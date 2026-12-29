//! A tiny software canvas. Shapes are rasterised straight into a 32-bit DIB
//! with analytic anti-aliasing; text goes through DirectWrite (see `text`).
//!
//! The canvas is a horizontal *strip*, not a full frame: a frame is drawn
//! strip by strip and each strip is blitted to the window. Drawing code uses
//! window coordinates and never needs to know; the canvas offsets and clips.
//! This keeps the back buffer near half a megabyte even on 4K screens.

pub use crate::text::Font;
#[cfg(target_os = "windows")]
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct R {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl R {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> R {
        R { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, dx: i32, dy: i32) -> R {
        R::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2 * dx).max(0),
            (self.h - 2 * dy).max(0),
        )
    }
    pub fn intersect(&self, o: &R) -> R {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        R::new(x, y, (r - x).max(0), (b - y).max(0))
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

#[cfg(target_os = "windows")]
pub fn colorref(c: u32) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

/// `c` with its alpha replaced (0-255).
pub fn alpha(c: u32, a: u32) -> u32 {
    (c & 0x00FF_FFFF) | (a.min(255) << 24)
}

#[inline]
fn mix(d: u32, c: u32, a: u32) -> u32 {
    // a in 0..=256
    let inv = 256 - a;
    let rb = (((c & 0x00FF_00FF) * a + (d & 0x00FF_00FF) * inv) >> 8) & 0x00FF_00FF;
    let g = (((c & 0x0000_FF00) * a + (d & 0x0000_FF00) * inv) >> 8) & 0x0000_FF00;
    0xFF00_0000 | rb | g
}

/// A fast non-cryptographic hash (FNV-style over 64-bit words).
struct Hash(u64);

impl Hash {
    fn new() -> Hash {
        Hash(0xcbf2_9ce4_8422_2325)
    }
    #[inline]
    fn u32(&mut self, x: u32) {
        self.0 = (self.0 ^ x as u64)
            .wrapping_mul(0x0000_0100_0000_01b3)
            .rotate_left(5);
    }
    fn str(&mut self, s: &str) {
        for b in s.bytes() {
            self.u32(b as u32);
        }
        self.u32(0xFFFF_FFFF);
    }
}

struct TextCache {
    map: std::collections::HashMap<u64, Vec<u32>>,
    pixels: usize,
}

/// About 6 MB of rendered labels; cleared wholesale when full.
const TEXT_CACHE_PIXELS: usize = 1_500_000;

thread_local! {
    static TEXT_CACHE: std::cell::RefCell<TextCache> =
        std::cell::RefCell::new(TextCache { map: std::collections::HashMap::new(), pixels: 0 });
}

pub struct Canvas {
    #[cfg(target_os = "windows")]
    pub dc: HDC,
    #[cfg(target_os = "windows")]
    bmp: HBITMAP,
    #[cfg(target_os = "windows")]
    old: HGDIOBJ,
    #[cfg(target_os = "windows")]
    px: *mut u32,
    #[cfg(target_os = "linux")]
    pixels: Vec<u32>,
    /// Cached Cairo context over `pixels` for text, keyed by (ptr, stride, rows);
    /// creating a surface per label churns the allocator.
    #[cfg(target_os = "linux")]
    text_ctx: Option<(usize, i32, i32, gtk::cairo::Context)>,
    stride: i32,
    rows: i32,
    /// Logical width being drawn (the window width).
    pub w: i32,
    /// Window y of the strip's first row.
    pub oy: i32,
    /// Strip height.
    pub sh: i32,
    clip: R,
    /// Drawing scale for the shape and text calls: the export card draws in
    /// 1200x630 coordinates and renders at 2x. The window always uses 1.
    pub zoom: i32,
}

impl Canvas {
    #[cfg(target_os = "windows")]
    pub fn new() -> Canvas {
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        unsafe {
            SetBkMode(dc, TRANSPARENT as i32);
        }
        Canvas {
            dc,
            bmp: std::ptr::null_mut(),
            old: std::ptr::null_mut(),
            px: std::ptr::null_mut(),
            stride: 0,
            rows: 0,
            w: 0,
            oy: 0,
            sh: 0,
            clip: R::default(),
            zoom: 1,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn new() -> Self {
        Self {
            pixels: Vec::new(),
            text_ctx: None,
            stride: 0,
            rows: 0,
            w: 0,
            oy: 0,
            sh: 0,
            clip: R::default(),
            zoom: 1,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn ensure(&mut self, w: i32, h: i32) {
        self.w = w;
        if w > self.stride || h > self.rows {
            // The cached Cairo surface wraps `pixels`; drop it before any realloc.
            self.text_ctx = None;
            self.stride = w;
            self.rows = h;
            self.pixels.resize(w as usize * h as usize, 0);
        }
    }

    #[cfg(target_os = "windows")]
    fn ready(&self) -> bool {
        !self.px.is_null()
    }

    #[cfg(target_os = "linux")]
    fn ready(&self) -> bool {
        !self.pixels.is_empty()
    }

    fn z(&self, r: R) -> R {
        if self.zoom == 1 {
            r
        } else {
            R::new(
                r.x * self.zoom,
                r.y * self.zoom,
                r.w * self.zoom,
                r.h * self.zoom,
            )
        }
    }

    /// Makes sure a `w` x `h` strip fits, growing the DIB only when needed.
    #[cfg(target_os = "windows")]
    pub fn ensure(&mut self, w: i32, h: i32) {
        self.w = w;
        if w <= self.stride && h <= self.rows && !self.bmp.is_null() {
            return;
        }
        unsafe {
            if !self.bmp.is_null() {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bmp);
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w.max(1);
            bmi.bmiHeader.biHeight = -h.max(1);
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mut bits = std::ptr::null_mut();
            self.bmp = CreateDIBSection(
                self.dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            self.px = bits as *mut u32;
            self.old = SelectObject(self.dc, self.bmp);
        }
        self.stride = w.max(1);
        self.rows = h.max(1);
    }

    pub fn begin(&mut self, oy: i32, sh: i32) {
        self.oy = oy;
        self.sh = sh;
        self.reset_clip();
    }

    pub fn strip(&self) -> R {
        R::new(0, self.oy, self.w, self.sh)
    }

    pub fn set_clip(&mut self, r: R) {
        self.clip = r.intersect(&self.strip());
        #[cfg(target_os = "windows")]
        unsafe {
            let rgn = CreateRectRgn(
                self.clip.x,
                self.clip.y - self.oy,
                self.clip.right(),
                self.clip.bottom() - self.oy,
            );
            SelectClipRgn(self.dc, rgn);
            DeleteObject(rgn);
        }
    }

    pub fn reset_clip(&mut self) {
        let s = self.strip();
        self.set_clip(s);
    }

    pub fn visible(&self, r: &R) -> bool {
        !r.intersect(&self.clip).is_empty()
    }

    #[inline]
    fn put(&mut self, x: i32, y: i32, c: u32, a: u32) {
        let i = ((y - self.oy) * self.stride + x) as usize;
        #[cfg(target_os = "windows")]
        unsafe {
            let p = self.px.add(i);
            *p = if a >= 256 {
                c | 0xFF00_0000
            } else {
                mix(*p, c, a)
            };
        }
        #[cfg(target_os = "linux")]
        {
            let p = &mut self.pixels[i];
            *p = if a >= 256 {
                c | 0xFF00_0000
            } else {
                mix(*p, c, a)
            };
        }
    }

    pub fn fill(&mut self, r: R, c: u32) {
        let r = self.z(r).intersect(&self.clip);
        if r.is_empty() || !self.ready() {
            return;
        }
        #[cfg(target_os = "windows")]
        unsafe {
            GdiFlush()
        };
        let a = ((c >> 24) * 256 + 127) / 255;
        if a >= 256 {
            let solid = c | 0xFF00_0000;
            for y in r.y..r.bottom() {
                self.row_slice_mut(y, r.x, r.w).fill(solid);
            }
            return;
        }
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                self.put(x, y, c, a);
            }
        }
    }

    /// Anti-aliased rounded rectangle.
    pub fn rrect(&mut self, r: R, radius: f32, c: u32) {
        let (r, radius) = (self.z(r), radius * self.zoom as f32);
        let vis = r.intersect(&self.clip);
        if vis.is_empty() || !self.ready() {
            return;
        }
        #[cfg(target_os = "windows")]
        unsafe {
            GdiFlush()
        };
        let rad = radius.min(r.w as f32 / 2.0).min(r.h as f32 / 2.0).max(0.0);
        let ca = (c >> 24) as f32 / 255.0;
        let (l, t) = (r.x as f32 + rad, r.y as f32 + rad);
        let (rt, b) = (r.right() as f32 - rad, r.bottom() as f32 - rad);
        let full = ((c >> 24) * 256 + 127) / 255;
        for y in vis.y..vis.bottom() {
            let py = y as f32 + 0.5;
            let dy = if py < t {
                t - py
            } else if py > b {
                py - b
            } else {
                0.0
            };
            if dy == 0.0 {
                // Opaque middle of the row: one slice fill.
                let (mut x0, mut x1) = (vis.x, vis.right());
                if full >= 256 {
                    let il = ((l - 0.5).ceil() as i32).max(vis.x);
                    let ir = ((rt + 0.5).floor() as i32).min(vis.right());
                    if ir > il {
                        self.row_slice_mut(y, il, ir - il).fill(c | 0xFF00_0000);
                        for x in vis.x..il {
                            let px = x as f32 + 0.5;
                            let dx = if px < l { l - px } else { 0.0 };
                            let cov = if dx == 0.0 {
                                1.0
                            } else {
                                (rad - dx + 0.5).clamp(0.0, 1.0)
                            };
                            self.put(
                                x,
                                y,
                                c,
                                if cov >= 1.0 {
                                    full
                                } else {
                                    (cov * ca * 256.0) as u32
                                },
                            );
                        }
                        x0 = ir;
                        x1 = vis.right();
                    }
                }
                for x in x0..x1 {
                    let px = x as f32 + 0.5;
                    let dx = if px < l {
                        l - px
                    } else if px > rt {
                        px - rt
                    } else {
                        0.0
                    };
                    let cov = if dx == 0.0 {
                        1.0
                    } else {
                        (rad - dx + 0.5).clamp(0.0, 1.0)
                    };
                    self.put(
                        x,
                        y,
                        c,
                        if cov >= 1.0 {
                            full
                        } else {
                            (cov * ca * 256.0) as u32
                        },
                    );
                }
                continue;
            }
            for x in vis.x..vis.right() {
                let px = x as f32 + 0.5;
                let dx = if px < l {
                    l - px
                } else if px > rt {
                    px - rt
                } else {
                    0.0
                };
                let d = (dx * dx + dy * dy).sqrt() - rad;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(
                        x,
                        y,
                        c,
                        if cov >= 1.0 {
                            full
                        } else {
                            (cov * ca * 256.0) as u32
                        },
                    );
                }
            }
        }
    }

    /// A filled rounded box with a 1px border (border drawn first, fill inset).
    pub fn panel(&mut self, r: R, radius: f32, fill: u32, border: u32) {
        let z = self.zoom;
        self.zoom = 1;
        let (r, radius) = (
            R::new(r.x * z, r.y * z, r.w * z, r.h * z),
            radius * z as f32,
        );
        self.rrect(r, radius, border);
        self.rrect(r.inset(z, z), (radius - z as f32).max(0.0), fill);
        self.zoom = z;
    }

    /// A soft radial glow: `max_alpha` at the centre fading to nothing at `radius`.
    pub fn glow(&mut self, cx: i32, cy: i32, radius: i32, c: u32, max_alpha: f32) {
        let (cx, cy, radius) = (cx * self.zoom, cy * self.zoom, radius * self.zoom);
        let r = R::new(cx - radius, cy - radius, radius * 2, radius * 2).intersect(&self.clip);
        if r.is_empty() || !self.ready() {
            return;
        }
        #[cfg(target_os = "windows")]
        unsafe {
            GdiFlush()
        };
        let rad = radius as f32;
        for y in r.y..r.bottom() {
            let dy = y as f32 + 0.5 - cy as f32;
            for x in r.x..r.right() {
                let dx = x as f32 + 0.5 - cx as f32;
                let d = (dx * dx + dy * dy).sqrt() / rad;
                if d < 1.0 {
                    let a = max_alpha * (1.0 - d) * (1.0 - d);
                    self.put(x, y, c, (a * 256.0) as u32);
                }
            }
        }
    }

    pub fn circle(&mut self, cx: i32, cy: i32, radius: i32, c: u32) {
        self.rrect(
            R::new(cx - radius, cy - radius, radius * 2, radius * 2),
            radius as f32,
            c,
        );
    }

    pub fn text(&mut self, s: &str, r: R, font: Font, c: u32, fmt: u32) {
        let r = self.z(r);
        if s.is_empty() || !self.visible(&r) || !self.ready() {
            return;
        }
        let v = r.intersect(&self.clip);
        if v.is_empty() {
            return;
        }
        #[cfg(target_os = "windows")]
        unsafe {
            GdiFlush()
        };
        // Rendered labels are cached by their text, style, box and the exact
        // background under them, so an unchanged label costs one copy.
        let mut h = Hash::new();
        h.str(s);
        for x in [
            font.id(),
            c,
            fmt,
            r.w as u32,
            r.h as u32,
            (v.x - r.x) as u32,
            (v.y - r.y) as u32,
            v.w as u32,
            v.h as u32,
            self.zoom as u32,
        ] {
            h.u32(x);
        }
        for y in v.y..v.bottom() {
            for px in self.row_slice(y, v.x, v.w) {
                h.u32(*px);
            }
        }
        let key = h.0;
        let hit = TEXT_CACHE.with(|tc| {
            let tc = tc.borrow();
            if let Some(pix) = tc.map.get(&key) {
                for (i, y) in (v.y..v.bottom()).enumerate() {
                    let src = &pix[i * v.w as usize..(i + 1) * v.w as usize];
                    self.row_slice_mut(y, v.x, v.w).copy_from_slice(src);
                }
                true
            } else {
                false
            }
        });
        if hit {
            return;
        }
        #[cfg(target_os = "windows")]
        let cl = self.clip;
        #[cfg(target_os = "windows")]
        crate::text::draw(
            self.dc as *mut _,
            (r.x, r.y - self.oy, r.w, r.h),
            (cl.x, cl.y - self.oy, cl.w, cl.h),
            s,
            font,
            c,
            fmt | DT_SINGLELINE,
            self.zoom == 1,
        );
        #[cfg(target_os = "windows")]
        unsafe {
            GdiFlush()
        };
        #[cfg(target_os = "linux")]
        {
            let rect = R::new(r.x, r.y - self.oy, r.w, r.h);
            let clip = R::new(v.x, v.y - self.oy, v.w, v.h);
            self.paint_text(rect, clip, s, font, c, fmt);
        }
        let mut pix = Vec::with_capacity((v.w * v.h) as usize);
        for y in v.y..v.bottom() {
            pix.extend_from_slice(self.row_slice(y, v.x, v.w));
        }
        TEXT_CACHE.with(|tc| {
            let mut tc = tc.borrow_mut();
            tc.pixels += pix.len();
            if tc.pixels > TEXT_CACHE_PIXELS {
                // Replace, don't clear: `clear` keeps the freed buckets resident.
                tc.map = std::collections::HashMap::new();
                tc.pixels = pix.len();
            }
            tc.map.insert(key, pix);
        });
    }

    fn row_slice(&self, y: i32, x: i32, w: i32) -> &[u32] {
        #[cfg(target_os = "windows")]
        unsafe {
            std::slice::from_raw_parts(
                self.px.add(((y - self.oy) * self.stride + x) as usize),
                w as usize,
            )
        }
        #[cfg(target_os = "linux")]
        {
            let offset = ((y - self.oy) * self.stride + x) as usize;
            &self.pixels[offset..offset + w as usize]
        }
    }

    fn row_slice_mut(&mut self, y: i32, x: i32, w: i32) -> &mut [u32] {
        #[cfg(target_os = "windows")]
        unsafe {
            std::slice::from_raw_parts_mut(
                self.px.add(((y - self.oy) * self.stride + x) as usize),
                w as usize,
            )
        }
        #[cfg(target_os = "linux")]
        {
            let offset = ((y - self.oy) * self.stride + x) as usize;
            &mut self.pixels[offset..offset + w as usize]
        }
    }

    pub fn measure(&self, s: &str, font: Font) -> i32 {
        (crate::text::measure(s, font) + self.zoom - 1) / self.zoom
    }

    /// Copies the strip to `dst` at its window position.
    #[cfg(target_os = "windows")]
    pub fn blit(&self, dst: HDC) {
        unsafe {
            BitBlt(dst, 0, self.oy, self.w, self.sh, self.dc, 0, 0, SRCCOPY);
        }
    }

    #[cfg(target_os = "linux")]
    fn paint_text(&mut self, rect: R, clip: R, text: &str, font: Font, color: u32, format: u32) {
        use gtk::cairo::{Context, Format, ImageSurface};

        let key = (self.pixels.as_ptr() as usize, self.stride, self.rows);
        let fresh = matches!(&self.text_ctx, Some((p, s, r, _)) if (*p, *s, *r) == key);
        if !fresh {
            self.text_ctx = None;
            // SAFETY: pixels is exclusively borrowed and holds stride * rows
            // entries; the cached surface only wraps that memory, is dropped
            // in `ensure` before any realloc, and is released with the canvas.
            let surface = unsafe {
                ImageSurface::create_for_data_unsafe(
                    self.pixels.as_mut_ptr().cast(),
                    Format::Rgb24,
                    self.stride,
                    self.rows,
                    self.stride * 4,
                )
            };
            if let Ok(surface) = surface {
                if let Ok(context) = Context::new(&surface) {
                    self.text_ctx = Some((key.0, key.1, key.2, context));
                }
            }
        }
        if let Some((_, _, _, context)) = &self.text_ctx {
            crate::text::draw(context, rect, clip, text, font, color, format);
            context.target().flush();
        }
    }

    #[cfg(target_os = "linux")]
    pub fn blit(&self, dst: &gtk::cairo::Context) -> Result<(), gtk::cairo::Error> {
        use gtk::cairo::{Format, ImageSurface};

        if self.w <= 0 || self.sh <= 0 || self.pixels.len() < (self.stride * self.sh) as usize {
            return Ok(());
        }
        // SAFETY: the buffer outlives the surface (dropped before return),
        // the surface is only read by `paint`, and `&self` prevents mutation
        // while it exists. Zero copy: no per-strip allocation per frame.
        let surface = unsafe {
            ImageSurface::create_for_data_unsafe(
                self.pixels.as_ptr().cast::<u8>().cast_mut(),
                Format::Rgb24,
                self.w,
                self.sh,
                self.stride * 4,
            )?
        };
        dst.save()?;
        dst.rectangle(
            0.0,
            f64::from(self.oy),
            f64::from(self.w),
            f64::from(self.sh),
        );
        dst.clip();
        let painted = dst
            .set_source_surface(&surface, 0.0, f64::from(self.oy))
            .and_then(|()| dst.paint());
        dst.restore()?;
        painted
    }

    /// Row `y` (strip-relative) as BGRA pixels, for image export.
    pub fn row(&self, y: i32) -> &[u32] {
        #[cfg(target_os = "windows")]
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts(self.px.add((y * self.stride) as usize), self.w as usize)
        }
        #[cfg(target_os = "linux")]
        self.row_slice(y + self.oy, 0, self.w)
    }
}

#[cfg(target_os = "windows")]
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if !self.bmp.is_null() {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bmp);
            }
            DeleteDC(self.dc);
        }
    }
}

#[cfg(target_os = "windows")]
pub const LEFT: u32 = DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS;
#[cfg(target_os = "windows")]
pub const RIGHT: u32 = DT_RIGHT | DT_VCENTER | DT_END_ELLIPSIS;
#[cfg(target_os = "windows")]
pub const CENTER: u32 = DT_CENTER | DT_VCENTER;
#[cfg(target_os = "windows")]
pub const PATH: u32 = DT_LEFT | DT_VCENTER | DT_PATH_ELLIPSIS;

#[cfg(target_os = "linux")]
pub const LEFT: u32 = 0;
#[cfg(target_os = "linux")]
pub const RIGHT: u32 = 1;
#[cfg(target_os = "linux")]
pub const CENTER: u32 = 2;
#[cfg(target_os = "linux")]
pub const PATH: u32 = 3;

/// A DirectWrite font for canvas text.
pub fn font(px: f32, weight: i32, face: &str) -> Font {
    crate::text::font(px, weight, face)
}

/// A GDI font, only for the native edit boxes.
#[cfg(target_os = "windows")]
pub fn gdi_font(px: f32, weight: i32, face: &str) -> HFONT {
    let f: Vec<u16> = face.encode_utf16().chain(Some(0)).collect();
    unsafe {
        CreateFontW(
            -(px.round() as i32),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            f.as_ptr(),
        )
    }
}

/// Every font the UI uses, rebuilt when the DPI changes.
pub struct Fonts {
    pub body: Font,
    pub body_md: Font,
    pub body_sb: Font,
    pub small: Font,
    pub small_md: Font,
    pub tiny: Font,
    pub cap: Font,
    pub h1: Font,
    pub num: Font,
    pub icon: Font,
    pub icon_sm: Font,
    /// For the native edit boxes.
    #[cfg(target_os = "windows")]
    pub edit: HFONT,
}

#[cfg(target_os = "windows")]
pub const UI_FACE: &str = "Segoe UI";

/// Windows 11's UI font comes in optical sizes: a Small cut for captions, Text
/// for body copy and Display for big numbers. Falls back to Segoe UI on
/// Windows 10 (DirectWrite does the fallback).
pub struct Faces {
    pub small: &'static str,
    pub text: &'static str,
    pub display: &'static str,
    pub icons: &'static str,
}

#[cfg(target_os = "windows")]
pub fn faces() -> &'static Faces {
    static F: std::sync::OnceLock<Faces> = std::sync::OnceLock::new();
    F.get_or_init(|| Faces {
        small: "Segoe UI Variable Small",
        text: "Segoe UI Variable Text",
        display: "Segoe UI Variable Display",
        icons: if crate::text::has_family("Segoe Fluent Icons") {
            "Segoe Fluent Icons"
        } else {
            "Segoe MDL2 Assets"
        },
    })
}

#[cfg(target_os = "linux")]
pub fn faces() -> &'static Faces {
    static FACES: Faces = Faces {
        small: "sans-serif",
        text: "sans-serif",
        display: "sans-serif",
        icons: "sans-serif",
    };
    &FACES
}

impl Fonts {
    pub fn new(s: f32) -> Fonts {
        let f = faces();
        Fonts {
            body: font(14.0 * s, 400, f.text),
            body_md: font(14.0 * s, 500, f.text),
            body_sb: font(14.0 * s, 600, f.text),
            small: font(12.5 * s, 400, f.text),
            small_md: font(12.5 * s, 600, f.text),
            tiny: font(12.0 * s, 400, f.small),
            cap: font(11.0 * s, 600, f.small),
            h1: font(22.0 * s, 600, f.display),
            num: font(28.0 * s, 600, f.display),
            icon: font(15.0 * s, 400, f.icons),
            icon_sm: font(12.0 * s, 400, f.icons),
            #[cfg(target_os = "windows")]
            edit: gdi_font(
                14.0 * s,
                400,
                if crate::text::has_family(f.text) {
                    f.text
                } else {
                    UI_FACE
                },
            ),
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.edit);
        }
    }
}
