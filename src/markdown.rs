//! Coloration Markdown : un style par unité UTF-16. Le texte lui-même n'est jamais modifié.
pub type Style = u16;
pub const BOLD: Style = 1;
pub const ITALIC: Style = 2;
pub const STRIKE: Style = 4;
pub const CODE: Style = 8;
pub const DIM: Style = 16;
pub const LINK: Style = 32;
pub const ACCENT: Style = 64;
pub fn heading(s: Style) -> usize { (s >> 8) as usize }

const fn c(ch: char) -> u16 { ch as u16 }

pub fn styles(t: &[u16]) -> Vec<Style> {
    let mut out = vec![0; t.len()];
    let mut fence = false;
    let mut a = 0;
    while a < t.len() {
        let e = t[a..].iter().position(|x| *x == 13).map_or(t.len(), |p| a + p);
        let (l, o) = (&t[a..e], &mut out[a..e]);
        let ind = l.iter().take_while(|x| **x == 32 || **x == 9).count();
        let b = &l[ind..];
        if b.starts_with(&[c('`'); 3]) {
            fence = !fence;
            o.fill(CODE | DIM);
        } else if fence {
            o.fill(CODE);
        } else {
            line(l, ind, o);
        }
        a = e + 1;
    }
    out
}

fn line(l: &[u16], ind: usize, o: &mut [Style]) {
    let b = &l[ind..];
    let h = b.iter().take_while(|x| **x == c('#')).count();
    if (1..=6).contains(&h) && b.get(h) == Some(&32) {
        inline(&l[ind + h..], &mut o[ind + h..]);
        o.iter_mut().for_each(|s| *s |= (h as u16) << 8);
        o[ind..ind + h].iter_mut().for_each(|s| *s |= DIM);
        return;
    }
    if b.len() >= 3 && [c('-'), c('*'), c('_')].contains(&b[0]) && b.iter().all(|x| *x == b[0]) {
        o.fill(DIM);
        return;
    }
    let digits = b.iter().take_while(|x| (48..58).contains(*x)).count();
    let m = match b.first() {
        Some(x) if [c('-'), c('*'), c('+')].contains(x) && b.get(1) == Some(&32) => 1,
        Some(x) if *x == c('>') => 1,
        _ if digits > 0 && b.get(digits) == Some(&c('.')) && b.get(digits + 1) == Some(&32) => digits + 1,
        _ => 0,
    };
    o[ind..ind + m].fill(ACCENT | BOLD);
    inline(&l[ind + m..], &mut o[ind + m..]);
}

fn find(l: &[u16], from: usize, pat: &[u16]) -> Option<usize> {
    l.get(from..)?.windows(pat.len()).position(|w| w == pat).map(|p| from + p)
}

fn inline(l: &[u16], o: &mut [Style]) {
    let word = |x: Option<&u16>| x.is_some_and(|x| char::from_u32(*x as u32).is_some_and(char::is_alphanumeric));
    let mut i = 0;
    while i < l.len() {
        let ch = l[i];
        if ch == c('\\') { i += 2; continue; }
        if ch == c('`') {
            if let Some(e) = find(l, i + 1, &[ch]) {
                o[i..=e].iter_mut().for_each(|s| *s |= CODE);
                o[i] |= DIM;
                o[e] |= DIM;
                i = e + 1;
                continue;
            }
        }
        if ch == c('[') {
            if let Some(m) = find(l, i, &[c(']'), c('(')]) {
                if let Some(e) = find(l, m, &[c(')')]) {
                    o[i..=e].iter_mut().for_each(|s| *s |= DIM);
                    o[i + 1..m].iter_mut().for_each(|s| *s = (*s & !DIM) | LINK);
                    i = e + 1;
                    continue;
                }
            }
        }
        let double = l.get(i + 1) == Some(&ch);
        let (n, st) = match ch {
            x if (x == c('*') || x == c('_')) && double => (2, BOLD),
            x if x == c('*') || x == c('_') => (1, ITALIC),
            x if x == c('~') && double => (2, STRIKE),
            _ => (0, 0),
        };
        let opens = n > 0
            && l.get(i + n).is_some_and(|x| *x != 32 && *x != ch)
            && !(ch == c('_') && i > 0 && word(l.get(i - 1)));
        if opens {
            let pat = vec![ch; n];
            let mut e = find(l, i + n + 1, &pat);
            while let Some(p) = e {
                if l[p - 1] != 32 && !(ch == c('_') && word(l.get(p + n))) && !(n == 1 && l.get(p + 1) == Some(&ch)) { break; }
                e = find(l, p + if l.get(p + 1) == Some(&ch) { 2 } else { 1 }, &pat);
            }
            if let Some(e) = e {
                inline(&l[i + n..e], &mut o[i + n..e]);
                o[i..e + n].iter_mut().for_each(|s| *s |= st);
                o[i..i + n].iter_mut().for_each(|s| *s |= DIM);
                o[e..e + n].iter_mut().for_each(|s| *s |= DIM);
                i = e + n;
                continue;
            }
        }
        i += n.max(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(s: &str, needle: &str) -> Style {
        let t: Vec<u16> = s.encode_utf16().collect();
        styles(&t)[s[..s.find(needle).unwrap()].encode_utf16().count()]
    }
    #[test]
    fn inline_styles() {
        assert_eq!(at("un **gras** ici", "gras"), BOLD);
        assert_eq!(at("un *ital* ici", "ital"), ITALIC);
        assert_eq!(at("**a *b* c**", "b"), BOLD | ITALIC);
        assert_eq!(at("~~non~~", "non"), STRIKE);
        assert_eq!(at("`x*y*`", "y"), CODE);
        assert_eq!(at("[lien](http://a)", "lien"), LINK);
        assert_eq!(at("snake_case_name", "case"), 0);
        assert_eq!(at("2 * 3 * 4", "3"), 0);
    }
    #[test]
    fn blocks() {
        assert_eq!(heading(at("## Titre", "Titre")), 2);
        assert_eq!(at("- item", "-"), ACCENT | BOLD);
        assert_eq!(at("```\r**x**\r```", "x"), CODE);
        assert_eq!(at("#tag", "tag"), 0);
    }
    #[test]
    fn never_panics() {
        for s in ["", "*", "**", "***", "_", "`", "[", "[](", "\\", "#", "# ", "****", "~~", "*a**", "**a*", "\r\r", "[a](b", "é*🦀*"] {
            let t: Vec<u16> = s.encode_utf16().collect();
            assert_eq!(styles(&t).len(), t.len());
        }
    }
}
