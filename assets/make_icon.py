"""Dessine assets/rustnote.ico (et docs/icon.png) sans dépendance : une feuille dont la reliure est un engrenage."""
import math, struct, zlib, pathlib
ROOT = pathlib.Path(__file__).resolve().parent.parent
RUST, DARK, PAPER, LINE = (200, 74, 22), (122, 40, 10), (255, 249, 244), (226, 190, 168)

def rrect(x, y, l, t, r, b, k):
    dx, dy = max(l + k - x, x - (r - k), 0), max(t + k - y, y - (b - k), 0)
    return l <= x <= r and t <= y <= b and dx * dx + dy * dy <= k * k

def color(x, y):
    # engrenage en bas à droite, devant la feuille
    gx, gy = x - .70, y - .70
    d, a = math.hypot(gx, gy), math.atan2(gy, gx)
    tooth = .225 + (.045 if math.cos(a * 9) > .1 else 0)
    if d <= tooth: return PAPER if d < .085 else RUST
    if d <= tooth + .035: return None
    if rrect(x, y, .12, .05, .80, .95, .09):
        if x < .24: return DARK
        for ly, end in ((.24, .68), (.38, .68), (.52, .56)):
            if abs(y - ly) < .028 and .33 < x < end: return LINE if ly > .3 else RUST
        return PAPER
    return None

def png(n, ss=4):
    rows = bytearray()
    for j in range(n):
        rows.append(0)
        for i in range(n):
            px = [color((i + (u + .5) / ss) / n, (j + (v + .5) / ss) / n) for u in range(ss) for v in range(ss)]
            on = [p for p in px if p]
            rows += bytes([sum(p[k] for p in on) // len(on) for k in range(3)] + [255 * len(on) // len(px)]) if on else bytes(4)
    chunk = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(bytes(rows), 9)) + chunk(b'IEND', b'')

sizes = [16, 20, 24, 32, 40, 48, 64, 256]
imgs = [png(s) for s in sizes]
head, off = struct.pack('<HHH', 0, 1, len(sizes)), 6 + 16 * len(sizes)
for s, d in zip(sizes, imgs):
    head += struct.pack('<BBBBHHII', s % 256, s % 256, 0, 0, 1, 32, len(d), off); off += len(d)
(ROOT / 'assets/rustnote.ico').write_bytes(head + b''.join(imgs))
(ROOT / 'docs/icon.png').write_bytes(imgs[-1])
