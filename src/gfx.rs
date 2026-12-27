//! Drawing. Everything goes into one memory bitmap the size of the window: no GPU, no toolkit.
//! Text and icons are drawn by Windows (GDI), shapes and pictures by the code below.
use crate::util::wide;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
pub fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn has(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

/// 0xRRGGBB
pub type Col = u32;

/// `a` with `f` (0..1) of `b` mixed in.
pub fn mix(a: Col, b: Col, f: f32) -> Col {
    let f = (f.clamp(0.0, 1.0) * 256.0) as i32;
    let ch = |s: u32| {
        let (x, y) = ((a >> s & 255) as i32, (b >> s & 255) as i32);
        ((x + ((y - x) * f >> 8)) as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Text,
    Bold,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A picture, already scaled: premultiplied 0xAARRGGBB.
pub struct Pic {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

/// The logo's squares on a 5 by 5 grid: a V, and its tip (the last one) in the accent colour.
pub const LOGO: [(i32, i32); 9] = [(0, 0), (4, 0), (0, 1), (4, 1), (1, 2), (3, 2), (1, 3), (3, 3), (2, 4)];

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    dc: HDC,
    bmp: HBITMAP,
    first_bmp: HGDIOBJ,
    bits: *mut u32,
    fonts: RefCell<HashMap<(Face, i32, &'static str), HFONT>>,
    pending: Cell<bool>, // GDI batches its drawing; flush before touching pixels directly
    clip: Cell<Rect>,
}

impl Canvas {
    #[cfg(test)]
    pub fn save_png(&self, file: &std::path::Path) {
        unsafe { GdiFlush() };
        let px = unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize) };
        let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        let mut e = png::Encoder::new(std::fs::File::create(file).unwrap(), self.w as u32, self.h as u32);
        e.set_color(png::ColorType::Rgb);
        e.write_header().unwrap().write_image_data(&rgb).unwrap();
    }
    pub fn new() -> Canvas {
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        let mut c = Canvas {
            w: 0,
            h: 0,
            dc,
            bmp: std::ptr::null_mut(),
            first_bmp: std::ptr::null_mut(),
            bits: std::ptr::null_mut(),
            fonts: RefCell::new(HashMap::new()),
            pending: Cell::new(false),
            clip: Cell::new(Rect::default()),
        };
        c.resize(1, 1);
        c
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == (self.w, self.h) {
            return;
        }
        unsafe {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top row first
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(self.dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                return; // out of memory: keep drawing at the old size
            }
            let old = SelectObject(self.dc, bmp as HGDIOBJ);
            if self.bmp.is_null() {
                self.first_bmp = old;
            } else {
                DeleteObject(self.bmp as HGDIOBJ);
            }
            (self.bmp, self.bits, self.w, self.h) = (bmp, bits as *mut u32, w, h);
            SetBkMode(self.dc, TRANSPARENT as _);
        }
        self.unclip();
    }

    pub fn show(&self, to: HDC) {
        unsafe { BitBlt(to, 0, 0, self.w, self.h, self.dc, 0, 0, SRCCOPY) };
    }

    // ---- clipping

    pub fn clip(&self, r: Rect) {
        let x = r.x.max(0);
        let y = r.y.max(0);
        let r = rect(x, y, (r.right().min(self.w) - x).max(0), (r.bottom().min(self.h) - y).max(0));
        self.clip.set(r);
        unsafe {
            let rgn = CreateRectRgn(r.x, r.y, r.right(), r.bottom());
            SelectClipRgn(self.dc, rgn);
            DeleteObject(rgn as HGDIOBJ);
        }
    }
    pub fn unclip(&self) {
        self.clip(rect(0, 0, self.w, self.h));
    }

    pub fn clipped(&self) -> Rect {
        self.clip.get()
    }

    /// The part of `r` that's visible, as x0, y0, x1, y1.
    fn visible(&self, r: Rect) -> (i32, i32, i32, i32) {
        let c = self.clip.get();
        (r.x.max(c.x), r.y.max(c.y), r.right().min(c.right()), r.bottom().min(c.bottom()))
    }

    /// One row of pixels. `y` and the range must come from `visible`.
    fn row(&self, y: i32, x0: i32, x1: i32) -> &mut [u32] {
        if self.pending.replace(false) {
            unsafe { GdiFlush() };
        }
        debug_assert!(y >= 0 && y < self.h && x0 >= 0 && x1 <= self.w && x0 <= x1);
        unsafe { std::slice::from_raw_parts_mut(self.bits.offset(y as isize * self.w as isize + x0 as isize), (x1 - x0) as usize) }
    }

    // ---- shapes

    pub fn fill(&self, r: Rect, c: Col) {
        let (x0, y0, x1, y1) = self.visible(r);
        if x0 < x1 {
            (y0..y1).for_each(|y| self.row(y, x0, x1).fill(c));
        }
    }

    /// Fill with `cover(x, y)` (0..1) of the colour at each pixel's centre.
    fn shade(&self, r: Rect, c: Col, cover: impl Fn(f32, f32) -> f32) {
        let (x0, y0, x1, y1) = self.visible(r);
        if x0 >= x1 {
            return;
        }
        for y in y0..y1 {
            for (i, p) in self.row(y, x0, x1).iter_mut().enumerate() {
                let a = cover((x0 + i as i32) as f32 + 0.5, y as f32 + 0.5);
                if a > 0.004 {
                    *p = mix(*p & 0xffffff, c, a);
                }
            }
        }
    }

    pub fn tint(&self, r: Rect, c: Col, a: f32) {
        let k = (a.clamp(0.0, 1.0) * 256.0) as u32;
        let (x0, y0, x1, y1) = self.visible(r);
        if x0 >= x1 || k == 0 {
            return;
        }
        // red and blue together, green on its own: two multiplications a pixel
        let (rb, g) = ((c & 0xff00ff) * k, (c & 0xff00) * k);
        for y in y0..y1 {
            for p in self.row(y, x0, x1) {
                let q = *p;
                *p = ((q & 0xff00ff) * (256 - k) + rb >> 8 & 0xff00ff) | ((q & 0xff00) * (256 - k) + g >> 8 & 0xff00);
            }
        }
    }

    /// The logo with squares of `s` pixels, faded by `a`.
    pub fn logo(&self, x: i32, y: i32, s: i32, a: f32) {
        for (i, (cx, cy)) in LOGO.into_iter().enumerate() {
            let c = if i + 1 == LOGO.len() { crate::ui::pal().blue } else { crate::ui::pal().text };
            self.tint(rect(x + cx * s, y + cy * s, s, s), c, a);
        }
    }
    /// A hollow box.
    pub fn outline(&self, r: Rect, th: i32, c: Col) {
        for e in [rect(r.x, r.y, r.w, th), rect(r.x, r.bottom() - th, r.w, th), rect(r.x, r.y, th, r.h), rect(r.right() - th, r.y, th, r.h)] {
            self.fill(e, c);
        }
    }
    /// A small triangle pointing up or down.
    pub fn tri(&self, r: Rect, up: bool, c: Col) {
        self.shade(r, c, |x, y| {
            let f = (y - r.y as f32) / r.h as f32;
            let half = r.w as f32 / 2.0 * if up { f } else { 1.0 - f };
            (half + 0.5 - (x - r.x as f32 - r.w as f32 / 2.0).abs()).clamp(0.0, 1.0)
        });
    }

    // ---- pictures

    pub fn pic(&self, p: &Pic, x: i32, y: i32, alpha: f32) {
        let (x0, y0, x1, y1) = self.visible(rect(x, y, p.w, p.h));
        if x0 >= x1 {
            return;
        }
        let k = (alpha.clamp(0.0, 1.0) * 256.0) as u32;
        for yy in y0..y1 {
            let from = ((yy - y) * p.w + (x0 - x)) as usize;
            let src = &p.px[from..from + (x1 - x0) as usize];
            for (d, s) in self.row(yy, x0, x1).iter_mut().zip(src) {
                let left = 255 - ((s >> 24) * k >> 8);
                let ch = |sh: u32| (((s >> sh & 255) * k >> 8) + (*d >> sh & 255) * left / 255).min(255) << sh;
                *d = ch(16) | ch(8) | ch(0);
            }
        }
    }

    // ---- text

    /// Sizes are Mono's; other looks draw a little bigger.
    fn scaled(size: i32) -> i32 {
        (size as f32 * crate::ui::pal().scale).round() as i32
    }
    fn font(&self, face: Face, size: i32) {
        let look = crate::ui::pal();
        let size = Self::scaled(size);
        let mut fonts = self.fonts.borrow_mut();
        if fonts.len() > 60 {
            unsafe {
                SelectObject(self.dc, GetStockObject(SYSTEM_FONT));
                fonts.drain().for_each(|(_, f)| { DeleteObject(f as HGDIOBJ); });
            }
        }
        let f = *fonts.entry((face, size, look.name)).or_insert_with(|| {
            let (name, weight) = match face {
                Face::Text => (look.font, 400),
                Face::Bold => (look.bold, 600),
            };
            let make = |name: &str| unsafe {
                CreateFontW(-size, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _,
                            CLIP_DEFAULT_PRECIS as _, CLEARTYPE_QUALITY as _, 0, wide(name).as_ptr())
            };
            let f = make(name);
            // Windows 10 may not have it, and would quietly pick some other font
            let mut got = [0u16; 64];
            let n = unsafe {
                SelectObject(self.dc, f as HGDIOBJ);
                GetTextFaceW(self.dc, 64, got.as_mut_ptr())
            };
            let family = name.split(' ').next().unwrap_or(name);
            if String::from_utf16_lossy(&got[..n.max(0) as usize]).starts_with(family) {
                return f;
            }
            let other = make(if family == "Cascadia" { "Consolas" } else { "Segoe UI" });
            unsafe {
                SelectObject(self.dc, other as HGDIOBJ);
                DeleteObject(f as HGDIOBJ);
            }
            other
        });
        unsafe { SelectObject(self.dc, f as HGDIOBJ) };
    }

    /// One line, centred vertically, cut with an ellipsis if it doesn't fit.
    pub fn text(&self, s: &str, r: Rect, size: i32, face: Face, c: Col, al: Align) {
        if s.is_empty() || r.w <= 0 || r.h <= 0 {
            return;
        }
        self.font(face, size);
        let mut b = wide(s);
        b.pop(); // DrawText gets the length instead of a trailing zero
        let how = match al { Align::Left => DT_LEFT, Align::Center => DT_CENTER, Align::Right => DT_RIGHT };
        let mut rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
        unsafe {
            SetTextColor(self.dc, (c & 0xff) << 16 | c & 0xff00 | c >> 16);
            DrawTextW(self.dc, b.as_mut_ptr(), b.len() as i32, &mut rc, how | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
        }
        self.pending.set(true);
    }

    pub fn width(&self, s: &str, size: i32, face: Face) -> i32 {
        self.font(face, size);
        let b = wide(s);
        let mut sz = SIZE { cx: 0, cy: 0 };
        unsafe { GetTextExtentPoint32W(self.dc, b.as_ptr(), b.len() as i32 - 1, &mut sz) };
        sz.cx
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, GetStockObject(SYSTEM_FONT));
            self.fonts.borrow_mut().drain().for_each(|(_, f)| { DeleteObject(f as HGDIOBJ); });
            SelectObject(self.dc, self.first_bmp);
            DeleteObject(self.bmp as HGDIOBJ);
            DeleteDC(self.dc);
        }
    }
}
