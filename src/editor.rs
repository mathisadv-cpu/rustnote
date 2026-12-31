//! Enveloppe du contrôle RichEdit, le moteur de texte de Windows (le même que celui du Bloc-notes).
use crate::{app::app, draw::*, markdown as md, sys::*, text};
use std::cell::{Cell, RefCell};
use windows::core::{Interface, IUnknown};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Controls::{EM_EMPTYUNDOBUFFER, EM_GETMODIFY, EM_REPLACESEL, EM_SCROLLCARET, EM_SETMODIFY};
use windows::Win32::UI::Controls::Dialogs::{FR_DOWN, FR_MATCHCASE, FR_WHOLEWORD};

pub const MD_MAX: usize = 100_000;
/// Au-delà, le contrôle passe en mode texte brut : plus rapide, sans mise en forme.
const RICH_MAX: usize = 2_000_000;

pub fn create(parent: HWND, len: usize) -> HWND {
    // Un lecteur d'écran s'appuie sur l'accessibilité intégrée au contrôle standard.
    let h = if screen_reader() { HWND::default() } else { crate::rich::create(parent) };
    if h.is_invalid() { create_std(parent, len) } else { setup(h, len) }
}
pub fn screen_reader() -> bool {
    let mut v = windows::core::BOOL(0);
    unsafe { let _ = SystemParametersInfoW(SPI_GETSCREENREADER, 0, Some(&mut v as *mut _ as _), Default::default()); }
    v.as_bool()
}
/// Contrôle standard, dessiné par GDI : lecteurs d'écran et impression.
pub fn create_std(parent: HWND, len: usize) -> HWND {
    let style = WINDOW_STYLE((WS_CHILD | WS_VSCROLL | WS_HSCROLL | WS_CLIPSIBLINGS).0
        | (ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL | ES_NOHIDESEL) as u32 | ES_NOOLEDRAGDROP);
    let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), MSFTEDIT_CLASS, None, style, 0, 0, 10, 10, Some(parent), None, Some(inst()), None).unwrap_or_default() };
    setup(h, len)
}
fn setup(h: HWND, len: usize) -> HWND {
    let mode = if len > RICH_MAX { TM_PLAINTEXT } else { TM_RICHTEXT };
    sm(h, EM_SETTEXTMODE, (mode.0 | TM_MULTILEVELUNDO.0) as usize, 0);
    sm(h, EM_EXLIMITTEXT, 0, 0x7FFF_FFFE);
    sm(h, EM_SETUNDOLIMIT, 1000, 0);
    sm(h, EM_SETEDITSTYLE, SES_USECTF as usize, SES_USECTF as isize);
    h
}
pub fn document(h: HWND) -> Option<ITextDocument> {
    let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
    sm(h, EM_GETOLEINTERFACE, 0, &mut p as *mut _ as isize);
    if p.is_null() { return None; }
    unsafe { IUnknown::from_raw(p).cast().ok() }
}
pub fn mask(h: HWND, on: bool) { sm(h, EM_SETEVENTMASK, 0, if on { (ENM_CHANGE | ENM_SELCHANGE) as isize } else { 0 }); }

/// Exécute `f` sans événement ni entrée d'annulation, et sans toucher à l'indicateur « modifié ».
pub fn quietly(h: HWND, doc: &Option<ITextDocument>, f: impl FnOnce()) {
    let modified = sm(h, EM_GETMODIFY, 0, 0);
    mask(h, false);
    unsafe {
        if let Some(d) = doc { let _ = d.Undo(tomSuspend.0); }
        f();
        if let Some(d) = doc { let _ = d.Undo(tomResume.0); }
    }
    sm(h, EM_SETMODIFY, modified as usize, 0);
    mask(h, true);
}

pub fn apply_look(h: HWND, doc: &Option<ITextDocument>) {
    let th = app().theme();
    set_window_dark(h, app().dark.get(), false);
    sm(h, EM_SETBKGNDCOLOR, 0, cref(th.edit).0 as isize);
    let (cf, wrap, size) = {
        let s = app().set.borrow();
        let mut cf = CHARFORMATW { cbSize: size_of::<CHARFORMATW>() as u32, ..Default::default() };
        cf.dwMask = CFM_FACE | CFM_SIZE | CFM_COLOR | CFM_BOLD | CFM_ITALIC | CFM_STRIKEOUT | CFM_CHARSET;
        cf.dwEffects = CFE_EFFECTS((s.bold as u32) | (s.italic as u32) << 1);
        cf.yHeight = s.size * 20;
        cf.crTextColor = cref(th.text);
        cf.bCharSet = DEFAULT_CHARSET;
        for (d, c) in cf.szFaceName[..31].iter_mut().zip(s.font.encode_utf16()) { *d = c; }
        (cf, s.wrap, s.size)
    };
    sm(h, EM_SETLANGOPTIONS, 0, sm(h, EM_GETLANGOPTIONS, 0, 0) & !(IMF_AUTOKEYBOARD as isize));
    quietly(h, doc, || {
        sm(h, EM_SETCHARFORMAT, SCF_DEFAULT as usize, &cf as *const _ as isize);
        sm(h, EM_SETCHARFORMAT, SCF_ALL as usize, &cf as *const _ as isize);
        if let Some(d) = doc { unsafe { let _ = d.SetDefaultTabStop(space_width(&cf, size) * 8.0); } }
    });
    sm(h, EM_SETTARGETDEVICE, 0, !wrap as isize);
}
fn space_width(cf: &CHARFORMATW, pt: i32) -> f32 {
    unsafe {
        let dc = GetDC(None);
        let l = LOGFONTW { lfHeight: -pt * 20, lfFaceName: cf.szFaceName, ..Default::default() };
        let f = CreateFontIndirectW(&l);
        let old = SelectObject(dc, f.into());
        let mut z = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &[32], &mut z);
        SelectObject(dc, old);
        let _ = DeleteObject(f.into());
        ReleaseDC(None, dc);
        (z.cx as f32 / 20.0).max(1.0)
    }
}

struct Feed<'a> { data: &'a [u8], pos: usize }
unsafe extern "system" fn feed(cookie: usize, buf: *mut u8, cb: i32, done: *mut i32) -> u32 {
    let f = &mut *(cookie as *mut Feed);
    let n = (cb.max(0) as usize & !1).min(f.data.len() - f.pos);
    std::ptr::copy_nonoverlapping(f.data.as_ptr().add(f.pos), buf, n);
    f.pos += n;
    *done = n as i32;
    0
}
/// Le flux est déclaré « texte » : du RTF ne sera jamais interprété.
fn stream(h: HWND, t: &[u16], flags: u32) {
    let bytes = unsafe { std::slice::from_raw_parts(t.as_ptr() as *const u8, t.len() * 2) };
    let mut f = Feed { data: bytes, pos: 0 };
    let mut es = EDITSTREAM { dwCookie: &mut f as *mut _ as usize, dwError: 0, pfnCallback: Some(feed) };
    // Chercher une police de secours caractère par caractère coûte 4 fois le prix du chargement :
    // inutile pour l'alphabet latin, le grec, le cyrillique et la ponctuation.
    let simple = t.iter().all(|c| *c < 0x0590 || (0x2000..0x2300).contains(c));
    let lang = sm(h, EM_GETLANGOPTIONS, 0, 0);
    if simple { sm(h, EM_SETLANGOPTIONS, 0, 0); }
    sm(h, EM_STREAMIN, (SF_TEXT | SF_UNICODE | flags) as usize, &mut es as *mut _ as isize);
    if simple { sm(h, EM_SETLANGOPTIONS, 0, lang); }
}
/// Remplace tout le contenu et repart d'un historique vide.
pub fn set_text(h: HWND, t: &[u16]) {
    mask(h, false);
    stream(h, t, 0);
    sm(h, EM_EMPTYUNDOBUFFER, 0, 0);
    sm(h, EM_SETMODIFY, 0, 0);
    mask(h, true);
}
pub fn len(h: HWND) -> usize {
    let g = GETTEXTLENGTHEX { flags: GTL_NUMCHARS | GTL_PRECISE, codepage: 1200 };
    sm(h, EM_GETTEXTLENGTHEX, &g as *const _ as usize, 0).max(0) as usize
}
pub fn text(h: HWND) -> Vec<u16> {
    let mut b = vec![0u16; len(h) + 1];
    let g = GETTEXTEX { cb: (b.len() * 2) as u32, flags: GT_DEFAULT, codepage: 1200, ..Default::default() };
    let n = sm(h, EM_GETTEXTEX, &g as *const _ as usize, b.as_mut_ptr() as isize).max(0) as usize;
    b.truncate(n);
    b
}
pub fn range(h: HWND, a: i32, b: i32) -> Vec<u16> {
    if b <= a { return vec![]; }
    let mut v = vec![0u16; (b - a) as usize + 1];
    let r = TEXTRANGEW { chrg: CHARRANGE { cpMin: a, cpMax: b }, lpstrText: PWSTR(v.as_mut_ptr()) };
    let n = sm(h, EM_GETTEXTRANGE, 0, &r as *const _ as isize).max(0) as usize;
    v.truncate(n);
    v
}
pub fn sel(h: HWND) -> (i32, i32) {
    let mut c = CHARRANGE::default();
    sm(h, EM_EXGETSEL, 0, &mut c as *mut _ as isize);
    if c.cpMin == c.cpMax { return (c.cpMin, c.cpMax); }
    // « Tout sélectionner » englobe la marque de fin du document, qui n'est pas du texte.
    let n = len(h) as i32;
    (c.cpMin.min(n), c.cpMax.min(n))
}
pub fn select(h: HWND, a: i32, b: i32) {
    let c = CHARRANGE { cpMin: a, cpMax: b };
    sm(h, EM_EXSETSEL, 0, &c as *const _ as isize);
    sm(h, EM_SCROLLCARET, 0, 0);
}
/// Remplace une plage par du texte brut, en une seule étape d'annulation.
pub fn replace(h: HWND, doc: &ITextDocument, a: i32, b: i32, t: &[u16]) {
    if t.len() > 4096 {
        // Bien plus rapide que SetText pour un grand texte (« Tout remplacer »).
        let c = CHARRANGE { cpMin: a, cpMax: b };
        sm(h, EM_EXSETSEL, 0, &c as *const _ as isize);
        stream(h, t, SFF_SELECTION);
        return;
    }
    unsafe { if let Ok(r) = doc.Range(a, b) { let _ = r.SetText(&BSTR::from_wide(t)); } }
}
/// Ligne et colonne logiques (le retour automatique à la ligne ne compte pas).
pub fn line_col(doc: &ITextDocument, cp: i32) -> (i32, i32) {
    unsafe {
        let Ok(r) = doc.Range(cp, cp) else { return (1, 1) };
        let line = r.GetIndex(tomParagraph.0).unwrap_or(1);
        let _ = r.StartOf(tomParagraph.0, 0);
        (line, cp - r.GetStart().unwrap_or(cp) + 1)
    }
}
pub fn find(h: HWND, pat: &[u16], from: i32, to: i32, case: bool, word: bool) -> Option<(i32, i32)> {
    let mut f = FINDTEXTEXW { chrg: CHARRANGE { cpMin: from, cpMax: to }, lpstrText: pw(pat), ..Default::default() };
    let fl = if to < 0 || to >= from { FR_DOWN.0 } else { 0 } | if case { FR_MATCHCASE.0 } else { 0 } | if word { FR_WHOLEWORD.0 } else { 0 };
    let r = sm(h, EM_FINDTEXTEXW, fl as usize, &mut f as *mut _ as isize);
    (r >= 0 && f.chrgText.cpMax > f.chrgText.cpMin).then_some((f.chrgText.cpMin, f.chrgText.cpMax))
}

pub fn set_clipboard(owner: HWND, t: &[u16]) -> bool {
    let v = text::with_eol(t, text::Eol::CrLf);
    unsafe {
        if OpenClipboard(Some(owner)).is_err() { return false; }
        let _ = EmptyClipboard();
        let mut ok = false;
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, (v.len() + 1) * 2) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(v.as_ptr(), p, v.len());
                let _ = GlobalUnlock(g);
                ok = SetClipboardData(13, Some(HANDLE(g.0))).is_ok();
            }
        }
        let _ = CloseClipboard();
        ok
    }
}
/// Copie en texte seul : aucune couleur du thème ne part dans le presse-papiers.
pub fn copy(h: HWND, cut: bool) {
    let (a, b) = sel(h);
    if a < b && set_clipboard(h, &range(h, a, b)) && cut { sm(h, EM_REPLACESEL, 1, [0u16].as_ptr() as isize); }
}
pub fn paste(h: HWND) { sm(h, EM_PASTESPECIAL, 13, 0); }

/// Mémoire de la dernière coloration, pour ne retoucher que ce qui a changé.
#[derive(Default)]
pub struct MdState { text: RefCell<Vec<u16>>, style: RefCell<Vec<md::Style>>, pub on: Cell<bool> }

pub fn restyle(h: HWND, doc: &Option<ITextDocument>, st: &MdState, force: bool) {
    let Some(d) = doc else { return };
    if len(h) > MD_MAX { return; }
    let t = text(h);
    let s = md::styles(&t);
    let (pre, end) = {
        let (ot, os) = (st.text.borrow(), st.style.borrow());
        if force { (0, t.len()) } else {
            let m = t.len().min(ot.len());
            let pre = (0..m).take_while(|&i| t[i] == ot[i] && s[i] == os[i]).count();
            let suf = (1..=m - pre).take_while(|&i| t[t.len() - i] == ot[ot.len() - i] && s[s.len() - i] == os[os.len() - i]).count();
            (pre, t.len() - suf)
        }
    };
    if pre < end {
        let th = app().theme();
        let (face, size, bold, italic) = { let x = app().set.borrow(); (x.font.clone(), x.size as f32, x.bold, x.italic) };
        quietly(h, doc, || unsafe {
            let _ = d.Freeze();
            let mut a = pre;
            while a < end {
                let k = s[a];
                let e = (a..end).find(|&i| s[i] != k).unwrap_or(end);
                if let Ok(f) = d.Range(a as i32, e as i32).and_then(|r| r.GetFont()) {
                    let on = |b: bool| if b { tomTrue.0 } else { 0 };
                    let hd = md::heading(k);
                    let _ = f.SetName(&BSTR::from(if k & md::CODE != 0 { "Consolas" } else { &face }));
                    let _ = f.SetSize((size * [1.0, 1.75, 1.45, 1.25, 1.1, 1.0, 1.0][hd.min(6)] * 2.0).round() / 2.0);
                    let _ = f.SetBold(on(bold || hd > 0 || k & md::BOLD != 0));
                    let _ = f.SetItalic(on(italic || k & md::ITALIC != 0));
                    let _ = f.SetStrikeThrough(on(k & md::STRIKE != 0));
                    let c = if k & md::DIM != 0 { th.dim } else if k & (md::LINK | md::ACCENT) != 0 { th.accent } else if k & md::CODE != 0 { th.code } else { th.text };
                    let _ = f.SetForeColor(cref(c).0 as i32);
                }
                a = e;
            }
            let _ = d.Unfreeze();
        });
    }
    *st.text.borrow_mut() = t;
    *st.style.borrow_mut() = s;
}
pub fn forget_style(st: &MdState) { st.text.take(); st.style.take(); }

#[cfg(test)]
mod tests {
    use super::*;
    /// `cargo test --release bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_open() {
        std::env::set_var("RUSTNOTE_DATA", std::env::temp_dir().join("rustnote-bench"));
        crate::app::init();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            let _ = windows::Win32::System::LibraryLoader::LoadLibraryW(w!("msftedit.dll"));
            let p = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_OVERLAPPEDWINDOW, 0, 0, 1000, 700, None, None, None, None).unwrap();
            let t: Vec<u16> = (0..20_000).flat_map(|i| format!("ligne de journal numéro {i:07} — tout va bien\r").encode_utf16().collect::<Vec<_>>()).collect();
            for name in ["ouverture", "remplacement"] {
                let h = create(p, usize::MAX);
                let _ = SetWindowPos(h, None, 0, 0, 980, 600, SWP_NOZORDER | SWP_SHOWWINDOW);
                let d = document(h);
                apply_look(h, &d);
                let z = t.clone();
                let t0 = std::time::Instant::now();
                if name == "remplacement" { replace(h, d.as_ref().unwrap(), 0, 0, &z) } else { set_text(h, &z) }
                println!("{name}: {:?} len {}", t0.elapsed(), len(h));
                if name == "remplacement" {
                    sm(h, windows::Win32::UI::Controls::EM_UNDO, 0, 0);
                    assert_eq!(len(h), 0, "une seule annulation");
                    sm(h, EM_REDO, 0, 0);
                    assert!(text(h) == t);
                }
                drop(d);
                let _ = DestroyWindow(h);
            }
        }
    }
}
