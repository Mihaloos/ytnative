//! Wayland surface handling and the LS2 pump, adapted from plx-native's `src/system.rs`
//! (GPL-3.0-or-later). The UI plane must have an empty opaque region, or the compositor treats it
//! as opaque and the video plane beneath it never shows.

use crate::sdl;
use plx_base::eventlog::log;
use std::os::raw::{c_int, c_uint, c_void};
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

extern "C" {
    fn wl_proxy_marshal(proxy: *mut c_void, opcode: c_uint, ...);
    fn g_main_context_pending(ctx: *mut c_void) -> c_int;
    fn g_main_context_iteration(ctx: *mut c_void, may_block: c_int) -> c_int;
}

const WL_SURFACE_SET_OPAQUE_REGION: c_uint = 4;
const SDL_SYSWM_WAYLAND: i32 = 6;

static SURFACE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static DISPLAY: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Marks the whole surface non-opaque. Takes effect at the next buffer commit (the GL swap).
pub fn clear_opaque_region() {
    let s = SURFACE.load(Ordering::Relaxed);
    if !s.is_null() {
        unsafe { wl_proxy_marshal(s, WL_SURFACE_SET_OPAQUE_REGION, std::ptr::null_mut::<c_void>()) };
    }
}

/// Drops the borrowed Wayland handles (the app is going to the background).
pub fn release() -> bool {
    let had = !SURFACE.swap(std::ptr::null_mut(), Ordering::Relaxed).is_null();
    DISPLAY.store(std::ptr::null_mut(), Ordering::Relaxed);
    if had {
        log("wl: released borrowed Wayland handles");
    }
    had
}

/// Reads wl_display / wl_surface out of SDL_SysWMinfo. The version handshake must use the RUNTIME
/// SDL version (SDL >= 2.0.6 refuses older callers), and the buffer is over-allocated because LG's
/// fork writes more than upstream headers declare.
pub fn grab(win: *mut c_void) {
    release();
    // Aligned like the C struct SDL writes into (ints and pointers), not like a byte array.
    #[repr(C, align(8))]
    struct WmInfo([u8; 512]);
    let mut wm = WmInfo([0; 512]);
    let info = &mut wm.0;
    unsafe {
        sdl::SDL_GetVersion(info.as_mut_ptr());
        let ok = sdl::SDL_GetWindowWMInfo(win, info.as_mut_ptr() as *mut c_void);
        let subsystem = i32::from_ne_bytes(info[4..8].try_into().unwrap());
        if ok != 0 && subsystem == SDL_SYSWM_WAYLAND {
            let p = info.as_ptr().add(8) as *const *mut c_void;
            let display = p.read_unaligned();
            let surface = p.add(1).read_unaligned();
            if !display.is_null() && !surface.is_null() {
                DISPLAY.store(display, Ordering::Relaxed);
                SURFACE.store(surface, Ordering::Relaxed);
            }
            // Asked now, so Search already lays out ytnative's keys on a TV without the keyboard.
            if !display.is_null() && !has_text_model() {
                crate::textin::note_unavailable();
            }
        }
        // The framebuffer's alpha: without it a clear to alpha 0 is no hole for the video plane.
        let mut alpha: c_int = -1;
        sdl::glGetIntegerv(sdl::GL_ALPHA_BITS, &mut alpha);
        log(&format!(
            "wl: sdl={}.{}.{} wm_ok={ok} subsystem={subsystem} surface={:p} alpha_bits={alpha}",
            info[0],
            info[1],
            info[2],
            SURFACE.load(Ordering::Relaxed)
        ));
        if SURFACE.load(Ordering::Relaxed).is_null() {
            log("wl: NO wl_surface: the UI plane cannot be made transparent; video would play invisibly beneath it");
        }
    }
    clear_opaque_region();
}

/// Whether the compositor offers `text_model_factory`, the TV keyboard's Wayland interface.
/// LG's SDL opens the keyboard (`SDL_StartTextInput` -> `WebOSShowScreenKeyboard`) through it
/// WITHOUT checking it was bound: its per-seat record is `malloc`ed and never cleared, and the
/// factory field is set only when the registry announces the global. On a TV that does not (webOS
/// 26, #49) SDL hands that uncleared field to `wl_proxy_get_user_data` and the app crashes
/// (SIGSEGV). Asked once, on a queue of our own so SDL's events are not dispatched from here;
/// `true` when it cannot be asked (no display yet, an old libwayland), as before.
pub fn has_text_model() -> bool {
    static ANSWER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(&a) = ANSWER.get() {
        return a;
    }
    let display = DISPLAY.load(Ordering::Relaxed);
    if display.is_null() {
        return true;
    }
    let found = unsafe { registry_has(display, c"text_model_factory") };
    log(&format!("wl: text_model_factory {}", match found {
        Some(true) => "offered",
        Some(false) => "NOT offered: the TV keyboard stays closed (Search uses ytnative's keys)",
        None => "unknown",
    }));
    let a = found.unwrap_or(true);
    let _ = ANSWER.set(a);
    a
}

/// `SDL_StartTextInput`, with LG's SDL made to wait for the keyboard's Wayland globals.
///
/// `WebOSShowScreenKeyboard` `malloc`s its per-seat record on the first open of a run without
/// clearing it, asks for a registry, calls `wl_display_dispatch` once and then uses the record's
/// `text_model_factory` and `wl_seat` fields. When other events are already queued (a video just
/// closed, the pointer moving) that one dispatch returns before the registry's globals arrive, the
/// fields still hold old heap bytes, and the app crashes (SIGSEGV in libwayland, seen on the C3).
/// SDL calls libwayland through pointers of its own, so the one to `wl_display_dispatch` is made to
/// lead to `wl_display_roundtrip` for this one call: the roundtrip returns only once everything
/// sent before it, the globals included, has been dispatched. The pointer is found by its value in
/// SDL's data: newer sets export it by name, webOS 4.10 does not (and crashed there on 2026-12-25).
pub fn start_text_input() {
    let (dispatch, roundtrip) = (wl_sym::<usize>(c"wl_display_dispatch"), wl_sym::<usize>(c"wl_display_roundtrip"));
    let slots = match (dispatch, roundtrip) {
        (Some(d), Some(r)) => {
            ROUNDTRIP.store(r, Ordering::SeqCst);
            sdl_words(d)
        }
        _ => Vec::new(),
    };
    let before = ROUNDTRIPS.load(Ordering::SeqCst);
    unsafe {
        for s in &slots {
            s.write_volatile(all_events as *const () as usize);
        }
        sdl::SDL_StartTextInput();
        for s in &slots {
            s.write_volatile(dispatch.unwrap_or_default());
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let n = ROUNDTRIPS.load(Ordering::SeqCst) - before;
        log(&format!("wl: the TV keyboard opened with {n} roundtrip(s), {} pointer(s) (LG's SDL keyboard race)", slots.len()));
    });
}

type DispatchFn = unsafe extern "C" fn(*mut c_void) -> c_int;
static ROUNDTRIP: AtomicUsize = AtomicUsize::new(0);
static ROUNDTRIPS: AtomicUsize = AtomicUsize::new(0);

/// Stands in for `wl_display_dispatch` while the keyboard opens.
unsafe extern "C" fn all_events(display: *mut c_void) -> c_int {
    ROUNDTRIPS.fetch_add(1, Ordering::SeqCst);
    let roundtrip: DispatchFn = std::mem::transmute(ROUNDTRIP.load(Ordering::SeqCst));
    roundtrip(display)
}

/// The words of SDL's writable data that hold `value`.
fn sdl_words(value: usize) -> Vec<*mut usize> {
    struct Find {
        value: usize,
        found: Vec<*mut usize>,
    }
    unsafe extern "C" fn each(info: *mut libc::dl_phdr_info, _size: usize, data: *mut c_void) -> c_int {
        let (info, find) = (&*info, &mut *(data as *mut Find));
        if info.dlpi_name.is_null() || !std::ffi::CStr::from_ptr(info.dlpi_name).to_string_lossy().contains("/libSDL2-2.0") {
            return 0;
        }
        let parts = std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize);
        let range = |p: &libc::Elf32_Phdr| {
            let from = info.dlpi_addr as usize + p.p_vaddr as usize;
            from..from + p.p_memsz as usize
        };
        // What the loader made read-only again after it filled it in.
        let fixed = parts.iter().find(|p| p.p_type == libc::PT_GNU_RELRO).map(range).unwrap_or(0..0);
        for p in parts.iter().filter(|p| p.p_type == libc::PT_LOAD && p.p_flags & libc::PF_W != 0) {
            let r = range(p);
            let size = std::mem::size_of::<usize>();
            for at in (r.start.next_multiple_of(size)..r.end.saturating_sub(size - 1)).step_by(size) {
                let word = at as *mut usize;
                if !fixed.contains(&at) && word.read_volatile() == find.value {
                    find.found.push(word);
                }
            }
        }
        1
    }
    let mut find = Find { value, found: Vec::new() };
    unsafe { libc::dl_iterate_phdr(Some(each), &mut find as *mut Find as *mut c_void) };
    find.found
}

fn wl_sym<T>(name: &std::ffi::CStr) -> Option<T> {
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
}

#[repr(C)]
struct RegistryListener {
    global: unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *const std::ffi::c_char, u32),
    global_remove: unsafe extern "C" fn(*mut c_void, *mut c_void, u32),
}

struct Lookup {
    want: &'static std::ffi::CStr,
    found: bool,
}

unsafe extern "C" fn on_global(data: *mut c_void, _reg: *mut c_void, _name: u32, iface: *const std::ffi::c_char, _ver: u32) {
    let l = &mut *(data as *mut Lookup);
    if !iface.is_null() && std::ffi::CStr::from_ptr(iface) == l.want {
        l.found = true;
    }
}

unsafe extern "C" fn on_global_remove(_data: *mut c_void, _reg: *mut c_void, _name: u32) {}

static LISTENER: RegistryListener = RegistryListener { global: on_global, global_remove: on_global_remove };

/// Whether the registry announces `iface`: a registry of our own on a private event queue, one
/// roundtrip. `None` when this libwayland lacks the calls (proxy wrappers came in 1.11).
unsafe fn registry_has(display: *mut c_void, iface: &'static std::ffi::CStr) -> Option<bool> {
    type Ptr = *mut c_void;
    let create_queue = wl_sym::<unsafe extern "C" fn(Ptr) -> Ptr>(c"wl_display_create_queue")?;
    let destroy_queue = wl_sym::<unsafe extern "C" fn(Ptr)>(c"wl_event_queue_destroy")?;
    let wrap = wl_sym::<unsafe extern "C" fn(Ptr) -> Ptr>(c"wl_proxy_create_wrapper")?;
    let unwrap = wl_sym::<unsafe extern "C" fn(Ptr)>(c"wl_proxy_wrapper_destroy")?;
    let set_queue = wl_sym::<unsafe extern "C" fn(Ptr, Ptr)>(c"wl_proxy_set_queue")?;
    let construct = wl_sym::<unsafe extern "C" fn(Ptr, u32, *const c_void, ...) -> Ptr>(c"wl_proxy_marshal_constructor")?;
    let add_listener = wl_sym::<unsafe extern "C" fn(Ptr, *const c_void, Ptr) -> c_int>(c"wl_proxy_add_listener")?;
    let roundtrip = wl_sym::<unsafe extern "C" fn(Ptr, Ptr) -> c_int>(c"wl_display_roundtrip_queue")?;
    let destroy = wl_sym::<unsafe extern "C" fn(Ptr)>(c"wl_proxy_destroy")?;
    let registry_iface = libc::dlsym(libc::RTLD_DEFAULT, c"wl_registry_interface".as_ptr());
    if registry_iface.is_null() {
        return None;
    }
    let queue = create_queue(display);
    if queue.is_null() {
        return None;
    }
    let wrapper = wrap(display);
    if wrapper.is_null() {
        destroy_queue(queue);
        return None;
    }
    set_queue(wrapper, queue);
    // wl_display.get_registry (opcode 1); the registry inherits the wrapper's queue.
    let registry = construct(wrapper, 1, registry_iface, std::ptr::null_mut::<c_void>());
    let mut lookup = Lookup { want: iface, found: false };
    let answer = if registry.is_null() {
        None
    } else {
        add_listener(registry, &LISTENER as *const RegistryListener as *const c_void, &mut lookup as *mut Lookup as Ptr);
        let ok = roundtrip(display, queue) >= 0;
        destroy(registry);
        ok.then_some(lookup.found)
    };
    unwrap(wrapper);
    destroy_queue(queue);
    answer
}

/// Dispatches pending default-context GLib work: SDL's registerApp replies (app lifecycle) are
/// delivered here.
pub fn ls2_pump() {
    unsafe {
        let mut guard = 8;
        while guard > 0 && g_main_context_pending(std::ptr::null_mut()) != 0 {
            g_main_context_iteration(std::ptr::null_mut(), 0);
            guard -= 1;
        }
    }
}

fn nothing() {}

/// The TV's menu language from its settings service, for the "System" interface language. webOS
/// 4 starts an app without `LANG`, which was all "System" read, so it stayed English there (#44).
/// Asked once at start on a thread of its own, so a slow bus holds the start back 800 ms at most.
fn system_locale() -> plx_platform::tv::LocaleReply {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = crate::ls2::Luna::wide(plx_base::paths::app_id())
            .map(|l| l.call("luna://com.webos.settingsservice/getSystemSettings", r#"{"keys":["localeInfo"]}"#));
        let _ = tx.send(r);
    });
    match rx.recv_timeout(std::time::Duration::from_millis(800)) {
        Ok(Ok(raw)) => plx_platform::tv::LocaleReply::Reply(raw),
        _ => plx_platform::tv::LocaleReply::Unavailable,
    }
}

/// Our `tv::Port`: the window/surface/bus entries are ours, Home comes from plx's webOS glue, the
/// rest (Plex storage, Starfish feed sink, toasts) stays at the library's no-op defaults.
pub static PORT: plx_platform::tv::Port = plx_platform::tv::Port {
    probe_device: nothing,
    start_capability_probe: nothing,
    repair_sandbox: || Err(plx_platform::tv::sandbox::Failure::Unsupported),
    seal: |_| None,
    open: |_| None,
    remove: |_, _| {},
    system_locale,
    sound_output: || plx_platform::tv::sound::Reply::NoPlatform,
    go_home: plx_platform::webos::go_home,
    poll_home: plx_platform::webos::poll_home,
    deliver_toast: plx_platform::tv::toast::deliver_without_port,
    bind_window: |_| {},
    grab_surface: grab,
    release_surface: release,
    arm_opaque_region: nothing,
    opaque_route: |_| {},
    clear_opaque_region,
    pump_bus: ls2_pump,
    frame_probe_request: nothing,
    frame_probe_prepare_begin: nothing,
    frame_probe_prepare_end: nothing,
    frame_probe_waiting: nothing,
    frame_probe_acquired: nothing,
    frame_probe_fields: String::new,
    sink: &plx_platform::tv::sink::NoSink,
    display_sink: &plx_platform::tv::sink::NoSink,
    uri_media: &plx_platform::tv::uri::NoUriMedia,
};
