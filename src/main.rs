#![cfg_attr(not(test), windows_subsystem = "windows")]
//! RustNote : un bloc-notes Windows natif.
mod app;
mod dialogs;
mod draw;
mod editor;
mod markdown;
mod spell;
mod sys;
mod text;
mod update;
mod win;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use sys::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::Threading::CreateMutexW;

/// Transmet la demande à l'instance déjà ouverte.
fn forward(class: &[u16], payload: &str) {
    for _ in 0..60 {
        unsafe {
            if let Ok(h) = FindWindowW(pw(class), None) {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let v = wide(payload);
                let c = COPYDATASTRUCT { dwData: win::COPY_TAG, cbData: ((v.len() - 1) * 2) as u32, lpData: v.as_ptr() as _ };
                sm(h, WM_COPYDATA, 0, &c as *const _ as isize);
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn main() {
    let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    FRENCH.store(lang & 0x3FF == 0x0C, Ordering::Relaxed);
    let files: Vec<PathBuf> = std::env::args_os().skip(1).filter(|a| !a.to_string_lossy().starts_with("--"))
        .map(|a| std::path::absolute(&a).unwrap_or(a.into())).collect();
    let a = app::init();
    let class = wide(&format!("RustNoteWindow{}", a.tag));
    unsafe {
        let _mutex = CreateMutexW(None, false, pw(&wide(&format!("RustNote.Instance{}", a.tag))));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let p: Vec<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
            return forward(&class, &p.join("\n"));
        }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = LoadLibraryW(w!("msftedit.dll"));
        draw::start_gdiplus();
        a.refresh_dark();
        win::register(&class);
        win::restore(files);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            if win::pre_translate(&m) { continue; }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
