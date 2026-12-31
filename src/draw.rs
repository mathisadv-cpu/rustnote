//! Thème et primitives de dessin (Direct2D pour les formes, DirectWrite pour le texte).
use crate::sys::*;
use std::cell::RefCell;
use windows::core::BOOL;
use windows::Win32::Graphics::Direct2D::{Common::*, *};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy)]
pub struct Theme {
    pub strip: u32, pub bar: u32, pub edit: u32, pub text: u32, pub dim: u32, pub line: u32,
    pub hover: u32, pub press: u32, pub accent: u32, pub on_accent: u32, pub field: u32, pub code: u32,
}
/// Teintes chaudes « oxyde de fer », accent rouille.
pub const LIGHT: Theme = Theme {
    strip: 0xEFE7E1, bar: 0xFBF7F4, edit: 0xFFFDFB, text: 0x1F1A17, dim: 0x73675F, line: 0xE6DBD3,
    hover: 0xEBE1DA, press: 0xE0D3CA, accent: 0xB7410E, on_accent: 0xFFFFFF, field: 0xFFFFFF, code: 0x8A3B12,
};
pub const DARK: Theme = Theme {
    strip: 0x1C1816, bar: 0x2A2421, edit: 0x231E1B, text: 0xF3ECE7, dim: 0xA89A90, line: 0x3A322D,
    hover: 0x3A322D, press: 0x453B35, accent: 0xF0834A, on_accent: 0x1C1816, field: 0x1E1917, code: 0xF2A97E,
};
/// Mélange de deux couleurs, `t` = part de la seconde.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |v, s| { let f = |c: u32| ((c >> s) & 0xFF) as f32; v | ((f(a) + (f(b) - f(a)) * t).round() as u32) << s })
}
pub fn cref(c: u32) -> COLORREF { COLORREF((c >> 16) | (c & 0xFF00) | ((c & 0xFF) << 16)) }

/// Police d'interface : une simple description, le format DirectWrite est mis en cache.
#[derive(Clone, Copy, PartialEq)]
pub struct Font { face: u8, size: f32, bold: bool }
#[derive(Clone, Copy)]
pub struct Fonts { pub ui: Font, pub bold: Font, pub small: Font, pub icon: Font, pub cap: Font, pub check: Font }
impl Fonts {
    pub fn new(dpi: i32) -> Fonts {
        let f = |face, px: f32, bold| Font { face, size: px * dpi as f32 / 96.0, bold };
        Fonts { ui: f(0, 14.0, false), bold: f(0, 14.0, true), small: f(0, 12.0, false), icon: f(1, 16.0, false), cap: f(1, 10.0, false), check: f(1, 13.0, false) }
    }
}
/// Familles par ordre de préférence : Windows 11, puis Windows 10.
const FACES: [[PCWSTR; 2]; 2] = [[w!("Segoe UI Variable Text"), w!("Segoe UI")], [w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")]];

struct Kit {
    d2d: ID2D1Factory, dw: IDWriteFactory, params: Option<IDWriteRenderingParams>, faces: [PCWSTR; 2],
    formats: RefCell<Vec<(Font, IDWriteTextFormat, Option<IDWriteInlineObject>)>>,
    /// Cibles réutilisables : opaques, puis transparentes (menus).
    pool: [RefCell<Vec<ID2D1DCRenderTarget>>; 2],
    icon: RefCell<(i32, Vec<u8>)>,
}
// Jamais libéré : rendre Direct2D pendant l'arrêt du processus le ferait planter.
thread_local!(static KIT: &'static Kit = Box::leak(Box::new(Kit::new())));
impl Kit {
    fn new() -> Kit {
        unsafe {
            let d2d = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("Direct2D");
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DirectWrite");
            // Lissage dans les deux sens : c'est ce qui manque à GDI et au réglage par défaut des petits corps.
            let params = dw.CreateRenderingParams().and_then(|p| dw.CreateCustomRenderingParams(p.GetGamma(), p.GetEnhancedContrast(), 0.0, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC)).ok();
            let mut fonts = None;
            let _ = dw.GetSystemFontCollection(&mut fonts, false);
            let faces = FACES.map(|f| {
                let (mut i, mut ok) = (0, BOOL(0));
                if let Some(c) = &fonts { let _ = c.FindFamilyName(f[0], &mut i, &mut ok); }
                if ok.as_bool() { f[0] } else { f[1] }
            });
            Kit { d2d, dw, params, faces, formats: Default::default(), pool: Default::default(), icon: Default::default() }
        }
    }
    fn layout(&self, s: &str, f: Font, w: f32, h: f32, wrap: bool) -> Option<IDWriteTextLayout> {
        let v: Vec<u16> = s.encode_utf16().collect();
        let known = self.formats.borrow().iter().find(|x| x.0 == f).map(|x| (x.1.clone(), x.2.clone()));
        unsafe {
            let (fmt, dots) = match known {
                Some(x) => x,
                None => {
                    let weight = if f.bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
                    let fmt = self.dw.CreateTextFormat(self.faces[f.face as usize], None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, f.size, w!("")).ok()?;
                    let dots = self.dw.CreateEllipsisTrimmingSign(&fmt).ok();
                    self.formats.borrow_mut().push((f, fmt.clone(), dots.clone()));
                    (fmt, dots)
                }
            };
            let l = self.dw.CreateTextLayout(&v, &fmt, w.max(0.0), h.max(0.0)).ok()?;
            if !wrap {
                let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = l.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, dots.as_ref());
            }
            Some(l)
        }
    }
}
fn metrics(s: &str, f: Font, w: f32, wrap: bool) -> (i32, i32) {
    let mut m = DWRITE_TEXT_METRICS::default();
    KIT.with(|k| if let Some(l) = k.layout(s, f, w, 0.0, wrap) { unsafe { let _ = l.GetMetrics(&mut m); } });
    (m.widthIncludingTrailingWhitespace.ceil() as i32, m.height.ceil() as i32)
}
pub fn text_width(s: &str, f: Font) -> i32 { metrics(s, f, 1e5, false).0 }
/// Hauteur d'un texte renvoyé à la ligne dans `w` pixels.
pub fn text_height(s: &str, f: Font, w: i32) -> i32 { metrics(s, f, w as f32, true).1 }

fn rf(r: RECT) -> D2D_RECT_F { D2D_RECT_F { left: r.left as f32, top: r.top as f32, right: r.right as f32, bottom: r.bottom as f32 } }
pub fn color(c: u32, a: f32) -> D2D1_COLOR_F {
    let f = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: f(16), g: f(8), b: f(0), a }
}
/// Rendu logiciel : quelques Mo au lieu des dizaines que réserve un pilote graphique.
pub fn new_target(alpha: bool) -> Option<ID2D1DCRenderTarget> {
    let p = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, dpiX: 96.0, dpiY: 96.0,
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: if alpha { D2D1_ALPHA_MODE_PREMULTIPLIED } else { D2D1_ALPHA_MODE_IGNORE } }, ..Default::default() };
    KIT.with(|k| unsafe {
        let rt = k.d2d.CreateDCRenderTarget(&p).ok()?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        rt.SetTextRenderingParams(k.params.as_ref());
        Some(rt)
    })
}

/// Surface de dessin Direct2D sur un contexte GDI. La cible a son propre tampon, copié d'un coup à la fin.
pub struct Canvas { rt: ID2D1DCRenderTarget, brush: ID2D1SolidColorBrush, alpha: bool, pub dpi: i32 }
impl Canvas {
    pub fn new(dst: HDC, clip: RECT, dpi: i32) -> Option<Canvas> { Self::start(dst, clip, dpi, false) }
    pub fn transparent(dst: HDC, size: RECT, dpi: i32) -> Option<Canvas> { Self::start(dst, size, dpi, true) }
    fn start(dst: HDC, clip: RECT, dpi: i32, alpha: bool) -> Option<Canvas> {
        if clip.right <= clip.left || clip.bottom <= clip.top { return None; }
        let rt = KIT.with(|k| k.pool[alpha as usize].borrow_mut().pop()).or_else(|| new_target(alpha))?;
        unsafe {
            rt.BindDC(dst, &clip).ok()?;
            let brush = rt.CreateSolidColorBrush(&color(0, 1.0), None).ok()?;
            rt.BeginDraw();
            rt.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: -clip.left as f32, M32: -clip.top as f32 });
            if alpha { rt.Clear(Some(&color(0, 0.0))); }
            Some(Canvas { rt, brush, alpha, dpi })
        }
    }
    pub fn px(&self, v: i32) -> i32 { (v * self.dpi + 48) / 96 }
    fn ink(&self, c: u32, a: f32) -> &ID2D1SolidColorBrush { unsafe { self.brush.SetColor(&color(c, a)); } &self.brush }
    fn rr(&self, r: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT {
        let m = radius.min((r.right - r.left) / 2.0).min((r.bottom - r.top) / 2.0).max(0.0);
        D2D1_ROUNDED_RECT { rect: r, radiusX: m, radiusY: m }
    }
    pub fn fill(&self, r: RECT, c: u32) { unsafe { self.rt.FillRectangle(&rf(r), self.ink(c, 1.0)); } }
    pub fn round(&self, r: RECT, radius: i32, c: u32) { self.round_a(r, radius, c, 1.0) }
    pub fn round_a(&self, r: RECT, radius: i32, c: u32, a: f32) { unsafe { self.rt.FillRoundedRectangle(&self.rr(rf(r), self.px(radius) as f32), self.ink(c, a)); } }
    /// Rayon en pixels réels (ombres).
    pub fn round_px(&self, r: RECT, radius: f32, c: u32, a: f32) { unsafe { self.rt.FillRoundedRectangle(&self.rr(rf(r), radius), self.ink(c, a)); } }
    /// Arrondi en haut seulement (onglet actif).
    pub fn round_top(&self, r: RECT, radius: i32, c: u32) {
        self.clip(r);
        self.round(rc(r.left, r.top, r.right, r.bottom + self.px(radius) * 2), radius, c);
        self.unclip();
    }
    pub fn outline(&self, r: RECT, radius: i32, c: u32) {
        let mut q = rf(r);
        q.left += 0.5; q.top += 0.5; q.right -= 0.5; q.bottom -= 0.5;
        unsafe { self.rt.DrawRoundedRectangle(&self.rr(q, self.px(radius) as f32 - 0.5), self.ink(c, 1.0), 1.0, None); }
    }
    pub fn clip(&self, r: RECT) { unsafe { self.rt.PushAxisAlignedClip(&rf(r), D2D1_ANTIALIAS_MODE_ALIASED); } }
    pub fn unclip(&self) { unsafe { self.rt.PopAxisAlignedClip(); } }
    fn text(&self, s: &str, r: RECT, font: Font, c: u32, align: DWRITE_TEXT_ALIGNMENT, wrap: bool) {
        if s.is_empty() { return; }
        KIT.with(|k| unsafe {
            let Some(l) = k.layout(s, font, (r.right - r.left) as f32, (r.bottom - r.top) as f32, wrap) else { return };
            let _ = l.SetTextAlignment(align);
            if !wrap { let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER); }
            self.rt.DrawTextLayout(Vector2 { X: r.left as f32, Y: r.top as f32 }, &l, self.ink(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        });
    }
    pub fn left(&self, s: &str, r: RECT, font: Font, c: u32) { self.text(s, r, font, c, DWRITE_TEXT_ALIGNMENT_LEADING, false) }
    pub fn center(&self, s: &str, r: RECT, font: Font, c: u32) { self.text(s, r, font, c, DWRITE_TEXT_ALIGNMENT_CENTER, false) }
    pub fn right(&self, s: &str, r: RECT, font: Font, c: u32) { self.text(s, r, font, c, DWRITE_TEXT_ALIGNMENT_TRAILING, false) }
    pub fn wrapped(&self, s: &str, r: RECT, font: Font, c: u32) { self.text(s, r, font, c, DWRITE_TEXT_ALIGNMENT_LEADING, true) }
    pub fn width(&self, s: &str, font: Font) -> i32 { text_width(s, font) }
    /// Icône de l'application, réduite proprement par Windows puis gardée en mémoire.
    pub fn app_icon(&self, x: i32, y: i32, size: i32) {
        KIT.with(|k| unsafe {
            if k.icon.borrow().0 != size { *k.icon.borrow_mut() = (size, icon_pixels(size)); }
            let i = k.icon.borrow();
            if i.1.is_empty() { return; }
            let p = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
            if let Ok(b) = self.rt.CreateBitmap(D2D_SIZE_U { width: size as u32, height: size as u32 }, Some(i.1.as_ptr() as _), size as u32 * 4, &p) {
                self.rt.DrawBitmap(&b, Some(&rf(rc(x, y, x + size, y + size))), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        });
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        // Une cible perdue n'est pas remise en réserve : la suivante sera neuve.
        if unsafe { self.rt.EndDraw(None, None) }.is_ok() { KIT.with(|k| k.pool[self.alpha as usize].borrow_mut().push(self.rt.clone())); }
    }
}
unsafe fn icon_pixels(size: i32) -> Vec<u8> {
    let Ok(ic) = windows::Win32::UI::Controls::LoadIconWithScaleDown(Some(inst()), PCWSTR(1 as _), size, size) else { return vec![] };
    let s = Surface::new(size, size);
    if let Some(s) = &s { let _ = DrawIconEx(s.dc, 0, 0, ic, size, size, 0, None, DI_NORMAL); let _ = GdiFlush(); }
    let _ = DestroyIcon(ic);
    // Sur un fond vide, DrawIconEx laisse des couleurs déjà multipliées par l'alpha.
    s.map_or(vec![], |s| std::slice::from_raw_parts(s.bits, (size * size * 4) as usize).to_vec())
}

/// Image 32 bits en mémoire.
pub struct Surface { pub dc: HDC, bmp: HBITMAP, old: HGDIOBJ, pub bits: *mut u8 }
impl Surface {
    pub fn new(w: i32, h: i32) -> Option<Surface> {
        unsafe {
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bmp.into());
            Some(Surface { dc, bmp, old, bits: bits as *mut u8 })
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) { unsafe { SelectObject(self.dc, self.old); let _ = DeleteObject(self.bmp.into()); let _ = DeleteDC(self.dc); } }
}

type SetMode = unsafe extern "system" fn(i32) -> i32;
type AllowDark = unsafe extern "system" fn(HWND, bool) -> bool;
fn uxtheme(ordinal: usize) -> FARPROC {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe { GetProcAddress(LoadLibraryW(w!("uxtheme.dll")).ok()?, windows::core::PCSTR(ordinal as *const u8)) }
}
/// Menus système sombres/clairs (ordinal 135 : SetPreferredAppMode, 136 : FlushMenuThemes).
pub fn set_app_dark(dark: bool) {
    unsafe {
        if let Some(f) = uxtheme(135) { std::mem::transmute::<_, SetMode>(f)(if dark { 2 } else { 3 }); }
        if let Some(f) = uxtheme(136) { f(); }
    }
}
/// Cadre et barres de défilement assortis au thème.
pub fn set_window_dark(h: HWND, dark: bool, frame: bool) {
    use windows::Win32::Graphics::Dwm::*;
    use windows::Win32::UI::Controls::SetWindowTheme;
    unsafe {
        if let Some(f) = uxtheme(133) { std::mem::transmute::<_, AllowDark>(f)(h, dark); }
        if frame {
            let v = dark as i32;
            let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &v as *const _ as _, 4);
        } else {
            let _ = SetWindowTheme(h, if dark { w!("DarkMode_Explorer") } else { w!("Explorer") }, None);
        }
    }
}
pub fn system_dark() -> bool {
    use windows::Win32::System::Registry::*;
    let (mut v, mut n) = (1u32, 4u32);
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as _), Some(&mut n));
    }
    v == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    /// `cargo test --release bench_target -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_target() {
        unsafe {
            let p = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP | WS_VISIBLE, 0, 0, 2560, 1400, None, None, None, None).unwrap();
            let dc = GetDC(Some(p));
            let f = Fonts::new(96);
            let line = "ligne — un texte assez long pour remplir une bonne partie de la largeur de la fenêtre, avec des mots variés.";
            let mem = || { let mut c = windows::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX { cb: 80, ..Default::default() }; let _ = windows::Win32::System::ProcessStatus::K32GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut c as *mut _ as _, 80); c.PrivateUsage as f32 / 1048576.0 };
            let m0 = mem();
            for (kind, name) in [(D2D1_RENDER_TARGET_TYPE_SOFTWARE, "logiciel"), (D2D1_RENDER_TARGET_TYPE_HARDWARE, "carte graphique")] {
                let props = D2D1_RENDER_TARGET_PROPERTIES { r#type: kind, dpiX: 96.0, dpiY: 96.0, pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }, ..Default::default() };
                let rt = KIT.with(|k| { let rt = k.d2d.CreateDCRenderTarget(&props).unwrap(); rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE); rt.SetTextRenderingParams(k.params.as_ref()); rt });
                for (h, lines, what) in [(1400, 0, "vide, plein écran"), (1400, 70, "70 lignes, plein écran"), (20, 1, "1 ligne, bande de 20 px")] {
                    let mut v: Vec<f32> = (0..30).map(|_| {
                        let t = std::time::Instant::now();
                        rt.BindDC(dc, &rc(0, 0, 2560, h)).unwrap();
                        rt.BeginDraw();
                        rt.Clear(Some(&color(0x231E1B, 1.0)));
                        let b = rt.CreateSolidColorBrush(&color(0xFFFFFF, 1.0), None).unwrap();
                        for i in 0..lines { let l = KIT.with(|k| k.layout(line, f.ui, 2500.0, 20.0, false)).unwrap(); rt.DrawTextLayout(Vector2 { X: 4.0, Y: i as f32 * 20.0 }, &l, &b, D2D1_DRAW_TEXT_OPTIONS_NONE); }
                        let _ = rt.EndDraw(None, None);
                        t.elapsed().as_secs_f32() * 1000.0
                    }).collect();
                    v.sort_by(f32::total_cmp);
                    println!("{name}, {what} : médiane {:.2} ms, pire {:.2} ms, +{:.1} Mo", v[15], v[29], mem() - m0);
                }
            }
            let t = std::time::Instant::now();
            let s = Surface::new(2560, 1400).unwrap();
            for _ in 0..20 { let _ = BitBlt(dc, 0, 0, 2560, 1400, Some(s.dc), 0, 0, SRCCOPY); }
            println!("copie GDI seule : {:.2} ms", t.elapsed().as_secs_f32() * 50.0);
            let _ = DestroyWindow(p);
        }
    }
}
