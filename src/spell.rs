//! Orthographe : le correcteur de Windows tourne sur son propre fil, la frappe ne l'attend jamais.
use crate::{editor as ed, markdown as md, sys::*};
use std::cell::RefCell;
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::Mutex;
use std::time::Duration;
use windows::Win32::Globalization::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Controls::RichEdit::*;

pub const WM_SPELL: u32 = WM_APP + 3;
const MAX: usize = 300_000;
const CHUNK: usize = 8_000;

enum Job { Check { hwnd: isize, tab: u64, at: usize, text: Vec<u16>, seen: Vec<u16> }, Suggest(String, SyncSender<Vec<String>>) }
pub struct Done { pub tab: u64, at: usize, text: Vec<u16>, bad: Vec<(usize, usize)> }
static DONE: Mutex<Vec<Done>> = Mutex::new(vec![]);
thread_local!(static TX: RefCell<Option<Sender<Job>>> = const { RefCell::new(None) });

fn send(j: Job) {
    TX.with_borrow_mut(|tx| {
        let tx = tx.get_or_insert_with(|| {
            let (tx, rx) = channel();
            std::thread::spawn(move || worker(rx));
            tx
        });
        let _ = tx.send(j);
    });
}
fn worker(rx: Receiver<Job>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut loc = [0u16; 85];
        GetUserDefaultLocaleName(&mut loc);
        let c = CoCreateInstance::<_, ISpellCheckerFactory>(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).and_then(|f| f.CreateSpellChecker(pw(&loc))).ok();
        for j in rx {
            match j {
                Job::Suggest(w, tx) => { let _ = tx.send(c.as_ref().map_or(vec![], |c| suggest(c, &w))); }
                Job::Check { hwnd, tab, at, text, seen } => {
                    let bad = c.as_ref().map_or(vec![], |c| check(c, &seen));
                    if let Ok(mut d) = DONE.lock() { d.push(Done { tab, at, text, bad }); }
                    let _ = PostMessageW(Some(HWND(hwnd as _)), WM_SPELL, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}
unsafe fn check(c: &ISpellChecker, t: &[u16]) -> Vec<(usize, usize)> {
    let v: Vec<u16> = t.iter().map(|c| if *c == 13 { 10 } else { *c }).chain([0]).collect();
    let mut out = vec![];
    if let Ok(e) = c.Check(pw(&v)) {
        let mut x = None;
        while e.Next(&mut x).is_ok() {
            let Some(s) = x.take() else { break };
            let (a, n) = (s.StartIndex().unwrap_or(0) as usize, s.Length().unwrap_or(0) as usize);
            if n > 0 && a + n <= t.len() { out.push((a, a + n)); }
        }
    }
    out
}
unsafe fn suggest(c: &ISpellChecker, w: &str) -> Vec<String> {
    let v = wide(w);
    let mut out = vec![];
    if check(c, &v[..v.len() - 1]).is_empty() { return out; }
    let Ok(list) = c.Suggest(pw(&v)) else { return out };
    for _ in 0..5 {
        let mut p = [PWSTR::null()];
        if list.Next(&mut p, None) != S_OK || p[0].is_null() { break; }
        out.push(p[0].to_string().unwrap_or_default());
        CoTaskMemFree(Some(p[0].0 as _));
    }
    out
}
/// Suggestions pour un mot mal orthographié ; vide s'il est correct.
pub fn suggestions(word: &str) -> Vec<String> {
    let (tx, rx) = sync_channel(1);
    send(Job::Suggest(word.into(), tx));
    rx.recv_timeout(Duration::from_millis(1500)).unwrap_or_default()
}
pub fn take_done() -> Vec<Done> { DONE.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default() }

/// Zone à revérifier, étendue aux paragraphes entiers et bornée à un lot.
fn region(old: &[u16], new: &[u16]) -> (usize, usize, usize) {
    let m = old.len().min(new.len());
    let pre = (0..m).take_while(|&i| old[i] == new[i]).count();
    let suf = (1..=m - pre).take_while(|&i| old[old.len() - i] == new[new.len() - i]).count();
    if pre == new.len() && old.len() == new.len() { return (pre, pre, pre); }
    let a = new[..pre].iter().rposition(|c| *c == 13).map_or(0, |i| i + 1);
    let to = new.len() - suf;
    let end = to + new[to..].iter().position(|c| *c == 13).unwrap_or(suf);
    let cut = (a + CHUNK).min(end);
    let cut = cut + new[cut..end].iter().position(|c| *c == 13).unwrap_or(end - cut);
    (a, cut, end)
}

/// Texte déjà vérifié.
#[derive(Default)]
pub struct State(RefCell<Vec<u16>>);
impl State {
    /// Envoie au correcteur ce qui a changé depuis la dernière fois.
    pub fn request(&self, win: HWND, tab: u64, h: HWND, markdown: bool) {
        if ed::len(h) > MAX { return; }
        let t = ed::text(h);
        let (a, b, _) = region(&self.0.borrow(), &t);
        if a >= b { return; }
        let mut seen = t[a..b].to_vec();
        if markdown {
            // Le code et les adresses des liens ne sont pas de la prose.
            for (c, s) in seen.iter_mut().zip(&md::styles(&t)[a..b]) { if s & (md::CODE | md::DIM) != 0 && *c != 13 { *c = 32; } }
        }
        send(Job::Check { hwnd: win.0 as isize, tab, at: a, text: t[a..b].to_vec(), seen });
    }
    /// Souligne les fautes. Vrai s'il reste du texte à vérifier.
    pub fn apply(&self, h: HWND, doc: &Option<ITextDocument>, d: &Done) -> bool {
        let t = ed::text(h);
        let end = d.at + d.text.len();
        if t.get(d.at..end) != Some(&d.text[..]) { return true; } // le texte a bougé entre-temps
        underline(h, doc, d.at, end, &d.bad);
        let mut old = self.0.borrow_mut();
        let (_, _, stop) = region(&old, &t);
        *old = [&t[..end], &t[stop.max(end)..]].concat();
        *old != t
    }
    pub fn clear(&self, h: HWND, doc: &Option<ITextDocument>) {
        if !self.0.take().is_empty() { underline(h, doc, 0, ed::len(h), &[]); }
    }
    pub fn forget(&self) { self.0.take(); }
}
fn underline(h: HWND, doc: &Option<ITextDocument>, a: usize, b: usize, bad: &[(usize, usize)]) {
    let Some(d) = doc else { return };
    ed::quietly(h, doc, || {
        unsafe { let _ = d.Freeze(); }
        let (mut old, mut scroll) = (CHARRANGE::default(), POINT::default());
        sm(h, EM_EXGETSEL, 0, &mut old as *mut _ as isize);
        sm(h, EM_GETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
        let set = |x: usize, y: usize, wave: bool| {
            let mut f = CHARFORMAT2W { bUnderlineType: 8 /* vague */, bUnderlineColor: 6 /* rouge */, ..Default::default() };
            f.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
            f.Base.dwMask = CFM_UNDERLINE | CFM_UNDERLINETYPE;
            f.Base.dwEffects = if wave { CFE_UNDERLINE } else { CFE_EFFECTS(0) };
            let c = CHARRANGE { cpMin: x as i32, cpMax: y as i32 };
            sm(h, EM_EXSETSEL, 0, &c as *const _ as isize);
            sm(h, EM_SETCHARFORMAT, SCF_SELECTION as usize, &f as *const _ as isize);
        };
        set(a, b, false);
        for (x, y) in bad { set(a + x, a + y, true); }
        sm(h, EM_EXSETSEL, 0, &old as *const _ as isize);
        sm(h, EM_SETSCROLLPOS, 0, &scroll as *const _ as isize);
        unsafe { let _ = d.Unfreeze(); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
    #[test]
    fn only_changed_paragraphs() {
        assert_eq!(region(&w("a\rbb\rc"), &w("a\rbxb\rc")), (2, 5, 5));
        assert_eq!(region(&w("abc"), &w("abc")), (3, 3, 3));
        assert_eq!(region(&[], &w("ab\rcd")), (0, 5, 5));
        assert_eq!(region(&w("a\rb\rc"), &w("a\rc")).1, 3);
        let big = vec![97; CHUNK * 3];
        assert_eq!(region(&[], &big).0, 0);
        assert!(region(&w("x"), &[]).1 == 0);
    }
    #[test]
    fn suggests() { assert!(suggestions("").is_empty()); }
}
