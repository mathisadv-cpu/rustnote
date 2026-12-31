//! Menus déroulants maison : fenêtres superposées à coins lissés, animées au rythme de l'écran.
//!
//! Les menus de Windows sont dessinés avec GDI et leur fondu avance par à-coups. Ici chaque image suit le
//! battement d'un minuteur haute précision réglé sur l'écran : 240 images par seconde à 240 Hz.
use crate::{app::app, draw::*, sys::*};
use std::cell::Cell;
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS};

pub enum Item { Cmd(u32, String, bool, bool), Sep, Sub(String, Vec<Item>) }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Out { None, Cmd(u32), /** Passer à un autre menu de la barre. */ Bar(u8), /** Menu voisin, au clavier. */ Step(i8) }

const CLASS: PCWSTR = w!("RustNoteMenu");
const SHADOW: i32 = 18;
const OPEN: f32 = 0.16;
const GLOW: f32 = 0.07;
const DELAY: Duration = Duration::from_millis(180);

thread_local!(static CANCEL: Cell<bool> = const { Cell::new(true) });
/// Ferme le menu ouvert, s'il y en a un (fenêtre désactivée, par exemple).
pub fn cancel() {
    if !CANCEL.replace(true) { unsafe { let _ = PostMessageW(None, WM_NULL, WPARAM(0), LPARAM(0)); } }
}
pub fn is_open() -> bool { !CANCEL.get() }

fn enabled(i: &Item) -> bool { match i { Item::Cmd(_, _, _, e) => *e, Item::Sub(_, v) => !v.is_empty(), Item::Sep => false } }
/// Faux si les effets d'animation sont coupés dans les paramètres d'accessibilité de Windows.
pub fn animated() -> bool {
    let mut v = windows::core::BOOL(1);
    unsafe { let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut v as *mut _ as _), Default::default()); }
    v.as_bool()
}

struct Level<'a> {
    hwnd: HWND, items: &'a [Item], rows: Vec<RECT>, s: Surface, x: i32, y: i32, w: i32, h: i32, up: bool,
    born: Instant, shown: bool, dirty: bool, hot: Option<usize>, glow: Vec<f32>, open: Option<usize>, checks: bool,
}
struct Look { dpi: i32, f: Fonts, th: Theme }
impl Look {
    fn px(&self, v: i32) -> i32 { (v * self.dpi + 48) / 96 }
}

impl<'a> Level<'a> {
    /// `side` : bord gauche du menu parent, pour ouvrir un sous-menu de l'autre côté si la place manque.
    fn new(owner: HWND, k: &Look, items: &'a [Item], x: i32, y: i32, side: Option<i32>) -> Option<Level<'a>> {
        let p = |v| k.px(v);
        let checks = items.iter().any(|i| matches!(i, Item::Cmd(_, _, true, _)));
        let (mut w, mut n, mut seps) = (0, 0, 0);
        for i in items {
            let (s, extra) = match i { Item::Sep => { seps += 1; continue; } Item::Cmd(_, s, ..) => (s.as_str(), 0), Item::Sub(s, _) => (s.as_str(), p(28)) };
            n += 1;
            let (a, b) = s.split_once('\t').unwrap_or((s, ""));
            w = w.max(text_width(a, k.f.ui) + extra + if b.is_empty() { 0 } else { text_width(b, k.f.small) + p(36) });
        }
        w = (w + p(36) + if checks { p(26) } else { 0 }).clamp(p(170), p(520));
        let mon = unsafe {
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut mi);
            mi.rcWork
        };
        let fixed = seps * p(9) + p(8);
        let row = ((mon.bottom - mon.top - p(8) - fixed) / n.max(1)).min(p(32));
        let h = n * row + fixed;
        let up = side.is_none() && y + h > mon.bottom && y - h >= mon.top;
        let y = if up { y - h } else { y.min(mon.bottom - h).max(mon.top) };
        let x = match side { Some(l) if x + w > mon.right => l - w + p(4), _ => x.min(mon.right - w) }.max(mon.left);
        let m = p(SHADOW);
        let mut at = m + p(4);
        let rows = items.iter().map(|i| {
            let hh = if matches!(i, Item::Sep) { p(9) } else { row };
            at += hh;
            rc(m + p(4), at - hh, m + w - p(4), at)
        }).collect();
        let s = Surface::new(w + 2 * m, h + 2 * m)?;
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST, CLASS, None, WS_POPUP, x - m, y - m, w + 2 * m, h + 2 * m, Some(owner), None, Some(inst()), None).ok()?
        };
        Some(Level { hwnd, items, rows, s, x: x - m, y: y - m, w: w + 2 * m, h: h + 2 * m, up, born: Instant::now(), shown: false, dirty: true, hot: None, glow: vec![0.0; items.len()], open: None, checks })
    }
    fn draw(&self, k: &Look) {
        let p = |v| k.px(v);
        let th = &k.th;
        let Some(c) = Canvas::transparent(self.s.dc, rc(0, 0, self.w, self.h), k.dpi) else { return };
        let m = p(SHADOW);
        let body = rc(m, m, self.w - m, self.h - m);
        // Ombre douce : des rectangles arrondis concentriques presque transparents, un peu décalés vers le bas.
        for i in 0..m - p(3) {
            let r = rc(body.left - i, body.top - i + p(4), body.right + i, body.bottom + i + p(3).min(m - i));
            c.round_px(r, (p(8) + i) as f32, 0, 0.018 * (1.0 - i as f32 / m as f32));
        }
        c.round(body, 8, th.bar);
        c.outline(body, 8, th.line);
        for (i, it) in self.items.iter().enumerate() {
            let r = self.rows[i];
            if let Item::Sep = it { let y = (r.top + r.bottom) / 2; c.fill(rc(r.left + p(6), y, r.right - p(6), y + 1), th.line); continue; }
            let on = enabled(it);
            let g = if self.open == Some(i) { 1.0 } else { self.glow[i] };
            if g > 0.0 && on { c.round_a(rc(r.left, r.top + 1, r.right, r.bottom - 1), 5, th.press, g); }
            let (ink, dim) = if on { (th.text, th.dim) } else { (mix(th.dim, th.bar, 0.45), mix(th.dim, th.bar, 0.45)) };
            let x = r.left + p(12) + if self.checks { p(26) } else { 0 };
            let (s, check, sub) = match it { Item::Cmd(_, s, c, _) => (s.as_str(), *c, false), Item::Sub(s, _) => (s.as_str(), false, true), Item::Sep => continue };
            let (a, b) = s.split_once('\t').unwrap_or((s, ""));
            if check { c.center("\u{E73E}", rc(r.left + p(4), r.top, r.left + p(34), r.bottom), k.f.check, th.accent); }
            let end = if sub { c.center("\u{E76C}", rc(r.right - p(28), r.top, r.right - p(6), r.bottom), k.f.cap, dim); r.right - p(30) } else { r.right - p(12) };
            let bw = if b.is_empty() { 0 } else { c.right(b, rc(x, r.top, end, r.bottom), k.f.small, dim); text_width(b, k.f.small) + p(12) };
            c.left(a, rc(x, r.top, end - bw, r.bottom), k.f.ui, ink);
        }
    }
    /// Fait avancer l'animation. Vrai tant qu'elle n'est pas finie.
    fn step(&mut self, k: &Look, dt: f32, anim: bool) -> bool {
        let t = if anim { (self.born.elapsed().as_secs_f32() / OPEN).min(1.0) } else { 1.0 };
        let mut busy = t < 1.0;
        for (i, g) in self.glow.iter_mut().enumerate() {
            let goal = if self.hot == Some(i) { 1.0 } else { 0.0 };
            if *g != goal {
                let d = if anim { dt / GLOW } else { 1.0 };
                *g = if goal > *g { (*g + d).min(1.0) } else { (*g - d).max(0.0) };
                self.dirty = true;
                busy |= *g != goal;
            }
        }
        if self.dirty { self.draw(k); }
        if self.dirty || busy || !self.shown || t < 1.0 { self.present(k, 1.0 - (1.0 - t).powi(4), t); }
        self.dirty = false;
        busy
    }
    fn present(&mut self, k: &Look, slide: f32, fade: f32) {
        #[cfg(test)] FRAMES.with(|f| f.borrow_mut().push(Instant::now()));
        let off = (k.px(14) as f32 * (1.0 - slide)).round() as i32;
        let (at, size, from) = (POINT { x: self.x, y: self.y + if self.up { off } else { -off } }, SIZE { cx: self.w, cy: self.h }, POINT::default());
        let b = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: ((fade * 1.6).min(1.0) * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            let _ = UpdateLayeredWindow(self.hwnd, None, Some(&at), Some(&size), Some(self.s.dc), Some(&from), COLORREF(0), Some(&b), ULW_ALPHA);
            if !std::mem::replace(&mut self.shown, true) { let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); }
        }
    }
    fn row_at(&self, p: POINT) -> Option<usize> { self.rows.iter().position(|r| inside(r, p.x - self.x, p.y - self.y)).filter(|i| !matches!(self.items[*i], Item::Sep)) }
    fn contains(&self, p: POINT, m: i32) -> bool { inside(&rc(self.x + m, self.y + m, self.x + self.w - m, self.y + self.h - m), p.x, p.y) }
    fn go(&mut self, dir: i32) {
        let n = self.items.len() as i32;
        let mut i = self.hot.map_or(if dir > 0 { -1 } else { n }, |i| i as i32);
        for _ in 0..n { i = (i + dir).rem_euclid(n); if !matches!(self.items[i as usize], Item::Sep) { break; } }
        self.hot = Some(i as usize);
    }
}
impl Drop for Level<'_> { fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.hwnd); } } }

/// Battement régulier à la fréquence de l'écran qui contient un point donné.
pub struct Pace { timer: HANDLE, every: Duration, next: Instant }
impl Pace {
    pub fn new(at: POINT) -> Pace {
        unsafe {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            let _ = GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut mi as *mut _ as *mut MONITORINFO);
            let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
            let _ = EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm);
            let hz = if dm.dmDisplayFrequency < 30 { 60 } else { dm.dmDisplayFrequency.min(500) };
            let timer = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).unwrap_or_default();
            Pace { timer, every: Duration::from_secs(1) / hz, next: Instant::now() }
        }
    }
    pub fn wait(&mut self) {
        let now = Instant::now();
        // Après une pause ou un retard, on repart de maintenant au lieu de rattraper.
        self.next = if self.next + self.every < now { now + self.every } else { self.next + self.every };
        let left = self.next.saturating_duration_since(now);
        if left.is_zero() { return; }
        let due = -(left.as_nanos() as i64 / 100).max(1);
        unsafe {
            if !self.timer.is_invalid() && SetWaitableTimer(self.timer, &due, 0, None, None, false).is_ok() { WaitForSingleObject(self.timer, 100); } else { std::thread::sleep(left); }
        }
    }
}
impl Drop for Pace { fn drop(&mut self) { unsafe { if !self.timer.is_invalid() { let _ = CloseHandle(self.timer); } } } }

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_MOUSEACTIVATE { return LRESULT(MA_NOACTIVATE as isize); }
    DefWindowProcW(h, m, wp, lp)
}

fn register() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: inst(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassExW(&wc);
    });
}
/// Affiche un menu et attend le choix. `x`, `y` en coordonnées écran ; `bar` dit quel menu de la barre est sous la souris.
pub fn track(owner: HWND, items: &[Item], x: i32, y: i32, dpi: i32, keyboard: bool, bar: Option<(u8, &dyn Fn(POINT) -> Option<u8>)>) -> Out {
    register();
    if is_open() { return Out::None; }
    let k = Look { dpi, f: Fonts::new(dpi), th: *app().theme() };
    let Some(first) = Level::new(owner, &k, items, x, y, None) else { return Out::None };
    let mut lv = vec![first];
    if keyboard { lv[0].go(1); }
    let anim = animated();
    let mut pace = Pace::new(POINT { x, y });
    let mut out = Out::None;
    let mut last = Instant::now();
    // Sous-menu à ouvrir ou fermer quand la souris s'est posée assez longtemps.
    let mut wait: Option<(usize, Option<usize>, Instant)> = None;
    let mut mouse = POINT { x: i32::MIN, y: 0 };
    // Windows simule un mouvement quand une fenêtre apparaît sous une souris immobile : à ignorer,
    // sinon un menu ouvert au clavier sélectionnerait l'entrée qui se trouve dessous.
    let cursor = || { let mut p = POINT::default(); unsafe { let _ = GetCursorPos(&mut p); } p };
    let rest = cursor();
    let mut still = true;
    let margin = k.px(SHADOW);
    CANCEL.set(false);
    for l in &mut lv { l.step(&k, 0.0, anim); }
    unsafe {
        let mut m = MSG::default();
        'run: loop {
            let mut open: Option<(usize, usize, bool)> = None;
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT { PostQuitMessage(m.wParam.0 as i32); break 'run; }
                let mousey = (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&m.message);
                let nc = (WM_NCMOUSEMOVE..=WM_NCXBUTTONDBLCLK).contains(&m.message);
                if mousey || nc {
                    let mut p = POINT { x: lo(m.lParam.0), y: hi(m.lParam.0) };
                    if !nc && !matches!(m.message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) { let _ = ClientToScreen(m.hwnd, &mut p); }
                    let at = lv.iter().rposition(|l| l.contains(p, margin));
                    match m.message {
                        WM_MOUSEMOVE | WM_NCMOUSEMOVE => {
                            SetCursor(LoadCursorW(None, IDC_ARROW).ok());
                            still = still && cursor() == rest;
                            if p == mouse || still && p == rest { continue; }
                            mouse = p;
                            match at {
                                Some(i) => {
                                    let r = lv[i].row_at(p);
                                    lv[i].hot = r;
                                    if r != lv[i].open || i + 1 < lv.len() {
                                        let want = r.filter(|r| matches!(&lv[i].items[*r], Item::Sub(_, v) if !v.is_empty()));
                                        if r.is_some() && r == lv[i].open { wait = None; }
                                        else if (want.is_some() || lv[i].open.is_some()) && !matches!(wait, Some((a, b, _)) if (a, b) == (i, want)) { wait = Some((i, want, Instant::now())); }
                                    }
                                }
                                None => {
                                    if let Some(l) = lv.last_mut() { l.hot = None; }
                                    if let Some((cur, f)) = bar { if let Some(j) = f(p) { if j != cur { out = Out::Bar(j); break 'run; } } }
                                }
                            }
                        }
                        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONDBLCLK | WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN if at.is_none() => break 'run,
                        WM_LBUTTONDOWN => if let Some((i, r)) = at.and_then(|i| lv[i].row_at(p).map(|r| (i, r))) {
                            if matches!(lv[i].items[r], Item::Sub(..)) && lv[i].open != Some(r) { open = Some((i, r, false)); }
                        },
                        WM_LBUTTONUP | WM_RBUTTONUP => if let Some((i, r)) = at.and_then(|i| lv[i].row_at(p).map(|r| (i, r))) {
                            if let Item::Cmd(id, _, _, true) = &lv[i].items[r] { out = Out::Cmd(*id); break 'run; }
                        },
                        _ => {}
                    }
                    continue;
                }
                if matches!(m.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
                    let d = lv.len() - 1;
                    let choose = |l: &Level, open: &mut Option<(usize, usize, bool)>| -> Option<u32> {
                        match l.hot.map(|h| (h, &l.items[h])) { Some((_, Item::Cmd(id, _, _, true))) => Some(*id), Some((h, Item::Sub(_, v))) if !v.is_empty() => { *open = Some((d, h, true)); None } _ => None }
                    };
                    match VIRTUAL_KEY(m.wParam.0 as u16) {
                        VK_ESCAPE => if d > 0 { lv.pop(); lv[d - 1].open = None; lv[d - 1].dirty = true; } else { break 'run; },
                        VK_MENU | VK_F10 | VK_LWIN | VK_RWIN => break 'run,
                        VK_DOWN => lv[d].go(1),
                        VK_UP => lv[d].go(-1),
                        VK_TAB => lv[d].go(if down(VK_SHIFT) { -1 } else { 1 }),
                        VK_HOME => { lv[d].hot = None; lv[d].go(1); }
                        VK_END => { lv[d].hot = None; lv[d].go(-1); }
                        VK_LEFT => if d > 0 { lv.pop(); lv[d - 1].open = None; lv[d - 1].dirty = true; } else if bar.is_some() { out = Out::Step(-1); break 'run; },
                        VK_RIGHT => match lv[d].hot.map(|h| &lv[d].items[h]) {
                            Some(Item::Sub(_, v)) if !v.is_empty() => { choose(&lv[d], &mut open); }
                            _ => if bar.is_some() { out = Out::Step(1); break 'run; },
                        },
                        VK_RETURN | VK_SPACE => if let Some(id) = choose(&lv[d], &mut open) { out = Out::Cmd(id); break 'run; },
                        v => {
                            // Première lettre : va à l'entrée, et la choisit si elle est seule.
                            let ch = char::from_u32(v.0 as u32).filter(|c| c.is_ascii_alphanumeric());
                            let same = |i: &Item| match i { Item::Cmd(_, s, ..) | Item::Sub(s, _) => s.chars().next().map(fold) == ch, Item::Sep => false };
                            let all: Vec<usize> = (0..lv[d].items.len()).filter(|i| ch.is_some() && same(&lv[d].items[*i])).collect();
                            if let Some(i) = all.iter().find(|i| lv[d].hot.is_none_or(|h| **i > h)).or(all.first()) {
                                lv[d].hot = Some(*i);
                                if all.len() == 1 { if let Some(id) = choose(&lv[d], &mut open) { out = Out::Cmd(id); break 'run; } }
                            }
                        }
                    }
                    if open.is_some() { break; }
                    continue;
                }
                if matches!(m.message, WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR) { continue; }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
                if CANCEL.get() { break; }
            }
            if CANCEL.get() || !IsWindow(Some(owner)).as_bool() { break; }
            if let Some((i, want, t)) = wait { if t.elapsed() >= DELAY {
                wait = None;
                if i < lv.len() { match want { Some(r) => open = Some((i, r, false)), None => { lv.truncate(i + 1); lv[i].open = None; lv[i].dirty = true; } } }
            } }
            if let Some((i, r, keys)) = open {
                wait = None;
                lv.truncate(i + 1);
                if let Item::Sub(_, v) = &lv[i].items[r] { if !v.is_empty() {
                    let q = lv[i].rows[r];
                    let (sx, sy, left) = (lv[i].x + q.right, lv[i].y + q.top - k.px(4), lv[i].x + margin);
                    if let Some(mut l) = Level::new(owner, &k, v, sx, sy, Some(left)) {
                        if keys { l.go(1); }
                        lv[i].open = Some(r);
                        lv[i].dirty = true;
                        lv.push(l);
                    }
                } }
            }
            let dt = last.elapsed().as_secs_f32().min(0.05);
            last = Instant::now();
            let mut busy = false;
            for l in &mut lv { busy |= l.step(&k, dt, anim); }
            if busy { pace.wait(); } else {
                let ms = wait.map_or(u32::MAX, |w| DELAY.saturating_sub(w.2.elapsed()).as_millis() as u32 + 1);
                MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                last = Instant::now();
            }
        }
        CANCEL.set(true);
        // Un choix ferme le menu aussitôt ; un abandon s'efface en douceur.
        if anim && out == Out::None && IsWindow(Some(owner)).as_bool() {
            let t = Instant::now();
            loop {
                let f = 1.0 - t.elapsed().as_secs_f32() / 0.07;
                if f <= 0.0 { break; }
                for l in &mut lv { l.present(&k, 1.0, f / 1.6); }
                pace.wait();
            }
        }
    }
    out
}
fn fold(c: char) -> char {
    match c.to_uppercase().next().unwrap_or(c) { 'É' | 'È' | 'Ê' => 'E', 'À' | 'Â' => 'A', c => c }
}

#[cfg(test)]
thread_local!(static FRAMES: std::cell::RefCell<Vec<Instant>> = const { std::cell::RefCell::new(Vec::new()) });
#[cfg(test)]
mod tests {
    use super::*;
    /// `cargo test --release bench_menu -- --ignored --nocapture` : cadence de l'animation d'ouverture.
    #[test]
    #[ignore]
    fn bench_menu() {
        std::env::set_var("RUSTNOTE_DATA", std::env::temp_dir().join("rustnote-bench"));
        crate::app::init();
        unsafe {
            let p = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 100, 100, 600, 400, None, None, None, None).unwrap();
            let items: Vec<Item> = (0..16).map(|i| Item::Cmd(i, format!("Commande numéro {i}\tCtrl+{i}"), i == 3, true)).collect();
            register();
            let k = Look { dpi: 96, f: Fonts::new(96), th: *app().theme() };
            let t = Instant::now();
            let mut l = Level::new(p, &k, &items, 300, 200, None).unwrap();
            let t1 = t.elapsed(); l.draw(&k); let t2 = t.elapsed();
            for _ in 0..50 { l.draw(&k); }
            let t3 = t.elapsed(); for i in 0..50 { l.present(&k, i as f32 / 50.0, 1.0); }
            println!("création {t1:?}, 1er dessin {:?}, dessin {:?}, affichage {:?}", t2 - t1, (t3 - t2) / 50, (t.elapsed() - t3) / 50);
            drop(l);
            for _ in 0..6 {
                FRAMES.take();
                let h = p.0 as isize;
                std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(400)); let _ = PostMessageW(Some(HWND(h as _)), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0)); });
                let t = Instant::now();
                track(p, &items, 200, 200, 96, false, None);
                let f: Vec<f32> = FRAMES.take().iter().map(|x| (*x - t).as_secs_f32() * 1000.0).take_while(|x| *x < 350.0).collect();
                let mut d: Vec<f32> = f.windows(2).map(|w| w[1] - w[0]).collect();
                d.sort_by(f32::total_cmp);
                println!("1re image {:.1} ms, {} images en {:.0} ms, écart médian {:.2} ms, 9 sur 10 sous {:.1} ms, pire {:.1} ms", f[0], f.len(), f[f.len() - 1] - f[0], d[d.len() / 2], d[d.len() * 9 / 10], d[d.len() - 1]);
            }
            let _ = DestroyWindow(p);
        }
    }
}
