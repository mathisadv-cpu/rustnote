"""Pilote de test : lance RustNote avec un dossier de données jetable et le commande par messages Windows.
   Les scénarios sont dans smoke() ; `python tests/ui.py [exe]` renvoie 0 si tout passe."""
import ctypes as C, ctypes.wintypes as W, os, pathlib, shutil, struct, subprocess, sys, tempfile, time, zlib
u, g, k = C.WinDLL('user32', use_last_error=True), C.WinDLL('gdi32'), C.WinDLL('kernel32')
for f, a, r in [(u.SendMessageW, [W.HWND, W.UINT, C.c_size_t, C.c_void_p], C.c_ssize_t), (u.PostMessageW, [W.HWND, W.UINT, C.c_size_t, C.c_ssize_t], W.BOOL),
                (u.GetDC, [W.HWND], W.HDC), (u.ReleaseDC, [W.HWND, W.HDC], C.c_int), (g.CreateCompatibleDC, [W.HDC], W.HDC), (g.CreateCompatibleBitmap, [W.HDC, C.c_int, C.c_int], W.HBITMAP),
                (g.SelectObject, [W.HDC, W.HANDLE], W.HANDLE), (u.PrintWindow, [W.HWND, W.HDC, W.UINT], W.BOOL), (g.DeleteObject, [W.HANDLE], W.BOOL), (g.DeleteDC, [W.HDC], W.BOOL),
                (g.GetDIBits, [W.HDC, W.HBITMAP, W.UINT, W.UINT, C.c_void_p, C.c_void_p, W.UINT], C.c_int)]:
    f.argtypes, f.restype = a, r
u.SetProcessDpiAwarenessContext(C.c_void_p(-4))
CTRL, SHIFT = 0x11, 0x10

class App:
    def __init__(self, exe, data, *files):
        self.env = {**os.environ, 'RUSTNOTE_DATA': str(data)}
        self.exe = str(pathlib.Path(exe).resolve())
        self.p = subprocess.Popen([self.exe, *map(str, files)], env=self.env)
        t = time.time()
        while not (w := self.windows()):
            if time.time() - t > 8: raise RuntimeError('pas de fenêtre')
            time.sleep(.01)
        self.start = time.time() - t
        self.h = w[0]
        time.sleep(.4)
    def again(self, *files): subprocess.run([self.exe, *map(str, files)], env=self.env, timeout=10); time.sleep(.4)
    def windows(self, cls='RustNoteWindow'):
        out = []
        def cb(h, _):
            pid = W.DWORD(); u.GetWindowThreadProcessId(h, C.byref(pid))
            if pid.value == self.p.pid and u.IsWindowVisible(h) and self.cls(h).startswith(cls): out.append(h)
            return True
        u.EnumWindows(C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)(cb), 0)
        return out
    def cls(self, h): b = C.create_unicode_buffer(64); u.GetClassNameW(h, b, 64); return b.value
    def kids(self, cls):
        out = []
        u.EnumChildWindows(self.h, C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)(lambda h, _: (out.append(h) if self.cls(h) == cls and u.IsWindowVisible(h) else None, True)[1]), 0)
        return out
    @property
    def ed(self): return self.kids('RustNoteText')[0]
    def text(self, h=None):
        h = h or self.ed
        n = u.SendMessageW(h, 14, 0, None); b = C.create_unicode_buffer(n + 1); u.SendMessageW(h, 13, n + 1, C.cast(b, C.c_void_p)); return b.value.replace('\r\n', '\n').replace('\r', '\n')
    def title(self): b = C.create_unicode_buffer(300); u.GetWindowTextW(self.h, b, 300); return b.value
    def type(self, s, h=None):
        b = s.encode('utf-16-le')
        for c in struct.unpack(f'<{len(b) // 2}H', b):
            u.PostMessageW(h or self.ed, 0x102, 13 if c == 10 else c, 0)
        time.sleep(.25)
    def key(self, vk, *mods, h=None, wait=.3):
        """Touche avec modificateurs, en partageant l'état clavier du fil de la fenêtre."""
        vk = ord(vk) if isinstance(vk, str) else vk
        h = h or self.ed
        me, tid = k.GetCurrentThreadId(), u.GetWindowThreadProcessId(self.h, None)
        u.AttachThreadInput(me, tid, True)
        st = (C.c_ubyte * 256)()
        for m in mods: st[m] = 0x80
        u.SetKeyboardState(st)
        u.PostMessageW(h, 0x100, vk, 0)
        end = time.time() + .08      # une activation de fenêtre remet l'état à zéro : on le maintient
        while time.time() < end: u.SetKeyboardState(st); time.sleep(.001)
        time.sleep(wait)
        u.SetKeyboardState((C.c_ubyte * 256)())
        u.AttachThreadInput(me, tid, False)
    def click(self, x, y, h=None):
        h = h or self.h
        for m, w in ((0x200, 0), (0x201, 1), (0x202, 0)): u.PostMessageW(h, m, w, (y << 16) | (x & 0xFFFF))
        time.sleep(.3)
    def shot(self, path, h=None):
        h = h or self.h
        r = W.RECT(); u.GetWindowRect(h, C.byref(r)); w, n = r.right - r.left, r.bottom - r.top
        d = u.GetDC(None); m = g.CreateCompatibleDC(d); b = g.CreateCompatibleBitmap(d, w, n); o = g.SelectObject(m, b)
        u.PrintWindow(h, m, 2); g.SelectObject(m, o)
        buf = C.create_string_buffer(w * n * 4); hd = struct.pack('<IiiHHIIiiII', 40, w, -n, 1, 32, 0, 0, 0, 0, 0, 0)
        g.GetDIBits(m, b, 0, n, buf, C.create_string_buffer(hd, 64), 0)
        g.DeleteObject(b); g.DeleteDC(m); u.ReleaseDC(None, d)
        px = bytearray(buf.raw); px[0::4], px[2::4] = px[2::4], px[0::4]; px[3::4] = b'\xff' * (w * n)
        m = 8 * u.GetDpiForWindow(h) // 96 if h == self.h else 0      # bords invisibles
        raw = b''.join(b'\0' + px[(i * w + m) * 4:((i + 1) * w - m) * 4] for i in range(n - m)); w, n = w - 2 * m, n - m
        ch = lambda t, x: struct.pack('>I', len(x)) + t + x + struct.pack('>I', zlib.crc32(t + x))
        pathlib.Path(path).write_bytes(b'\x89PNG\r\n\x1a\n' + ch(b'IHDR', struct.pack('>IIBBBBB', w, n, 8, 6, 0, 0, 0)) + ch(b'IDAT', zlib.compress(raw, 6)) + ch(b'IEND', b''))
        return raw
    def close(self):
        u.PostMessageW(self.h, 0x10, 0, 0)
        try: self.p.wait(6)
        except subprocess.TimeoutExpired: return False
        assert self.p.returncode == 0, f'code de sortie {self.p.returncode:#x}'
        return True
    def kill(self):
        if self.p.poll() is None: self.p.kill()

def dialog(a):
    for _ in range(30):
        if w := a.windows('RustNoteAsk'): return w[0]
        time.sleep(.05)
    raise AssertionError('boîte de dialogue attendue')
ENTER, ESC, TAB, HOME = 0x0D, 0x1B, 0x09, 0x24

def t_edit(d, exe):
    f = d / 'a.txt'; f.write_bytes(b'un\r\ndeux\r\nun trois\r\n')
    a = App(exe, d / 'data', f); yield a
    assert a.text() == 'un\ndeux\nun trois\n', a.text()
    a.type('X'); assert a.title().startswith('*a.txt') and a.text().startswith('Xun')
    a.key('Z', CTRL); assert a.text().startswith('un'); a.key('Y', CTRL); assert a.text().startswith('Xun')
    a.key('Z', CTRL)
    a.key('H', CTRL); e = a.kids('RustNoteField'); assert len(e) == 2
    a.type('UN', e[0]); a.type('dix', e[1])
    r = W.RECT(); u.GetClientRect(a.h, C.byref(r)); a.shot(d / 'replace.png')
    # « Tout remplacer » est le second bouton de la deuxième ligne
    s = u.GetDpiForWindow(a.h) / 96; a.click(int((52 + 420 + 8 + 120) * s), int((42 + 42 + 6 + 40 + 17) * s))
    assert a.text() == 'dix\ndeux\ndix trois\n', a.text()
    a.key('Z', CTRL); assert a.text() == 'un\ndeux\nun trois\n', 'une seule annulation attendue'
    a.key('Y', CTRL); a.key('S', CTRL)
    assert f.read_bytes() == b'dix\r\ndeux\r\ndix trois\r\n', f.read_bytes()
    assert a.title() == 'a.txt - RustNote', a.title()
    a.key(ESC, h=e[0]); assert not a.kids('RustNoteField')
    a.key('G', CTRL); w = dialog(a); ed = []
    u.EnumChildWindows(w, C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)(lambda h, _: (ed.append(h), True)[1]), 0)
    a.type('3', ed[0]); u.PostMessageW(ed[0], 0x100, ENTER, 0); time.sleep(.3); a.type('>')
    assert '\n>dix trois' in a.text(), a.text()

def t_session(d, exe):
    f = d / 'b.txt'; f.write_text('fichier')
    a = App(exe, d / 'data', f); yield a
    a.key('N', CTRL); a.type('brouillon é🦀'); a.key('N', CTRL); a.type('second')
    assert a.close(), 'doit se fermer sans question'
    a = App(exe, d / 'data'); yield a
    assert a.text() == 'second', a.text()
    a.key('1', CTRL); assert a.text() == 'fichier'; a.key('2', CTRL); assert a.text() == 'brouillon é🦀', a.text()
    a.type('+'); time.sleep(2); a.kill(); a.p.wait()          # plantage simulé
    a = App(exe, d / 'data'); yield a
    assert a.text() == '+brouillon é🦀' or a.text() == 'brouillon é🦀+', a.text()
    a.again(f); assert a.text() == 'fichier' and len(a.windows()) == 1
    a.again(); assert len(a.windows()) == 2, 'sans argument : nouvelle fenêtre'

def t_files(d, exe):
    enc = {'u16.txt': '\ufeffété\nfin'.encode('utf-16-le'), 'ansi.txt': 'été\nfin'.encode('cp1252'), 'bom.txt': b'\xef\xbb\xbf' + 'été\nfin'.encode(), 'rtf.txt': b'{\\rtf1 \\b gras}', 'cr.txt': b'a\rb'}
    for n, b in enc.items(): (d / n).write_bytes(b)
    a = App(exe, d / 'data', *[d / n for n in enc]); yield a
    for i, (n, b) in enumerate(enc.items()):
        a.key(str(i + 1), CTRL)
        assert a.title().startswith(n), (a.title(), n)
        assert a.text() == {'rtf.txt': '{\\rtf1 \\b gras}', 'cr.txt': 'a\nb'}.get(n, 'été\nfin'), (n, a.text())
        a.type('Z'); a.key('S', CTRL)
        out = (d / n).read_bytes()
        assert out == ({'u16.txt': '\ufeffZété\nfin'.encode('utf-16-le'), 'bom.txt': b'\xef\xbb\xbfZ' + 'été\nfin'.encode()}.get(n, b'Z' + b)), (n, out)

def t_markdown(d, exe):
    f = d / 'c.md'; f.write_bytes(b'mot\n')
    a = App(exe, d / 'data', f); yield a
    a.key('A', CTRL); a.key('B', CTRL); assert a.text() == '**mot**\n', a.text()
    a.key('B', CTRL); assert a.text() == 'mot\n', a.text()
    a.key('I', CTRL); assert a.text() == '*mot*\n', a.text()
    a.key('Z', CTRL); assert a.text() == 'mot\n', ('annulation', a.text())
    a.key('L', CTRL); a.key('R', CTRL); a.key('S', CTRL); assert f.read_bytes() == b'mot\n'

def t_dialogs(d, exe):
    f = d / 'e.txt'; f.write_text('x')
    a = App(exe, d / 'data', f); yield a
    a.key('N', CTRL); a.type('non enregistré'); a.key('W', CTRL)
    w = dialog(a); a.shot(d / 'ask.png', w); u.PostMessageW(w, 0x100, ESC, 0); time.sleep(.3)
    assert a.text() == 'non enregistré', 'Annuler garde tout'
    a.key('W', CTRL); w = dialog(a); u.PostMessageW(w, 0x100, TAB, 0); u.PostMessageW(w, 0x100, ENTER, 0); time.sleep(.3)
    assert a.text() == 'x', a.text()
    time.sleep(.05); f.write_text('modifié ailleurs', encoding='utf-8')
    u.PostMessageW(a.h, 0x8002, 0, 0); w = dialog(a); u.PostMessageW(w, 0x100, ENTER, 0); time.sleep(.3)
    assert a.text() == 'modifié ailleurs', a.text()
    a.key(0x74); assert ':' in a.text(), 'F5 insère heure et date'
    s = u.GetDpiForWindow(a.h) / 96; r = W.RECT(); u.GetClientRect(a.h, C.byref(r))
    a.click(r.right - int(26 * s), int(63 * s)); assert not a.kids('RustNoteText'); a.shot(d / 'settings.png')
    a.key(ESC, h=a.h); assert a.kids('RustNoteText')

class Interrupted(Exception): pass

def popups(a, n=1):
    for _ in range(40):
        if len(w := a.windows('RustNoteMenu')) == n: return w
        time.sleep(.05)
    # Un menu se ferme, à raison, quand une autre application passe devant : ce n'est alors pas un échec.
    if n and u.GetForegroundWindow() != a.h: raise Interrupted('une autre fenêtre est passée devant')
    out = pathlib.Path('echec'); out.mkdir(exist_ok=True); a.shot(out / 'fenetre.png')
    for i, h in enumerate(w): a.shot(out / f'menu{i}.png', h)
    c = W.POINT(); u.GetCursorPos(C.byref(c)); r = W.RECT(); u.GetWindowRect(a.h, C.byref(r))
    raise AssertionError(f'{n} menu(s) attendu(s), {len(w)} ouvert(s) ; souris {c.x},{c.y}, fenêtre {r.left},{r.top},{r.right},{r.bottom}')

def t_menus(d, exe):
    f = d / 'm.txt'; f.write_text('mot')
    a = App(exe, d / 'data', f); yield a
    s = u.GetDpiForWindow(a.h) / 96; px = lambda v: int(v * s)
    def at(h, x, y, *msgs):
        for m in msgs: u.PostMessageW(h, m, 0, (y << 16) | (x & 0xFFFF))
        time.sleep(.35)
    edit, view = (105, 175) if k.GetUserDefaultUILanguage() & 0x3FF == 0x0C else (76, 127)      # largeur des libellés
    a.click(px(35), px(63)); w = popups(a)[0]; a.shot(d / 'fichier.png', w)
    at(a.h, px(edit), px(63), 0x200); popups(a)                                  # glisser vers « Modifier »
    a.shot(d / 'modifier.png'); a.key(ESC, h=a.h); popups(a, 0)
    a.click(px(view), px(63)); w = popups(a)[0]                                  # Affichage > Zoom > Zoom avant
    at(w, px(60), px(18 + 4 + 16), 0x200); sub = [x for x in popups(a, 2) if x != w][0]
    at(sub, px(60), px(18 + 4 + 16), 0x200, 0x201, 0x202); popups(a, 0); a.shot(d / 'zoom.png')
    a.click(px(35), px(63)); popups(a); a.click(px(500), px(400)); popups(a, 0)  # clic à côté
    a.click(px(35), px(63)); popups(a); a.click(px(35), px(63)); popups(a, 0)    # second clic : referme
    a.key(0x79); popups(a)                                                       # F10, flèche droite, bas, Entrée
    a.key(0x27, h=a.h); popups(a); a.key(0x23, h=a.h); a.key(0x26, h=a.h); a.key(ENTER, h=a.h); popups(a, 0)
    if u.GetForegroundWindow() != a.h: raise Interrupted('une autre fenêtre est passée devant')
    assert ':' in a.text() and 'mot' in a.text(), ('Heure/Date au clavier', a.text())
    a.type('X'); assert 'X' in a.text(), 'le texte garde le focus'

def t_scroll(d, exe):
    """L'image décalée au défilement doit être identique à un dessin complet."""
    f = d / 's.md'; f.write_text('# Titre\n' + ''.join(f'ligne {i} **gras** `code` et une fôte\n' + '## Section\n' * (i % 7 == 0) for i in range(300)), encoding='utf-8')
    a = App(exe, d / 'data', f); yield a
    time.sleep(1.5)
    def same(what):
        time.sleep(.25); p = a.shot(d / 'a.png', a.ed); u.InvalidateRect(W.HWND(a.ed), None, False); time.sleep(.25); q = a.shot(d / 'b.png', a.ed)
        # Tolérance : le lissage de la vague rouge s'arrondit un peu différemment au bord d'une bande.
        assert max((abs(x - y) for x, y in zip(p, q) if x != y), default=0) <= 32, what
    seen = set()
    for delta in [-120] * 6 + [-360, 120, 240, -120]:
        u.PostMessageW(a.ed, 0x20A, (delta & 0xFFFF) << 16, 0); time.sleep(.4); same(f'molette {delta}'); seen.add((d / 'b.png').read_bytes())
    assert len(seen) > 6, 'la molette doit défiler'
    for code in (3, 1, 2, 7): u.PostMessageW(a.ed, 0x115, code, 0); same(f'barre {code}')

def t_long(d, exe):
    """La barre de défilement d'un long fichier se stabilise, et la fin est accessible."""
    f = d / 'long.log'; f.write_text(''.join(f'ligne {i}\n' for i in range(60000)))
    a = App(exe, d / 'data', f); yield a
    class SI(C.Structure): _fields_ = [('cb', W.UINT), ('mask', W.UINT), ('lo', C.c_int), ('hi', C.c_int), ('page', W.UINT), ('pos', C.c_int), ('track', C.c_int)]
    def bar(): s = SI(28, 0x17); u.GetScrollInfo(W.HWND(a.ed), 1, C.byref(s)); return s.hi, s.pos
    t = time.time()
    while bar()[0] < 500_000 and time.time() - t < 15: time.sleep(.1)
    full = bar()[0]; assert full > 500_000, full
    u.PostMessageW(a.ed, 0x20A, (-120 & 0xFFFF) << 16, 0); time.sleep(.8); assert 20 < bar()[1] < 200, bar()
    a.key(0x23, CTRL); hi, pos = bar(); assert hi >= full and pos > hi * .9, (full, hi, pos)

def t_big(d, exe):
    f = d / 'big.log'; line = 'ligne de journal numéro {:07d} — tout va bien\n'
    f.write_text(''.join(line.format(i) for i in range(500_000)), encoding='utf-8', newline='\n')
    t = time.time(); a = App(exe, d / 'data', f); yield a
    while a.title() != 'big.log - RustNote' and time.time() - t < 30: time.sleep(.05)
    size = f.stat().st_size; u.SendMessageW(a.ed, 14, 0, None); print(f'   {f.stat().st_size >> 20} Mo ouverts en {time.time() - t:.1f} s')
    a.type('Q'); assert a.title().startswith('*')
    for _ in range(3):          # l'état de Ctrl partagé peut se perdre si une autre fenêtre s'active au même moment
        a.key('S', CTRL, wait=1)
        if not a.title().startswith('*'): break
    with f.open('rb') as h: assert h.read(6) == b'Qligne', 'enregistrement'
    assert f.stat().st_size == size + 1

def t_clipboard(d, exe):
    """Écrase le presse-papiers : seulement avec --clipboard (machine de build)."""
    f = d / 'p.txt'; f.write_bytes(b'un\r\ndeux')
    a = App(exe, d / 'data', f); yield a
    a.key('A', CTRL); a.key('C', CTRL); a.key('N', CTRL); a.key('V', CTRL); assert a.text() == 'un\ndeux', a.text()
    a.key('A', CTRL); a.key('X', CTRL); assert a.text() == '', a.text()
    a.key('V', CTRL); a.key('V', CTRL); assert a.text() == 'un\ndeuxun\ndeux', a.text()

def smoke(exe):
    from concurrent.futures import ThreadPoolExecutor
    root = pathlib.Path(tempfile.mkdtemp(prefix='rustnote-ui-'))
    def run(fn, tries=4):
        d = root / f'{fn.__name__}{tries if tries < 4 else ""}'; d.mkdir(); apps = []
        try:
            for a in fn(d, exe): apps.append(a)
            for a in apps: assert a.p.poll() in (None, 0) or a is not apps[-1], 'plantage'
            return fn.__name__, None
        except Interrupted as e:
            print('   repris :', e)
            return run(fn, tries - 1) if tries > 1 else (fn.__name__, str(e))
        except Exception as e:
            import traceback; return fn.__name__, traceback.format_exc()
        finally:
            for a in apps: a.kill()
    only = [x for x in sys.argv[1:] if x.startswith('t_')]
    with ThreadPoolExecutor(3) as ex: res = list(ex.map(run, [globals()[n] for n in only] or [t_big, t_session, t_files, t_edit, t_dialogs, t_markdown, t_scroll, t_long] + [t_clipboard] * ('--clipboard' in sys.argv)))
    if not only: res.append(run(t_menus))      # seul : les menus ont besoin du premier plan
    for n, e in res: print('ÉCHEC' if e else 'ok   ', n, e or '')
    print(root)
    return any(e for _, e in res)

if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf-8')
    sys.exit(smoke(sys.argv[1] if len(sys.argv) > 1 and sys.argv[1].endswith('.exe') else 'target/release/rustnote.exe'))
