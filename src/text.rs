//! Encodages et fins de ligne. En mémoire, le texte est de l'UTF-16 avec `\r` pour seul saut de ligne
//! (la convention du contrôle d'édition de Windows).
use windows::core::BOOL;
use windows::Win32::Globalization::{MultiByteToWideChar, WideCharToMultiByte, CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Enc { Ansi, Utf16Le, Utf16Be, Utf8, Utf8Bom }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Eol { CrLf, Lf, Cr }

impl Enc {
    pub const ALL: [Enc; 5] = [Enc::Ansi, Enc::Utf16Le, Enc::Utf16Be, Enc::Utf8, Enc::Utf8Bom];
    pub fn name(self) -> &'static str {
        match self {
            Enc::Ansi => "ANSI",
            Enc::Utf16Le => "UTF-16 LE",
            Enc::Utf16Be => "UTF-16 BE",
            Enc::Utf8 => "UTF-8",
            Enc::Utf8Bom => "UTF-8 (BOM)",
        }
    }
    pub fn index(self) -> usize { Self::ALL.iter().position(|e| *e == self).unwrap() }
    pub fn from_index(i: usize) -> Enc { *Self::ALL.get(i).unwrap_or(&Enc::Utf8) }
}
impl Eol {
    pub const ALL: [Eol; 3] = [Eol::CrLf, Eol::Lf, Eol::Cr];
    pub fn name(self) -> &'static str {
        match self { Eol::CrLf => "Windows (CRLF)", Eol::Lf => "Unix (LF)", Eol::Cr => "Macintosh (CR)" }
    }
    pub fn index(self) -> usize { self as usize }
    pub fn from_index(i: usize) -> Eol { *Self::ALL.get(i).unwrap_or(&Eol::CrLf) }
}

fn detect(b: &[u8]) -> Enc {
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) { return Enc::Utf8Bom; }
    if b.len() % 2 == 0 {
        if b.starts_with(&[0xFF, 0xFE]) { return Enc::Utf16Le; }
        if b.starts_with(&[0xFE, 0xFF]) { return Enc::Utf16Be; }
        // UTF-16 sans BOM : presque un octet nul sur deux, toujours du même côté.
        let s = &b[..b.len().min(4096)];
        if s.len() >= 4 {
            let even = s.iter().step_by(2).filter(|c| **c == 0).count();
            let odd = s.iter().skip(1).step_by(2).filter(|c| **c == 0).count();
            let half = s.len() / 2;
            if odd * 10 > half * 7 && even == 0 { return Enc::Utf16Le; }
            if even * 10 > half * 7 && odd == 0 { return Enc::Utf16Be; }
        }
    }
    if std::str::from_utf8(b).is_ok() { Enc::Utf8 } else { Enc::Ansi }
}

/// Décode un fichier ; `force` impose l'encodage au lieu de le détecter.
pub fn decode(bytes: &[u8], force: Option<Enc>) -> (Vec<u16>, Enc, Eol) {
    let enc = force.unwrap_or_else(|| detect(bytes));
    let wide: Vec<u16> = match enc {
        Enc::Utf8 | Enc::Utf8Bom => {
            let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
            String::from_utf8_lossy(b).encode_utf16().collect()
        }
        Enc::Utf16Le => {
            let b = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
            b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
        }
        Enc::Utf16Be => {
            let b = bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes);
            b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect()
        }
        Enc::Ansi if bytes.is_empty() => vec![],
        Enc::Ansi => unsafe {
            let f = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
            let n = MultiByteToWideChar(CP_ACP, f, bytes, None);
            let mut v = vec![0u16; n.max(0) as usize];
            MultiByteToWideChar(CP_ACP, f, bytes, Some(&mut v));
            v
        },
    };
    let (v, eol) = normalize(wide);
    (v, enc, eol)
}

/// Ramène tous les sauts de ligne à `\r` et renvoie le premier style rencontré.
pub fn normalize(mut v: Vec<u16>) -> (Vec<u16>, Eol) {
    const CR: u16 = 13;
    const LF: u16 = 10;
    let mut eol = None;
    let (mut r, mut w) = (0, 0);
    while r < v.len() {
        let mut c = v[r];
        if c == CR {
            if v.get(r + 1) == Some(&LF) { eol.get_or_insert(Eol::CrLf); r += 1; } else { eol.get_or_insert(Eol::Cr); }
        } else if c == LF {
            eol.get_or_insert(Eol::Lf);
            c = CR;
        } else if c == 0 {
            c = 32; // comme le Bloc-notes : un NUL tronquerait le texte
        }
        v[w] = c;
        w += 1;
        r += 1;
    }
    v.truncate(w);
    (v, eol.unwrap_or(Eol::CrLf))
}

pub fn with_eol(t: &[u16], eol: Eol) -> Vec<u16> {
    if eol == Eol::Cr { return t.to_vec(); }
    let mut o = Vec::with_capacity(t.len() + t.len() / 16);
    for &c in t {
        match (c, eol) {
            (13, Eol::CrLf) => o.extend([13, 10]),
            (13, _) => o.push(10),
            _ => o.push(c),
        }
    }
    o
}

/// Encode le texte ; le booléen signale une perte de caractères (ANSI).
pub fn encode(t: &[u16], enc: Enc, eol: Eol) -> (Vec<u8>, bool) {
    let w = with_eol(t, eol);
    match enc {
        Enc::Utf8 => (String::from_utf16_lossy(&w).into_bytes(), false),
        Enc::Utf8Bom => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend(String::from_utf16_lossy(&w).into_bytes());
            (v, false)
        }
        Enc::Utf16Le => ([0xFEFFu16].iter().chain(&w).flat_map(|c| c.to_le_bytes()).collect(), false),
        Enc::Utf16Be => ([0xFEFFu16].iter().chain(&w).flat_map(|c| c.to_be_bytes()).collect(), false),
        Enc::Ansi if w.is_empty() => (vec![], false),
        Enc::Ansi => unsafe {
            const NO_BEST_FIT: u32 = 0x400;
            let mut lost = BOOL(0);
            let n = WideCharToMultiByte(CP_ACP, NO_BEST_FIT, &w, None, None, None);
            let mut v = vec![0u8; n.max(0) as usize];
            WideCharToMultiByte(CP_ACP, NO_BEST_FIT, &w, Some(&mut v), None, Some(&mut lost));
            (v, lost.as_bool())
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }

    #[test]
    fn round_trips_every_encoding_and_eol() {
        for enc in Enc::ALL {
            for eol in Eol::ALL {
                let t = w("Été à la plage\r\rligne 3\tfin\r");
                let (b, lost) = encode(&t, enc, eol);
                assert!(!lost);
                assert_eq!(decode(&b, None), (t, enc, eol), "{enc:?} {eol:?}");
            }
        }
    }
    #[test]
    fn detects_bomless() {
        assert_eq!(decode(b"h\0e\0l\0l\0o\0!\0", None).1, Enc::Utf16Le);
        assert_eq!(decode(b"\xe9t\xe9", None), (w("été"), Enc::Ansi, Eol::CrLf));
        assert_eq!(decode(b"", None), (vec![], Enc::Utf8, Eol::CrLf));
        assert_eq!(decode("🦀 crabe".as_bytes(), None).0, w("🦀 crabe"));
    }
    #[test]
    fn ansi_loss_is_reported() { assert!(encode(&w("🦀"), Enc::Ansi, Eol::Lf).1); }
    #[test]
    fn mixed_newlines() { assert_eq!(normalize(w("a\nb\r\nc\rd\0")), (w("a\rb\rc\rd "), Eol::Lf)); }
}
