//! Thème et primitives de dessin (GDI pour le texte, GDI+ pour les formes lissées).
use crate::sys::*;
use std::ptr::null_mut;
use windows::Win32::Graphics::GdiPlus::*;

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
pub fn cref(c: u32) -> COLORREF { COLORREF((c >> 16) | (c & 0xFF00) | ((c & 0xFF) << 16)) }

pub struct Fonts { pub ui: HFONT, pub bold: HFONT, pub small: HFONT, pub icon: HFONT, pub cap: HFONT, pub title: HFONT }
impl Fonts {
    pub fn new(dpi: i32) -> Fonts {
        let f = |name: &str, px: i32, weight: i32| {
            let mut l = LOGFONTW { lfHeight: -(px * dpi + 48) / 96, lfWeight: weight, lfQuality: CLEARTYPE_QUALITY, ..Default::default() };
            for (d, s) in l.lfFaceName.iter_mut().zip(name.encode_utf16()) { *d = s; }
            unsafe { CreateFontIndirectW(&l) }
        };
        let (ui, ic) = ("Segoe UI Variable Text", "Segoe Fluent Icons");
        Fonts { ui: f(ui, 14, 400), bold: f(ui, 14, 600), small: f(ui, 12, 400), icon: f(ic, 16, 400), cap: f(ic, 10, 400), title: f("Segoe UI Variable Display", 28, 600) }
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [self.ui, self.bold, self.small, self.icon, self.cap, self.title] { unsafe { let _ = DeleteObject(f.into()); } }
    }
}

pub fn start_gdiplus() {
    let mut token = 0;
    let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
    unsafe { GdiplusStartup(&mut token, &input, null_mut()); }
}

/// Surface hors écran, copiée d'un coup à la fin : aucun scintillement.
pub struct Canvas { pub dc: HDC, g: *mut GpGraphics, bmp: HBITMAP, old: HGDIOBJ, dst: HDC, clip: RECT, pub dpi: i32 }
impl Canvas {
    pub fn new(dst: HDC, clip: RECT, size: RECT, dpi: i32) -> Canvas {
        unsafe {
            let dc = CreateCompatibleDC(Some(dst));
            let bmp = CreateCompatibleBitmap(dst, size.right.max(1), size.bottom.max(1));
            let old = SelectObject(dc, bmp.into());
            SetBkMode(dc, TRANSPARENT);
            let mut g = null_mut();
            GdipCreateFromHDC(dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            Canvas { dc, g, bmp, old, dst, clip, dpi }
        }
    }
    pub fn px(&self, v: i32) -> i32 { (v * self.dpi + 48) / 96 }
    pub fn fill(&self, r: RECT, c: u32) {
        unsafe {
            let b = CreateSolidBrush(cref(c));
            FillRect(self.dc, &r, b);
            let _ = DeleteObject(b.into());
        }
    }
    fn path(&self, r: RECT, radius: f32, top_only: bool, f: impl FnOnce(*mut GpPath)) {
        let (x, y, w, h, d) = (r.left as f32, r.top as f32, (r.right - r.left - 1) as f32, (r.bottom - r.top - 1) as f32, radius * 2.0);
        unsafe {
            let mut p = null_mut();
            GdipCreatePath(FillModeAlternate, &mut p);
            GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(p, x + w - d, y, d, d, 270.0, 90.0);
            if top_only {
                GdipAddPathLine(p, x + w, y + h + 1.0, x, y + h + 1.0);
            } else {
                GdipAddPathArc(p, x + w - d, y + h - d, d, d, 0.0, 90.0);
                GdipAddPathArc(p, x, y + h - d, d, d, 90.0, 90.0);
            }
            GdipClosePathFigure(p);
            f(p);
            GdipDeletePath(p);
        }
    }
    pub fn round(&self, r: RECT, radius: i32, c: u32) { self.round_ex(r, radius, c, false) }
    pub fn round_ex(&self, r: RECT, radius: i32, c: u32, top_only: bool) {
        self.path(r, self.px(radius) as f32, top_only, |p| unsafe {
            let mut b = null_mut();
            GdipCreateSolidFill(0xFF00_0000 | c, &mut b);
            GdipFillPath(self.g, b as *mut GpBrush, p);
            GdipDeleteBrush(b as *mut GpBrush);
        });
    }
    pub fn outline(&self, r: RECT, radius: i32, c: u32) {
        self.path(r, self.px(radius) as f32, false, |p| unsafe {
            let mut pen = null_mut();
            GdipCreatePen1(0xFF00_0000 | c, 1.0, UnitPixel, &mut pen);
            GdipDrawPath(self.g, pen, p);
            GdipDeletePen(pen);
        });
    }
    pub fn text(&self, s: &str, mut r: RECT, font: HFONT, c: u32, flags: DRAW_TEXT_FORMAT) {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        if v.is_empty() { return; }
        unsafe {
            SelectObject(self.dc, font.into());
            SetTextColor(self.dc, cref(c));
            DrawTextW(self.dc, &mut v, &mut r, flags | DT_NOPREFIX);
        }
    }
    pub fn left(&self, s: &str, r: RECT, font: HFONT, c: u32) { self.text(s, r, font, c, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS) }
    pub fn center(&self, s: &str, r: RECT, font: HFONT, c: u32) { self.text(s, r, font, c, DT_SINGLELINE | DT_VCENTER | DT_CENTER) }
    pub fn width(&self, s: &str, font: HFONT) -> i32 {
        let v: Vec<u16> = s.encode_utf16().collect();
        let mut z = SIZE::default();
        unsafe {
            SelectObject(self.dc, font.into());
            let _ = GetTextExtentPoint32W(self.dc, &v, &mut z);
        }
        z.cx
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        let c = self.clip;
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            GdipDeleteGraphics(self.g);
            let _ = BitBlt(self.dst, c.left, c.top, c.right - c.left, c.bottom - c.top, Some(self.dc), c.left, c.top, SRCCOPY);
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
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
