//! Mise à jour depuis les releases GitHub : interrogation, téléchargement, contrôle SHA-256.
use crate::sys::*;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::Win32::Networking::WinHttp::*;

pub const REPO: &str = "mathisadv-cpu/rustnote";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WM_UPDATE: u32 = WM_APP + 1;

#[derive(Clone, PartialEq, Debug)]
pub struct Release { pub version: String, pub url: String, pub sha: String }
#[derive(Clone, PartialEq, Debug)]
pub enum State { Idle, Checking, UpToDate, Available(Release), Downloading(Release, u32), Ready(PathBuf), Failed(String) }
static STATE: Mutex<State> = Mutex::new(State::Idle);
pub fn state() -> State { STATE.lock().map(|s| s.clone()).unwrap_or(State::Idle) }
pub fn set_state(s: State) { if let Ok(mut g) = STATE.lock() { *g = s; } }

struct Handle(*mut core::ffi::c_void);
impl Drop for Handle { fn drop(&mut self) { if !self.0.is_null() { unsafe { let _ = WinHttpCloseHandle(self.0); } } } }
fn check(p: *mut core::ffi::c_void) -> Result<Handle, String> {
    if p.is_null() { Err(windows::core::Error::from_thread().message()) } else { Ok(Handle(p)) }
}

/// GET en HTTPS uniquement (WinHTTP refuse les redirections vers HTTP).
fn get(url: &str, max: usize, mut progress: impl FnMut(u32)) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://").ok_or("https")?;
    let (host, path) = rest.split_once('/').ok_or("url")?;
    let (host, path, agent) = (wide(host), wide(&format!("/{path}")), wide(&format!("rustnote/{VERSION}")));
    let err = |e: windows::core::Error| e.message();
    unsafe {
        let s = check(WinHttpOpen(pw(&agent), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        let _ = WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 30_000);
        let c = check(WinHttpConnect(s.0, pw(&host), 443, 0))?;
        let r = check(WinHttpOpenRequest(c.0, w!("GET"), pw(&path), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).map_err(err)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(err)?;
        let number = |what: u32| {
            let (mut v, mut n) = (0u32, 4u32);
            WinHttpQueryHeaders(r.0, what | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut v as *mut _ as _), &mut n, std::ptr::null_mut()).ok().map(|_| v)
        };
        let status = number(WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
        if status != 200 { return Err(format!("HTTP {status}")); }
        let total = number(WINHTTP_QUERY_CONTENT_LENGTH).unwrap_or(0) as usize;
        if total > max { return Err(t("fichier trop volumineux", "file too large").into()); }
        let (mut out, mut buf, mut last) = (Vec::with_capacity(total), vec![0u8; 65536], 0);
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n).map_err(err)?;
            if n == 0 { break; }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > max { return Err(t("fichier trop volumineux", "file too large").into()); }
            if total > 0 {
                let p = (out.len() * 100 / total) as u32;
                if p != last { last = p; progress(p); }
            }
        }
        if total > 0 && out.len() != total { return Err(t("téléchargement interrompu", "download interrupted").into()); }
        Ok(out)
    }
}

fn field<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let i = s.find(&format!("\"{key}\""))? + key.len() + 2;
    s[i..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?.split('"').next()
}
/// Extrait version, installateur et empreinte de la réponse de l'API GitHub.
pub fn parse_release(json: &str) -> Option<Release> {
    let version = field(json, "tag_name")?.trim_start_matches('v').to_string();
    let prefix = format!("https://github.com/{REPO}/releases/download/");
    let mut rest = json;
    while let Some(i) = rest.find("\"browser_download_url\"") {
        let url = field(&rest[i..], "browser_download_url")?;
        if url.starts_with(&prefix) && url.ends_with("-setup.exe") {
            let before = &rest[..i];
            let sha = field(&before[before.rfind("\"digest\"")?..], "digest")?.strip_prefix("sha256:")?;
            return (sha.len() == 64).then(|| Release { version, url: url.into(), sha: sha.to_lowercase() });
        }
        rest = &rest[i + 22..];
    }
    None
}
pub fn newer(a: &str, b: &str) -> bool {
    let p = |s: &str| -> Vec<u32> { s.split(['.', '-']).take(3).map(|x| x.parse().unwrap_or(0)).collect() };
    p(a) > p(b)
}
fn sha256(d: &[u8]) -> String {
    use windows::Win32::Security::Cryptography::*;
    let mut o = [0u8; 32];
    let ok = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, d, &mut o) }.is_ok();
    if ok { o.iter().map(|b| format!("{b:02x}")).collect() } else { String::new() }
}

fn notify(h: isize, s: State) {
    set_state(s);
    unsafe { let _ = PostMessageW(Some(HWND(h as _)), WM_UPDATE, WPARAM(0), LPARAM(0)); }
}
/// Supprime les installateurs laissés par les mises à jour précédentes.
pub fn cleanup() {
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("rustnote-update-") { let _ = std::fs::remove_dir_all(e.path()); }
    }
}
pub fn check_async(h: HWND) {
    if matches!(state(), State::Checking | State::Downloading(..) | State::Ready(_)) { return; }
    set_state(State::Checking);
    let h = h.0 as isize;
    std::thread::spawn(move || {
        let r = get(&format!("https://api.github.com/repos/{REPO}/releases/latest"), 4 << 20, |_| {});
        notify(h, match r {
            Err(e) => State::Failed(e),
            Ok(b) => match parse_release(&String::from_utf8_lossy(&b)) {
                Some(r) if newer(&r.version, VERSION) => State::Available(r),
                Some(_) => State::UpToDate,
                None => State::Failed(t("réponse inattendue de GitHub", "unexpected reply from GitHub").into()),
            },
        });
    });
}
pub fn download_async(h: HWND, r: Release) {
    set_state(State::Downloading(r.clone(), 0));
    let h = h.0 as isize;
    std::thread::spawn(move || {
        let go = || -> Result<PathBuf, String> {
            let data = get(&r.url, 100 << 20, |p| notify(h, State::Downloading(r.clone(), p)))?;
            if sha256(&data) != r.sha { return Err(t("empreinte SHA-256 incorrecte, installation refusée", "SHA-256 mismatch, install refused").into()); }
            let dir = std::env::temp_dir().join(format!("rustnote-update-{}", std::process::id()));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let p = dir.join(format!("rustnote-{}-setup.exe", r.version.replace(|c: char| !c.is_ascii_alphanumeric() && c != '.', "_")));
            std::fs::write(&p, &data).map_err(|e| e.to_string())?;
            Ok(p)
        };
        notify(h, go().map_or_else(State::Failed, State::Ready));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(newer("1.0.1", "1.0.0") && newer("1.10.0", "1.9.9") && newer("2.0.0", "1.9.9"));
        assert!(!newer("1.0.0", "1.0.0") && !newer("0.9.9", "1.0.0") && !newer("n'importe", "1.0.0"));
    }
    #[test]
    fn release_json() {
        let sha = "ab".repeat(32);
        let u = format!("https://github.com/{REPO}/releases/download/v1.2.3");
        let j = format!(r#"{{"tag_name": "v1.2.3","assets":[{{"digest":"sha256:{}","browser_download_url":"{u}/rustnote.exe"}},{{"digest":"sha256:{sha}","browser_download_url":"{u}/rustnote-1.2.3-setup.exe"}}],"body":"x"}}"#, "00".repeat(32));
        assert_eq!(parse_release(&j), Some(Release { version: "1.2.3".into(), url: format!("{u}/rustnote-1.2.3-setup.exe"), sha: sha.clone() }));
        assert_eq!(parse_release(&j.replace("github.com", "evil.com")), None);
        assert_eq!(parse_release(&j.replace(&format!("sha256:{sha}"), "null")), None);
        assert_eq!(parse_release("{}"), None);
    }
    #[test]
    fn hash() { assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"); }
}
