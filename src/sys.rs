//! Imports Win32 communs et petits utilitaires.
pub use windows::core::{w, BSTR, PCWSTR, PWSTR};
pub use windows::Win32::Foundation::*;
pub use windows::Win32::Graphics::Gdi::*;
pub use windows::Win32::System::LibraryLoader::GetModuleHandleW;
pub use windows::Win32::UI::Input::KeyboardAndMouse::*;
pub use windows::Win32::UI::WindowsAndMessaging::*;
pub use windows::Win32::UI::HiDpi::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub static FRENCH: AtomicBool = AtomicBool::new(true);

/// Choisit la version française ou anglaise d'un libellé, selon la langue de Windows.
pub fn t(fr: &'static str, en: &'static str) -> &'static str {
    if FRENCH.load(Ordering::Relaxed) { fr } else { en }
}
pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
pub fn wide_path(p: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain([0]).collect()
}
pub fn pw(v: &[u16]) -> PCWSTR { PCWSTR(v.as_ptr()) }
pub fn sm(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(h, m, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}
pub fn inst() -> HINSTANCE { unsafe { GetModuleHandleW(None).unwrap_or_default().into() } }
pub fn down(k: VIRTUAL_KEY) -> bool { unsafe { GetKeyState(k.0 as i32) < 0 } }
pub fn lo(l: isize) -> i32 { l as i16 as i32 }
pub fn hi(l: isize) -> i32 { (l >> 16) as i16 as i32 }
pub fn inside(r: &RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }
pub fn rc(l: i32, t: i32, r: i32, b: i32) -> RECT { RECT { left: l, top: t, right: r, bottom: b } }
pub fn client(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe { let _ = GetClientRect(h, &mut r); }
    r
}
pub fn window_text(h: HWND) -> String {
    unsafe {
        let mut b = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        let n = GetWindowTextW(h, &mut b) as usize;
        String::from_utf16_lossy(&b[..n])
    }
}
/// Ouvre une adresse ou un dossier avec le programme par défaut.
pub fn open(target: &str, args: Option<&str>) {
    let (a, b) = (wide(target), args.map(wide));
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), pw(&a), b.as_ref().map_or(PCWSTR::null(), |b| pw(b)), None, SW_SHOWNORMAL);
    }
}
