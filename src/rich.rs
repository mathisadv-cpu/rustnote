//! Fenêtre hôte du moteur RichEdit « sans fenêtre » : même moteur, mais rendu par DirectWrite et non par GDI.
//!
//! Le contrôle fini de Windows (`RICHEDIT50W`) ne sait dessiner qu'avec GDI. Le même moteur, hébergé ici par
//! `ITextHost2`, accepte Direct2D (`TXTBIT_D2DDWRITE`). Tous les messages `EM_*` habituels continuent de marcher.
#![allow(non_snake_case)]
use crate::{draw::*, sys::*};
use std::cell::{Cell, RefCell, UnsafeCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use windows::core::{implement, IUnknown, IUnknown_Vtbl, Interface, BOOL, GUID, HRESULT};
use windows::Win32::Graphics::Direct2D::ID2D1DCRenderTarget;
use windows::Win32::System::Com::DVASPECT_CONTENT;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Controls::{EM_CHARFROMPOS, EM_LINESCROLL, EM_POSFROMCHAR, EM_SETCUEBANNER, SetScrollInfo, ShowScrollBar, NMHDR};
use windows::Win32::UI::Input::Ime::{ImmGetContext, ImmReleaseContext, HIMC};

pub const TEXT: PCWSTR = w!("RustNoteText");
pub const FIELD: PCWSTR = w!("RustNoteField");
const IID_SERVICES2: GUID = GUID::from_u128(0x8D33F741_CF58_11CE_A89D_00AA006CADC5);
const BIT_RICH: u32 = 1; const BIT_MULTI: u32 = 2; const BIT_WRAP: u32 = 0x400; const BIT_NODRAG: u32 = 0x1000;
const BIT_CLIENT: u32 = 0x10_0000; const BIT_D2D: u32 = 0x100_0000; /* lignes sur des pixels entiers, pour défiler par décalage */ const BIT_SNAP: u32 = 0x400_0000;

#[windows::core::interface("C5BDD8D0-D26E-11CE-A89E-00AA006CADC5")]
unsafe trait IHost: IUnknown {
    fn TxGetDC(&self) -> HDC;
    fn TxReleaseDC(&self, dc: HDC) -> i32;
    fn TxShowScrollBar(&self, bar: i32, show: BOOL) -> BOOL;
    fn TxEnableScrollBar(&self, flags: i32, arrows: i32) -> BOOL;
    fn TxSetScrollRange(&self, bar: i32, min: i32, max: i32, redraw: BOOL) -> BOOL;
    fn TxSetScrollPos(&self, bar: i32, pos: i32, redraw: BOOL) -> BOOL;
    fn TxInvalidateRect(&self, r: *const RECT, mode: BOOL);
    fn TxViewChange(&self, update: BOOL);
    fn TxCreateCaret(&self, bmp: HBITMAP, w: i32, h: i32) -> BOOL;
    fn TxShowCaret(&self, show: BOOL) -> BOOL;
    fn TxSetCaretPos(&self, x: i32, y: i32) -> BOOL;
    fn TxSetTimer(&self, id: u32, ms: u32) -> BOOL;
    fn TxKillTimer(&self, id: u32);
    fn TxScrollWindowEx(&self, dx: i32, dy: i32, scroll: *const RECT, clip: *const RECT, rgn: HRGN, update: *mut RECT, flags: u32);
    fn TxSetCapture(&self, on: BOOL);
    fn TxSetFocus(&self);
    fn TxSetCursor(&self, cur: HCURSOR, text: BOOL);
    fn TxScreenToClient(&self, p: *mut POINT) -> BOOL;
    fn TxClientToScreen(&self, p: *mut POINT) -> BOOL;
    fn TxActivate(&self, old: *mut i32) -> HRESULT;
    fn TxDeactivate(&self, new: i32) -> HRESULT;
    fn TxGetClientRect(&self, r: *mut RECT) -> HRESULT;
    fn TxGetViewInset(&self, r: *mut RECT) -> HRESULT;
    fn TxGetCharFormat(&self, p: *mut *const CHARFORMAT2W) -> HRESULT;
    fn TxGetParaFormat(&self, p: *mut *const PARAFORMAT2) -> HRESULT;
    fn TxGetSysColor(&self, i: i32) -> COLORREF;
    fn TxGetBackStyle(&self, p: *mut i32) -> HRESULT;
    fn TxGetMaxLength(&self, p: *mut u32) -> HRESULT;
    fn TxGetScrollBars(&self, p: *mut u32) -> HRESULT;
    fn TxGetPasswordChar(&self, p: *mut u16) -> HRESULT;
    fn TxGetAcceleratorPos(&self, p: *mut i32) -> HRESULT;
    fn TxGetExtent(&self, p: *mut SIZE) -> HRESULT;
    fn OnTxCharFormatChange(&self, p: *const CHARFORMATW) -> HRESULT;
    fn OnTxParaFormatChange(&self, p: *const PARAFORMAT) -> HRESULT;
    fn TxGetPropertyBits(&self, mask: u32, p: *mut u32) -> HRESULT;
    fn TxNotify(&self, code: u32, p: *mut c_void) -> HRESULT;
    fn TxImmGetContext(&self) -> HIMC;
    fn TxImmReleaseContext(&self, c: HIMC);
    fn TxGetSelectionBarWidth(&self, p: *mut i32) -> HRESULT;
}
#[windows::core::interface("13E670F5-1A5A-11CF-ABEB-00AA00B65EA1")]
unsafe trait IHost2: IHost {
    fn TxIsDoubleClickPending(&self) -> BOOL;
    fn TxGetWindow(&self, p: *mut HWND) -> HRESULT;
    fn TxSetForegroundWindow(&self) -> HRESULT;
    fn TxGetPalette(&self) -> HPALETTE;
    fn TxGetEastAsianFlags(&self, p: *mut i32) -> HRESULT;
    fn TxSetCursor2(&self, cur: HCURSOR, text: BOOL) -> HCURSOR;
    fn TxFreeTextServicesNotification(&self);
    fn TxGetEditStyle(&self, item: u32, p: *mut u32) -> HRESULT;
    fn TxGetWindowStyles(&self, style: *mut u32, ex: *mut u32) -> HRESULT;
    fn TxShowDropCaret(&self, show: BOOL, dc: HDC, r: *const RECT) -> HRESULT;
    fn TxDestroyCaret(&self) -> HRESULT;
    fn TxGetHorzExtent(&self, p: *mut i32) -> HRESULT;
}

/// Image suivante du défilement animé.
const WM_FRAME: u32 = WM_APP + 9;
/// Constante de temps du ralenti, en secondes.
const GLIDE: f32 = 0.045;
/// Défilement en cours : position visée, position exacte, dernière position posée.
#[derive(Clone)]
struct Glide { goal: f32, at: f32, set: i32, last: Instant, busy: Arc<AtomicBool>, stop: Arc<AtomicBool> }

struct State {
    hwnd: HWND, multi: bool, digits: bool, wrap: Cell<bool>, back: Cell<u32>, cue: RefCell<String>, cue_font: Cell<Option<(Font, u32)>>,
    /// Le moteur ne compte pas de référence sur son hôte : c'est à nous de le garder en vie.
    host: RefCell<Option<IHost2>>, svc: RefCell<Option<ITextServices2>>, rt: RefCell<Option<ID2D1DCRenderTarget>>, syncing: Cell<bool>, glide: RefCell<Option<Glide>>, scrolling: Cell<bool>, full: Cell<bool>, seen: Cell<(i32, i32)>, bars: Cell<[(i32, i32, i32, bool); 2]>,
    cf: UnsafeCell<CHARFORMAT2W>, pf: UnsafeCell<PARAFORMAT2>,
}
#[implement(IHost2)]
struct Host(Rc<State>);

impl IHost_Impl for Host_Impl {
    unsafe fn TxGetDC(&self) -> HDC { GetDC(Some(self.0.hwnd)) }
    unsafe fn TxReleaseDC(&self, dc: HDC) -> i32 { ReleaseDC(Some(self.0.hwnd), dc) }
    // Les barres sont mises à jour en une fois après chaque message, voir `State::sync`.
    unsafe fn TxShowScrollBar(&self, _: i32, _: BOOL) -> BOOL { true.into() }
    unsafe fn TxEnableScrollBar(&self, _: i32, _: i32) -> BOOL { true.into() }
    unsafe fn TxSetScrollRange(&self, _: i32, _: i32, _: i32, _: BOOL) -> BOOL { true.into() }
    unsafe fn TxSetScrollPos(&self, _: i32, _: i32, _: BOOL) -> BOOL { true.into() }
    unsafe fn TxInvalidateRect(&self, r: *const RECT, _: BOOL) { if self.0.defer(r) { return; } let _ = InvalidateRect(Some(self.0.hwnd), (!r.is_null()).then_some(r), false); }
    unsafe fn TxViewChange(&self, update: BOOL) { if update.as_bool() && !self.0.scrolling.get() { let _ = UpdateWindow(self.0.hwnd); } }
    unsafe fn TxCreateCaret(&self, bmp: HBITMAP, w: i32, h: i32) -> BOOL { CreateCaret(self.0.hwnd, (!bmp.is_invalid()).then_some(bmp), w, h).is_ok().into() }
    unsafe fn TxShowCaret(&self, show: BOOL) -> BOOL { if show.as_bool() { ShowCaret(Some(self.0.hwnd)) } else { HideCaret(Some(self.0.hwnd)) }.is_ok().into() }
    unsafe fn TxSetCaretPos(&self, x: i32, y: i32) -> BOOL { SetCaretPos(x, y).is_ok().into() }
    unsafe fn TxSetTimer(&self, id: u32, ms: u32) -> BOOL { (SetTimer(Some(self.0.hwnd), id as usize, ms, None) != 0).into() }
    unsafe fn TxKillTimer(&self, id: u32) { let _ = KillTimer(Some(self.0.hwnd), id as usize); }
    unsafe fn TxScrollWindowEx(&self, dx: i32, dy: i32, scroll: *const RECT, clip: *const RECT, _: HRGN, _: *mut RECT, _: u32) {
        ScrollWindowEx(self.0.hwnd, dx, dy, (!scroll.is_null()).then_some(scroll), (!clip.is_null()).then_some(clip), None, None, SW_INVALIDATE);
    }
    unsafe fn TxSetCapture(&self, on: BOOL) { if on.as_bool() { SetCapture(self.0.hwnd); } else { let _ = ReleaseCapture(); } }
    unsafe fn TxSetFocus(&self) { let _ = SetFocus(Some(self.0.hwnd)); }
    unsafe fn TxSetCursor(&self, cur: HCURSOR, _: BOOL) { SetCursor(Some(cur)); }
    unsafe fn TxScreenToClient(&self, p: *mut POINT) -> BOOL { ScreenToClient(self.0.hwnd, p) }
    unsafe fn TxClientToScreen(&self, p: *mut POINT) -> BOOL { ClientToScreen(self.0.hwnd, p) }
    unsafe fn TxActivate(&self, old: *mut i32) -> HRESULT { if !old.is_null() { *old = 0; } S_OK }
    unsafe fn TxDeactivate(&self, _: i32) -> HRESULT { S_OK }
    unsafe fn TxGetClientRect(&self, r: *mut RECT) -> HRESULT { *r = self.0.view(); S_OK }
    unsafe fn TxGetViewInset(&self, r: *mut RECT) -> HRESULT { *r = RECT::default(); S_OK }
    unsafe fn TxGetCharFormat(&self, p: *mut *const CHARFORMAT2W) -> HRESULT { *p = self.0.cf.get(); S_OK }
    unsafe fn TxGetParaFormat(&self, p: *mut *const PARAFORMAT2) -> HRESULT { *p = self.0.pf.get(); S_OK }
    unsafe fn TxGetSysColor(&self, i: i32) -> COLORREF { if i == COLOR_WINDOW.0 { cref(self.0.back.get()) } else { COLORREF(GetSysColor(SYS_COLOR_INDEX(i))) } }
    unsafe fn TxGetBackStyle(&self, p: *mut i32) -> HRESULT { *p = 0; S_OK }
    unsafe fn TxGetMaxLength(&self, p: *mut u32) -> HRESULT { *p = 0x7FFF_FFFE; S_OK }
    unsafe fn TxGetScrollBars(&self, p: *mut u32) -> HRESULT { *p = self.0.scroll_style(); S_OK }
    unsafe fn TxGetPasswordChar(&self, _: *mut u16) -> HRESULT { S_FALSE }
    unsafe fn TxGetAcceleratorPos(&self, p: *mut i32) -> HRESULT { *p = -1; S_OK }
    unsafe fn TxGetExtent(&self, _: *mut SIZE) -> HRESULT { E_NOTIMPL }
    unsafe fn OnTxCharFormatChange(&self, _: *const CHARFORMATW) -> HRESULT { S_OK }
    unsafe fn OnTxParaFormatChange(&self, _: *const PARAFORMAT) -> HRESULT { S_OK }
    unsafe fn TxGetPropertyBits(&self, mask: u32, p: *mut u32) -> HRESULT { *p = self.0.bits() & mask; S_OK }
    unsafe fn TxNotify(&self, code: u32, _: *mut c_void) -> HRESULT {
        let h = self.0.hwnd;
        let Ok(parent) = GetParent(h) else { return S_OK };
        match code {
            EN_CHANGE => { sm(parent, WM_COMMAND, (EN_CHANGE as usize) << 16, h.0 as isize); }
            EN_SELCHANGE => {
                let n = NMHDR { hwndFrom: h, idFrom: 0, code };
                sm(parent, WM_NOTIFY, 0, &n as *const _ as isize);
            }
            _ => {}
        }
        S_OK
    }
    unsafe fn TxImmGetContext(&self) -> HIMC { ImmGetContext(self.0.hwnd) }
    unsafe fn TxImmReleaseContext(&self, c: HIMC) { let _ = ImmReleaseContext(self.0.hwnd, c); }
    unsafe fn TxGetSelectionBarWidth(&self, p: *mut i32) -> HRESULT { *p = 0; S_OK }
}
impl IHost2_Impl for Host_Impl {
    unsafe fn TxIsDoubleClickPending(&self) -> BOOL { false.into() }
    unsafe fn TxGetWindow(&self, p: *mut HWND) -> HRESULT { *p = self.0.hwnd; S_OK }
    unsafe fn TxSetForegroundWindow(&self) -> HRESULT { S_OK }
    unsafe fn TxGetPalette(&self) -> HPALETTE { HPALETTE::default() }
    unsafe fn TxGetEastAsianFlags(&self, _: *mut i32) -> HRESULT { E_NOTIMPL }
    unsafe fn TxSetCursor2(&self, cur: HCURSOR, _: BOOL) -> HCURSOR { SetCursor(Some(cur)) }
    unsafe fn TxFreeTextServicesNotification(&self) {}
    unsafe fn TxGetEditStyle(&self, _: u32, _: *mut u32) -> HRESULT { E_NOTIMPL }
    unsafe fn TxGetWindowStyles(&self, style: *mut u32, ex: *mut u32) -> HRESULT {
        *style = GetWindowLongW(self.0.hwnd, GWL_STYLE) as u32 | self.0.scroll_style() | if self.0.multi { ES_MULTILINE as u32 } else { 0 };
        *ex = 0;
        S_OK
    }
    unsafe fn TxShowDropCaret(&self, _: BOOL, _: HDC, _: *const RECT) -> HRESULT { S_OK }
    unsafe fn TxDestroyCaret(&self) -> HRESULT { let _ = DestroyCaret(); S_OK }
    unsafe fn TxGetHorzExtent(&self, _: *mut i32) -> HRESULT { E_NOTIMPL }
}

impl State {
    /// Zone de texte. La place de la barre verticale est toujours réservée : si elle changeait la largeur en
    /// apparaissant, tout le fichier serait remis en page, la barre disparaîtrait, et ainsi de suite.
    fn view(&self) -> RECT {
        let mut r = client(self.hwnd);
        if self.multi {
            let mut w = RECT::default();
            unsafe {
                let _ = GetWindowRect(self.hwnd, &mut w);
                r.right = (w.right - w.left - GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(self.hwnd))).max(1);
            }
        }
        r
    }
    fn bits(&self) -> u32 { BIT_RICH | BIT_D2D | BIT_SNAP | BIT_NODRAG | if self.multi { BIT_MULTI } else { 0 } | if self.multi && self.wrap.get() { BIT_WRAP } else { 0 } }
    fn scroll_style(&self) -> u32 {
        (ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32 | if !self.multi { 0 } else { (WS_VSCROLL | if self.wrap.get() { WINDOW_STYLE(0) } else { WS_HSCROLL }).0 }
    }
    fn svc(&self) -> Option<ITextServices2> { self.svc.borrow().clone() }
    /// `None` : le moteur laisse Windows traiter le message.
    unsafe fn send(&self, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let s = self.svc()?;
        let mut r = LRESULT(0);
        let hr = (Interface::vtable(&s).base__.TxSendMessage)(Interface::as_raw(&s), m, wp, lp, &mut r);
        (hr != S_FALSE).then_some(r)
    }
    /// Pendant un défilement, retient les demandes de tout redessiner : `scroll` fera mieux.
    unsafe fn defer(&self, r: *const RECT) -> bool {
        let all = self.scrolling.get() && r.as_ref().is_none_or(|r| r.bottom - r.top >= client(self.hwnd).bottom);
        if all { self.full.set(true); }
        all
    }
    unsafe fn char_pos(&self, cp: isize) -> POINTL {
        let mut p = POINTL::default();
        self.send(EM_POSFROMCHAR, WPARAM(&mut p as *mut _ as usize), LPARAM(cp));
        p
    }
    /// Défilement vertical : décale l'image déjà dessinée et ne redessine que la bande découverte.
    unsafe fn scroll(&self, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if self.scrolling.get() || !self.multi { return self.send(m, wp, lp); }
        let _ = UpdateWindow(self.hwnd);
        let top = POINTL::default();
        let cp = self.send(EM_CHARFROMPOS, WPARAM(0), LPARAM(&top as *const _ as isize)).map_or(0, |r| r.0);
        let a = self.char_pos(cp);
        self.full.set(false);
        self.scrolling.set(true);
        let r = self.send(m, wp, lp);
        self.scrolling.set(false);
        if self.full.get() {
            let b = self.char_pos(cp);
            let (h, dy) = (client(self.hwnd).bottom, b.y - a.y);
            if a.x == b.x && dy != 0 && dy.abs() < h * 3 / 4 {
                ScrollWindowEx(self.hwnd, 0, dy, None, None, None, None, SW_INVALIDATE);
                // Un peu plus que la bande découverte : la ligne à cheval sur le bord est redessinée en entier.
                let more = dy.abs() + 48;
                let w = client(self.hwnd).right;
                let _ = InvalidateRect(Some(self.hwnd), Some(&if dy < 0 { rc(0, h - more, w, h) } else { rc(0, 0, w, more) }), false);
            }
            else if dy != 0 || a.x != b.x { let _ = InvalidateRect(Some(self.hwnd), None, false); }
            let _ = UpdateWindow(self.hwnd);
        }
        r
    }
    unsafe fn pos(&self) -> POINT {
        let mut p = POINT::default();
        self.send(EM_GETSCROLLPOS, WPARAM(0), LPARAM(&mut p as *mut _ as isize));
        p
    }
    unsafe fn set_y(&self, y: i32) -> i32 {
        let p = POINT { x: self.pos().x, y: y.max(0) };
        self.scroll(EM_SETSCROLLPOS, WPARAM(0), LPARAM(&p as *const _ as isize));
        self.pos().y
    }
    /// Distance d'un cran de molette, selon le réglage de Windows et la taille du texte.
    unsafe fn notch(&self) -> f32 {
        let mut lines = 3u32;
        let _ = SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, Some(&mut lines as *mut _ as _), Default::default());
        let page = client(self.hwnd).bottom as f32 * 0.9;
        if lines == u32::MAX { return page; }
        let mut cf = CHARFORMATW { cbSize: size_of::<CHARFORMATW>() as u32, ..Default::default() };
        self.send(EM_GETCHARFORMAT, WPARAM(SCF_DEFAULT as usize), LPARAM(&mut cf as *mut _ as isize));
        let (mut n, mut d) = (0i32, 0i32);
        self.send(EM_GETZOOM, WPARAM(&mut n as *mut _ as usize), LPARAM(&mut d as *mut _ as isize));
        let zoom = if n > 0 && d > 0 { n as f32 / d as f32 } else { 1.0 };
        (lines as f32 * cf.yHeight as f32 * GetDpiForSystem() as f32 / 1440.0 * 1.17 * zoom).min(page)
    }
    /// Molette : l'animation d'origine avance à 30 images par seconde, la nôtre suit l'écran.
    unsafe fn wheel(&self, delta: i32) {
        let by = -delta as f32 / 120.0 * self.notch();
        if by == 0.0 { return; }
        let y = self.pos().y;
        if !crate::menu::animated() { self.set_y(y + by.round() as i32); return self.sync(); }
        if let Some(g) = self.glide.borrow_mut().as_mut() {
            // Dans le même sens, les crans s'ajoutent ; en sens inverse, on repart d'ici.
            if g.set == y { g.goal = if (g.goal - g.at) * by >= 0.0 { g.goal } else { g.at } + by; return; }
        }
        self.halt();
        let (busy, stop) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        *self.glide.borrow_mut() = Some(Glide { goal: y as f32 + by, at: y as f32, set: y, last: Instant::now(), busy: busy.clone(), stop: stop.clone() });
        let mut r = RECT::default();
        let _ = GetWindowRect(self.hwnd, &mut r);
        let h = self.hwnd.0 as isize;
        // Le métronome vit le temps du défilement ; il ne poste une image que si la précédente est faite.
        std::thread::spawn(move || {
            let mut pace = crate::menu::Pace::new(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 });
            while !stop.load(Ordering::Relaxed) {
                if !busy.swap(true, Ordering::Relaxed) && PostMessageW(Some(HWND(h as _)), WM_FRAME, WPARAM(0), LPARAM(0)).is_err() { break; }
                pace.wait();
            }
        });
    }
    fn halt(&self) { if let Some(g) = self.glide.take() { g.stop.store(true, Ordering::Relaxed); } }
    unsafe fn glide_step(&self) {
        let Some(mut g) = self.glide.borrow().clone() else { return };
        // Quelqu'un d'autre a fait défiler (clavier, barre, recherche) : on lui laisse la main.
        if self.pos().y != g.set { return self.halt(); }
        let dt = g.last.elapsed().as_secs_f32().min(0.05);
        g.last = Instant::now();
        g.at += (g.goal - g.at) * (1.0 - (-dt / GLIDE).exp());
        let end = (g.goal - g.at).abs() < 0.5;
        let want = if end { g.goal } else { g.at }.round() as i32;
        if want != g.set {
            g.set = self.set_y(want);
            self.sync();
            if g.set != want { return self.halt(); } // début ou fin du document
        }
        if end { return self.halt(); }
        g.busy.store(false, Ordering::Relaxed);
        if let Some(c) = self.glide.borrow_mut().as_mut() { *c = g; }
    }
    unsafe fn changed(&self, mask: u32) {
        if let Some(s) = self.svc() { let _ = s.OnTxPropertyBitsChange(mask, self.bits() & mask); }
    }
    /// Aligne les barres de défilement sur la vue du moteur.
    unsafe fn sync(&self) {
        if !self.multi || self.syncing.replace(true) { return; }
        if let Some(s) = self.svc() {
            for (i, bar) in [SB_VERT, SB_HORZ].into_iter().enumerate() {
                let (mut lo, mut hi, mut pos, mut page, mut on) = (0, 0, 0, 0, BOOL(0));
                let ok = if i == 0 { s.TxGetVScroll(&mut lo, &mut hi, &mut pos, &mut page, &mut on) } else { s.TxGetHScroll(&mut lo, &mut hi, &mut pos, &mut page, &mut on) };
                let show = ok.is_ok() && on.as_bool() && hi > page && (i == 0 || !self.wrap.get());
                let mut b = self.bars.get();
                let new = (hi, pos, page, show);
                if b[i] == new { continue; }
                let was = std::mem::replace(&mut b[i], new).3;
                self.bars.set(b);
                if show {
                    let si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_POS, nMin: lo, nMax: hi, nPage: page as u32, nPos: pos, nTrackPos: 0 };
                    SetScrollInfo(self.hwnd, bar, &si, true);
                }
                if show != was { let _ = ShowScrollBar(self.hwnd, bar, show); }
            }
        }
        self.syncing.set(false);
    }
    unsafe fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(self.hwnd, &mut ps);
        let r = client(self.hwnd);
        if r.right > 0 && r.bottom > 0 {
            if self.rt.borrow().is_none() { *self.rt.borrow_mut() = new_target(false); }
            let rt = self.rt.borrow().clone();
            if let (Some(rt), Some(s)) = (rt, self.svc()) {
                // Seule la zone à rafraîchir est dessinée puis copiée : une ligne à la frappe, une bande au défilement.
                // On décale les limites plutôt que la cible : une translation déforme la vague de l'orthographe.
                let q = ps.rcPaint;
                if q.right > q.left && q.bottom > q.top && rt.BindDC(dc, &q).is_ok() {
                    rt.BeginDraw();
                    rt.Clear(Some(&color(self.back.get(), 1.0)));
                    let v = self.view();
                    let mut b = RECTL { left: -q.left, top: -q.top, right: v.right - q.left, bottom: v.bottom - q.top };
                    // Marge : la vague dépasse un peu de sa ligne.
                    let mut u = rc(0, -12, q.right - q.left, q.bottom - q.top + 12);
                    let _ = s.TxDrawD2D(&rt, &mut b, &mut u, 0);
                    if rt.EndDraw(None, None).is_err() { self.rt.take(); }
                }
            }
            if let Some((f, c)) = self.cue_font.get() {
                if GetWindowTextLengthW(self.hwnd) == 0 {
                    if let Some(c2) = Canvas::new(dc, r, 96) { c2.fill(r, self.back.get()); c2.left(&self.cue.borrow(), rc(1, 0, r.right, r.bottom), f, c); }
                }
            }
        }
        let _ = EndPaint(self.hwnd, &ps);
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
    if p.is_null() {
        if m == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            let mut cf = CHARFORMAT2W::default();
            cf.Base = CHARFORMATW { cbSize: size_of::<CHARFORMAT2W>() as u32, dwMask: CFM_FACE | CFM_SIZE | CFM_COLOR | CFM_CHARSET, yHeight: 220, bCharSet: DEFAULT_CHARSET, ..Default::default() };
            for (d, c) in cf.Base.szFaceName.iter_mut().zip("Consolas".encode_utf16()) { *d = c; }
            let mut pf = PARAFORMAT2::default();
            pf.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
            let kind = cs.lpCreateParams as usize;
            let s = Rc::new(State { hwnd: h, multi: kind == 0, digits: kind == 2, wrap: Cell::new(true), back: Cell::new(0xFFFFFF), cue: Default::default(), cue_font: Cell::new(None), host: Default::default(), svc: Default::default(), rt: Default::default(),
                syncing: Cell::new(false), glide: Default::default(), scrolling: Cell::new(false), full: Cell::new(false), seen: Default::default(), bars: Default::default(), cf: UnsafeCell::new(cf), pf: UnsafeCell::new(pf) });
            let host: IHost2 = Host(s.clone()).into();
            *s.host.borrow_mut() = Some(host.clone());
            type Create = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
            let Some(f) = LoadLibraryW(w!("msftedit.dll")).ok().and_then(|l| GetProcAddress(l, windows::core::s!("CreateTextServices"))) else { return LRESULT(0) };
            let mut unk = std::ptr::null_mut();
            if std::mem::transmute::<_, Create>(f)(std::ptr::null_mut(), host.as_raw(), &mut unk).is_err() || unk.is_null() { return LRESULT(0); }
            let unk = IUnknown::from_raw(unk);
            let mut svc = std::ptr::null_mut();
            if (unk.vtable().QueryInterface)(unk.as_raw(), &IID_SERVICES2, &mut svc).is_err() || svc.is_null() { return LRESULT(0); }
            *s.svc.borrow_mut() = Some(ITextServices2::from_raw(svc));
            SetWindowLongPtrW(h, GWLP_USERDATA, Rc::into_raw(s) as isize);
        }
        return DefWindowProcW(h, m, wp, lp);
    }
    // La fenêtre peut être détruite pendant le message : on garde l'état en vie jusqu'au retour.
    Rc::increment_strong_count(p);
    let s = Rc::from_raw(p);
    match m {
        WM_CREATE => {
            if let Some(v) = s.svc() { let mut r = s.view(); let _ = v.OnTxInPlaceActivate(&mut r); }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            s.halt();
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            let v = s.svc.take();
            if let Some(v) = v { let _ = v.OnTxInPlaceDeactivate(); }
            drop(s.host.take());
            drop(Rc::from_raw(p));
            return DefWindowProcW(h, m, wp, lp);
        }
        WM_PAINT => { s.paint(); return LRESULT(0); }
        WM_FRAME => { s.glide_step(); return LRESULT(0); }
        // La position transmise tient sur 16 bits : trop peu pour un long fichier, on lit la vraie.
        WM_VSCROLL if matches!(SCROLLBAR_COMMAND(wp.0 as i32 & 0xFFFF), SB_THUMBTRACK | SB_THUMBPOSITION) => {
            let mut si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_TRACKPOS, ..Default::default() };
            if GetScrollInfo(h, SB_VERT, &mut si).is_ok() { s.set_y(si.nTrackPos); s.sync(); }
            return LRESULT(0);
        }
        // Maj ou Ctrl enfoncé : défilement horizontal et zoom restent au moteur.
        WM_MOUSEWHEEL if s.multi && wp.0 & 0xC == 0 => { s.wheel((wp.0 >> 16) as i16 as i32); return LRESULT(0); }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            let v = s.view();
            if s.seen.replace((v.right, v.bottom)) != (v.right, v.bottom) { s.changed(BIT_CLIENT); s.sync(); }
            let _ = InvalidateRect(Some(h), None, false);
            return LRESULT(0);
        }
        EM_SETBKGNDCOLOR => {
            let c = lp.0 as u32;
            s.back.set((c & 0xFF) << 16 | (c & 0xFF00) | (c >> 16) & 0xFF);
            let _ = InvalidateRect(Some(h), None, false);
            return LRESULT(0);
        }
        // Largeur 0 : suivre la fenêtre. Largeur 1 : ne jamais couper les lignes.
        EM_SETTARGETDEVICE => {
            s.wrap.set(lp.0 == 0);
            s.changed(BIT_WRAP);
            if let Some(v) = s.svc() { let _ = v.OnTxPropertyBitsChange(0x10000, 0x10000); }
            s.sync();
            return LRESULT(1);
        }
        EM_SETCUEBANNER => {
            *s.cue.borrow_mut() = PCWSTR(lp.0 as _).to_string().unwrap_or_default();
            return LRESULT(1);
        }
        WM_SETCURSOR if lp.0 as u32 & 0xFFFF == HTCLIENT => {
            let mut q = POINT::default();
            let _ = GetCursorPos(&mut q);
            let _ = ScreenToClient(h, &mut q);
            if let Some(v) = s.svc() {
                let dc = GetDC(Some(h));
                let mut r = s.view();
                let _ = v.OnTxSetCursor(DVASPECT_CONTENT, -1, std::ptr::null_mut(), std::ptr::null_mut(), dc, HDC::default(), &mut r, q.x, q.y);
                ReleaseDC(Some(h), dc);
            }
            return LRESULT(1);
        }
        WM_CHAR if s.digits && wp.0 >= 32 && !(48..58).contains(&wp.0) => return LRESULT(0),
        WM_GETDLGCODE => return LRESULT((DLGC_WANTALLKEYS | DLGC_WANTARROWS | DLGC_WANTCHARS) as isize),
        WM_SETFOCUS | WM_KILLFOCUS => {
            if let Some(v) = s.svc() { let _ = if m == WM_SETFOCUS { v.OnTxUIActivate() } else { v.OnTxUIDeactivate() }; }
            s.send(m, wp, lp);
            if !s.multi { if let Ok(p) = GetParent(h) { sm(p, WM_COMMAND, ((if m == WM_SETFOCUS { EN_SETFOCUS } else { EN_KILLFOCUS }) as usize) << 16, h.0 as isize); } }
            return LRESULT(0);
        }
        _ => {}
    }
    let ours = matches!(m, WM_SETTEXT | WM_GETTEXT | WM_GETTEXTLENGTH | WM_CUT..=WM_UNDO | WM_TIMER | WM_CAPTURECHANGED | WM_HSCROLL | WM_VSCROLL | WM_SYSCOLORCHANGE | WM_INPUTLANGCHANGE | WM_INPUTLANGCHANGEREQUEST)
        || (WM_KEYFIRST..=WM_KEYLAST).contains(&m) || (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&m) || (0x281..=0x291).contains(&m) || (0x10D..=0x10F).contains(&m)
        || (0xB0..=0xD9).contains(&m) || (WM_USER..WM_USER + 400).contains(&m);
    let r = match m { WM_VSCROLL | WM_MOUSEWHEEL | EM_LINESCROLL => s.scroll(m, wp, lp), _ if ours => s.send(m, wp, lp), _ => None };
    if ours && !matches!(m, WM_MOUSEMOVE | WM_GETTEXT | WM_GETTEXTLENGTH) { s.sync(); }
    r.unwrap_or_else(|| DefWindowProcW(h, m, wp, lp))
}

fn register() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| for c in [TEXT, FIELD] {
        let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: inst(), lpszClassName: c, ..Default::default() };
        unsafe { RegisterClassExW(&wc); }
    });
}
/// Zone de texte principale. Invalide si le moteur ne peut pas être hébergé (l'appelant se rabat sur `RICHEDIT50W`).
pub fn create(parent: HWND) -> HWND {
    register();
    unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), TEXT, None, WS_CHILD | WS_CLIPSIBLINGS, 0, 0, 10, 10, Some(parent), None, Some(inst()), None).unwrap_or_default() }
}
/// Champ d'une ligne (recherche, « Atteindre »).
pub fn field(parent: HWND, cue: &str, digits: bool) -> HWND {
    register();
    let kind = if digits { 2usize } else { 1 };
    let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), FIELD, None, WS_CHILD, 0, 0, 10, 10, Some(parent), None, Some(inst()), Some(kind as *const c_void)).unwrap_or_default() };
    sm(h, EM_SETTEXTMODE, (TM_PLAINTEXT.0 | TM_MULTILEVELUNDO.0) as usize, 0);
    sm(h, EM_SETCUEBANNER, 0, wide(cue).as_ptr() as isize);
    sm(h, EM_SETEVENTMASK, 0, ENM_CHANGE as isize);
    h
}
pub fn style_field(h: HWND, font: Font, dpi: i32, th: &Theme) {
    let p = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *const State;
    if !p.is_null() { unsafe { (*p).cue_font.set(Some((font, th.dim))); } }
    sm(h, EM_SETBKGNDCOLOR, 0, cref(th.field).0 as isize);
    // La taille d'un RichEdit est en points de l'écran système, pas de celui de la fenêtre.
    let sys = unsafe { GetDpiForSystem() } as i32;
    let mut cf = CHARFORMATW { cbSize: size_of::<CHARFORMATW>() as u32, dwMask: CFM_FACE | CFM_SIZE | CFM_COLOR | CFM_CHARSET, yHeight: 14 * 15 * dpi / sys, crTextColor: cref(th.text), bCharSet: DEFAULT_CHARSET, ..Default::default() };
    for (d, c) in cf.szFaceName[..31].iter_mut().zip("Segoe UI Variable Text".encode_utf16()) { *d = c; }
    sm(h, EM_SETCHARFORMAT, SCF_DEFAULT as usize, &cf as *const _ as isize);
    sm(h, EM_SETCHARFORMAT, SCF_ALL as usize, &cf as *const _ as isize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor as ed;
    #[test]
    fn hosts_the_engine() {
        unsafe {
            let p = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_OVERLAPPEDWINDOW, 0, 0, 600, 400, None, None, None, None).unwrap();
            let h = ed::create(p, 0);
            assert_ne!(GetWindowLongPtrW(h, GWLP_USERDATA), 0);
            let t: Vec<u16> = "un\rdeux\r".encode_utf16().collect();
            ed::set_text(h, &t);
            assert_eq!(ed::text(h), t);
            let d = ed::document(h).expect("ITextDocument");
            ed::replace(h, &d, 0, 2, &[65]);
            assert_eq!(ed::text(h)[0], 65);
            let f = field(p, "cherche", false);
            let _ = SetWindowTextW(f, w!("abc"));
            assert_eq!(window_text(f), "abc");
            drop(d);
            let _ = DestroyWindow(p);
        }
    }
    /// `cargo test --release bench_paint -- --ignored --nocapture` : dessin et défilement en 2560 × 1440.
    #[test]
    #[ignore]
    fn bench_paint() {
        std::env::set_var("RUSTNOTE_DATA", std::env::temp_dir().join("rustnote-bench"));
        crate::app::init();
        unsafe {
            let p = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP | WS_VISIBLE, 0, 0, 2560, 1400, None, None, None, None).unwrap();
            let h = ed::create(p, 0);
            ed::apply_look(h, &ed::document(h));
            let t: Vec<u16> = (0..2000).flat_map(|i| format!("ligne {i} — un texte assez long pour remplir une bonne partie de la largeur de la fenêtre, avec des mots variés.\r").encode_utf16().collect::<Vec<_>>()).collect();
            ed::set_text(h, &t);
            let _ = SetWindowPos(h, None, 0, 0, 2560, 1400, SWP_SHOWWINDOW);
            let go = |name: &str, f: &dyn Fn()| {
                let mut v: Vec<f32> = (0..40).map(|_| { let t = std::time::Instant::now(); f(); let _ = UpdateWindow(h); t.elapsed().as_secs_f32() * 1000.0 }).collect();
                v.sort_by(f32::total_cmp);
                println!("{name} : meilleur {:.1} ms, médiane {:.1} ms, pire {:.1} ms", v[0], v[20], v[39]);
            };
            go("tout redessiner", &|| { let _ = InvalidateRect(Some(h), None, false); });
            go("défiler", &|| { sm(h, EM_LINESCROLL, 0, 3); });
            go("taper", &|| { sm(h, WM_CHAR, 'x' as usize, 0); });
            let _ = DestroyWindow(p);
        }
    }
    /// `cargo test --release bench_wheel -- --ignored --nocapture` : pas de l'animation de la molette.
    #[test]
    #[ignore]
    fn bench_wheel() {
        std::env::set_var("RUSTNOTE_DATA", std::env::temp_dir().join("rustnote-bench"));
        crate::app::init();
        unsafe {
            let p = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP | WS_VISIBLE, 0, 0, 1000, 700, None, None, None, None).unwrap();
            let h = ed::create(p, 0);
            ed::apply_look(h, &ed::document(h));
            for lines in [300, 60_000] {
                ed::set_text(h, &(0..lines).flat_map(|i| format!("ligne {i}\r").encode_utf16().collect::<Vec<_>>()).collect::<Vec<_>>());
                let _ = SetWindowPos(h, None, 0, 0, 1000, 700, SWP_SHOWWINDOW);
                let y = || { let mut q = POINTL::default(); sm(h, EM_POSFROMCHAR, &mut q as *mut _ as usize, 0); q.y };
                let t = std::time::Instant::now();
                let mut m = MSG::default();
                while t.elapsed().as_millis() < 2500 { while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); } std::thread::sleep(std::time::Duration::from_millis(1)); }
                for goal in [7, 1000, 1001, 400_003] {
                    let q = POINT { x: 0, y: goal };
                    sm(h, EM_SETSCROLLPOS, 0, &q as *const _ as isize);
                    let mut g = POINT::default();
                    sm(h, EM_GETSCROLLPOS, 0, &mut g as *mut _ as isize);
                    println!("{lines} lignes, demandé {goal}, relu {}, réel {}", g.y, -y());
                }
                sm(h, EM_SETSCROLLPOS, 0, &POINT::default() as *const _ as isize);
                let t = std::time::Instant::now();
                let (mut last, mut out) = (y(), vec![]);
                let _ = PostMessageW(Some(h), WM_MOUSEWHEEL, WPARAM((-120i32 as usize & 0xFFFF) << 16), LPARAM(0));
                let mut m = MSG::default();
                while t.elapsed().as_millis() < 700 {
                    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                        let n = y();
                        if n != last { out.push((t.elapsed().as_millis(), n - last)); last = n; }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                println!("{lines} lignes, molette d'un cran : {} images, {} px en {} ms, dernière avancée {:?}", out.len(), out.iter().map(|x| x.1).sum::<i32>(), out.last().unwrap().0, out.last().unwrap().1);
            }
            let _ = DestroyWindow(p);
        }
    }
}
