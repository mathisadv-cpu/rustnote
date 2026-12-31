//! État global du processus (un seul fil d'interface) : réglages, fenêtres, session.
use crate::{draw::*, sys::*, text::*, win::Win};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Settings {
    pub theme: i32, pub font: String, pub size: i32, pub bold: bool, pub italic: bool,
    pub wrap: bool, pub status: bool, pub markdown: bool, pub new_window: bool, pub restore: bool,
    pub recent_on: bool, pub spell: bool, pub auto_update: bool, pub ram: bool,
    pub match_case: bool, pub whole_word: bool, pub wrap_find: bool,
    pub margins: [i32; 4], pub last_check: u64, pub recent: Vec<PathBuf>,
}
impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: 0, font: "Consolas".into(), size: 11, bold: false, italic: false, wrap: true, status: true,
            markdown: true, new_window: false, restore: true, recent_on: true, spell: true, auto_update: true, ram: true,
            match_case: false, whole_word: false, wrap_find: true, margins: [2000, 2500, 2000, 2500], last_check: 0, recent: vec![],
        }
    }
}
impl Settings {
    fn bools(&mut self) -> [(&'static str, &mut bool); 14] {
        [("bold", &mut self.bold), ("italic", &mut self.italic), ("wrap", &mut self.wrap), ("status", &mut self.status),
         ("markdown", &mut self.markdown), ("new_window", &mut self.new_window), ("restore", &mut self.restore),
         ("recent_on", &mut self.recent_on), ("spell", &mut self.spell), ("auto_update", &mut self.auto_update),
         ("ram", &mut self.ram), ("match_case", &mut self.match_case), ("whole_word", &mut self.whole_word), ("wrap_find", &mut self.wrap_find)]
    }
    pub fn parse(s: &str) -> Settings {
        let mut o = Settings::default();
        for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
            if let Some((_, b)) = o.bools().into_iter().find(|(n, _)| *n == k) { *b = v == "1"; continue; }
            match k {
                "theme" => o.theme = v.parse().unwrap_or(0),
                "font" if !v.is_empty() => o.font = v.into(),
                "size" => o.size = v.parse().unwrap_or(11).clamp(4, 200),
                "last_check" => o.last_check = v.parse().unwrap_or(0),
                "margins" => for (m, x) in o.margins.iter_mut().zip(v.split(',')) { *m = x.parse().unwrap_or(*m).clamp(0, 20000) },
                "recent" => o.recent.push(v.into()),
                _ => {}
            }
        }
        o
    }
    pub fn dump(&mut self) -> String {
        let m = self.margins.map(|m| m.to_string()).join(",");
        let mut s = format!("theme={}\nfont={}\nsize={}\nlast_check={}\nmargins={m}\n", self.theme, self.font, self.size, self.last_check);
        for (k, v) in self.bools() { s += &format!("{k}={}\n", *v as u8); }
        for r in &self.recent { s += &format!("recent={}\n", r.display()); }
        s
    }
}

/// Un onglet tel qu'il est écrit dans la session.
pub struct Saved { pub id: u64, pub dirty: bool, pub enc: Enc, pub eol: Eol, pub caret: i32, pub md: bool, pub mtime: u64, pub title: String, pub path: Option<PathBuf> }
#[derive(Default)]
pub struct SavedWin { pub rect: [i32; 4], pub max: bool, pub active: usize, pub tabs: Vec<Saved> }

pub struct App {
    pub set: RefCell<Settings>, pub wins: RefCell<Vec<Rc<Win>>>, pub dark: Cell<bool>, pub dir: PathBuf,
    pub next_id: Cell<u64>, pub closed: RefCell<Vec<PathBuf>>, pub quitting: Cell<bool>, pub devmode: Cell<HGLOBAL>, pub tag: String,
}
thread_local!(static APP: Cell<Option<&'static App>> = const { Cell::new(None) });
pub fn app() -> &'static App { APP.get().expect("fil d'interface") }

pub fn init() -> &'static App {
    let custom = std::env::var_os("RUSTNOTE_DATA").map(PathBuf::from);
    // Un dossier de données distinct = une instance distincte (sert aux tests).
    let tag = custom.as_ref().map_or(String::new(), |p| p.to_string_lossy().bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32).to_string());
    let dir = custom.unwrap_or_else(|| PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("RustNote"));
    let set = Settings::parse(&fs::read_to_string(dir.join("settings.ini")).unwrap_or_default());
    let a: &'static App = Box::leak(Box::new(App {
        set: RefCell::new(set), wins: Default::default(), dark: Cell::new(false), dir, next_id: Cell::new(1),
        closed: Default::default(), quitting: Cell::new(false), devmode: Cell::new(HGLOBAL::default()), tag,
    }));
    APP.set(Some(a));
    a
}

/// Écrit à côté puis renomme : jamais de fichier à moitié écrit après une coupure.
fn write_atomic(p: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = p.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, p)
}
pub fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
pub fn mtime(p: &Path) -> u64 {
    fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

pub fn parse_session(s: &str) -> Vec<SavedWin> {
    let mut out: Vec<SavedWin> = vec![];
    for l in s.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        let n = |i: usize| f.get(i).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        match f[0] {
            "win" if f.len() >= 7 => out.push(SavedWin { rect: [n(1) as i32, n(2) as i32, n(3) as i32, n(4) as i32], max: n(5) == 1, active: n(6).max(0) as usize, tabs: vec![] }),
            "tab" if f.len() >= 10 => if let Some(w) = out.last_mut() {
                w.tabs.push(Saved { id: n(1) as u64, dirty: n(2) == 1, enc: Enc::from_index(n(3) as usize), eol: Eol::from_index(n(4) as usize),
                    caret: n(5) as i32, md: n(6) == 1, mtime: n(7) as u64, title: f[8].into(), path: (!f[9].is_empty()).then(|| f[9].into()) });
            },
            _ => {}
        }
    }
    out
}
pub fn dump_session(ws: &[SavedWin]) -> String {
    let mut s = String::from("rustnote-session\t1\n");
    for w in ws {
        let r = w.rect;
        s += &format!("win\t{}\t{}\t{}\t{}\t{}\t{}\n", r[0], r[1], r[2], r[3], w.max as u8, w.active);
        for t in &w.tabs {
            let path = t.path.as_ref().map_or(String::new(), |p| p.display().to_string());
            s += &format!("tab\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{path}\n", t.id, t.dirty as u8, t.enc.index(), t.eol.index(), t.caret, t.md as u8, t.mtime,
                t.title.replace(['\t', '\n', '\r'], " "));
        }
    }
    s
}

impl App {
    pub fn theme(&self) -> &'static Theme { if self.dark.get() { &DARK } else { &LIGHT } }
    pub fn refresh_dark(&self) {
        let t = self.set.borrow().theme;
        self.dark.set(match t { 1 => false, 2 => true, _ => system_dark() });
        set_app_dark(self.dark.get());
    }
    pub fn win(&self, h: HWND) -> Option<Rc<Win>> { self.wins.borrow().iter().find(|w| w.hwnd == h).cloned() }
    pub fn all(&self) -> Vec<Rc<Win>> { self.wins.borrow().clone() }
    pub fn new_id(&self) -> u64 { let i = self.next_id.get(); self.next_id.set(i + 1); i }
    fn sdir(&self) -> PathBuf { self.dir.join("session") }
    pub fn buf(&self, id: u64) -> PathBuf { self.sdir().join(format!("{id}.buf")) }

    pub fn save_settings(&self) {
        let _ = fs::create_dir_all(&self.dir);
        let s = self.set.borrow_mut().dump();
        let _ = write_atomic(&self.dir.join("settings.ini"), s.as_bytes());
    }
    pub fn add_recent(&self, p: &Path) {
        let v = wide_path(p);
        {
            let mut s = self.set.borrow_mut();
            if !s.recent_on { return; }
            s.recent.retain(|r| r != p);
            s.recent.insert(0, p.into());
            s.recent.truncate(10);
        }
        unsafe { windows::Win32::UI::Shell::SHAddToRecentDocs(3 /* SHARD_PATHW */, Some(v.as_ptr() as _)); }
        self.save_settings();
    }

    /// Enregistre fenêtres, onglets et textes non enregistrés. Renvoie faux si quelque chose n'a pas pu être écrit.
    pub fn save_session(&self) -> bool {
        let _ = fs::create_dir_all(self.sdir());
        let (mut ok, mut ws) = (true, vec![]);
        for w in self.all() {
            for tab in w.all_tabs() {
                if tab.dirty.get() && tab.unsaved.get() && !tab.edit.get().is_invalid() {
                    let b: Vec<u8> = crate::editor::text(tab.edit.get()).iter().flat_map(|c| c.to_le_bytes()).collect();
                    if write_atomic(&self.buf(tab.id), &b).is_ok() { tab.unsaved.set(false); } else { ok = false; }
                }
            }
            ws.push(w.saved());
        }
        // Si un texte n'a pas pu être écrit, on garde l'ancienne session intacte.
        ok = ok && write_atomic(&self.sdir().join("session.txt"), dump_session(&ws).as_bytes()).is_ok();
        if ok { self.purge(&ws); }
        ok
    }
    fn purge(&self, ws: &[SavedWin]) {
        for (id, p) in self.buffers() {
            if !ws.iter().any(|w| w.tabs.iter().any(|t| t.id == id && t.dirty)) { let _ = fs::remove_file(p); }
        }
    }
    fn buffers(&self) -> Vec<(u64, PathBuf)> {
        fs::read_dir(self.sdir()).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "buf"))
            .filter_map(|p| Some((p.file_stem()?.to_str()?.parse().ok()?, p))).collect()
    }
    pub fn clear_session(&self) {
        let _ = write_atomic(&self.sdir().join("session.txt"), b"");
        self.purge(&[]);
    }
    pub fn load_session(&self) -> Vec<SavedWin> {
        let mut ws = parse_session(&fs::read_to_string(self.sdir().join("session.txt")).unwrap_or_default());
        for w in &mut ws { w.tabs.retain(|t| if t.dirty { self.buf(t.id).exists() } else { t.path.is_some() }); }
        // Textes orphelins (session illisible) : on les rouvre au lieu de les perdre.
        for (id, _) in self.buffers() {
            if ws.iter().any(|w| w.tabs.iter().any(|t| t.id == id)) { continue; }
            if ws.is_empty() { ws.push(SavedWin::default()); }
            ws[0].tabs.push(Saved { id, dirty: true, enc: Enc::Utf8, eol: Eol::CrLf, caret: 0, md: false, mtime: 0, title: t("Récupéré", "Recovered").into(), path: None });
        }
        ws.retain(|w| !w.tabs.is_empty());
        let max = ws.iter().flat_map(|w| &w.tabs).map(|t| t.id).max().unwrap_or(0);
        self.next_id.set(max + 1);
        ws
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_round_trip() {
        let mut s = Settings { theme: 2, font: "Cascadia Mono".into(), wrap: false, recent: vec!["C:\\é=a.txt".into()], ..Default::default() };
        let d = s.dump();
        assert_eq!(Settings::parse(&d).dump(), d);
        assert!(!Settings::parse(&d).wrap);
        assert_eq!(Settings::parse("size=abc\nnope\n=\n").size, 11);
    }
    #[test]
    fn session_round_trip() {
        let tab = |id, path: Option<&str>| Saved { id, dirty: true, enc: Enc::Ansi, eol: Eol::Lf, caret: 4, md: true, mtime: 9, title: "a\tb".into(), path: path.map(Into::into) };
        let d = dump_session(&[SavedWin { rect: [-5, 1, 2, 3], max: true, active: 1, tabs: vec![tab(3, None), tab(4, Some("C:\\x y.txt"))] }]);
        let p = parse_session(&d);
        assert_eq!(p[0].tabs[1].path.as_deref(), Some(Path::new("C:\\x y.txt")));
        assert_eq!((p[0].rect[0], p[0].active, p[0].tabs[0].title.as_str(), p[0].tabs[0].enc), (-5, 1, "a b", Enc::Ansi));
        assert!(parse_session("n'importe\tquoi\ntab\t1").is_empty());
    }
}
