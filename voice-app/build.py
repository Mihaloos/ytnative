"""Packs the listening web app (app/) into an .ipk: python -I voice-app/build.py OUT.ipk"""
import sys, io, os, tarfile, json, time
sl, out = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'app'), sys.argv[1]
info = json.load(open(os.path.join(sl, 'appinfo.json'), encoding='utf-8')); ID, V = info['id'], info['version']
def tar(soubory):
    b = io.BytesIO(); t = tarfile.open(fileobj=b, mode='w:gz', format=tarfile.GNU_FORMAT); dirs = set()
    for n, d in soubory:
        c = ''
        for p in n.split('/')[:-1]:
            c += p + '/'
            if c not in dirs:
                dirs.add(c); i = tarfile.TarInfo(c.rstrip('/')); i.type = tarfile.DIRTYPE; i.mode = 0o755; i.mtime = int(time.time()); t.addfile(i)
        i = tarfile.TarInfo(n); i.size = len(d); i.mode = 0o644; i.mtime = int(time.time()); t.addfile(i, io.BytesIO(d))
    t.close(); return b.getvalue()
A = 'usr/palm/applications/%s/' % ID
f = [(A + n, open(os.path.join(sl, n), 'rb').read()) for n in sorted(os.listdir(sl))]
f.append(('usr/palm/packages/%s/packageinfo.json' % ID, json.dumps({'id': ID, 'version': V, 'app': ID}).encode()))
ctl = ('Package: %s\nVersion: %s\nSection: misc\nPriority: optional\nArchitecture: all\nInstalled-Size: %d\nMaintainer: N/A <nobody@example.com>\nDescription: webOS app\nwebOS-Package-Format-Version: 2\nwebOS-Packager-Version: x.y.x\n' % (ID, V, sum(len(d) for _, d in f))).encode()
o = b'!<arch>\n'
for n, d in (('debian-binary', b'2.0\n'), ('control.tar.gz', tar([('control', ctl)])), ('data.tar.gz', tar(f))):
    o += ('%-16s%-12d%-6d%-6d%-8s%-10d`\n' % (n, int(time.time()), 0, 0, '100644', len(d))).encode() + d + (b'\n' if len(d) % 2 else b'')
open(out, 'wb').write(o); print(len(o))
