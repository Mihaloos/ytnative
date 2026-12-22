//! Process-wide network options: an HTTP/SOCKS proxy and DNS-over-HTTPS. Every HTTP client the
//! app builds comes from [`builder`], so one call to [`configure`] at startup covers YouTube,
//! thumbnails, SponsorBlock and the lounge. (The TV's media pipeline fetches video segments
//! itself and uses neither; a proxy for video needs the local segment relay.)

use anyhow::{bail, Result};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetConfig {
    /// `http://host:port`, `https://...`, `socks5://host:port` or `socks5h://...`; empty = direct.
    pub proxy: String,
    /// DoH provider: "" / "off", "cloudflare", "google", or an `https://IP/dns-query` URL. "quad9"
    /// is accepted but means the system resolver (Quad9 retired its JSON service).
    pub doh: String,
}

static CONFIG: RwLock<Option<NetConfig>> = RwLock::new(None);

/// Validates and installs `cfg` for clients built from now on.
pub fn configure(cfg: NetConfig) -> Result<()> {
    if !cfg.proxy.is_empty() {
        reqwest::Proxy::all(&cfg.proxy)?;
    }
    if !cfg.doh.is_empty() && cfg.doh != "off" && cfg.doh != "quad9" {
        doh_endpoint(&cfg.doh)?;
    }
    *CONFIG.write().unwrap() = Some(cfg);
    Ok(())
}

/// A blocking client builder with the configured proxy / DNS. gzip is on.
pub fn builder() -> reqwest::blocking::ClientBuilder {
    let mut b = reqwest::blocking::Client::builder().gzip(true);
    let cfg = CONFIG.read().unwrap().clone().unwrap_or_default();
    if !cfg.proxy.is_empty() {
        if let Ok(p) = reqwest::Proxy::all(&cfg.proxy) {
            b = b.proxy(p);
        }
    }
    if let Ok(url) = doh_endpoint(&cfg.doh) {
        // A proxy that resolves names itself (socks5h, HTTP CONNECT) makes local DNS moot, but
        // the resolver is harmless there.
        b = b.dns_resolver(Arc::new(Doh::new(url)));
    }
    b
}

/// Shorthand: [`builder`] with a timeout, built.
pub fn client(timeout: Duration) -> reqwest::blocking::Client {
    builder().timeout(timeout).build().unwrap_or_default()
}

/// Image hosts that any Google front end serves (issue #55).
const FRONTEND_HOSTS: &[&str] = &["i.ytimg.com", "i9.ytimg.com", "yt3.ggpht.com", "yt3.googleusercontent.com"];
/// Names whose addresses are other Google front ends, tried when an image host cannot be reached.
const FRONTEND_NAMES: &[&str] = &["www.google.com", "www.gstatic.com"];
/// The most front-end addresses tried per host (each may take a connect timeout).
const FRONTEND_TRIES: usize = 4;
/// Connect + TLS limit for a front-end try and for image clients.
pub const IMAGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);

/// Per image host, once its own addresses failed: `Some` = a front end that answered (used for
/// the rest of the session), `None` = none did (the normal path only, no more tries).
static ROUTES: Mutex<Option<HashMap<String, Option<reqwest::blocking::Client>>>> = Mutex::new(None);
/// One front-end search at a time; the other workers wait for its result.
static PROBE: Mutex<()> = Mutex::new(());

/// GET `url` with `http`. On some networks every address DNS gives for a Google image host is
/// blocked (TCP connects, TLS never finishes, issue #55). When such a host fails to *connect*
/// (an HTTP answer of any kind is left alone), the same request is tried on the addresses of
/// another Google name: any Google front end serves any Google host, the URL, SNI and `Host` stay
/// the original's, and the certificate must still validate for it, so only a real Google front
/// end can answer. The working address is kept for the session. With a proxy set, the proxy
/// connects, so this is skipped. On a network that reaches the host, nothing changes. `log`
/// gets one line when a host's route is decided.
pub fn get_with_frontend_fallback(http: &reqwest::blocking::Client, url: &str, timeout: Duration, log: impl Fn(&str)) -> reqwest::Result<reqwest::blocking::Response> {
    let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    if !FRONTEND_HOSTS.contains(&host.as_str()) || proxy_set() {
        return http.get(url).send();
    }
    if let Some(Some(c)) = route(&host) {
        match c.get(url).send() {
            // That address is gone too (another network, a front end taken down): forgotten, and
            // looked for anew below.
            Err(e) if e.is_connect() => {
                if let Some(r) = ROUTES.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                    r.remove(&host);
                }
            }
            other => return other,
        }
    }
    let err = match http.get(url).send() {
        Err(e) if e.is_connect() => e,
        other => return other,
    };
    let _one = PROBE.lock().unwrap_or_else(|p| p.into_inner());
    match route(&host) {
        Some(Some(c)) => return c.get(url).send(),
        Some(None) => return Err(err),
        None => {}
    }
    let found = frontend_addrs().into_iter().find_map(|addr| {
        let c = reqwest::blocking::Client::builder()
            .gzip(true)
            .connect_timeout(IMAGE_CONNECT_TIMEOUT)
            .timeout(timeout)
            .resolve(&host, addr)
            .build()
            .ok()?;
        let r = c.get(url).send().ok()?;
        Some((c, r))
    });
    let mut routes = ROUTES.lock().unwrap_or_else(|p| p.into_inner());
    let routes = routes.get_or_insert_with(HashMap::new);
    match found {
        Some((c, r)) => {
            log(&format!("net: {host} could not be reached; using another Google front end"));
            routes.insert(host, Some(c));
            Ok(r)
        }
        None => {
            log(&format!("net: {host} could not be reached, nor any other Google front end"));
            routes.insert(host, None);
            Err(err)
        }
    }
}

fn route(host: &str) -> Option<Option<reqwest::blocking::Client>> {
    ROUTES.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(host).cloned()
}

fn proxy_set() -> bool {
    CONFIG.read().unwrap().as_ref().is_some_and(|c| !c.proxy.is_empty())
}

/// Addresses of other Google front ends (system resolver), IPv4 first, at most [`FRONTEND_TRIES`].
fn frontend_addrs() -> Vec<SocketAddr> {
    let mut v: Vec<SocketAddr> = Vec::new();
    for name in FRONTEND_NAMES {
        for a in (*name, 443).to_socket_addrs().into_iter().flatten() {
            if !v.contains(&a) {
                v.push(a);
            }
        }
    }
    v.sort_by_key(|a| a.is_ipv6());
    v.truncate(FRONTEND_TRIES);
    v
}

fn doh_endpoint(name: &str) -> Result<String> {
    Ok(match name {
        "" | "off" => bail!("DoH off"),
        "cloudflare" => "https://1.1.1.1/dns-query".into(),
        "google" => "https://8.8.8.8/resolve".into(),
        // Quad9 retired its JSON service (port 5053) in May 2025 and serves only RFC 8484 over
        // HTTP/2, which this client does not speak: the system resolver, rather than a dead
        // server and a 5 s stall every minute.
        "quad9" => bail!("Quad9 has no JSON DoH service"),
        u if u.starts_with("https://") => {
            // The endpoint is reached without DNS, so its host must be an IP literal.
            let url = reqwest::Url::parse(u)?;
            let host = url.host_str().unwrap_or("");
            let ip = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
            if url.scheme() != "https" || ip.parse::<IpAddr>().is_err() {
                bail!("DoH URL must use an IP address, not {host}");
            }
            u.into()
        }
        other => bail!("unknown DoH provider {other}"),
    })
}

/// DNS-over-HTTPS (JSON flavour, `application/dns-json`) with a small TTL cache. Falls back to
/// the system resolver when the DoH server is unreachable, so a bad setting never cuts the app off.
struct Doh {
    url: String,
    http: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>>,
    /// The DoH server did not answer: the system resolver until then (no 10 s wait per host).
    down_until: Arc<Mutex<Option<Instant>>>,
}

/// Well under the shortest timeout of the clients that use the resolver: a request must live to
/// see the system resolver's answer.
const DOH_TIMEOUT: Duration = Duration::from_millis(2500);

impl Doh {
    fn new(url: String) -> Doh {
        let http = reqwest::Client::builder().timeout(DOH_TIMEOUT).no_proxy().build().unwrap_or_default();
        Doh { url, http, cache: Arc::default(), down_until: Arc::default() }
    }
}

impl Resolve for Doh {
    fn resolve(&self, name: Name) -> Resolving {
        let (url, http, cache, down_until) = (self.url.clone(), self.http.clone(), self.cache.clone(), self.down_until.clone());
        let host = name.as_str().to_string();
        Box::pin(async move {
            if let Some((ips, until)) = cache.lock().unwrap().get(&host) {
                if Instant::now() < *until {
                    return Ok(addrs(ips.clone()));
                }
            }
            let mut ips = Vec::new();
            let mut ttl = 300u64;
            let doh_down = down_until.lock().unwrap().is_some_and(|t| Instant::now() < t);
            if !doh_down {
                for ty in ["A", "AAAA"] {
                    match query(&http, &url, &host, ty).await {
                        Ok((found, t)) => {
                            ttl = ttl.min(t.max(30));
                            ips.extend(found);
                        }
                        // No answer to the first question: the second would only wait as long.
                        Err(_) => {
                            *down_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(60));
                            break;
                        }
                    }
                    if !ips.is_empty() {
                        break; // IPv4 is enough; AAAA only when there is no A record.
                    }
                }
            }
            if ips.is_empty() {
                // System resolver fallback, off the client's runtime thread (it blocks).
                let h = host.clone();
                ips = tokio::task::spawn_blocking(move || (h.as_str(), 0).to_socket_addrs().map(|a| a.map(|a| a.ip()).collect::<Vec<_>>()))
                    .await
                    .map_err(|e| std::io::Error::other(e.to_string()))??;
            } else {
                let now = Instant::now();
                let mut c = cache.lock().unwrap();
                c.retain(|_, (_, until)| *until > now);
                c.insert(host, (ips.clone(), now + Duration::from_secs(ttl)));
            }
            Ok(addrs(ips))
        })
    }
}

fn addrs(ips: Vec<IpAddr>) -> Addrs {
    Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)))
}

async fn query(http: &reqwest::Client, url: &str, host: &str, ty: &str) -> Result<(Vec<IpAddr>, u64)> {
    let v: serde_json::Value = http
        .get(url)
        .query(&[("name", host), ("type", ty)])
        .header("accept", "application/dns-json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parse_answer(&v))
}

/// Addresses and the smallest TTL from a dns-json answer (CNAME chains are skipped).
fn parse_answer(v: &serde_json::Value) -> (Vec<IpAddr>, u64) {
    let mut ttl = u64::MAX;
    let ips = v["Answer"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| matches!(a["type"].as_u64(), Some(1) | Some(28)))
        .filter_map(|a| {
            ttl = ttl.min(a["TTL"].as_u64().unwrap_or(300));
            a["data"].as_str()?.parse().ok()
        })
        .collect();
    (ips, if ttl == u64::MAX { 300 } else { ttl })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dns_json() {
        let v = serde_json::json!({"Status":0,"Answer":[
            {"name":"www.youtube.com","type":5,"TTL":100,"data":"youtube-ui.l.google.com."},
            {"name":"youtube-ui.l.google.com","type":1,"TTL":120,"data":"142.250.1.1"},
            {"name":"youtube-ui.l.google.com","type":1,"TTL":60,"data":"142.250.1.2"}]});
        let (ips, ttl) = parse_answer(&v);
        assert_eq!(ips.len(), 2);
        assert_eq!(ttl, 60);
    }

    #[test]
    fn endpoints() {
        assert!(doh_endpoint("off").is_err());
        assert_eq!(doh_endpoint("cloudflare").unwrap(), "https://1.1.1.1/dns-query");
        assert!(doh_endpoint("https://dns.example/dns-query").is_err());
        assert!(doh_endpoint("https://[2606:4700::1111]/dns-query").is_ok());
        assert!(doh_endpoint("https://https://1.1.1.1/dns-query").is_err());
        assert!(doh_endpoint("https://1.1.1.1:x@dns.example/dns-query").is_err());
        assert!(doh_endpoint("https://1.1.1.1:8443/dns-query").is_ok());
        // A saved "quad9" keeps the proxy and uses the system resolver.
        assert!(doh_endpoint("quad9").is_err());
        assert!(configure(NetConfig { proxy: String::new(), doh: "quad9".into() }).is_ok());
        assert!(configure(NetConfig { proxy: "socks5h://127.0.0.1:1080".into(), doh: "off".into() }).is_ok());
        assert!(configure(NetConfig { proxy: "not a url".into(), doh: String::new() }).is_err());
    }

    #[test]
    #[ignore = "network"]
    fn blocked_image_host_falls_back_to_another_front_end() {
        // i.ytimg.com pointed at an address nothing answers on, as on the networks of #55.
        let blocked = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .resolve("i.ytimg.com", "10.255.255.1:443".parse().unwrap())
            .build()
            .unwrap();
        let url = "https://i.ytimg.com/vi/dQw4w9WgXcQ/mqdefault.jpg";
        let lines = Mutex::new(Vec::new());
        let r = get_with_frontend_fallback(&blocked, url, Duration::from_secs(10), |l| lines.lock().unwrap().push(l.to_string())).unwrap();
        assert!(r.status().is_success());
        assert!(lines.lock().unwrap()[0].contains("another Google front end"));
        // Pinned: the next request goes straight to the front end.
        assert!(get_with_frontend_fallback(&blocked, url, Duration::from_secs(10), |_| panic!("probed again")).unwrap().status().is_success());
    }

    #[test]
    #[ignore = "network"]
    fn resolves_via_cloudflare() {
        configure(NetConfig { proxy: String::new(), doh: "cloudflare".into() }).unwrap();
        let r = client(Duration::from_secs(10)).get("https://www.youtube.com/robots.txt").send().unwrap();
        assert!(r.status().is_success());
    }
}
