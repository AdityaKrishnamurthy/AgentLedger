//! Text through DirectWrite, drawn by a Direct2D DC render target straight
//! into the canvas's DIB. DirectWrite gives gamma-correct ClearType, real
//! font weights and Windows 11's variable UI font, where GDI renders thin,
//! uneven strokes that wash out on dark backgrounds.

use std::cell::RefCell;
use std::collections::HashMap;
use windows::core::PCWSTR;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;
use windows_numerics::Vector2;

/// A text style: family, weight and size. Cheap to copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Font(u32);

impl Font {
    pub fn id(self) -> u32 {
        self.0
    }
}

// DrawText-style flags, as the canvas already passes them.
const DT_CENTER: u32 = 0x1;
const DT_RIGHT: u32 = 0x2;
const DT_VCENTER: u32 = 0x4;
const DT_PATH_ELLIPSIS: u32 = 0x4000;
const DT_END_ELLIPSIS: u32 = 0x8000;

struct Style {
    format: IDWriteTextFormat,
    ellipsis: Option<IDWriteInlineObject>,
}

/// An off-screen DIB the size of one text box. Every label is rendered whole
/// here and only its visible part is copied into the canvas strip, so text
/// that straddles two strips is rasterised identically in both.
struct Scratch {
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    bmp: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    w: i32,
    h: i32,
}

impl Scratch {
    fn ensure(&mut self, w: i32, h: i32) -> bool {
        use windows_sys::Win32::Graphics::Gdi::*;
        if w <= self.w && h <= self.h && !self.bmp.is_null() {
            return true;
        }
        let (w, h) = (w.max(self.w).max(64), h.max(self.h).max(32));
        unsafe {
            if self.dc.is_null() {
                self.dc = CreateCompatibleDC(std::ptr::null_mut());
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(
                self.dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bmp.is_null() {
                return false;
            }
            SelectObject(self.dc, bmp);
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
            self.bmp = bmp;
        }
        self.w = w;
        self.h = h;
        true
    }
}

struct Engine {
    scratch: Scratch,
    dw: IDWriteFactory,
    d2d: ID2D1Factory,
    rt: Option<ID2D1DCRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    params: Option<IDWriteRenderingParams>,
    styles: Vec<Style>,
    by_key: HashMap<(String, i32, u32), Font>,
    families: HashMap<String, bool>,
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

// Release DirectWrite and Direct2D objects while Windows graphics services
// are still available, before thread-local teardown on process exit.
pub fn shutdown() {
    ENGINE.with(|slot| slot.borrow_mut().take());
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn with<T>(f: impl FnOnce(&mut Engine) -> Option<T>) -> Option<T> {
    ENGINE.with(|e| {
        let mut e = e.borrow_mut();
        if e.is_none() {
            *e = Engine::new();
        }
        e.as_mut().and_then(f)
    })
}

impl Engine {
    fn new() -> Option<Engine> {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let d2d: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            // Stronger contrast than the default keeps light-on-dark strokes solid.
            let params = dw
                .CreateCustomRenderingParams(
                    1.8,
                    1.0,
                    1.0,
                    DWRITE_PIXEL_GEOMETRY_RGB,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                )
                .ok();
            Some(Engine {
                scratch: Scratch {
                    dc: std::ptr::null_mut(),
                    bmp: std::ptr::null_mut(),
                    w: 0,
                    h: 0,
                },
                dw,
                d2d,
                rt: None,
                brush: None,
                params,
                styles: Vec::new(),
                by_key: HashMap::new(),
                families: HashMap::new(),
            })
        }
    }

    fn has_family(&mut self, name: &str) -> bool {
        if let Some(v) = self.families.get(name) {
            return *v;
        }
        let found = unsafe {
            let mut coll: Option<IDWriteFontCollection> = None;
            if self.dw.GetSystemFontCollection(&mut coll, false).is_err() {
                false
            } else if let Some(coll) = coll {
                let w = wide(name);
                let mut idx = 0u32;
                let mut exists = windows::core::BOOL(0);
                coll.FindFamilyName(PCWSTR(w.as_ptr()), &mut idx, &mut exists)
                    .is_ok()
                    && exists.as_bool()
            } else {
                false
            }
        };
        self.families.insert(name.to_string(), found);
        found
    }

    fn target(&mut self) -> Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
        if self.rt.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = unsafe { self.d2d.CreateDCRenderTarget(&props).ok()? };
            if let Some(p) = &self.params {
                unsafe { rt.SetTextRenderingParams(p) };
            }
            self.rt = Some(rt);
            self.brush = None;
        }
        let rt = self.rt.clone()?;
        if self.brush.is_none() {
            let c = D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            };
            self.brush = unsafe { rt.CreateSolidColorBrush(&c, None).ok() };
        }
        Some((rt, self.brush.clone()?))
    }

    fn layout(
        &self,
        text: &str,
        font: Font,
        w: f32,
        h: f32,
        flags: u32,
    ) -> Option<IDWriteTextLayout> {
        let st = self.styles.get(font.0 as usize)?;
        let s: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let l = self
                .dw
                .CreateTextLayout(&s, &st.format, w.max(1.0), h.max(1.0))
                .ok()?;
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = l.SetTextAlignment(if flags & DT_RIGHT != 0 {
                DWRITE_TEXT_ALIGNMENT_TRAILING
            } else if flags & DT_CENTER != 0 {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            let _ = l.SetParagraphAlignment(if flags & DT_VCENTER != 0 {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            });
            if flags & (DT_END_ELLIPSIS | DT_PATH_ELLIPSIS) != 0 {
                if let Some(sign) = &st.ellipsis {
                    // Paths keep their last component visible.
                    let (delimiter, count) = if flags & DT_PATH_ELLIPSIS != 0 {
                        ('\\' as u32, 1)
                    } else {
                        (0, 0)
                    };
                    let t = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter,
                        delimiterCount: count,
                    };
                    let _ = l.SetTrimming(&t, sign);
                }
            }
            Some(l)
        }
    }
}

/// A font from the system collection, falling back to Segoe UI when the
/// family is missing (Windows 10 has no Segoe UI Variable).
pub fn font(px: f32, weight: i32, family: &str) -> Font {
    with(|e| {
        let fam = if e.has_family(family) {
            family.to_string()
        } else {
            fallback(family).to_string()
        };
        let key = (fam.clone(), weight, px.to_bits());
        if let Some(f) = e.by_key.get(&key) {
            return Some(*f);
        }
        let w = wide(&fam);
        let locale = wide("en-us");
        let format = unsafe {
            e.dw.CreateTextFormat(
                PCWSTR(w.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px.max(1.0),
                PCWSTR(locale.as_ptr()),
            )
            .ok()?
        };
        let ellipsis = unsafe { e.dw.CreateEllipsisTrimmingSign(&format).ok() };
        e.styles.push(Style { format, ellipsis });
        let f = Font((e.styles.len() - 1) as u32);
        e.by_key.insert(key, f);
        Some(f)
    })
    .unwrap_or(Font(u32::MAX))
}

fn fallback(family: &str) -> &'static str {
    if family.contains("Icons") || family.contains("MDL2") {
        "Segoe MDL2 Assets"
    } else {
        "Segoe UI"
    }
}

pub fn has_family(name: &str) -> bool {
    with(|e| Some(e.has_family(name))).unwrap_or(false)
}

/// Advance width of `text`, in pixels.
pub fn measure(text: &str, font: Font) -> i32 {
    if text.is_empty() {
        return 0;
    }
    with(|e| {
        let l = e.layout(text, font, 100_000.0, 1000.0, 0)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { l.GetMetrics(&mut m).ok()? };
        Some(m.widthIncludingTrailingWhitespace.ceil() as i32)
    })
    .unwrap_or(0)
}

/// Draws `text` into `dc` inside `r`, clipped to `clip` (both in DC pixels).
/// `color` is 0xAARRGGBB. ClearType needs an opaque destination, which the
/// canvas always is; `cleartype: false` gives greyscale (for exported images).
#[allow(
    clippy::too_many_arguments,
    reason = "The Windows drawing entry point takes separate bounds, clip, and text attributes."
)]
pub fn draw(
    dc: *mut core::ffi::c_void,
    r: (i32, i32, i32, i32),
    clip: (i32, i32, i32, i32),
    text: &str,
    font: Font,
    color: u32,
    flags: u32,
    cleartype: bool,
) {
    let (l, t) = (r.0.max(clip.0), r.1.max(clip.1));
    let (rr, b) = (
        (r.0 + r.2).min(clip.0 + clip.2),
        (r.1 + r.3).min(clip.1 + clip.3),
    );
    if rr <= l || b <= t || text.is_empty() {
        return;
    }
    with(|e| {
        use windows_sys::Win32::Graphics::Gdi::{BitBlt, GdiFlush, SRCCOPY};
        let layout = e.layout(text, font, r.2 as f32, r.3 as f32, flags)?;
        let (rt, brush) = e.target()?;
        if !e.scratch.ensure(r.2, r.3) {
            return None;
        }
        let sdc = e.scratch.dc;
        let (vx, vy, vw, vh) = (l - r.0, t - r.1, rr - l, b - t);
        // Background in, so ClearType blends against what is really there.
        unsafe { BitBlt(sdc, vx, vy, vw, vh, dc as _, l, t, SRCCOPY) };
        let bound = RECT {
            left: 0,
            top: 0,
            right: r.2,
            bottom: r.3,
        };
        let ch = |s: u32| ((color >> s) & 0xFF) as f32 / 255.0;
        let c = D2D1_COLOR_F {
            r: ch(16),
            g: ch(8),
            b: ch(0),
            a: ((color >> 24) & 0xFF) as f32 / 255.0,
        };
        unsafe {
            rt.BindDC(HDC(sdc as _), &bound).ok()?;
            rt.BeginDraw();
            rt.SetTextAntialiasMode(if cleartype {
                D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE
            } else {
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            });
            brush.SetColor(&c);
            let origin = Vector2 { X: 0.0, Y: 0.0 };
            rt.DrawTextLayout(origin, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            if rt.EndDraw(None, None).is_err() {
                // Device lost or similar: rebuild on the next call.
                e.rt = None;
                e.brush = None;
                return None;
            }
            GdiFlush();
            BitBlt(dc as _, l, t, vw, vh, sdc, vx, vy, SRCCOPY);
        }
        Some(())
    });
}
