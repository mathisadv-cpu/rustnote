//! Fenêtre principale : onglets, menus, recherche, réglages, barre d'état.
//!
//! Tout l'état mutable passe par `Cell`/`RefCell` car Windows rappelle `wndproc` pendant nos propres appels.
//! Règle : ne jamais garder un emprunt `RefCell` ouvert pendant un `SendMessage`.
use crate::{app::*, dialogs, draw::*, editor as ed, menu::{self, Item, Out}, rich, spell, sys::*, text::*, update};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Controls::{EM_GETMODIFY, EM_SETMODIFY, EM_SETSEL, EM_UNDO, WM_MOUSELEAVE, EM_CANUNDO, EM_CHARFROMPOS};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};

pub const COPY_TAG: usize = 0x524E;
const T_SAVE: usize = 1;
const T_RAM: usize = 2;
const T_MD: usize = 3;
const T_CHECK: usize = 4;
const T_SPELL: usize = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit { None, Icon, Tab(usize), TabClose(usize), NewTab, Min, Max, Close, Menu(u8), Fmt(u8), Gear, Status(u8), Find(u8), Set(u8), Back, Update }

mod cmd {
    pub const NEW: u32 = 1; pub const NEW_WIN: u32 = 2; pub const OPEN: u32 = 3; pub const SAVE: u32 = 4; pub const SAVE_AS: u32 = 5;
    pub const SAVE_ALL: u32 = 6; pub const PAGE: u32 = 7; pub const PRINT: u32 = 8; pub const CLOSE_TAB: u32 = 9; pub const CLOSE_WIN: u32 = 10;
    pub const EXIT: u32 = 11; pub const UNDO: u32 = 12; pub const REDO: u32 = 13; pub const CUT: u32 = 14; pub const COPY: u32 = 15; pub const PASTE: u32 = 16;
    pub const DELETE: u32 = 17; pub const BING: u32 = 18; pub const FIND: u32 = 19; pub const NEXT: u32 = 20; pub const PREV: u32 = 21; pub const REPLACE: u32 = 22;
    pub const GOTO: u32 = 23; pub const ALL: u32 = 24; pub const DATE: u32 = 25; pub const FONT: u32 = 26; pub const ZOOM_IN: u32 = 27; pub const ZOOM_OUT: u32 = 28;
    pub const ZOOM_0: u32 = 29; pub const STATUS: u32 = 30; pub const WRAP: u32 = 31; pub const MARKDOWN: u32 = 32; pub const REOPEN: u32 = 33;
    pub const CLEAR_RECENT: u32 = 34; pub const SETTINGS: u32 = 35; pub const CLOSE_OTHERS: u32 = 36; pub const CLOSE_RIGHT: u32 = 37; pub const COPY_PATH: u32 = 38;
    pub const FOLDER: u32 = 39; pub const DETACH: u32 = 40; pub const BOLD: u32 = 41; pub const ITALIC: u32 = 42; pub const STRIKE: u32 = 43; pub const LINK: u32 = 44;
    pub const BULLETS: u32 = 45; pub const NUMBERS: u32 = 46; pub const CLEAR_FMT: u32 = 47; pub const CODE: u32 = 48; pub const QUOTE: u32 = 49;
    pub const HEAD: u32 = 50; // 50..=56 : corps de texte puis titres 1 à 6
    pub const RECENT: u32 = 100; pub const EOL: u32 = 120; pub const ENC: u32 = 130; pub const REOPEN_ENC: u32 = 140; pub const ZOOM: u32 = 1000; pub const SUGGEST: u32 = 200;
}

fn it(id: u32, s: &str) -> Item { Item::Cmd(id, s.into(), false, true) }
fn en(id: u32, s: &str, on: bool) -> Item { Item::Cmd(id, s.into(), false, on) }
fn ck(id: u32, s: &str, c: bool) -> Item { Item::Cmd(id, s.into(), c, true) }

pub struct Tab {
    pub id: u64, pub edit: Cell<HWND>, doc: RefCell<Option<ITextDocument>>, pub path: RefCell<Option<PathBuf>>, title: RefCell<String>,
    pub dirty: Cell<bool>, pub unsaved: Cell<bool>, forced: Cell<bool>, enc: Cell<Enc>, eol: Cell<Eol>, mtime: Cell<u64>, caret: Cell<i32>, md: ed::MdState, spell: spell::State,
    /// Texte en transit (onglet détaché vers une autre fenêtre).
    carried: RefCell<Option<Vec<u16>>>,
}
impl Tab {
    fn new(s: Option<Saved>) -> Rc<Tab> {
        let s = s.unwrap_or_else(|| Saved { id: app().new_id(), dirty: false, enc: Enc::Utf8, eol: Eol::CrLf, caret: 0, md: false, mtime: 0, title: String::new(), path: None });
        let md = ed::MdState::default();
        md.on.set(s.md);
        Rc::new(Tab { id: s.id, edit: Default::default(), doc: Default::default(), path: RefCell::new(s.path), title: RefCell::new(s.title), dirty: Cell::new(s.dirty), unsaved: Cell::new(false),
            forced: Cell::new(s.dirty), enc: Cell::new(s.enc), eol: Cell::new(s.eol), mtime: Cell::new(s.mtime), caret: Cell::new(s.caret), md, spell: Default::default(), carried: Default::default() })
    }
    pub fn name(&self) -> String {
        if let Some(p) = &*self.path.borrow() { return p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()); }
        let s = self.title.borrow();
        if s.is_empty() { t("Sans titre", "Untitled").into() } else { s.clone() }
    }
    fn doc(&self) -> Option<ITextDocument> { self.doc.borrow().clone() }
    /// Comme le Bloc-notes : pas de correction dans les fichiers de code ou de données.
    fn spell_on(&self) -> bool {
        app().set.borrow().spell && self.path.borrow().as_ref().is_none_or(|p| p.extension().is_none_or(|e| ["txt", "md", "markdown", "srt", "tex"].iter().any(|x| e.eq_ignore_ascii_case(x))))
    }
    fn blank(&self) -> bool { self.path.borrow().is_none() && !self.dirty.get() }
    fn md_on(&self) -> bool { self.md.on.get() && app().set.borrow().markdown }
    fn drop_edit(&self) {
        self.doc.take();
        ed::forget_style(&self.md);
        self.spell.forget();
        let h = self.edit.replace(HWND::default());
        if !h.is_invalid() { unsafe { let _ = DestroyWindow(h); } }
    }
}
fn is_md(p: &Path) -> bool { p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown")) }

#[derive(Clone, Copy)]
struct Drag { x: i32, y: i32, moved: bool }

pub struct Win {
    pub hwnd: HWND, tabs: RefCell<Vec<Rc<Tab>>>, active: Cell<usize>, dpi: Cell<i32>, fonts: RefCell<Rc<Fonts>>,
    hits: RefCell<Vec<(RECT, Hit)>>, hot: Cell<Hit>, press: Cell<Hit>, drag: Cell<Option<Drag>>, tab_off: Cell<i32>, tracking: Cell<bool>,
    zoom: Cell<i32>, find_ed: Cell<HWND>, repl_ed: Cell<HWND>, find_on: Cell<bool>, repl_on: Cell<bool>, note: RefCell<String>,
    settings: Cell<bool>, set_off: Cell<i32>, set_max: Cell<i32>, open: Cell<Hit>, checking: Cell<bool>,
}

pub fn register(class: &[u16]) {
    unsafe {
        let icon = LoadIconW(Some(inst()), PCWSTR(1 as _)).unwrap_or_default();
        let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: inst(), hIcon: icon, hIconSm: icon,
            lpszClassName: pw(class), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassExW(&wc);
    }
}
/// Rouvre la session précédente puis les fichiers demandés.
pub fn restore(files: Vec<PathBuf>) {
    let mut first = None;
    for s in app().load_session() {
        let w = Win::create();
        let (active, max, r) = (s.active, s.max, s.rect);
        *w.tabs.borrow_mut() = s.tabs.into_iter().map(|t| Tab::new(Some(t))).collect();
        first.get_or_insert(w.clone());
        w.show(Some(r), max, active);
    }
    let w = first.unwrap_or_else(|| {
        let w = Win::create();
        if files.is_empty() { w.tabs.borrow_mut().push(Tab::new(None)); }
        w
    });
    if w.count() == 0 {
        w.tabs.borrow_mut().push(Tab::new(None));
        w.show(None, false, 0);
    } else if !unsafe { IsWindowVisible(w.hwnd) }.as_bool() {
        w.show(None, false, 0);
    }
    for f in files { w.open_path(&f, None); }
    unsafe {
        SetTimer(Some(w.hwnd), T_CHECK, 3000, None);
        // Les pages touchées seulement au démarrage sont rendues à Windows.
        let _ = windows::Win32::System::Threading::SetProcessWorkingSetSize(windows::Win32::System::Threading::GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

impl Win {
    pub fn create() -> Rc<Win> {
        unsafe {
            let class = wide(&format!("RustNoteWindow{}", app().tag));
            let dpi = GetDpiForSystem() as i32;
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), pw(&class), w!("RustNote"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, 980 * dpi / 96, 680 * dpi / 96, None, None, Some(inst()), None)
                .expect("création de la fenêtre");
            let dpi = GetDpiForWindow(hwnd) as i32;
            let w = Rc::new(Win { hwnd, tabs: Default::default(), active: Cell::new(0), dpi: Cell::new(dpi), fonts: RefCell::new(Rc::new(Fonts::new(dpi))), hits: Default::default(),
                hot: Cell::new(Hit::None), press: Cell::new(Hit::None), drag: Cell::new(None), tab_off: Cell::new(0), tracking: Cell::new(false), zoom: Cell::new(100),
                find_ed: Cell::new(rich::field(hwnd, t("Rechercher", "Find"), false)), repl_ed: Cell::new(rich::field(hwnd, t("Remplacer par", "Replace with"), false)), find_on: Cell::new(false), repl_on: Cell::new(false), note: Default::default(),
                settings: Cell::new(false), set_off: Cell::new(0), set_max: Cell::new(0), open: Cell::new(Hit::None), checking: Cell::new(false) });
            app().wins.borrow_mut().push(w.clone());
            DragAcceptFiles(hwnd, true);
            w.retheme();
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            SetTimer(Some(hwnd), T_RAM, 2000, None);
            w
        }
    }
    fn show(&self, rect: Option<[i32; 4]>, max: bool, active: usize) {
        unsafe {
            self.activate(active.min(self.count().saturating_sub(1)));
            let cmd = if max { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL };
            match rect {
                Some([l, t, r, b]) if r - l > 100 && b - t > 100 => {
                    let p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, showCmd: cmd.0 as u32, rcNormalPosition: rc(l, t, r, b), ..Default::default() };
                    let _ = SetWindowPlacement(self.hwnd, &p);
                }
                _ => { let _ = ShowWindow(self.hwnd, cmd); }
            }
            self.layout();
            self.focus();
        }
    }
    fn retheme(&self) {
        set_window_dark(self.hwnd, app().dark.get(), true);
        let f = self.fonts();
        for e in [self.find_ed.get(), self.repl_ed.get()] { rich::style_field(e, f.ui, self.dpi.get(), app().theme()); }
        for t in self.all_tabs() { self.look(&t); }
        self.redraw();
    }
    fn look(&self, t: &Tab) {
        let h = t.edit.get();
        if h.is_invalid() { return; }
        let d = t.doc();
        ed::apply_look(h, &d);
        ed::forget_style(&t.md);
        if t.md_on() { ed::restyle(h, &d, &t.md, true); }
        t.spell.clear(h, &d);
        self.spell_soon();
    }
    fn spell_soon(&self) { unsafe { SetTimer(Some(self.hwnd), T_SPELL, 400, None); } }
    pub fn all_tabs(&self) -> Vec<Rc<Tab>> { self.tabs.borrow().clone() }
    fn count(&self) -> usize { self.tabs.borrow().len() }
    fn tab(&self, i: usize) -> Option<Rc<Tab>> { self.tabs.borrow().get(i).cloned() }
    fn cur(&self) -> Option<Rc<Tab>> { self.tab(self.active.get()) }
    fn fonts(&self) -> Rc<Fonts> { self.fonts.borrow().clone() }
    fn px(&self, v: i32) -> i32 { (v * self.dpi.get() + 48) / 96 }
    /// Redessine tout ce qui entoure la zone de texte (elle se dessine seule), bande par bande.
    fn redraw(&self) {
        let r = client(self.hwnd);
        if self.settings.get() || self.cur().is_none() { unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); } return; }
        let b = self.body();
        self.dirty(rc(0, 0, r.right, b.top + self.px(8)));
        self.dirty(rc(0, b.top, self.px(14), b.bottom));
        self.dirty(rc(0, b.bottom, r.right, r.bottom));
    }
    fn dirty(&self, r: RECT) { if r.bottom > r.top { unsafe { let _ = InvalidateRect(Some(self.hwnd), Some(&r), false); } } }
    fn focus(&self) { if let Some(t) = self.cur() { if !self.settings.get() { unsafe { let _ = SetFocus(Some(t.edit.get())); } } } }
    pub fn saved(&self) -> SavedWin {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { let _ = GetWindowPlacement(self.hwnd, &mut p); }
        let r = p.rcNormalPosition;
        let mut active = 0;
        let mut tabs = vec![];
        for (i, t) in self.all_tabs().iter().enumerate() {
            if t.blank() { continue; }
            if i == self.active.get() { active = tabs.len(); }
            let e = t.edit.get();
            tabs.push(Saved { id: t.id, dirty: t.dirty.get(), enc: t.enc.get(), eol: t.eol.get(), caret: if e.is_invalid() { t.caret.get() } else { ed::sel(e).0 },
                md: t.md.on.get(), mtime: t.mtime.get(), title: t.title.borrow().clone(), path: t.path.borrow().clone() });
        }
        SavedWin { rect: [r.left, r.top, r.right, r.bottom], max: p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || p.flags.contains(WPF_RESTORETOMAXIMIZED), active, tabs }
    }

    // ───── Onglets ─────

    fn fill_tab(&self, t: &Tab, text: &[u16]) {
        let h = ed::create(self.hwnd, text.len());
        t.edit.set(h);
        *t.doc.borrow_mut() = ed::document(h);
        ed::apply_look(h, &t.doc());
        ed::set_text(h, text);
        unsafe { DragAcceptFiles(h, true); }
        if t.dirty.get() { sm(h, EM_SETMODIFY, 1, 0); }
        if t.md_on() { ed::restyle(h, &t.doc(), &t.md, true); }
        ed::select(h, t.caret.get(), t.caret.get());
    }
    fn load(&self, t: &Tab) -> Result<(), String> {
        if !t.edit.get().is_invalid() { return Ok(()); }
        let carried = t.carried.take();
        let path = t.path.borrow().clone();
        let text = if let Some(c) = carried { c } else if t.dirty.get() {
            let b = std::fs::read(app().buf(t.id)).map_err(|e| e.to_string())?;
            b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
        } else if let Some(p) = path {
            let b = std::fs::read(&p).map_err(|e| format!("{}\n{e}", p.display()))?;
            t.mtime.set(mtime(&p));
            let (v, enc, eol) = decode(&b, None);
            t.enc.set(enc);
            t.eol.set(eol);
            v
        } else { vec![] };
        self.fill_tab(t, &text);
        Ok(())
    }
    fn activate(&self, i: usize) {
        let Some(t) = self.tab(i) else { return };
        if let Err(e) = self.load(&t) {
            self.remove(i);
            if self.count() == 0 { self.tabs.borrow_mut().push(Tab::new(None)); }
            self.activate(i.min(self.count() - 1));
            dialogs::error(self.hwnd, crate::sys::t("Impossible d'ouvrir le fichier", "Can't open the file"), &e);
            return;
        }
        self.active.set(i);
        self.settings.set(false);
        self.apply_zoom();
        self.layout();
        self.ensure_visible();
        self.focus();
        self.retitle();
        self.spell_soon();
    }
    fn retitle(&self) {
        if let Some(t) = self.cur() {
            let s = format!("{}{} - RustNote", if t.dirty.get() { "*" } else { "" }, t.name());
            unsafe { let _ = SetWindowTextW(self.hwnd, pw(&wide(&s))); }
        }
        self.redraw();
    }
    fn add(&self, t: Rc<Tab>) {
        self.tabs.borrow_mut().push(t);
        self.activate(self.count() - 1);
        self.touch();
    }
    fn new_tab(&self) { self.add(Tab::new(None)); }
    /// Retire l'onglet sans rien demander.
    fn remove(&self, i: usize) {
        let Some(t) = self.tab(i) else { return };
        t.drop_edit();
        self.tabs.borrow_mut().remove(i);
        if self.active.get() > i || self.active.get() >= self.count() { self.active.set(self.active.get().saturating_sub(1)); }
    }
    pub fn open_path(&self, p: &Path, enc: Option<Enc>) {
        for w in app().all() {
            let i = w.tabs.borrow().iter().position(|t| t.path.borrow().as_deref().is_some_and(|q| q.as_os_str().eq_ignore_ascii_case(p.as_os_str())));
            if let Some(i) = i {
                w.activate(i);
                unsafe { let _ = SetForegroundWindow(w.hwnd); }
                return;
            }
        }
        let tab = Tab::new(None);
        match std::fs::read(p) {
            Ok(b) => {
                if b.len() > 512 << 20 { return dialogs::error(self.hwnd, t("Fichier trop volumineux", "File too large"), t("RustNote ouvre les fichiers jusqu'à 512 Mo.", "RustNote opens files up to 512 MB.")); }
                tab.mtime.set(mtime(p));
                let (v, e, l) = decode(&b, enc);
                tab.enc.set(e);
                tab.eol.set(l);
                *tab.carried.borrow_mut() = Some(v);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let q = format!("{}\n{}", p.display(), t("Ce fichier n'existe pas. Voulez-vous le créer ?", "This file doesn't exist. Create it?"));
                if dialogs::ask(self.hwnd, t("Fichier introuvable", "File not found"), &q, &[t("Créer", "Create"), t("Annuler", "Cancel")], None).0 != Some(0) { return; }
                if let Err(e) = std::fs::write(p, b"") { return dialogs::error(self.hwnd, t("Impossible de créer le fichier", "Can't create the file"), &e.to_string()); }
                tab.mtime.set(mtime(p));
            }
            Err(e) => return dialogs::error(self.hwnd, t("Impossible d'ouvrir le fichier", "Can't open the file"), &format!("{}\n{e}", p.display())),
        }
        *tab.path.borrow_mut() = Some(p.into());
        tab.md.on.set(is_md(p));
        app().add_recent(p);
        if let Some((i, c)) = self.cur().filter(|c| c.blank()).map(|c| (self.active.get(), c)) {
            c.drop_edit();
            self.tabs.borrow_mut()[i] = tab;
            self.activate(i);
            self.touch();
        } else { self.add(tab); }
    }
    /// Ouvre selon le réglage « nouvel onglet / nouvelle fenêtre ».
    fn open_user(&self, p: &Path, enc: Option<Enc>) {
        if app().set.borrow().new_window && !self.cur().is_some_and(|c| c.blank()) {
            let w = Win::create();
            w.tabs.borrow_mut().push(Tab::new(None));
            w.show(None, false, 0);
            w.open_path(p, enc);
        } else { self.open_path(p, enc); }
    }
    fn save(&self, t: &Tab, choose: bool) -> bool {
        if let Err(e) = self.load(t) { dialogs::error(self.hwnd, "RustNote", &e); return false; }
        let old = t.path.borrow().clone();
        let mut enc = t.enc.get();
        let path = match (&old, choose) {
            (Some(p), false) => p.clone(),
            _ => {
                let md = t.md.on.get();
                let name = old.as_ref().map_or_else(|| {
                    let n: String = t.name().chars().filter(|c| !"\\/:*?\"<>|".contains(*c) && !c.is_control()).collect();
                    format!("{}.{}", n.trim().trim_end_matches('.'), if md { "md" } else { "txt" })
                }, |_| t.name());
                let Some((p, e)) = dialogs::save_file(self.hwnd, &name, old.as_ref().and_then(|p| p.parent()), enc, md) else { return false };
                enc = e;
                p
            }
        };
        let text = ed::text(t.edit.get());
        let (mut data, lost) = encode(&text, enc, t.eol.get());
        if lost {
            let m = crate::sys::t("Ce texte contient des caractères qui n'existent pas en ANSI. Ils seraient remplacés par « ? ».", "This text has characters that don't exist in ANSI. They would be replaced with \"?\".");
            match dialogs::ask(self.hwnd, crate::sys::t("Caractères perdus", "Characters would be lost"), m, &[crate::sys::t("Passer en UTF-8", "Use UTF-8"), crate::sys::t("Garder ANSI", "Keep ANSI"), crate::sys::t("Annuler", "Cancel")], None).0 {
                Some(0) => { enc = Enc::Utf8; data = encode(&text, enc, t.eol.get()).0; }
                Some(1) => {}
                _ => return false,
            }
        }
        if let Err(e) = std::fs::write(&path, data) {
            dialogs::error(self.hwnd, crate::sys::t("Enregistrement impossible", "Couldn't save"), &format!("{}\n{e}", path.display()));
            return false;
        }
        t.enc.set(enc);
        t.mtime.set(mtime(&path));
        t.dirty.set(false);
        t.forced.set(false);
        sm(t.edit.get(), EM_SETMODIFY, 0, 0);
        if old.as_ref() != Some(&path) {
            *t.path.borrow_mut() = Some(path.clone());
            let md = is_md(&path);
            if md != t.md.on.get() { t.md.on.set(md); self.look(t); }
            app().add_recent(&path);
        }
        self.retitle();
        self.touch();
        true
    }
    /// Propose d'enregistrer. Faux si l'utilisateur annule.
    fn confirm(&self, i: usize) -> bool {
        let Some(t) = self.tab(i) else { return true };
        if !t.dirty.get() { return true; }
        self.activate(i);
        let q = crate::sys::t("Voulez-vous enregistrer les modifications de « {} » ?", "Do you want to save changes to \"{}\"?").replace("{}", &t.name());
        match dialogs::ask(self.hwnd, "RustNote", &q, &[crate::sys::t("Enregistrer", "Save"), crate::sys::t("Ne pas enregistrer", "Don't save"), crate::sys::t("Annuler", "Cancel")], None).0 {
            Some(0) => self.save(&t, false),
            Some(1) => true,
            _ => false,
        }
    }
    fn close_tab(&self, i: usize) -> bool {
        let Some(t) = self.tab(i) else { return true };
        if !self.confirm(i) { return false; }
        if let Some(p) = t.path.borrow().clone() { app().closed.borrow_mut().push(p); }
        if self.count() == 1 {
            if app().all().len() > 1 || t.blank() { t.dirty.set(false); self.close(); return true; }
            self.remove(0);
            self.close();
            return true;
        }
        let was = self.active.get();
        self.remove(i);
        if was == i || t.dirty.get() { self.activate(self.active.get()); } else { self.layout(); self.redraw(); }
        self.touch();
        true
    }
    fn close(&self) {
        let last = app().all().len() == 1;
        let keep = last && app().set.borrow().restore;
        if !keep {
            for i in 0..self.count() { if !self.confirm(i) { return; } }
        }
        if keep && !app().save_session() {
            let m = t("La session n'a pas pu être enregistrée. Fermer ferait perdre les textes non enregistrés.", "The session couldn't be saved. Closing would lose unsaved text.");
            if dialogs::ask(self.hwnd, "RustNote", m, &[t("Annuler", "Cancel"), t("Fermer quand même", "Close anyway")], None).0 != Some(1) { return; }
        }
        if last && !keep { app().clear_session(); }
        if last { app().quitting.set(true); }
        unsafe { let _ = DestroyWindow(self.hwnd); }
        if !last { app().save_session(); }
    }
    /// Détache un onglet vers une autre fenêtre (ou une nouvelle, à la position donnée).
    fn detach(&self, i: usize, target: Option<Rc<Win>>, at: Option<(i32, i32)>) {
        let Some(tab) = self.tab(i) else { return };
        if self.load(&tab).is_err() || (target.is_none() && self.count() == 1) { return; }
        let h = tab.edit.get();
        tab.caret.set(ed::sel(h).0);
        *tab.carried.borrow_mut() = Some(ed::text(h));
        if tab.dirty.get() { tab.forced.set(true); tab.unsaved.set(true); }
        self.remove(i);
        let w = target.clone().unwrap_or_else(Win::create);
        w.tabs.borrow_mut().push(tab);
        let n = w.count() - 1;
        if target.is_some() { w.activate(n); } else {
            let mut r = RECT::default();
            unsafe { let _ = GetWindowRect(self.hwnd, &mut r); }
            let (x, y) = at.map_or((r.left + self.px(40), r.top + self.px(40)), |(x, y)| (x - self.px(120), y - self.px(20)));
            w.show(Some([x, y, x + self.px(980), y + self.px(680)]), false, n);
        }
        if self.count() == 0 { unsafe { let _ = DestroyWindow(self.hwnd); } } else { self.activate(self.active.get()); }
        unsafe { let _ = SetForegroundWindow(w.hwnd); }
        w.touch();
    }
    fn reload(&self, t: &Tab, enc: Option<Enc>) {
        let Some(p) = t.path.borrow().clone() else { return };
        match std::fs::read(&p) {
            Ok(b) => {
                let (v, e, l) = decode(&b, enc);
                t.enc.set(e);
                t.eol.set(l);
                t.mtime.set(mtime(&p));
                t.dirty.set(false);
                t.forced.set(false);
                t.caret.set(ed::sel(t.edit.get()).0);
                t.drop_edit();
                self.fill_tab(t, &v);
                self.activate(self.active.get());
            }
            Err(e) => dialogs::error(self.hwnd, crate::sys::t("Impossible d'ouvrir le fichier", "Can't open the file"), &e.to_string()),
        }
    }
    /// Le fichier a-t-il changé sur le disque pendant qu'on était ailleurs ?
    fn check_disk(&self) {
        if self.checking.replace(true) { return; }
        if let Some(t) = self.cur().filter(|t| !t.edit.get().is_invalid()) {
            let p = t.path.borrow().clone();
            if let Some(m) = p.map(|p| mtime(&p)).filter(|m| *m != 0 && *m != t.mtime.get()) {
                t.mtime.set(m);
                let q = format!("{} {}", t.name(), crate::sys::t("a été modifié par un autre programme. Recharger son contenu ?", "was changed by another program. Reload it?"));
                if dialogs::ask(self.hwnd, crate::sys::t("Fichier modifié", "File changed"), &q, &[crate::sys::t("Recharger", "Reload"), crate::sys::t("Garder ma version", "Keep mine")], None).0 == Some(0) {
                    self.reload(&t, None);
                } else {
                    t.forced.set(true);
                    t.dirty.set(true);
                    t.unsaved.set(true);
                    self.retitle();
                }
            }
        }
        self.checking.set(false);
    }
    /// Programme l'écriture de la session.
    fn touch(&self) { unsafe { SetTimer(Some(self.hwnd), T_SAVE, 1500, None); } }
    fn changed(&self, t: &Tab) {
        let h = t.edit.get();
        let untitled = t.path.borrow().is_none();
        let dirty = if untitled { ed::len(h) > 0 } else { t.forced.get() || sm(h, EM_GETMODIFY, 0, 0) != 0 };
        let mut redraw = t.dirty.replace(dirty) != dirty;
        t.unsaved.set(true);
        if untitled {
            let l = ed::range(h, 0, (ed::len(h) as i32).min(60));
            let l = l.split(|c| *c == 13).next().unwrap_or(&[]);
            let s = String::from_utf16_lossy(l).trim().trim_start_matches(['#', '-', '*', ' ']).chars().take(40).collect::<String>();
            if *t.title.borrow() != s { *t.title.borrow_mut() = s; redraw = true; }
        }
        if t.md_on() { unsafe { SetTimer(Some(self.hwnd), T_MD, 60, None); } }
        self.spell_soon();
        self.touch();
        if redraw { self.retitle(); } else { self.redraw_status(); }
    }

    // ───── Géométrie ─────

    fn strip_h(&self) -> i32 { self.px(42) }
    fn find_h(&self) -> i32 { if !self.find_on.get() || self.settings.get() { 0 } else { self.px(if self.repl_on.get() { 88 } else { 48 }) } }
    fn status_h(&self) -> i32 { if app().set.borrow().status && !self.settings.get() { self.px(30) } else { 0 } }
    fn body(&self) -> RECT {
        let r = client(self.hwnd);
        rc(0, self.strip_h() + self.px(42) + self.find_h(), r.right, (r.bottom - self.status_h()).max(0))
    }
    fn redraw_status(&self) {
        let r = client(self.hwnd);
        unsafe { let _ = InvalidateRect(Some(self.hwnd), Some(&rc(0, r.bottom - self.px(30), r.right, r.bottom)), false); }
    }
    fn field(&self, row: i32) -> RECT {
        let y = self.strip_h() + self.px(42) + self.px(6 + row * 40);
        let w = (client(self.hwnd).right - self.px(430)).clamp(self.px(120), self.px(420));
        rc(self.px(52), y, self.px(52) + w, y + self.px(34))
    }
    pub fn layout(&self) {
        let b = self.body();
        let f = self.find_on.get() && !self.settings.get();
        unsafe {
            for (e, row, on) in [(self.find_ed.get(), 0, f), (self.repl_ed.get(), 1, f && self.repl_on.get())] {
                let r = self.field(row);
                let _ = SetWindowPos(e, None, r.left + self.px(10), r.top + self.px(8), r.right - r.left - self.px(20), self.px(20), SWP_NOZORDER | SWP_NOACTIVATE | if on { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW });
            }
            let act = self.active.get();
            for (i, t) in self.all_tabs().iter().enumerate() {
                let e = t.edit.get();
                if e.is_invalid() { continue; }
                if i == act && !self.settings.get() {
                    let (x, y) = (self.px(14), b.top + self.px(8));
                    let _ = SetWindowPos(e, None, x, y, (b.right - x).max(0), (b.bottom - y).max(0), SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                } else { let _ = ShowWindow(e, SW_HIDE); }
            }
        }
        self.redraw();
    }
    fn tab_w(&self) -> i32 {
        let avail = client(self.hwnd).right - self.px(42 + 40 + 138 + 48);
        (avail / self.count().max(1) as i32).clamp(self.px(110), self.px(220))
    }
    fn tabs_area(&self) -> (i32, i32) { (self.px(42), client(self.hwnd).right - self.px(138 + 40 + 40)) }
    fn ensure_visible(&self) {
        let (a, b) = self.tabs_area();
        let (w, i) = (self.tab_w(), self.active.get() as i32);
        let max = (w * self.count() as i32 - (b - a)).max(0);
        let lo = (w * (i + 1) - (b - a)).max(0);
        self.tab_off.set(self.tab_off.get().clamp(lo.min(w * i), w * i).min(max));
    }
    fn hit(&self, x: i32, y: i32) -> Hit { self.hits.borrow().iter().rev().find(|(r, _)| inside(r, x, y)).map_or(Hit::None, |h| h.1) }

    // ───── Dessin ─────

    fn paint(&self) {
        unsafe {
            let rects = dirty_rects(self.hwnd);
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut ps);
            for r in if rects.is_empty() { vec![ps.rcPaint] } else { rects } {
                let Some(c) = Canvas::new(dc, r, self.dpi.get()) else { continue };
                let mut hits = vec![];
                self.draw(&c, &mut hits);
                drop(c);
                *self.hits.borrow_mut() = hits;
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }
    fn draw(&self, c: &Canvas, hits: &mut Vec<(RECT, Hit)>) {
        let (th, f, r) = (app().theme(), self.fonts(), client(self.hwnd));
        let p = |v| c.px(v);
        let (hot, press) = (self.hot.get(), self.press.get());
        let back = |h: Hit| if self.open.get() == h { Some(th.press) } else if press == h && hot == h { Some(th.press) } else if hot == h { Some(th.hover) } else { None };
        let sh = self.strip_h();

        // Bandeau : icône, onglets, boutons de fenêtre
        c.fill(rc(0, 0, r.right, sh), th.strip);
        c.app_icon(p(13), (sh - p(18)) / 2, p(18));
        hits.push((rc(p(6), p(6), p(40), sh), Hit::Icon));
        let (a, b) = self.tabs_area();
        let (w, tabs) = (self.tab_w(), self.all_tabs());
        c.clip(rc(a, 0, b.max(a), sh));
        for (i, tab) in tabs.iter().enumerate() {
            let x = a + w * i as i32 - self.tab_off.get();
            if x >= b || x + w <= a { continue; }
            let q = rc(x, p(7), x + w, sh);
            let on = i == self.active.get() && !self.settings.get();
            let hov = hot == Hit::Tab(i) || hot == Hit::TabClose(i);
            if on {
                c.round_top(q, 8, th.bar);
                c.round(rc(q.left + p(12), q.top, q.right - p(12), q.top + p(3)), 1, th.accent);
            } else if hov { c.round(rc(q.left + p(2), q.top, q.right - p(2), q.bottom - p(4)), 6, th.hover); }
            c.left(&tab.name(), rc(q.left + p(14), q.top, q.right - p(38), q.bottom), f.small, if on { th.text } else { th.dim });
            let k = rc(q.right - p(34), q.top + p(6), q.right - p(10), q.top + p(30));
            if let Some(bg) = back(Hit::TabClose(i)) { c.round(k, 4, bg); }
            if tab.dirty.get() && !hov { c.round(rc(k.left + p(8), k.top + p(8), k.left + p(16), k.top + p(16)), 4, if on { th.accent } else { th.dim }); }
            else if on || hov { c.center("\u{E8BB}", k, f.cap, th.dim); }
            hits.push((rc(q.left.max(a), 0, q.right.min(b), sh), Hit::Tab(i)));
            if k.left >= a && k.right <= b { hits.push((k, Hit::TabClose(i))); }
        }
        c.unclip();
        let nx = (a + w * tabs.len() as i32 - self.tab_off.get()).min(b) + p(6);
        let nt = rc(nx, p(8), nx + p(32), p(38));
        if let Some(bg) = back(Hit::NewTab) { c.round(nt, 5, bg); }
        c.center("\u{E710}", nt, f.cap, th.text);
        hits.push((nt, Hit::NewTab));
        let zoomed = unsafe { IsZoomed(self.hwnd) }.as_bool();
        for (i, (g, h)) in [("\u{E921}", Hit::Min), (if zoomed { "\u{E923}" } else { "\u{E922}" }, Hit::Max), ("\u{E8BB}", Hit::Close)].into_iter().enumerate() {
            let x = r.right - p(46) * (3 - i as i32);
            let q = rc(x, 0, x + p(46), sh);
            let red = h == Hit::Close && hot == h;
            if red { c.fill(q, 0xC42B1C) } else if let Some(bg) = back(h) { c.fill(q, bg) }
            c.center(g, q, f.cap, if red { 0xFFFFFF } else { th.text });
            hits.push((q, h));
        }

        // Barre de menus et de mise en forme
        let (y0, y1) = (sh, sh + p(42));
        c.fill(rc(0, y0, r.right, y1), th.bar);
        let mut x = p(8);
        let mut button = |x: &mut i32, w: i32, s: &str, font: Font, h: Hit| {
            let q = rc(*x, y0 + p(5), *x + w, y1 - p(5));
            if let Some(bg) = back(h) { c.round(q, 5, bg); }
            c.center(s, q, font, th.text);
            hits.push((q, h));
            *x += w + p(2);
        };
        if self.settings.get() {
            button(&mut x, p(36), "\u{E72B}", f.icon, Hit::Back);
            c.left(t("Paramètres", "Settings"), rc(x + p(8), y0, r.right, y1), f.bold, th.text);
        } else {
            for (i, s) in [t("Fichier", "File"), t("Modifier", "Edit"), t("Affichage", "View")].iter().enumerate() {
                button(&mut x, c.width(s, f.ui) + p(22), s, f.ui, Hit::Menu(i as u8));
            }
            if app().set.borrow().markdown && r.right > p(620) {
                x += p(10);
                c.fill(rc(x, y0 + p(12), x + 1, y1 - p(12)), th.line);
                x += p(10);
                button(&mut x, p(42), "H₁", f.ui, Hit::Fmt(0));
                for (i, g) in ["\u{E8FD}", "\u{E8DD}", "\u{E8DB}", "\u{EDE0}", "\u{E943}", "\u{E71B}", "\u{E75C}"].iter().enumerate() { button(&mut x, p(36), g, f.icon, Hit::Fmt(i as u8 + 1)); }
            }
            let mut gx = r.right - p(44);
            button(&mut gx, p(36), "\u{E713}", f.icon, Hit::Gear);
            let label = match update::state() {
                update::State::Available(v) => Some(format!("{} {}", t("Mettre à jour vers", "Update to"), v.version)),
                update::State::Downloading(_, n) => Some(format!("{} {n} %", t("Téléchargement", "Downloading"))),
                _ => None,
            };
            if let Some(s) = label {
                let w = c.width(&s, f.small) + p(24);
                let q = rc(r.right - p(52) - w, y0 + p(8), r.right - p(52), y1 - p(8));
                c.round(q, 12, th.accent);
                c.center(&s, q, f.small, th.on_accent);
                hits.push((q, Hit::Update));
            }
        }
        c.fill(rc(0, y1 - 1, r.right, y1), th.line);

        // Corps
        let b = self.body();
        if self.settings.get() {
            c.fill(rc(0, y1, r.right, r.bottom), th.edit);
            c.clip(rc(0, y1, r.right, r.bottom.max(y1)));
            self.draw_settings(c, hits, y1);
            c.unclip();
            return;
        }
        c.fill(b, th.edit);
        if self.find_on.get() { self.draw_find(c, hits, y1, b.top); }
        if self.status_h() > 0 { self.draw_status(c, hits, b.bottom, r); }
    }
    fn draw_find(&self, c: &Canvas, hits: &mut Vec<(RECT, Hit)>, y0: i32, y1: i32) {
        let (th, f) = (app().theme(), self.fonts());
        let p = |v| c.px(v);
        let hot = self.hot.get();
        c.fill(rc(0, y0, client(self.hwnd).right, y1), th.bar);
        c.fill(rc(0, y1 - 1, client(self.hwnd).right, y1), th.line);
        let focus = unsafe { GetFocus() };
        for (row, e) in [(0, self.find_ed.get()), (1, self.repl_ed.get())].into_iter().take(1 + self.repl_on.get() as usize) {
            let q = self.field(row);
            c.round(q, 5, th.field);
            c.outline(q, 5, if focus == e { th.accent } else { th.line });
        }
        let mut btn = |x: i32, row: i32, w: i32, s: &str, font: Font, id: u8, on: bool| {
            let q = rc(x, y0 + p(6 + 40 * row), x + w, y0 + p(40 + 40 * row));
            if on { c.round(q, 5, th.accent) } else if hot == Hit::Find(id) { c.round(q, 5, th.hover) }
            c.center(s, q, font, if on { th.on_accent } else { th.text });
            hits.push((q, Hit::Find(id)));
            x + w + p(4)
        };
        btn(p(10), 0, p(34), if self.repl_on.get() { "\u{E70E}" } else { "\u{E70D}" }, f.cap, 0, false);
        let (mc, ww, wr) = { let s = app().set.borrow(); (s.match_case, s.whole_word, s.wrap_find) };
        let mut x = self.field(0).right + p(8);
        x = btn(x, 0, p(34), "\u{E74B}", f.icon, 1, false);
        x = btn(x, 0, p(34), "\u{E74A}", f.icon, 2, false);
        x = btn(x, 0, p(36), "Aa", f.ui, 3, mc);
        x = btn(x, 0, p(48), t("Mot", "Word"), f.ui, 4, ww);
        x = btn(x, 0, p(34), "\u{E8EE}", f.icon, 5, wr);
        x = btn(x, 0, p(34), "\u{E711}", f.icon, 6, false);
        c.left(&self.note.borrow(), rc(x + p(6), y0 + p(6), client(self.hwnd).right - p(4), y0 + p(40)), f.small, th.accent);
        if self.repl_on.get() {
            let x = self.field(1).right + p(8);
            let (a, b) = (t("Remplacer", "Replace"), t("Tout remplacer", "Replace all"));
            let x = btn(x, 1, c.width(a, f.ui) + p(24), a, f.ui, 7, false);
            btn(x, 1, c.width(b, f.ui) + p(24), b, f.ui, 8, false);
        }
    }
    fn draw_status(&self, c: &Canvas, hits: &mut Vec<(RECT, Hit)>, y: i32, r: RECT) {
        let (th, f) = (app().theme(), self.fonts());
        let p = |v| c.px(v);
        c.fill(rc(0, y, r.right, r.bottom), th.bar);
        c.fill(rc(0, y, r.right, y + 1), th.line);
        let Some(tab) = self.cur() else { return };
        let h = tab.edit.get();
        if h.is_invalid() { return; }
        let (a, b) = ed::sel(h);
        let (l, k) = tab.doc().map_or((1, 1), |d| ed::line_col(&d, a));
        let n = ed::len(h);
        let chars = t("caractère", "character").to_string() + if n > 1 { "s" } else { "" };
        let count = if b > a { format!("{} {} {n} {chars}", b - a, t("sur", "of")) } else { format!("{n} {chars}") };
        let mut item = |x0: i32, x1: i32, s: &str, id: u8| {
            let q = rc(x0, y + p(3), x1, r.bottom - p(2));
            if id > 0 && self.hot.get() == Hit::Status(id) { c.round(q, 4, th.hover); }
            c.left(s, rc(x0 + p(8), y, x1, r.bottom), f.small, th.dim);
            if id > 0 { hits.push((q, Hit::Status(id))); }
        };
        let pos = format!("Ln {l}, Col {k}");
        let x = p(8) + c.width(&pos, f.small).max(p(80)) + p(18);
        item(p(8), x, &pos, 1);
        let right: Vec<(String, u8)> = [
            app().set.borrow().ram.then(|| (format!("RAM {}", ram()), 0)),
            Some((if tab.md_on() { "Markdown".into() } else { t("Texte brut", "Plain text").into() }, 2)),
            Some((format!("{} %", self.zoom.get()), 3)),
            Some((tab.eol.get().name().into(), 4)),
            Some((tab.enc.get().name().into(), 5)),
        ].into_iter().flatten().collect();
        let mut xr = r.right - p(8);
        for (s, id) in right.iter().rev() {
            let w = c.width(s, f.small) + p(20);
            if xr - w < x + p(10) { break; }
            item(xr - w, xr, s, *id);
            xr -= w + p(6);
        }
        if xr - x > p(60) { item(x + p(4), xr, &count, 0); }
    }
    fn draw_settings(&self, c: &Canvas, hits: &mut Vec<(RECT, Hit)>, top: i32) {
        enum K { Head, Toggle(bool), Value(String), Button(&'static str) }
        let (th, f, r) = (app().theme(), self.fonts(), client(self.hwnd));
        let p = |v| c.px(v);
        let rows: Vec<(u8, &str, String, String, K)> = {
            let s = app().set.borrow();
            let up = match update::state() {
                update::State::Idle => format!("Version {}", update::VERSION),
                update::State::Checking => t("Recherche en cours…", "Checking…").into(),
                update::State::UpToDate => format!("{} ({})", t("RustNote est à jour", "RustNote is up to date"), update::VERSION),
                update::State::Available(v) => format!("{} {}", t("Nouvelle version disponible :", "New version available:"), v.version),
                update::State::Downloading(_, n) => format!("{} {n} %", t("Téléchargement", "Downloading")),
                update::State::Ready(_) => t("Installation…", "Installing…").into(),
                update::State::Failed(e) => format!("{} {}", t("Échec :", "Failed:"), e.trim()),
            };
            let avail = matches!(update::state(), update::State::Available(_));
            let theme = [t("Système", "System"), t("Clair", "Light"), t("Sombre", "Dark")][s.theme.clamp(0, 2) as usize];
            let mut font = format!("{} · {} pt", s.font, s.size);
            if s.bold { font += t(" · gras", " · bold"); }
            if s.italic { font += t(" · italique", " · italic"); }
            let h = |s: &str| (0, "", s.to_string(), String::new(), K::Head);
            let v = |id, g, a: &str, b: &str, k| (id, g, a.to_string(), b.to_string(), k);
            vec![
                h(t("Apparence", "Appearance")),
                v(1, "\u{E790}", t("Thème de l'application", "App theme"), "", K::Value(theme.into())),
                v(2, "\u{E8D2}", t("Police", "Font"), &font, K::Button(t("Modifier", "Change"))),
                v(3, "\u{E751}", t("Retour automatique à la ligne", "Word wrap"), "", K::Toggle(s.wrap)),
                v(4, "\u{E8D3}", t("Mise en forme Markdown", "Markdown formatting"), t("Barre d'outils et aperçu en direct", "Toolbar and live preview"), K::Toggle(s.markdown)),
                v(5, "\u{E950}", t("Mémoire utilisée dans la barre d'état", "Memory use in the status bar"), "", K::Toggle(s.ram)),
                h(t("Fichiers", "Files")),
                v(6, "\u{E8A7}", t("Ouverture des fichiers", "Opening files"), "", K::Value(if s.new_window { t("Nouvelle fenêtre", "New window") } else { t("Nouvel onglet", "New tab") }.into())),
                v(7, "\u{E81C}", t("Reprendre la session précédente", "Continue previous session"), t("Les textes non enregistrés sont conservés à la fermeture", "Unsaved text is kept when you close"), K::Toggle(s.restore)),
                v(8, "\u{E823}", t("Fichiers récents", "Recent files"), "", K::Toggle(s.recent_on)),
                h(t("Orthographe", "Spelling")),
                v(9, "\u{F87B}", t("Vérification orthographique", "Spell check"), t("Clic droit sur un mot souligné pour les suggestions", "Right-click an underlined word for suggestions"), K::Toggle(s.spell)),
                h(t("Mises à jour", "Updates")),
                v(10, "\u{E895}", t("Rechercher automatiquement", "Check automatically"), t("Une fois par jour, sur GitHub", "Once a day, on GitHub"), K::Toggle(s.auto_update)),
                v(11, "\u{E896}", t("Mise à jour de RustNote", "RustNote update"), &up, K::Button(if avail { t("Installer", "Install") } else { t("Rechercher", "Check now") })),
                h(t("À propos", "About")),
                v(12, "\u{E943}", &format!("RustNote {}", update::VERSION), t("Logiciel libre écrit en Rust, licence MIT", "Free software written in Rust, MIT license"), K::Button("GitHub")),
            ]
        };
        let w = (r.right - p(48)).min(p(760));
        let x = (r.right - w) / 2;
        let mut y = top + p(12) - self.set_off.get();
        for (id, g, a, b, k) in rows {
            if let K::Head = k {
                c.left(&a, rc(x, y + p(10), x + w, y + p(38)), f.bold, th.text);
                y += p(42);
                continue;
            }
            let q = rc(x, y, x + w, y + p(60));
            c.round(q, 7, if self.hot.get() == Hit::Set(id) { th.hover } else { th.bar });
            c.outline(q, 7, th.line);
            c.center(g, rc(x + p(8), y, x + p(48), q.bottom), f.icon, th.accent);
            let tx = x + p(58);
            let edge = q.right - p(190);
            if b.is_empty() { c.left(&a, rc(tx, y, edge, q.bottom), f.ui, th.text); } else {
                c.left(&a, rc(tx, y + p(9), edge, y + p(31)), f.ui, th.text);
                c.left(&b, rc(tx, y + p(31), edge, y + p(51)), f.small, th.dim);
            }
            match k {
                K::Toggle(on) => {
                    let s = rc(q.right - p(58), y + p(20), q.right - p(18), y + p(40));
                    if on { c.round(s, 10, th.accent) } else { c.outline(s, 10, th.dim) }
                    let kx = if on { s.right - p(16) } else { s.left + p(4) };
                    c.round(rc(kx, s.top + p(4), kx + p(13), s.top + p(17)), 7, if on { th.on_accent } else { th.dim });
                }
                K::Value(s) => {
                    c.right(&s, rc(edge, y, q.right - p(42), q.bottom), f.ui, th.text);
                    c.center("\u{E70D}", rc(q.right - p(38), y, q.right - p(14), q.bottom), f.cap, th.dim);
                }
                K::Button(s) => {
                    let bw = c.width(s, f.ui) + p(28);
                    let s_ = rc(q.right - p(16) - bw, y + p(14), q.right - p(16), y + p(46));
                    c.round(s_, 5, th.press);
                    c.center(s, s_, f.ui, th.text);
                }
                K::Head => {}
            }
            hits.push((rc(q.left, q.top.max(top), q.right, q.bottom.max(top)), Hit::Set(id)));
            y += p(66);
        }
        self.set_max.set((y + self.set_off.get() + p(20) - r.bottom).max(0));
    }

    // ───── Menus et commandes ─────

    fn popup(&self, items: Vec<Item>, x: i32, y: i32) -> u32 {
        match self.popup_ex(&items, x, y, false, None) { Out::Cmd(c) => c, _ => 0 }
    }
    fn popup_ex(&self, items: &[Item], x: i32, y: i32, keys: bool, bar: Option<u8>) -> Out {
        let mut p = POINT { x, y };
        unsafe { let _ = ClientToScreen(self.hwnd, &mut p); }
        if ed::screen_reader() { return Out::Cmd(self.native(items, p)); }
        let under = |mut q: POINT| {
            unsafe { let _ = ScreenToClient(self.hwnd, &mut q); }
            match self.hit(q.x, q.y) { Hit::Menu(i) => Some(i), _ => None }
        };
        let r = menu::track(self.hwnd, items, p.x, p.y, self.dpi.get(), keys, bar.map(|i| (i, &under as &dyn Fn(POINT) -> Option<u8>)));
        self.hot.set(Hit::None);
        self.redraw();
        r
    }
    /// Menu standard de Windows : les lecteurs d'écran savent le lire.
    fn native(&self, items: &[Item], p: POINT) -> u32 {
        unsafe fn build(items: &[Item]) -> HMENU {
            let m = CreatePopupMenu().unwrap_or_default();
            for i in items {
                let _ = match i {
                    Item::Sep => AppendMenuW(m, MF_SEPARATOR, 0, None),
                    Item::Cmd(id, s, c, e) => AppendMenuW(m, MF_STRING | if *c { MF_CHECKED } else { MF_UNCHECKED } | if *e { MF_ENABLED } else { MF_GRAYED }, *id as usize, pw(&wide(&s.replace('&', "&&")))),
                    Item::Sub(s, v) => AppendMenuW(m, MF_POPUP | if v.is_empty() { MF_GRAYED } else { MF_ENABLED }, build(v).0 as usize, pw(&wide(s))),
                };
            }
            m
        }
        unsafe {
            let m = build(items);
            let r = TrackPopupMenuEx(m, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, p.x, p.y, self.hwnd, None).0 as u32;
            let _ = DestroyMenu(m);
            self.hot.set(Hit::None);
            self.redraw();
            r
        }
    }
    fn below(&self, h: Hit) -> (i32, i32) { self.hits.borrow().iter().find(|x| x.1 == h).map_or((0, self.strip_h()), |x| (x.0.left, x.0.bottom + 2)) }
    /// Menus de la barre : on passe de l'un à l'autre à la souris ou aux flèches.
    fn menu(&self, mut i: u8, mut keys: bool) {
        loop {
            let items = self.bar_items(i);
            let (x, y) = self.below(Hit::Menu(i));
            self.open.set(Hit::Menu(i));
            self.redraw();
            unsafe { let _ = UpdateWindow(self.hwnd); }
            let r = self.popup_ex(&items, x, y, keys, Some(i));
            self.open.set(Hit::None);
            match r {
                Out::Bar(j) => { i = j; keys = false; }
                Out::Step(d) => { i = (i as i8 + d).rem_euclid(3) as u8; keys = true; }
                Out::Cmd(c) => return self.exec(c),
                Out::None => return,
            }
        }
    }
    fn bar_items(&self, i: u8) -> Vec<Item> {
        let (sel, undo, redo, has_path) = self.cur().map_or((false, false, false, false), |t| {
            let h = t.edit.get();
            let (a, b) = ed::sel(h);
            let p = t.path.borrow().is_some();
            (b > a, sm(h, EM_CANUNDO, 0, 0) != 0, sm(h, EM_CANREDO, 0, 0) != 0, p)
        });
        match i {
            0 => {
                let recent = { let s = app().set.borrow(); if s.recent_on { s.recent.clone() } else { vec![] } };
                let mut r: Vec<Item> = recent.iter().enumerate().map(|(i, p)| it(cmd::RECENT + i as u32, &p.display().to_string())).collect();
                if !r.is_empty() { r.push(Item::Sep); r.push(it(cmd::CLEAR_RECENT, t("Effacer la liste", "Clear list"))); }
                vec![it(cmd::NEW, t("Nouvel onglet\tCtrl+N", "New tab\tCtrl+N")), it(cmd::NEW_WIN, t("Nouvelle fenêtre\tCtrl+Maj+N", "New window\tCtrl+Shift+N")), it(cmd::OPEN, t("Ouvrir\tCtrl+O", "Open\tCtrl+O")),
                    Item::Sub(t("Récent", "Recent").into(), r), en(cmd::REOPEN, t("Rouvrir l'onglet fermé\tCtrl+Maj+T", "Reopen closed tab\tCtrl+Shift+T"), !app().closed.borrow().is_empty()), Item::Sep,
                    it(cmd::SAVE, t("Enregistrer\tCtrl+S", "Save\tCtrl+S")), it(cmd::SAVE_AS, t("Enregistrer sous\tCtrl+Maj+S", "Save as\tCtrl+Shift+S")), it(cmd::SAVE_ALL, t("Enregistrer tout\tCtrl+Alt+S", "Save all\tCtrl+Alt+S")), Item::Sep,
                    en(cmd::FOLDER, t("Ouvrir l'emplacement du fichier", "Open file location"), has_path), it(cmd::PAGE, t("Mise en page", "Page setup")), it(cmd::PRINT, t("Imprimer\tCtrl+P", "Print\tCtrl+P")), Item::Sep,
                    it(cmd::CLOSE_TAB, t("Fermer l'onglet\tCtrl+W", "Close tab\tCtrl+W")), it(cmd::CLOSE_WIN, t("Fermer la fenêtre\tCtrl+Maj+W", "Close window\tCtrl+Shift+W")), it(cmd::EXIT, t("Quitter", "Exit"))]
            }
            1 => vec![en(cmd::UNDO, t("Annuler\tCtrl+Z", "Undo\tCtrl+Z"), undo), en(cmd::REDO, t("Rétablir\tCtrl+Y", "Redo\tCtrl+Y"), redo), Item::Sep,
                en(cmd::CUT, t("Couper\tCtrl+X", "Cut\tCtrl+X"), sel), en(cmd::COPY, t("Copier\tCtrl+C", "Copy\tCtrl+C"), sel), it(cmd::PASTE, t("Coller\tCtrl+V", "Paste\tCtrl+V")), en(cmd::DELETE, t("Supprimer\tSuppr", "Delete\tDel"), sel), Item::Sep,
                en(cmd::BING, t("Rechercher avec Bing\tCtrl+E", "Search with Bing\tCtrl+E"), sel), Item::Sep,
                it(cmd::FIND, t("Rechercher\tCtrl+F", "Find\tCtrl+F")), it(cmd::NEXT, t("Rechercher suivant\tF3", "Find next\tF3")), it(cmd::PREV, t("Rechercher précédent\tMaj+F3", "Find previous\tShift+F3")),
                it(cmd::REPLACE, t("Remplacer\tCtrl+H", "Replace\tCtrl+H")), it(cmd::GOTO, t("Atteindre\tCtrl+G", "Go to\tCtrl+G")), Item::Sep,
                it(cmd::ALL, t("Sélectionner tout\tCtrl+A", "Select all\tCtrl+A")), it(cmd::DATE, t("Heure/Date\tF5", "Time/Date\tF5")), Item::Sep, it(cmd::FONT, t("Police", "Font"))],
            _ => {
                let (wrap, status, mdset) = { let s = app().set.borrow(); (s.wrap, s.status, s.markdown) };
                vec![Item::Sub("Zoom".into(), vec![it(cmd::ZOOM_IN, t("Zoom avant\tCtrl+Plus", "Zoom in\tCtrl+Plus")), it(cmd::ZOOM_OUT, t("Zoom arrière\tCtrl+Moins", "Zoom out\tCtrl+Minus")), it(cmd::ZOOM_0, t("Zoom par défaut\tCtrl+0", "Default zoom\tCtrl+0"))]),
                    ck(cmd::STATUS, t("Barre d'état", "Status bar"), status), ck(cmd::WRAP, t("Retour automatique à la ligne", "Word wrap"), wrap),
                    Item::Cmd(cmd::MARKDOWN, t("Affichage Markdown", "Markdown view").into(), self.cur().is_some_and(|t| t.md_on()), mdset)]
            }
        }
    }
    /// Clic droit dans un champ de recherche.
    fn field_menu(&self, h: HWND, screen: POINT) {
        let mut p = screen;
        unsafe { let _ = SetFocus(Some(h)); let _ = ScreenToClient(self.hwnd, &mut p); }
        let (a, b) = ed::sel(h);
        let r = self.popup(vec![en(cmd::UNDO, t("Annuler", "Undo"), sm(h, EM_CANUNDO, 0, 0) != 0), Item::Sep, en(cmd::CUT, t("Couper", "Cut"), b > a), en(cmd::COPY, t("Copier", "Copy"), b > a), it(cmd::PASTE, t("Coller", "Paste")),
            Item::Sep, it(cmd::ALL, t("Sélectionner tout", "Select all"))], p.x, p.y);
        match r {
            cmd::UNDO => { sm(h, EM_UNDO, 0, 0); }
            cmd::CUT => { sm(h, WM_CUT, 0, 0); }
            cmd::COPY => { sm(h, WM_COPY, 0, 0); }
            cmd::PASTE => ed::paste(h),
            cmd::ALL => { sm(h, EM_SETSEL, 0, -1); }
            _ => {}
        }
    }
    fn context(&self, screen: Option<(i32, i32)>) {
        let Some(tab) = self.cur() else { return };
        let h = tab.edit.get();
        let mut items = vec![];
        let mut fix = None;
        let mut pt = POINT::default();
        unsafe {
            match screen {
                Some((x, y)) => { pt = POINT { x, y }; let _ = ScreenToClient(self.hwnd, &mut pt); }
                None => { let _ = GetCaretPos(&mut pt); pt.x += self.px(14); pt.y += self.body().top + self.px(26); }
            }
        }
        if app().set.borrow().spell {
            let mut q = pt;
            unsafe { MapWindowPoints(Some(self.hwnd), Some(h), std::slice::from_mut(&mut q)); }
            let cp = if screen.is_some() { let pl = POINTL { x: q.x, y: q.y }; sm(h, EM_CHARFROMPOS, 0, &pl as *const _ as isize) as i32 } else { ed::sel(h).0 };
            let from = (cp - 60).max(0);
            let around = ed::range(h, from, (cp + 60).min(ed::len(h) as i32));
            let at = (cp - from) as usize;
            let word = |c: &u16| char::from_u32(*c as u32).is_some_and(|c| c.is_alphabetic() || c == '\'' || c == '’');
            if at <= around.len() {
                let a = around[..at].iter().rposition(|c| !word(c)).map_or(0, |i| i + 1);
                let b = around[at..].iter().position(|c| !word(c)).map_or(around.len(), |i| at + i);
                if b > a + 1 {
                    let s = spell::suggestions(&String::from_utf16_lossy(&around[a..b]));
                    for (i, w) in s.iter().enumerate() { items.push(it(cmd::SUGGEST + i as u32, w)); }
                    if !s.is_empty() { items.push(Item::Sep); fix = Some((from + a as i32, from + b as i32, s)); }
                }
            }
        }
        let (a, b) = ed::sel(h);
        let s = b > a;
        items.extend([en(cmd::UNDO, t("Annuler", "Undo"), sm(h, EM_CANUNDO, 0, 0) != 0), Item::Sep, en(cmd::CUT, t("Couper", "Cut"), s), en(cmd::COPY, t("Copier", "Copy"), s), it(cmd::PASTE, t("Coller", "Paste")), en(cmd::DELETE, t("Supprimer", "Delete"), s),
            Item::Sep, it(cmd::ALL, t("Sélectionner tout", "Select all")), en(cmd::BING, t("Rechercher avec Bing", "Search with Bing"), s)]);
        let r = self.popup(items, pt.x, pt.y);
        match (fix, tab.doc()) {
            (Some((a, b, s)), Some(d)) if r >= cmd::SUGGEST && ((r - cmd::SUGGEST) as usize) < s.len() => {
                let v: Vec<u16> = s[(r - cmd::SUGGEST) as usize].encode_utf16().collect();
                ed::replace(h, &d, a, b, &v);
            }
            _ => self.exec(r),
        }
    }
    fn tab_menu(&self, i: usize, x: i32, y: i32) {
        let Some(tab) = self.tab(i) else { return };
        let (n, p) = (self.count(), tab.path.borrow().clone());
        let r = self.popup(vec![it(cmd::CLOSE_TAB, t("Fermer l'onglet", "Close tab")), en(cmd::CLOSE_OTHERS, t("Fermer les autres onglets", "Close other tabs"), n > 1), en(cmd::CLOSE_RIGHT, t("Fermer les onglets à droite", "Close tabs to the right"), i + 1 < n), Item::Sep,
            en(cmd::DETACH, t("Déplacer vers une nouvelle fenêtre", "Move to new window"), n > 1), en(cmd::COPY_PATH, t("Copier le chemin", "Copy path"), p.is_some()), en(cmd::FOLDER, t("Ouvrir l'emplacement du fichier", "Open file location"), p.is_some())], x, y);
        match r {
            cmd::CLOSE_TAB => { self.close_tab(i); }
            cmd::CLOSE_RIGHT => while self.count() > i + 1 { if !self.close_tab(self.count() - 1) { break; } },
            cmd::CLOSE_OTHERS => {
                while self.count() > i + 1 { if !self.close_tab(self.count() - 1) { return; } }
                while self.count() > 1 { if !self.close_tab(0) { return; } }
            }
            cmd::DETACH => self.detach(i, None, None),
            cmd::COPY_PATH => if let Some(p) = p { ed::set_clipboard(self.hwnd, &p.display().to_string().encode_utf16().collect::<Vec<_>>()); },
            cmd::FOLDER => if let Some(p) = p { reveal(&p); },
            _ => {}
        }
    }
    fn settings_changed(&self) {
        app().save_settings();
        for w in app().all() { w.retheme(); w.layout(); }
    }
    fn exec(&self, id: u32) {
        let Some(tab) = self.cur() else { return };
        let h = tab.edit.get();
        match id {
            cmd::NEW => self.new_tab(),
            cmd::NEW_WIN => new_window(),
            cmd::OPEN => {
                let (v, e) = dialogs::open_files(self.hwnd);
                for p in v { self.open_user(&p, e); }
            }
            cmd::SAVE => { self.save(&tab, false); }
            cmd::SAVE_AS => { self.save(&tab, true); }
            cmd::SAVE_ALL => for w in app().all() { for t in w.all_tabs() { if t.dirty.get() && !w.save(&t, false) { return; } } },
            cmd::PAGE => dialogs::page_setup(self.hwnd),
            cmd::PRINT => if let Err(e) = dialogs::print(self.hwnd, h, &tab.name()) { dialogs::error(self.hwnd, t("Impression impossible", "Couldn't print"), &e); },
            cmd::CLOSE_TAB => { self.close_tab(self.active.get()); }
            cmd::CLOSE_WIN => self.close(),
            cmd::EXIT => {
                let ws = app().all();
                if app().set.borrow().restore && app().save_session() { quit(); } else { for w in ws { w.close(); } }
            }
            cmd::REOPEN => { let p = app().closed.borrow_mut().pop(); if let Some(p) = p { self.open_path(&p, None); } }
            cmd::FOLDER => { let p = tab.path.borrow().clone(); if let Some(p) = p { reveal(&p); } }
            cmd::UNDO => { sm(h, EM_UNDO, 0, 0); }
            cmd::REDO => { sm(h, EM_REDO, 0, 0); }
            cmd::CUT => ed::copy(h, true),
            cmd::COPY => ed::copy(h, false),
            cmd::PASTE => ed::paste(h),
            cmd::DELETE => { sm(h, windows::Win32::UI::Controls::EM_REPLACESEL, 1, [0u16].as_ptr() as isize); }
            cmd::ALL => { let c = CHARRANGE { cpMin: 0, cpMax: -1 }; sm(h, EM_EXSETSEL, 0, &c as *const _ as isize); }
            cmd::BING => {
                let (a, b) = ed::sel(h);
                if b > a {
                    let q: String = String::from_utf16_lossy(&ed::range(h, a, b.min(a + 500))).bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
                    open(&format!("https://www.bing.com/search?q={q}"), None);
                }
            }
            cmd::FIND | cmd::REPLACE => {
                if self.settings.get() { return; }
                self.find_on.set(true);
                self.repl_on.set(id == cmd::REPLACE);
                self.note.borrow_mut().clear();
                let (a, b) = ed::sel(h);
                if b > a && b - a < 200 {
                    let s = String::from_utf16_lossy(&ed::range(h, a, b));
                    if !s.contains('\r') { unsafe { let _ = SetWindowTextW(self.find_ed.get(), pw(&wide(&s))); } }
                }
                self.layout();
                sm(self.find_ed.get(), EM_SETSEL, 0, -1);
                unsafe { let _ = SetFocus(Some(self.find_ed.get())); }
            }
            cmd::NEXT | cmd::PREV => {
                if unsafe { GetWindowTextLengthW(self.find_ed.get()) } == 0 { return self.exec(cmd::FIND); }
                self.find(id == cmd::NEXT, false);
            }
            cmd::GOTO => {
                let Some(d) = tab.doc() else { return };
                let l = ed::line_col(&d, ed::sel(h).0).0;
                let (r, s) = dialogs::ask(self.hwnd, t("Atteindre la ligne", "Go to line"), "", &[t("Atteindre", "Go to"), t("Annuler", "Cancel")], Some(&l.to_string()));
                if r == Some(0) {
                    let last = ed::line_col(&d, ed::len(h) as i32).0;
                    let n = s.parse::<i32>().unwrap_or(if s.is_empty() { 1 } else { last }).clamp(1, last);
                    unsafe {
                        if let Ok(r) = d.Range(0, 0) {
                            let _ = r.SetIndex(tomParagraph.0, n, 0);
                            let a = r.GetStart().unwrap_or(0);
                            ed::select(h, a, a);
                        }
                    }
                }
                self.focus();
            }
            cmd::DATE => {
                use windows::Win32::Globalization::*;
                let (mut a, mut b) = ([0u16; 80], [0u16; 80]);
                unsafe {
                    let x = GetTimeFormatEx(None, TIME_NOSECONDS, None, None, Some(&mut a)).max(1) as usize - 1;
                    let y = GetDateFormatEx(None, DATE_SHORTDATE, None, None, Some(&mut b), None).max(1) as usize - 1;
                    let mut v = [&a[..x], &[32], &b[..y]].concat();
                    v.push(0);
                    sm(h, windows::Win32::UI::Controls::EM_REPLACESEL, 1, v.as_ptr() as isize);
                }
            }
            cmd::FONT => if dialogs::choose_font(self.hwnd) { self.settings_changed(); },
            cmd::ZOOM_IN => self.set_zoom(self.zoom.get() + 10),
            cmd::ZOOM_OUT => self.set_zoom(self.zoom.get() - 10),
            cmd::ZOOM_0 => self.set_zoom(100),
            cmd::STATUS => { { let mut s = app().set.borrow_mut(); s.status = !s.status; } app().save_settings(); for w in app().all() { w.layout(); } }
            cmd::WRAP => { { let mut s = app().set.borrow_mut(); s.wrap = !s.wrap; } self.settings_changed(); }
            cmd::MARKDOWN => { tab.md.on.set(!tab.md.on.get()); self.look(&tab); self.touch(); self.redraw(); }
            cmd::CLEAR_RECENT => { app().set.borrow_mut().recent.clear(); app().save_settings(); }
            cmd::SETTINGS => { self.settings.set(true); self.set_off.set(0); self.layout(); unsafe { let _ = SetFocus(Some(self.hwnd)); } }
            cmd::BOLD => self.wrap_sel(&tab, "**"),
            cmd::ITALIC => self.wrap_sel(&tab, "*"),
            cmd::STRIKE => self.wrap_sel(&tab, "~~"),
            cmd::CODE => self.wrap_sel(&tab, "`"),
            cmd::LINK => {
                let (a, b) = ed::sel(h);
                let mut v: Vec<u16> = "[".encode_utf16().collect();
                v.extend(ed::range(h, a, b));
                v.extend("](https://)".encode_utf16());
                self.edit_md(&tab, a, b, &v);
                let e = a + v.len() as i32;
                if b > a { ed::select(h, e - 9, e - 1) } else { ed::select(h, a + 1, a + 1) }
            }
            cmd::BULLETS => self.prefix(&tab, |_| "- ".into()),
            cmd::NUMBERS => self.prefix(&tab, |i| format!("{}. ", i + 1)),
            cmd::QUOTE => self.prefix(&tab, |_| "> ".into()),
            cmd::CLEAR_FMT => {
                let (a, b) = ed::sel(h);
                let v: Vec<u16> = String::from_utf16_lossy(&ed::range(h, a, b)).replace("**", "").replace("~~", "").replace(['*', '`'], "").encode_utf16().collect();
                if b > a { self.edit_md(&tab, a, b, &v); ed::select(h, a, a + v.len() as i32); }
            }
            _ if (cmd::HEAD..=cmd::HEAD + 6).contains(&id) => { let n = (id - cmd::HEAD) as usize; self.prefix(&tab, |_| if n == 0 { String::new() } else { "#".repeat(n) + " " }); }
            _ if (cmd::RECENT..cmd::RECENT + 10).contains(&id) => { let p = app().set.borrow().recent.get((id - cmd::RECENT) as usize).cloned(); if let Some(p) = p { self.open_user(&p, None); } }
            _ if (cmd::EOL..cmd::EOL + 3).contains(&id) => { let e = Eol::from_index((id - cmd::EOL) as usize); if tab.eol.replace(e) != e { self.force_dirty(&tab); } }
            _ if (cmd::ENC..cmd::ENC + 5).contains(&id) => { let e = Enc::from_index((id - cmd::ENC) as usize); if tab.enc.replace(e) != e { self.force_dirty(&tab); } }
            _ if (cmd::REOPEN_ENC..cmd::REOPEN_ENC + 5).contains(&id) => if self.confirm(self.active.get()) { self.reload(&tab, Some(Enc::from_index((id - cmd::REOPEN_ENC) as usize))); },
            _ if id > cmd::ZOOM => self.set_zoom((id - cmd::ZOOM) as i32),
            _ => {}
        }
    }
    fn force_dirty(&self, t: &Tab) {
        if t.path.borrow().is_some() { t.forced.set(true); t.dirty.set(true); t.unsaved.set(true); }
        self.touch();
        self.retitle();
    }
    fn set_zoom(&self, z: i32) { self.zoom.set(z.clamp(10, 500)); self.apply_zoom(); self.redraw_status(); }
    fn apply_zoom(&self) { if let Some(t) = self.cur() { let z = self.zoom.get(); sm(t.edit.get(), EM_SETZOOM, if z == 100 { 0 } else { z as usize }, if z == 100 { 0 } else { 100 }); } }

    // ───── Markdown ─────

    fn edit_md(&self, t: &Tab, a: i32, b: i32, v: &[u16]) {
        if !t.md.on.replace(true) { self.redraw(); }
        if let Some(d) = t.doc() { ed::replace(t.edit.get(), &d, a, b, v); }
    }
    /// Ajoute ou retire un marqueur autour de la sélection.
    fn wrap_sel(&self, t: &Tab, mark: &str) {
        let h = t.edit.get();
        let m: Vec<u16> = mark.encode_utf16().collect();
        let n = m.len() as i32;
        let (a, mut b) = ed::sel(h);
        let mut s = ed::range(h, a, b);
        while s.last().is_some_and(|c| *c == 13 || *c == 32) { s.pop(); b -= 1; }
        let around = a >= n && ed::range(h, a - n, a) == m && ed::range(h, b, b + n) == m
            && !(n == 1 && mark == "*" && ed::range(h, a - 2, a) == [42, 42] && ed::range(h, (a - 3).max(0), a) != [42, 42, 42]);
        if around { self.edit_md(t, a - n, b + n, &s); ed::select(h, a - n, b - n); } else {
            let v = [&m[..], &s, &m].concat();
            self.edit_md(t, a, b, &v);
            ed::select(h, a + n, b + n);
        }
    }
    /// Applique un préfixe à chaque ligne sélectionnée, ou le retire s'il est déjà partout.
    fn prefix(&self, t: &Tab, f: impl Fn(usize) -> String) {
        let (h, Some(d)) = (t.edit.get(), t.doc()) else { return };
        let (a, b) = ed::sel(h);
        let start = a - (ed::line_col(&d, a).1 - 1);
        let len = ed::len(h) as i32;
        let tail = ed::range(h, b, (b + 20_000).min(len));
        let end = if b > a && ed::range(h, b - 1, b) == [13] { b - 1 } else { b + tail.iter().position(|c| *c == 13).unwrap_or(tail.len()) as i32 };
        let src = String::from_utf16_lossy(&ed::range(h, start, end));
        let strip = |l: &str| -> String {
            let x = l.trim_start_matches('#');
            if x.len() < l.len() && x.starts_with(' ') { return x[1..].into(); }
            for p in ["- ", "* ", "> "] { if let Some(r) = l.strip_prefix(p) { return r.into(); } }
            let n = l.bytes().take_while(u8::is_ascii_digit).count();
            if n > 0 && l[n..].starts_with(". ") { return l[n + 2..].into(); }
            l.into()
        };
        let lines: Vec<&str> = src.split('\r').collect();
        let all = lines.iter().enumerate().all(|(i, l)| { let p = f(i); !p.is_empty() && l.starts_with(&p) });
        let out: Vec<String> = lines.iter().enumerate().map(|(i, l)| if all { strip(l) } else { f(i) + &strip(l) }).collect();
        let v: Vec<u16> = out.join("\r").encode_utf16().collect();
        self.edit_md(t, start, end, &v);
        let e = start + v.len() as i32;
        if b > a { ed::select(h, start, e) } else { ed::select(h, e, e) }
    }
    fn fmt(&self, i: u8) {
        let (x, y) = self.below(Hit::Fmt(i));
        let r = match i {
            0 => {
                let mut v = vec![it(cmd::HEAD, t("Corps de texte", "Body"))];
                v.extend((1..=6).map(|n| it(cmd::HEAD + n, &format!("{} {n}", t("Titre", "Heading")))));
                self.popup(v, x, y)
            }
            1 => self.popup(vec![it(cmd::BULLETS, t("Liste à puces", "Bulleted list")), it(cmd::NUMBERS, t("Liste numérotée", "Numbered list")), it(cmd::QUOTE, t("Citation", "Quote"))], x, y),
            _ => [cmd::BOLD, cmd::ITALIC, cmd::STRIKE, cmd::CODE, cmd::LINK, cmd::CLEAR_FMT][i as usize - 2],
        };
        self.exec(r);
        self.focus();
    }

    // ───── Recherche ─────

    fn find(&self, fwd: bool, typing: bool) -> bool {
        let Some(tab) = self.cur() else { return false };
        let pat = wide(&window_text(self.find_ed.get()));
        let h = tab.edit.get();
        self.note.borrow_mut().clear();
        let (case, word, wrap) = { let s = app().set.borrow(); (s.match_case, s.whole_word, s.wrap_find) };
        let (a, b) = ed::sel(h);
        let r = if pat.len() < 2 { None } else if fwd {
            ed::find(h, &pat, if typing { a } else { b }, -1, case, word).or_else(|| if wrap { ed::find(h, &pat, 0, -1, case, word) } else { None })
        } else {
            let up = |from: i32| if from > 0 { ed::find(h, &pat, from, 0, case, word) } else { None };
            up(a).or_else(|| if wrap { up(ed::len(h) as i32) } else { None })
        };
        if let Some((x, y)) = r { ed::select(h, x, y); }
        else if pat.len() > 1 { *self.note.borrow_mut() = t("Introuvable", "Not found").into(); }
        self.redraw();
        r.is_some()
    }
    fn replace_one(&self) {
        let Some(tab) = self.cur() else { return };
        let (h, Some(d)) = (tab.edit.get(), tab.doc()) else { return };
        let pat = wide(&window_text(self.find_ed.get()));
        let (case, word) = { let s = app().set.borrow(); (s.match_case, s.whole_word) };
        let (a, b) = ed::sel(h);
        if b > a && ed::find(h, &pat, a, b, case, word) == Some((a, b)) {
            let v: Vec<u16> = window_text(self.repl_ed.get()).encode_utf16().collect();
            ed::replace(h, &d, a, b, &v);
            let e = a + v.len() as i32;
            ed::select(h, e, e);
        }
        self.find(true, false);
    }
    /// Reconstruit la zone touchée d'un bloc : une seule étape d'annulation, même pour des milliers d'occurrences.
    fn replace_all(&self) {
        let Some(tab) = self.cur() else { return };
        let (h, Some(d)) = (tab.edit.get(), tab.doc()) else { return };
        let pat = wide(&window_text(self.find_ed.get()));
        if pat.len() < 2 { return; }
        let v: Vec<u16> = window_text(self.repl_ed.get()).encode_utf16().collect();
        let (case, word) = { let s = app().set.borrow(); (s.match_case, s.whole_word) };
        let (mut at, mut m) = (0, vec![]);
        while let Some((a, b)) = ed::find(h, &pat, at, -1, case, word) { m.push((a, b)); at = b; }
        if let (Some(&(first, _)), Some(&(_, last))) = (m.first(), m.last()) {
            let src = ed::range(h, first, last);
            let (mut out, mut pos) = (Vec::with_capacity(src.len()), first);
            for (a, b) in &m {
                out.extend_from_slice(&src[(pos - first) as usize..(a - first) as usize]);
                out.extend_from_slice(&v);
                pos = *b;
            }
            ed::replace(h, &d, first, last, &out);
        }
        *self.note.borrow_mut() = format!("{} {}", m.len(), if m.len() > 1 { t("remplacements", "replaced") } else { t("remplacement", "replaced") });
        self.redraw();
    }
    fn find_btn(&self, i: u8) {
        let toggle = |f: fn(&mut Settings) -> &mut bool| { { let mut s = app().set.borrow_mut(); let b = f(&mut s); *b = !*b; } app().save_settings(); self.redraw(); };
        match i {
            0 => { self.repl_on.set(!self.repl_on.get()); self.layout(); }
            1 | 2 => { self.find(i == 1, false); }
            3 => toggle(|s| &mut s.match_case),
            4 => toggle(|s| &mut s.whole_word),
            5 => toggle(|s| &mut s.wrap_find),
            6 => { self.find_on.set(false); self.layout(); self.focus(); }
            7 => self.replace_one(),
            _ => self.replace_all(),
        }
    }

    // ───── Réglages et mises à jour ─────

    fn set_btn(&self, i: u8) {
        let mut pt = POINT::default();
        unsafe { let _ = GetCursorPos(&mut pt); let _ = ScreenToClient(self.hwnd, &mut pt); }
        let toggle = |f: fn(&mut Settings) -> &mut bool| { { let mut s = app().set.borrow_mut(); let b = f(&mut s); *b = !*b; } self.settings_changed(); };
        match i {
            1 => {
                let k = app().set.borrow().theme;
                let r = self.popup(vec![ck(1, t("Système", "System"), k == 0), ck(2, t("Clair", "Light"), k == 1), ck(3, t("Sombre", "Dark"), k == 2)], pt.x, pt.y);
                if r > 0 { app().set.borrow_mut().theme = r as i32 - 1; app().refresh_dark(); self.settings_changed(); }
            }
            2 => self.exec(cmd::FONT),
            3 => toggle(|s| &mut s.wrap),
            4 => toggle(|s| &mut s.markdown),
            5 => toggle(|s| &mut s.ram),
            6 => {
                let k = app().set.borrow().new_window;
                let r = self.popup(vec![ck(1, t("Nouvel onglet", "New tab"), !k), ck(2, t("Nouvelle fenêtre", "New window"), k)], pt.x, pt.y);
                if r > 0 { app().set.borrow_mut().new_window = r == 2; self.settings_changed(); }
            }
            7 => toggle(|s| &mut s.restore),
            8 => toggle(|s| &mut s.recent_on),
            9 => toggle(|s| &mut s.spell),
            10 => toggle(|s| &mut s.auto_update),
            11 => if let update::State::Available(_) = update::state() { self.update() } else { update::check_async(self.hwnd); self.redraw(); },
            _ => open(&format!("https://github.com/{}", update::REPO), None),
        }
    }
    fn update(&self) { if let update::State::Available(r) = update::state() { update::download_async(self.hwnd, r); self.redraw(); } }
    fn on_update(&self) {
        if let update::State::Ready(p) = update::state() {
            // La session complète (textes non enregistrés compris) est écrite avant de fermer.
            let e = if !app().save_session() { Some(t("la session n'a pas pu être enregistrée", "the session couldn't be saved").to_string()) }
                else { std::process::Command::new(&p).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/RELAUNCH=1"]).spawn().err().map(|e| e.to_string()) };
            match e { None => return quit(), Some(e) => update::set_state(update::State::Failed(e)) }
        }
        for w in app().all() { w.redraw(); }
    }

    // ───── Événements ─────

    fn click(&self, h: Hit) {
        match h {
            Hit::NewTab => self.new_tab(),
            Hit::TabClose(i) => { self.close_tab(i); }
            Hit::Min => unsafe { let _ = ShowWindow(self.hwnd, SW_MINIMIZE); },
            Hit::Max => unsafe { let _ = ShowWindow(self.hwnd, if IsZoomed(self.hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE }); },
            Hit::Close => self.close(),
            Hit::Fmt(i) => self.fmt(i),
            Hit::Gear => self.exec(cmd::SETTINGS),
            Hit::Back => { self.settings.set(false); self.layout(); self.focus(); }
            Hit::Set(i) => self.set_btn(i),
            Hit::Find(i) => self.find_btn(i),
            Hit::Update => self.update(),
            Hit::Status(i) => self.status_menu(i),
            _ => {}
        }
    }
    fn status_menu(&self, i: u8) {
        let Some(tab) = self.cur() else { return };
        let (x, _) = self.below(Hit::Status(i));
        let y = client(self.hwnd).bottom - self.px(30);
        let r = match i {
            1 => cmd::GOTO,
            2 => cmd::MARKDOWN,
            3 => self.popup([50, 75, 100, 125, 150, 200, 300].iter().map(|z| ck(cmd::ZOOM + z, &format!("{z} %"), self.zoom.get() == *z as i32)).collect(), x, y),
            4 => self.popup(Eol::ALL.iter().enumerate().map(|(i, e)| ck(cmd::EOL + i as u32, e.name(), *e == tab.eol.get())).collect(), x, y),
            _ => {
                let list = |base: u32, mark: bool| Enc::ALL.iter().enumerate().map(|(i, e)| ck(base + i as u32, e.name(), mark && *e == tab.enc.get())).collect();
                let re = if tab.path.borrow().is_some() { list(cmd::REOPEN_ENC, false) } else { vec![] };
                self.popup(vec![Item::Sub(t("Enregistrer avec l'encodage", "Save with encoding").into(), list(cmd::ENC, true)), Item::Sub(t("Rouvrir avec l'encodage", "Reopen with encoding").into(), re)], x, y)
            }
        };
        self.exec(r);
    }
    fn mouse_move(&self, x: i32, y: i32) {
        if let Some(mut d) = self.drag.get() {
            if !d.moved && (x - d.x).abs() < self.px(6) && (y - d.y).abs() < self.px(6) { return; }
            d.moved = true;
            self.drag.set(Some(d));
            let i = ((x - self.tabs_area().0 + self.tab_off.get()) / self.tab_w()).clamp(0, self.count() as i32 - 1) as usize;
            let a = self.active.get();
            if i != a && y < self.strip_h() * 2 {
                let t = self.tabs.borrow_mut().remove(a);
                self.tabs.borrow_mut().insert(i, t);
                self.active.set(i);
                self.redraw();
            }
            unsafe { SetCursor(LoadCursorW(None, if y > self.strip_h() * 2 || y < -self.px(30) { IDC_SIZEALL } else { IDC_ARROW }).ok()); }
            return;
        }
        self.set_hot(self.hit(x, y));
        if !self.tracking.replace(true) {
            let mut e = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            unsafe { let _ = TrackMouseEvent(&mut e); }
        }
    }
    fn set_hot(&self, h: Hit) { if self.hot.replace(h) != h { self.redraw(); } }
    fn drop_tab(&self, x: i32, y: i32) {
        let Some(d) = self.drag.take() else { return };
        self.touch();
        if !d.moved || (y >= -self.px(30) && y <= self.strip_h() * 2) { return; }
        let mut p = POINT { x, y };
        let target = unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
            app().win(GetAncestor(WindowFromPoint(p), GA_ROOT)).filter(|w| w.hwnd != self.hwnd)
        };
        self.detach(self.active.get(), target, Some((p.x, p.y)));
    }
    fn message(self: &Rc<Self>, m: u32, wp: usize, lp: isize) -> Option<isize> {
        let (x, y) = (lo(lp), hi(lp));
        match m {
            WM_PAINT => self.paint(),
            WM_ERASEBKGND => return Some(1),
            WM_SIZE => if wp != SIZE_MINIMIZED as usize { self.ensure_visible(); self.layout(); self.touch(); },
            WM_MOVE => self.touch(),
            WM_SETFOCUS => self.focus(),
            WM_ACTIVATE => { if wp & 0xFFFF == 0 { menu::cancel(); } else { unsafe { let _ = PostMessageW(Some(self.hwnd), WM_APP + 2, WPARAM(0), LPARAM(0)); } } return None; }
            x if x == WM_APP + 2 => self.check_disk(),
            update::WM_UPDATE => self.on_update(),
            spell::WM_SPELL => for d in spell::take_done() {
                for w in app().all() {
                    if let Some(t) = w.all_tabs().iter().find(|t| t.id == d.tab && t.spell_on() && !t.edit.get().is_invalid()) {
                        if t.spell.apply(t.edit.get(), &t.doc(), &d) { unsafe { SetTimer(Some(w.hwnd), T_SPELL, 30, None); } }
                    }
                }
            },
            WM_MOUSEMOVE => self.mouse_move(x, y),
            WM_MOUSELEAVE => { self.tracking.set(false); self.set_hot(Hit::None); }
            WM_NCMOUSEMOVE => { if wp == HTMAXBUTTON as usize { self.set_hot(Hit::Max); } else if self.hot.get() == Hit::Max { self.set_hot(Hit::None); } return None; }
            WM_NCMOUSELEAVE => { self.set_hot(Hit::None); return None; }
            WM_NCLBUTTONDOWN if wp == HTMAXBUTTON as usize => self.press.set(Hit::Max),
            WM_NCLBUTTONUP if wp == HTMAXBUTTON as usize => if self.press.replace(Hit::None) == Hit::Max { self.click(Hit::Max); },
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let h = self.hit(x, y);
                self.press.set(h);
                match h {
                    Hit::Tab(i) => {
                        if i != self.active.get() || self.settings.get() { self.activate(i); self.check_disk(); }
                        if self.count() > i { self.drag.set(Some(Drag { x, y, moved: false })); unsafe { SetCapture(self.hwnd); } }
                    }
                    Hit::Menu(i) => { self.press.set(Hit::None); self.menu(i, false); }
                    Hit::None if y > self.body().top => self.focus(),
                    _ => self.redraw(),
                }
            }
            WM_LBUTTONUP => {
                let p = self.press.replace(Hit::None);
                if self.drag.get().is_some() {
                    unsafe { let d = self.drag.take(); let _ = ReleaseCapture(); self.drag.set(d); }
                    self.drop_tab(x, y);
                } else if p == self.hit(x, y) { self.click(p); }
                self.redraw();
            }
            WM_CAPTURECHANGED => self.drag.set(None),
            WM_MBUTTONUP => if let Hit::Tab(i) | Hit::TabClose(i) = self.hit(x, y) { self.close_tab(i); },
            WM_RBUTTONUP => if let Hit::Tab(i) | Hit::TabClose(i) = self.hit(x, y) { self.tab_menu(i, x, y); },
            WM_MOUSEWHEEL => {
                let mut p = POINT { x, y };
                unsafe { let _ = ScreenToClient(self.hwnd, &mut p); }
                let d = (wp >> 16) as i16 as i32;
                if p.y < self.strip_h() {
                    let (a, b) = self.tabs_area();
                    let max = (self.tab_w() * self.count() as i32 - (b - a)).max(0);
                    self.tab_off.set((self.tab_off.get() - d).clamp(0, max));
                } else if self.settings.get() { self.set_off.set((self.set_off.get() - d * self.px(60) / 120).clamp(0, self.set_max.get())); }
                self.redraw();
            }
            WM_COMMAND => {
                let (h, code) = (HWND(lp as _), (wp >> 16) as u32);
                if h == self.find_ed.get() || h == self.repl_ed.get() {
                    match code {
                        x if x == EN_CHANGE && h == self.find_ed.get() && unsafe { GetFocus() } == h => { self.find(true, true); }
                        x if x == EN_SETFOCUS || x == EN_KILLFOCUS => self.redraw(),
                        _ => {}
                    }
                } else if code == EN_CHANGE { if let Some(t) = self.all_tabs().iter().find(|t| t.edit.get() == h) { self.changed(t); } }
            }
            WM_NOTIFY => {
                let n = unsafe { &*(lp as *const windows::Win32::UI::Controls::NMHDR) };
                if n.code == EN_SELCHANGE { self.redraw_status(); }
            }
            WM_TIMER => match wp {
                T_SAVE => { unsafe { let _ = KillTimer(Some(self.hwnd), T_SAVE); } if !app().quitting.get() { app().save_session(); } }
                T_MD => {
                    unsafe { let _ = KillTimer(Some(self.hwnd), T_MD); }
                    if let Some(t) = self.cur().filter(|t| t.md_on()) { ed::restyle(t.edit.get(), &t.doc(), &t.md, false); }
                }
                T_SPELL => {
                    unsafe { let _ = KillTimer(Some(self.hwnd), T_SPELL); }
                    if let Some(t) = self.cur().filter(|t| t.spell_on() && !t.edit.get().is_invalid()) { t.spell.request(self.hwnd, t.id, t.edit.get(), t.md_on()); }
                }
                T_RAM => if unsafe { GetForegroundWindow() } == self.hwnd && app().set.borrow().ram { self.redraw_status(); },
                T_CHECK => {
                    unsafe { let _ = KillTimer(Some(self.hwnd), T_CHECK); }
                    let due = { let mut s = app().set.borrow_mut(); let d = s.auto_update && now().abs_diff(s.last_check) > 86_400; if d { s.last_check = now(); } d };
                    if due { update::cleanup(); app().save_settings(); update::check_async(self.hwnd); }
                }
                _ => {}
            },
            WM_COPYDATA => {
                let c = unsafe { &*(lp as *const COPYDATASTRUCT) };
                if c.dwData != COPY_TAG { return Some(0); }
                let v = if c.lpData.is_null() || c.cbData < 2 { String::new() } else { String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(c.lpData as *const u16, c.cbData as usize / 2) }) };
                unsafe { let _ = ReplyMessage(LRESULT(1)); }
                if v.is_empty() { new_window(); } else {
                    unsafe { if IsIconic(self.hwnd).as_bool() { let _ = ShowWindow(self.hwnd, SW_RESTORE); } let _ = SetForegroundWindow(self.hwnd); }
                    for p in v.lines() { self.open_user(Path::new(p), None); }
                }
                return Some(1);
            }
            WM_DROPFILES => self.drop_files(wp),
            WM_SETTINGCHANGE => {
                if app().set.borrow().theme == 0 && system_dark() != app().dark.get() { app().refresh_dark(); for w in app().all() { w.retheme(); } }
                return None;
            }
            WM_DPICHANGED => {
                let r = unsafe { *(lp as *const RECT) };
                self.dpi.set((wp & 0xFFFF) as i32);
                let f = Rc::new(Fonts::new(self.dpi.get()));
                let _old = self.fonts.replace(f);
                self.retheme();
                unsafe { let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE); }
            }
            WM_GETMINMAXINFO => {
                let i = unsafe { &mut *(lp as *mut MINMAXINFO) };
                i.ptMinTrackSize = POINT { x: self.px(420), y: self.px(260) };
            }
            WM_QUERYENDSESSION => return Some(app().save_session() as isize),
            WM_ENDSESSION => if wp != 0 && !app().quitting.get() && app().save_session() { quit(); },
            WM_CLOSE => self.close(),
            WM_DESTROY => {
                for t in self.all_tabs() { t.doc.take(); }
                app().wins.borrow_mut().retain(|w| w.hwnd != self.hwnd);
                unsafe { if app().wins.borrow().is_empty() { PostQuitMessage(0); } }
            }
            _ => return None,
        }
        Some(0)
    }
    fn drop_files(&self, wp: usize) {
        let d = HDROP(wp as _);
        let mut v = vec![];
        unsafe {
            for i in 0..DragQueryFileW(d, u32::MAX, None) {
                let mut b = vec![0u16; DragQueryFileW(d, i, None) as usize + 1];
                let n = DragQueryFileW(d, i, Some(&mut b)) as usize;
                v.push(PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&b[..n])));
            }
            DragFinish(d);
        }
        for p in v { if p.is_file() { self.open_user(&p, None); } }
    }
    /// Raccourcis clavier. Vrai si la touche est consommée.
    fn key(&self, h: HWND, vk: u16) -> bool {
        let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
        let k = VIRTUAL_KEY(vk);
        let in_edit = self.cur().is_some_and(|t| t.edit.get() == h);
        let in_find = h == self.find_ed.get() || h == self.repl_ed.get();
        if alt && !ctrl {
            let i = match vk as u8 { b'F' => 0, b'M' | b'E' => 1, b'A' | b'V' => 2, _ => return false };
            if !self.settings.get() { self.menu(i, true); }
            return true;
        }
        if !ctrl {
            match k {
                VK_F3 => self.exec(if shift { cmd::PREV } else { cmd::NEXT }),
                VK_F5 if in_edit => self.exec(cmd::DATE),
                VK_F10 if shift && in_edit => self.context(None),
                VK_F10 => if !self.settings.get() { self.menu(0, true) },
                VK_APPS if in_edit => self.context(None),
                VK_INSERT if shift && in_edit => self.exec(cmd::PASTE),
                VK_DELETE if shift && in_edit => self.exec(cmd::CUT),
                VK_ESCAPE if self.settings.get() => self.click(Hit::Back),
                VK_ESCAPE if self.find_on.get() => self.find_btn(6),
                VK_RETURN if in_find => { if h == self.repl_ed.get() { self.replace_one() } else { self.find(!shift, false); } }
                VK_TAB if in_find => { if self.repl_on.get() { let o = if h == self.find_ed.get() { self.repl_ed.get() } else { self.find_ed.get() }; unsafe { let _ = SetFocus(Some(o)); } sm(o, EM_SETSEL, 0, -1); } }
                _ => return false,
            }
            return true;
        }
        if alt {
            // AltGr = Ctrl+Alt : on laisse passer pour @ # { [ | …
            if !down(VK_RMENU) && vk == b'S' as u16 { self.exec(cmd::SAVE_ALL); return true; }
            return false;
        }
        let n = self.count();
        let c = match (vk as u8, shift) {
            (b'N', false) | (b'T', false) => cmd::NEW, (b'N', true) => cmd::NEW_WIN, (b'O', false) => cmd::OPEN, (b'S', false) => cmd::SAVE, (b'S', true) => cmd::SAVE_AS,
            (b'P', false) => cmd::PRINT, (b'W', false) => cmd::CLOSE_TAB, (b'W', true) => cmd::CLOSE_WIN, (b'T', true) => cmd::REOPEN,
            (b'F', false) => cmd::FIND, (b'H', false) => cmd::REPLACE, (b'G', false) => cmd::GOTO,
            _ => 0,
        };
        if c != 0 { if self.settings.get() && c != cmd::CLOSE_WIN { self.click(Hit::Back); } self.exec(c); return true; }
        match k {
            VK_TAB => { let a = self.active.get(); self.activate(if shift { (a + n - 1) % n } else { (a + 1) % n }); self.check_disk(); return true; }
            VK_F4 => { self.exec(cmd::CLOSE_TAB); return true; }
            VK_ADD | VK_OEM_PLUS => { self.exec(cmd::ZOOM_IN); return true; }
            VK_SUBTRACT | VK_OEM_MINUS => { self.exec(cmd::ZOOM_OUT); return true; }
            VK_NUMPAD0 => { self.exec(cmd::ZOOM_0); return true; }
            _ => {}
        }
        if vk == b'0' as u16 { self.exec(cmd::ZOOM_0); return true; }
        if (b'1' as u16..=b'9' as u16).contains(&vk) && !shift { let i = (vk - b'1' as u16) as usize; let i = if i == 8 { n - 1 } else { i }; if i < n { self.activate(i); } return true; }
        if !in_edit { return false; }
        let md = app().set.borrow().markdown;
        let c = match (vk as u8, shift) {
            (b'Z', false) => cmd::UNDO, (b'Y', _) | (b'Z', true) => cmd::REDO, (b'X', false) => cmd::CUT, (b'C', false) => cmd::COPY, (b'V', _) => cmd::PASTE, (b'A', false) => cmd::ALL, (b'E', false) => cmd::BING,
            (b'B', false) if md => cmd::BOLD, (b'I', false) if md => cmd::ITALIC, (b'K', false) if md => cmd::LINK,
            _ => 0,
        };
        if c != 0 { self.exec(c); return true; }
        if k == VK_INSERT { self.exec(cmd::COPY); return true; }
        // Le contrôle a ses propres raccourcis de traitement de texte (centrer, interligne…) : on les neutralise.
        !matches!(k, VK_CONTROL | VK_SHIFT | VK_LCONTROL | VK_RCONTROL | VK_LSHIFT | VK_RSHIFT | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT | VK_BACK | VK_DELETE | VK_RETURN)
    }
}

/// Zones à redessiner, séparément : leur boîte englobante couvrirait toute la fenêtre. Vide s'il y en a trop.
fn dirty_rects(h: HWND) -> Vec<RECT> {
    unsafe {
        let rgn = CreateRectRgn(0, 0, 0, 0);
        GetUpdateRgn(h, rgn, false);
        let mut buf = [0usize; 32]; // en-tête de 32 octets puis des RECT de 16
        let n = GetRegionData(rgn, size_of_val(&buf) as u32, Some(buf.as_mut_ptr() as *mut RGNDATA));
        let _ = DeleteObject(rgn.into());
        if n == 0 { return vec![]; }
        let d = buf.as_ptr() as *const RGNDATA;
        std::slice::from_raw_parts((d as *const u8).add((*d).rdh.dwSize as usize) as *const RECT, (*d).rdh.nCount as usize).to_vec()
    }
}
fn new_window() {
    let w = Win::create();
    w.tabs.borrow_mut().push(Tab::new(None));
    w.show(None, false, 0);
    unsafe { let _ = SetForegroundWindow(w.hwnd); }
}
/// Ferme tout sans rien demander : la session vient d'être enregistrée.
fn quit() {
    app().quitting.set(true);
    for w in app().all() { unsafe { let _ = DestroyWindow(w.hwnd); } }
}
fn reveal(p: &Path) { open("explorer.exe", Some(&format!("/select,\"{}\"", p.display()))); }
fn ram() -> String {
    use windows::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    unsafe { let _ = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as _, c.cb); }
    let s = format!("{:.1}", c.PrivateUsage as f64 / 1048576.0);
    if t("fr", "en") == "fr" { s.replace('.', ",") + " Mo" } else { s + " MB" }
}

/// Messages interceptés avant distribution : clavier, molette+Ctrl, clic droit et dépôt sur l'éditeur.
pub fn pre_translate(m: &MSG) -> bool {
    if !matches!(m.message, WM_KEYDOWN | WM_SYSKEYDOWN | WM_RBUTTONUP | WM_MOUSEWHEEL | WM_DROPFILES) { return false; }
    let Some(w) = app().win(unsafe { GetAncestor(m.hwnd, GA_ROOT) }) else { return false };
    let in_edit = w.cur().is_some_and(|t| t.edit.get() == m.hwnd);
    match m.message {
        WM_KEYDOWN | WM_SYSKEYDOWN => w.key(m.hwnd, m.wParam.0 as u16),
        WM_RBUTTONUP if in_edit => {
            let mut p = POINT { x: lo(m.lParam.0), y: hi(m.lParam.0) };
            unsafe { let _ = ClientToScreen(m.hwnd, &mut p); }
            w.context(Some((p.x, p.y)));
            true
        }
        WM_RBUTTONUP if m.hwnd == w.find_ed.get() || m.hwnd == w.repl_ed.get() => {
            let mut p = POINT { x: lo(m.lParam.0), y: hi(m.lParam.0) };
            unsafe { let _ = ClientToScreen(m.hwnd, &mut p); }
            w.field_menu(m.hwnd, p);
            true
        }
        WM_MOUSEWHEEL if in_edit && m.wParam.0 & 8 != 0 => { w.set_zoom(w.zoom.get() + if (m.wParam.0 >> 16) as i16 > 0 { 10 } else { -10 }); true }
        WM_DROPFILES if in_edit => { w.drop_files(m.wParam.0); true }
        _ => false,
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(w) = app().win(h) else { return DefWindowProcW(h, m, wp, lp) };
    match m {
        // La zone client monte jusqu'en haut : la barre de titre, ce sont nos onglets.
        WM_NCCALCSIZE if wp.0 != 0 => {
            let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
            let top = p.rgrc[0].top;
            let r = DefWindowProcW(h, m, wp, lp);
            if r.0 != 0 { return r; }
            p.rgrc[0].top = top;
            if IsZoomed(h).as_bool() {
                let d = w.dpi.get() as u32;
                p.rgrc[0].top += GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d);
            }
            return LRESULT(0);
        }
        WM_NCHITTEST => {
            let r = DefWindowProcW(h, m, wp, lp);
            if r.0 != HTCLIENT as isize { return r; }
            let mut p = POINT { x: lo(lp.0), y: hi(lp.0) };
            let _ = ScreenToClient(h, &mut p);
            let hit = w.hit(p.x, p.y);
            if p.y < w.px(6) && !IsZoomed(h).as_bool() && !matches!(hit, Hit::Close | Hit::Max | Hit::Min) { return LRESULT(HTTOP as isize); }
            return LRESULT(match hit {
                Hit::Max => HTMAXBUTTON,
                Hit::Icon => HTSYSMENU,
                Hit::None if p.y < w.strip_h() => HTCAPTION,
                _ => HTCLIENT,
            } as isize);
        }
        _ => {}
    }
    match w.message(m, wp.0, lp.0) { Some(r) => LRESULT(r), None => DefWindowProcW(h, m, wp, lp) }
}
