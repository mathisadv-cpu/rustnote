//! Boîtes de dialogue : question maison, ouvrir/enregistrer, police, mise en page, impression.
use crate::{app::app, draw::*, editor, sys::*, text::Enc};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use windows::core::Interface;
use windows::Win32::Storage::Xps::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;

struct Ask { title: String, msg: String, buttons: Vec<String>, edit: Cell<HWND>, brush: HBRUSH, fonts: Fonts, dpi: i32, hot: Cell<usize>, focus: Cell<usize>, done: Cell<Option<usize>>, rects: RefCell<Vec<RECT>>, input: bool }
thread_local!(static ASK: Cell<*const Ask> = const { Cell::new(std::ptr::null()) });

unsafe extern "system" fn ask_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = ASK.get().as_ref() else { return DefWindowProcW(h, m, wp, lp) };
    let th = app().theme();
    let hit = |l: LPARAM| a.rects.borrow().iter().position(|r| inside(r, lo(l.0), hi(l.0))).unwrap_or(usize::MAX);
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let r = client(h);
            {
                let c = Canvas::new(dc, ps.rcPaint, r, a.dpi);
                let p = |v| c.px(v);
                c.fill(r, th.bar);
                c.fill(rc(0, r.bottom - p(72), r.right, r.bottom), th.strip);
                c.outline(r, 8, th.line);
                c.left(&a.title, rc(p(24), p(20), r.right - p(24), p(48)), a.fonts.bold, th.text);
                c.text(&a.msg, rc(p(24), p(54), r.right - p(24), r.bottom - p(76)), a.fonts.ui, th.dim, DT_WORDBREAK);
                if a.input {
                    let f = rc(p(24), p(56), r.right - p(24), p(90));
                    c.round(f, 5, th.field);
                    c.outline(f, 5, th.accent);
                }
                for (i, b) in a.rects.borrow().iter().enumerate() {
                    let on = a.hot.get() == i;
                    if i == 0 { c.round(*b, 5, th.accent) } else { c.round(*b, 5, if on { th.press } else { th.hover }) }
                    if a.focus.get() == i { c.outline(*b, 5, th.text); }
                    c.center(&a.buttons[i], *b, a.fonts.ui, if i == 0 { th.on_accent } else { th.text });
                }
            }
            let _ = EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            let i = hit(lp);
            if a.hot.replace(i) != i { let _ = InvalidateRect(Some(h), None, false); }
        }
        WM_LBUTTONUP => { let i = hit(lp); if i != usize::MAX { a.done.set(Some(i)); } }
        WM_CLOSE => a.done.set(Some(usize::MAX)),
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as _);
            SetTextColor(dc, cref(th.text));
            SetBkColor(dc, cref(th.field));
            return LRESULT(a.brush.0 as isize);
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    LRESULT(0)
}

/// Question modale. Renvoie l'indice du bouton (le premier est celui par défaut) ou `None` si fermée.
pub fn ask(owner: HWND, title: &str, msg: &str, buttons: &[&str], input: Option<&str>) -> (Option<usize>, String) {
    unsafe {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(ask_proc), hInstance: inst(), lpszClassName: w!("RustNoteAsk"),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
            RegisterClassExW(&wc);
        });
        let dpi = GetDpiForWindow(owner).max(96) as i32;
        let p = |v: i32| (v * dpi + 48) / 96;
        let a = Ask { title: title.into(), msg: msg.into(), buttons: buttons.iter().map(|s| s.to_string()).collect(), edit: Default::default(), brush: CreateSolidBrush(cref(app().theme().field)),
            fonts: Fonts::new(dpi), dpi, hot: Cell::new(usize::MAX), focus: Cell::new(if input.is_some() { usize::MAX } else { 0 }), done: Cell::new(None), rects: Default::default(), input: input.is_some() };
        let width = p(440);
        let text_h = {
            let dc = GetDC(None);
            let old = SelectObject(dc, a.fonts.ui.into());
            let mut r = rc(0, 0, width - p(48), 0);
            DrawTextW(dc, &mut msg.encode_utf16().chain([32]).collect::<Vec<_>>(), &mut r, DT_WORDBREAK | DT_CALCRECT | DT_NOPREFIX);
            SelectObject(dc, old);
            ReleaseDC(None, dc);
            if a.input { p(38) } else { r.bottom }
        };
        let height = p(54) + text_h + p(20) + p(72);
        let (n, gap) = (buttons.len() as i32, p(8));
        let bw = (width - p(48) - gap * (n - 1)) / n;
        *a.rects.borrow_mut() = (0..n).map(|i| { let x = p(24) + i * (bw + gap); rc(x, height - p(52), x + bw, height - p(20)) }).collect();
        let mut o = RECT::default();
        let _ = GetWindowRect(owner, &mut o);
        ASK.set(&a);
        let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("RustNoteAsk"), pw(&wide(title)), WS_POPUP, (o.left + o.right - width) / 2, (o.top + o.bottom - height) / 2, width, height, Some(owner), None, Some(inst()), None) else {
            ASK.set(std::ptr::null());
            return (None, String::new());
        };
        use windows::Win32::Graphics::Dwm::*;
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND as *const _ as _, 4);
        set_window_dark(h, app().dark.get(), true);
        if let Some(v) = input {
            let e = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), pw(&wide(v)), WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_AUTOHSCROLL | ES_NUMBER) as u32), p(34), p(64), width - p(68), p(20), Some(h), None, Some(inst()), None).unwrap_or_default();
            sm(e, WM_SETFONT, a.fonts.ui.0 as usize, 1);
            sm(e, windows::Win32::UI::Controls::EM_SETSEL, 0, -1);
            a.edit.set(e);
        }
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetFocus(Some(if a.input { a.edit.get() } else { h }));
        let mut m = MSG::default();
        while a.done.get().is_none() {
            if !GetMessageW(&mut m, None, 0, 0).as_bool() { PostQuitMessage(m.wParam.0 as i32); break; }
            if m.message == WM_KEYDOWN && (m.hwnd == h || m.hwnd == a.edit.get()) {
                let f = a.focus.get();
                let step = |d: usize| { a.focus.set(if f == usize::MAX { 0 } else { (f + d) % n as usize }); let _ = SetFocus(Some(h)); let _ = InvalidateRect(Some(h), None, false); };
                match VIRTUAL_KEY(m.wParam.0 as u16) {
                    VK_RETURN => { a.done.set(Some(if f == usize::MAX { 0 } else { f })); continue; }
                    VK_SPACE if f != usize::MAX => { a.done.set(Some(f)); continue; }
                    VK_ESCAPE => { a.done.set(Some(usize::MAX)); continue; }
                    VK_TAB => { step(if down(VK_SHIFT) { n as usize - 1 } else { 1 }); continue; }
                    VK_RIGHT if f != usize::MAX => { step(1); continue; }
                    VK_LEFT if f != usize::MAX => { step(n as usize - 1); continue; }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let out = if a.input { window_text(a.edit.get()) } else { String::new() };
        let _ = EnableWindow(owner, true);
        let _ = SetForegroundWindow(owner);
        let _ = DestroyWindow(h);
        ASK.set(std::ptr::null());
        let _ = DeleteObject(a.brush.into());
        (a.done.get().filter(|i| *i != usize::MAX), out)
    }
}
pub fn error(owner: HWND, title: &str, msg: &str) { ask(owner, title, msg, &["OK"], None); }

fn with_filters<R>(f: impl FnOnce(&[COMDLG_FILTERSPEC]) -> R) -> R {
    let v = [(t("Documents texte", "Text documents"), "*.txt"), ("Markdown", "*.md;*.markdown"), (t("Tous les fichiers", "All files"), "*.*")].map(|(a, b)| (wide(a), wide(b)));
    let s: Vec<_> = v.iter().map(|(a, b)| COMDLG_FILTERSPEC { pszName: pw(a), pszSpec: pw(b) }).collect();
    f(&s)
}
fn encoding_box(d: &IFileDialog, first: Option<&str>, sel: u32) -> Option<IFileDialogCustomize> {
    unsafe {
        let c: IFileDialogCustomize = d.cast().ok()?;
        c.StartVisualGroup(10, pw(&wide(t("Encodage :", "Encoding:")))).ok()?;
        c.AddComboBox(1).ok()?;
        if let Some(f) = first { c.AddControlItem(1, 100, pw(&wide(f))).ok()?; }
        for (i, e) in Enc::ALL.iter().enumerate() { c.AddControlItem(1, i as u32, pw(&wide(e.name()))).ok()?; }
        c.SetSelectedControlItem(1, sel).ok()?;
        c.EndVisualGroup().ok()?;
        Some(c)
    }
}
fn item_path(i: &IShellItem) -> Option<PathBuf> {
    unsafe {
        let p = i.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(p.as_wide()));
        CoTaskMemFree(Some(p.0 as _));
        Some(s)
    }
}
pub fn open_files(owner: HWND) -> (Vec<PathBuf>, Option<Enc>) {
    unsafe {
        let Ok(d) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) else { return (vec![], None) };
        let _ = with_filters(|f| d.SetFileTypes(f));
        let _ = d.SetFileTypeIndex(3);
        let _ = d.SetOptions(FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        let c = d.cast::<IFileDialog>().ok().and_then(|d| encoding_box(&d, Some(t("Détection automatique", "Auto-detect")), 100));
        if d.Show(Some(owner)).is_err() { return (vec![], None); }
        let enc = c.and_then(|c| c.GetSelectedControlItem(1).ok()).filter(|i| *i != 100).map(|i| Enc::from_index(i as usize));
        let Ok(r) = d.GetResults() else { return (vec![], None) };
        ((0..r.GetCount().unwrap_or(0)).filter_map(|i| item_path(&r.GetItemAt(i).ok()?)).collect(), enc)
    }
}
pub fn save_file(owner: HWND, name: &str, dir: Option<&Path>, enc: Enc, md: bool) -> Option<(PathBuf, Enc)> {
    unsafe {
        let d = CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = with_filters(|f| d.SetFileTypes(f));
        let _ = d.SetFileTypeIndex(if md { 2 } else { 1 });
        let _ = d.SetDefaultExtension(if md { w!("md") } else { w!("txt") });
        let _ = d.SetFileName(pw(&wide(name)));
        if let Some(i) = dir.and_then(|p| SHCreateItemFromParsingName::<_, _, IShellItem>(pw(&wide_path(p)), None).ok()) { let _ = d.SetFolder(&i); }
        let _ = d.SetOptions(FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let c = d.cast::<IFileDialog>().ok().and_then(|d| encoding_box(&d, None, enc.index() as u32));
        d.Show(Some(owner)).ok()?;
        let e = c.and_then(|c| c.GetSelectedControlItem(1).ok()).map_or(enc, |i| Enc::from_index(i as usize));
        Some((item_path(&d.GetResult().ok()?)?, e))
    }
}

pub fn choose_font(owner: HWND) -> bool {
    let mut l = LOGFONTW::default();
    {
        let s = app().set.borrow();
        l.lfHeight = -s.size * unsafe { GetDpiForWindow(owner) } as i32 / 72;
        l.lfWeight = if s.bold { 700 } else { 400 };
        l.lfItalic = s.italic as u8;
        for (d, c) in l.lfFaceName[..31].iter_mut().zip(s.font.encode_utf16()) { *d = c; }
    }
    let mut c = CHOOSEFONTW { lStructSize: size_of::<CHOOSEFONTW>() as u32, hwndOwner: owner, lpLogFont: &mut l,
        Flags: CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_NOSCRIPTSEL | CF_FORCEFONTEXIST | CF_NOVERTFONTS, ..Default::default() };
    if !unsafe { ChooseFontW(&mut c) }.as_bool() { return false; }
    let mut s = app().set.borrow_mut();
    let n = l.lfFaceName.iter().position(|c| *c == 0).unwrap_or(32);
    s.font = String::from_utf16_lossy(&l.lfFaceName[..n]);
    s.size = (c.iPointSize / 10).clamp(4, 200);
    s.bold = l.lfWeight >= 600;
    s.italic = l.lfItalic != 0;
    true
}

pub fn page_setup(owner: HWND) {
    let m = app().set.borrow().margins;
    let mut p = PAGESETUPDLGW { lStructSize: size_of::<PAGESETUPDLGW>() as u32, hwndOwner: owner, hDevMode: app().devmode.get(),
        Flags: PSD_MARGINS | PSD_INHUNDREDTHSOFMILLIMETERS, rtMargin: rc(m[0], m[1], m[2], m[3]), ..Default::default() };
    unsafe {
        if PageSetupDlgW(&mut p).as_bool() {
            app().devmode.set(p.hDevMode);
            let r = p.rtMargin;
            app().set.borrow_mut().margins = [r.left, r.top, r.right, r.bottom];
            app().save_settings();
        }
        let _ = GlobalFree(Some(p.hDevNames));
    }
}

pub fn print(owner: HWND, edit: HWND, title: &str) -> Result<(), String> {
    unsafe {
        let (a, b) = editor::sel(edit);
        let mut pd = PRINTDLGW { lStructSize: size_of::<PRINTDLGW>() as u32, hwndOwner: owner, hDevMode: app().devmode.get(), nCopies: 1,
            Flags: PD_RETURNDC | PD_USEDEVMODECOPIESANDCOLLATE | PD_NOPAGENUMS | if a == b { PD_NOSELECTION } else { PD_ALLPAGES }, ..Default::default() };
        let ok = PrintDlgW(&mut pd).as_bool();
        if ok { app().devmode.set(pd.hDevMode); }
        let _ = GlobalFree(Some(pd.hDevNames));
        if !ok { return Ok(()); }
        let txt = if pd.Flags.contains(PD_SELECTION) { editor::range(edit, a, b) } else { editor::text(edit) };
        let r = print_dc(owner, pd.hDC, &txt, title, None);
        let _ = DeleteDC(pd.hDC);
        r
    }
}
/// Met en page dans un contrôle caché, en noir sur blanc quel que soit le thème.
pub unsafe fn print_dc(owner: HWND, dc: HDC, txt: &[u16], title: &str, file: Option<&Path>) -> Result<(), String> {
    let fail = || t("L'imprimante a refusé le document.", "The printer rejected the document.").to_string();
    let h = editor::create(owner, usize::MAX);
    editor::apply_look(h, &None);
    let black = CHARFORMATW { cbSize: size_of::<CHARFORMATW>() as u32, dwMask: CFM_COLOR, ..Default::default() };
    sm(h, EM_SETCHARFORMAT, SCF_DEFAULT as usize, &black as *const _ as isize);
    editor::set_text(h, txt);
    sm(h, EM_SETCHARFORMAT, SCF_ALL as usize, &black as *const _ as isize);
    let cap = |i| GetDeviceCaps(Some(dc), i);
    let (dx, dy) = (cap(LOGPIXELSX).max(1), cap(LOGPIXELSY).max(1));
    let tw = |v: i32, d: i32| v * 1440 / d;
    let m = app().set.borrow().margins.map(|v| v * 1440 / 2540);
    let (ox, oy) = (tw(cap(PHYSICALOFFSETX), dx), tw(cap(PHYSICALOFFSETY), dy));
    let (pw_, ph) = (tw(cap(PHYSICALWIDTH), dx), tw(cap(PHYSICALHEIGHT), dy));
    let body = rc((m[0] - ox).max(0), (m[1] - oy).max(0), pw_ - m[2] - ox, ph - m[3] - oy);
    let mut out = Err(fail());
    if body.right - body.left > 500 && body.bottom - body.top > 500 {
        let (name, dest) = (wide(title), file.map(wide_path));
        let di = DOCINFOW { cbSize: size_of::<DOCINFOW>() as i32, lpszDocName: pw(&name), lpszOutput: dest.as_ref().map_or(PCWSTR::null(), |d| pw(d)), ..Default::default() };
        if StartDocW(dc, &di) > 0 {
            let lf = LOGFONTW { lfHeight: -9 * dy / 72, ..Default::default() };
            let font = CreateFontIndirectW(&lf);
            let n = editor::len(h) as i32;
            let (mut at, mut page) = (0, 1);
            out = Ok(());
            loop {
                if StartPage(dc) <= 0 { out = Err(fail()); break; }
                let old = SelectObject(dc, font.into());
                let px = |r: RECT| rc(r.left * dx / 1440, r.top * dy / 1440, r.right * dx / 1440, r.bottom * dy / 1440);
                for (s, y0, y1) in [(title.to_string(), body.top - 500, body.top - 100), (format!("Page {page}"), body.bottom + 100, body.bottom + 500)] {
                    let mut r = px(rc(body.left, y0.max(0), body.right, y1));
                    DrawTextW(dc, &mut s.encode_utf16().collect::<Vec<_>>(), &mut r, DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
                }
                SelectObject(dc, old);
                let fr = FORMATRANGE { hdc: dc, hdcTarget: dc, rc: body, rcPage: rc(0, 0, pw_, ph), chrg: CHARRANGE { cpMin: at, cpMax: -1 } };
                let next = sm(h, EM_FORMATRANGE, 1, &fr as *const _ as isize) as i32;
                EndPage(dc);
                if next <= at || next >= n { break; }
                at = next;
                page += 1;
            }
            sm(h, EM_FORMATRANGE, 0, 0);
            EndDoc(dc);
            let _ = DeleteObject(font.into());
        }
    }
    let _ = DestroyWindow(h);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    /// `cargo test print_pdf -- --ignored` : imprime dans `%TEMP%\rustnote-print.pdf`.
    #[test]
    #[ignore]
    fn print_pdf() {
        std::env::set_var("RUSTNOTE_DATA", std::env::temp_dir().join("rustnote-bench"));
        crate::app::init().dark.set(true);
        unsafe {
            let _ = windows::Win32::System::LibraryLoader::LoadLibraryW(w!("msftedit.dll"));
            let p = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_OVERLAPPEDWINDOW, 0, 0, 100, 100, None, None, None, None).unwrap();
            let dc = CreateDCW(None, w!("Microsoft Print to PDF"), None, None);
            assert!(!dc.is_invalid());
            let t: Vec<u16> = (1..=120).flat_map(|i| format!("Ligne {i} — texte imprimé assez long pour vérifier que le retour à la ligne automatique respecte bien les marges de la page.\r").encode_utf16().collect::<Vec<_>>()).collect();
            print_dc(p, dc, &t, "essai.txt", Some(&std::env::temp_dir().join("rustnote-print.pdf"))).unwrap();
            let _ = DeleteDC(dc);
        }
    }
}
