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
    pub fn inset(&self, n: i32) -> Rect {
        rect(self.x + n, self.y + n, self.w - 2 * n, self.h - 2 * n)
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
    /// Windows' own icon font
    Icon,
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

impl Pic {
    /// The picture's own colour: what its strongest-coloured pixels average out to.
    pub fn mood(&self) -> Col {
        let (mut sum, mut n) = ([0f32; 3], 1.0);
        for p in self.px.iter().step_by(37).filter(|p| *p >> 24 > 200) {
            let c = [p >> 16 & 255, p >> 8 & 255, p & 255].map(|v| v as f32);
            let hi = c[0].max(c[1]).max(c[2]);
            let w = (hi - c[0].min(c[1]).min(c[2])) / 255.0;
            let w = w * w;
            (0..3).for_each(|i| sum[i] += c[i] * w);
            n += w;
        }
        let hi = sum[0].max(sum[1]).max(sum[2]).max(1.0);
        let k = 170.0 / hi * (n > 1.5) as i32 as f32;
        let ch = |i: usize| (sum[i] * k) as u32;
        if k == 0.0 { 0x3a5fd0 } else { ch(0) << 16 | ch(1) << 8 | ch(2) }
    }
}

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    dc: HDC,
    bmp: HBITMAP,
    first_bmp: HGDIOBJ,
    bits: *mut u32,
    fonts: RefCell<HashMap<(Face, i32), HFONT>>,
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
    /// Clip to `r` inside the current clip.
    pub fn clip_more(&self, r: Rect) {
        let (x0, y0, x1, y1) = self.visible(r);
        self.clip(rect(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0)));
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

    pub fn round(&self, r: Rect, rad: i32, c: Col, a: f32) {
        let n = rad.min(r.w / 2).min(r.h / 2).max(0);
        let f = |x: f32, y: f32| a * (0.5 - box_dist(r, rad as f32, x, y)).clamp(0.0, 1.0);
        // only the corners need the slow way
        for (x, y) in [(r.x, r.y), (r.right() - n, r.y), (r.x, r.bottom() - n), (r.right() - n, r.bottom() - n)] {
            self.shade(rect(x, y, n, n), c, f);
        }
        self.tint(rect(r.x + n, r.y, r.w - 2 * n, n), c, a);
        self.tint(rect(r.x + n, r.bottom() - n, r.w - 2 * n, n), c, a);
        self.tint(rect(r.x, r.y + n, r.w, r.h - 2 * n), c, a);
    }

    /// The outline of a rounded box, see-through by `a`.
    pub fn ring_box(&self, r: Rect, rad: i32, th: f32, c: Col, a: f32) {
        let f = |x: f32, y: f32| {
            let d = box_dist(r, rad as f32, x, y);
            a * (0.5 - d).clamp(0.0, 1.0) * (d + th + 0.5).clamp(0.0, 1.0)
        };
        let n = (rad.max(th.ceil() as i32) + 1).min(r.h / 2).min(r.w / 2).max(0);
        self.shade(rect(r.x, r.y, r.w, n), c, f);
        self.shade(rect(r.x, r.bottom() - n, r.w, n), c, f);
        let e = th.ceil() as i32 + 1;
        self.shade(rect(r.x, r.y + n, e, r.h - 2 * n), c, f);
        self.shade(rect(r.right() - e, r.y + n, e, r.h - 2 * n), c, f);
    }

    pub fn dot(&self, cx: f32, cy: f32, rad: f32, c: Col) {
        let r = around(cx, cy, rad);
        self.shade(r, c, |x, y| (rad + 0.5 - (x - cx).hypot(y - cy)).clamp(0.0, 1.0));
    }

    /// The valset crosshair. `sweep` (0..1) draws the ring round from the top; the four lines sit
    /// `out` radii further from the middle and the dot is `dot` times its size.
    pub fn logo(&self, at: (f32, f32), rad: f32, ring: Col, line: Col, a: f32, sweep: f32, out: f32, dot: f32) {
        let (cx, cy) = at;
        let th = rad * 0.2;
        self.shade(around(cx, cy, rad * 1.05), ring, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let d = dx.hypot(dy);
            let mut band = (0.5 + th - (d - rad * 0.8).abs()).clamp(0.0, 1.0);
            if band > 0.0 {
                band *= (dx.abs().min(dy.abs()) - rad * 0.16 + 0.5).clamp(0.0, 1.0);
                if sweep < 1.0 {
                    let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
                    band *= ((sweep - turn) * 40.0).clamp(0.0, 1.0);
                }
            }
            a * band.max((rad * 0.18 * dot + 0.5 - d).clamp(0.0, 1.0) * dot.min(1.0))
        });
        let (w, half, mid) = (rad * 0.1, rad * 0.27, rad * (0.85 + out));
        let b = |x: f32, y: f32, hw: f32, hh: f32| {
            rect((x - hw).floor() as i32 - 1, (y - hh).floor() as i32 - 1, (hw * 2.0) as i32 + 4, (hh * 2.0) as i32 + 4)
        };
        for (x, y, hw, hh) in [(cx, cy - mid, w, half), (cx, cy + mid, w, half), (cx - mid, cy, half, w), (cx + mid, cy, half, w)] {
            self.shade(b(x, y, hw, hh), line, |px, py| {
                a * (hw + 0.5 - (px - x).abs()).clamp(0.0, 1.0) * (hh + 0.5 - (py - y).abs()).clamp(0.0, 1.0)
            });
        }
    }

    /// Soft light: strongest in the middle, gone at `rad`.
    pub fn glow(&self, cx: f32, cy: f32, rad: f32, c: Col, a: f32) {
        if a < 0.005 {
            return;
        }
        let k = 1.0 / (rad * rad);
        self.shade(around(cx, cy, rad), c, |x, y| {
            let q = (1.0 - ((x - cx) * (x - cx) + (y - cy) * (y - cy)) * k).max(0.0);
            a * q * q
        });
    }
    /// A thin circle.
    pub fn circle(&self, cx: f32, cy: f32, rad: f32, th: f32, c: Col, a: f32) {
        if a < 0.005 {
            return;
        }
        let (lo, hi) = ((rad - th).max(0.0).powi(2), (rad + th + 1.0).powi(2));
        self.shade(around(cx, cy, rad + th), c, |x, y| {
            let q = (x - cx) * (x - cx) + (y - cy) * (y - cy);
            if q < lo || q > hi { 0.0 } else { a * (th * 0.5 + 0.5 - (q.sqrt() - rad).abs()).clamp(0.0, 1.0) }
        });
    }
    pub fn disc(&self, cx: f32, cy: f32, rad: f32, c: Col, a: f32) {
        self.shade(around(cx, cy, rad), c, |x, y| a * (rad + 0.5 - (x - cx).hypot(y - cy)).clamp(0.0, 1.0));
    }
    /// A small arrow head pointing right.
    pub fn arrow(&self, r: Rect, c: Col, a: f32) {
        self.shade(r, c, |x, y| {
            let half = r.h as f32 / 2.0 * (1.0 - (x - r.x as f32) / r.w as f32);
            a * (half + 0.5 - (y - r.y as f32 - r.h as f32 / 2.0).abs()).clamp(0.0, 1.0)
        });
    }
    /// Fade from `a0` of the colour on the left to `a1` on the right.
    pub fn fade(&self, r: Rect, c: Col, a0: f32, a1: f32) {
        self.shade(r, c, |x, _| a0 + (a1 - a0) * (x - r.x as f32) / r.w.max(1) as f32);
    }

    /// Fade from `a0` of the colour at the top to `a1` at the bottom.
    pub fn fade_down(&self, r: Rect, c: Col, a0: f32, a1: f32) {
        for y in r.y.max(0)..r.bottom().min(self.h) {
            self.tint(rect(r.x, y, r.w, 1), c, a0 + (a1 - a0) * (y - r.y) as f32 / r.h.max(1) as f32);
        }
    }

    // ---- pictures

    /// A copy of what's on the canvas now, to fade out later.
    pub fn grab(&self, r: Rect) -> (Pic, i32, i32) {
        let x = r.x.clamp(0, self.w);
        let y = r.y.clamp(0, self.h);
        let (w, h) = ((r.right().min(self.w) - x).max(0), (r.bottom().min(self.h) - y).max(0));
        let mut px = Vec::with_capacity((w * h) as usize);
        for yy in y..y + h {
            px.extend(self.row(yy, x, x + w).iter().map(|p| p | 0xff000000));
        }
        (Pic { w, h, px }, x, y)
    }

    /// A streak of light running over a picture, and only over it. `at` goes from 0 to 1.
    pub fn glint(&self, p: &Pic, x: i32, y: i32, at: f32, a: f32) {
        if at <= 0.0 || at >= 1.0 {
            return;
        }
        let (x0, y0, x1, y1) = self.visible(rect(x, y, p.w, p.h));
        if x0 >= x1 {
            return;
        }
        let w = (p.w as f32 * 0.14).max(4.0);
        let mid = -w - p.h as f32 * 0.5 + at * (p.w as f32 + 2.0 * w + p.h as f32 * 0.5);
        for yy in y0..y1 {
            let c = mid + (p.h - (yy - y)) as f32 * 0.5;
            for (i, d) in self.row(yy, x0, x1).iter_mut().enumerate() {
                let xx = x0 + i as i32 - x;
                let l = 1.0 - (xx as f32 - c).abs() / w;
                if l > 0.0 {
                    let cover = (p.px[((yy - y) * p.w + xx) as usize] >> 24) as f32 / 255.0;
                    *d = mix(*d & 0xffffff, 0xffffff, a * l * l * cover);
                }
            }
        }
    }

    /// A picture at any size and position, smooth enough to move by less than a pixel.
    pub fn sprite(&self, p: &Pic, cx: f32, cy: f32, scale: f32, alpha: f32) {
        let (w, h) = (p.w as f32 * scale, p.h as f32 * scale);
        let (l, t) = (cx - w / 2.0, cy - h / 2.0);
        if scale <= 0.01 || alpha < 0.005 {
            return;
        }
        if (scale - 1.0).abs() < 0.001 && (l - l.round()).abs() < 0.02 && (t - t.round()).abs() < 0.02 {
            return self.pic(p, l.round() as i32, t.round() as i32, alpha);
        }
        let (x0, y0, x1, y1) = self.visible(rect(l.floor() as i32, t.floor() as i32, w.ceil() as i32 + 1, h.ceil() as i32 + 1));
        if x0 >= x1 {
            return;
        }
        let k = (alpha.clamp(0.0, 1.0) * 256.0) as u32;
        let at = |x: i32, y: i32| if x < 0 || y < 0 || x >= p.w || y >= p.h { 0 } else { p.px[(y * p.w + x) as usize] };
        let step = 1.0 / scale;
        for y in y0..y1 {
            let v = (y as f32 + 0.5 - t) * step - 0.5;
            let (vi, vf) = (v.floor() as i32, ((v - v.floor()) * 256.0) as u32);
            for (i, d) in self.row(y, x0, x1).iter_mut().enumerate() {
                let u = ((x0 + i as i32) as f32 + 0.5 - l) * step - 0.5;
                let (ui, uf) = (u.floor() as i32, ((u - u.floor()) * 256.0) as u32);
                let q = [at(ui, vi), at(ui + 1, vi), at(ui, vi + 1), at(ui + 1, vi + 1)];
                if q == [0; 4] {
                    continue;
                }
                let w = [(256 - uf) * (256 - vf), uf * (256 - vf), (256 - uf) * vf, uf * vf];
                let ch = |s: u32| (0..4).map(|n| (q[n] >> s & 255) * (w[n] >> 4)).sum::<u32>() / 4096 * k >> 8;
                let left = 255 - ch(24).min(255);
                let out = |s: u32| (ch(s) + (*d >> s & 255) * left / 255).min(255) << s;
                *d = out(16) | out(8) | out(0);
            }
        }
    }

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

    fn font(&self, face: Face, size: i32) {
        let mut fonts = self.fonts.borrow_mut();
        if fonts.len() > 60 {
            unsafe {
                SelectObject(self.dc, GetStockObject(SYSTEM_FONT));
                fonts.drain().for_each(|(_, f)| { DeleteObject(f as HGDIOBJ); });
            }
        }
        let f = *fonts.entry((face, size)).or_insert_with(|| {
            let (name, weight) = match face {
                Face::Text => ("Segoe UI", 400),
                Face::Bold => ("Segoe UI Semibold", 600),
                Face::Icon => ("Segoe MDL2 Assets", 400),
            };
            // smooth grey edges for icons, sharper ClearType for text
            let quality = if matches!(face, Face::Text | Face::Bold) { CLEARTYPE_QUALITY } else { ANTIALIASED_QUALITY };
            unsafe {
                CreateFontW(-size, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _,
                            CLIP_DEFAULT_PRECIS as _, quality as _, 0, wide(name).as_ptr())
            }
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
        let icon = face == Face::Icon;
        let cut = if icon { DT_NOCLIP } else { DT_END_ELLIPSIS };
        let mut rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
        unsafe {
            SetTextColor(self.dc, (c & 0xff) << 16 | c & 0xff00 | c >> 16);
            DrawTextW(self.dc, b.as_mut_ptr(), b.len() as i32, &mut rc, how | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | cut);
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

fn around(cx: f32, cy: f32, rad: f32) -> Rect {
    let (x, y) = ((cx - rad - 1.0).floor() as i32, (cy - rad - 1.0).floor() as i32);
    let n = (rad * 2.0).ceil() as i32 + 3;
    rect(x, y, n, n)
}

/// Distance from a rounded box's edge: negative inside.
fn box_dist(r: Rect, rad: f32, x: f32, y: f32) -> f32 {
    let (hw, hh) = (r.w as f32 / 2.0, r.h as f32 / 2.0);
    let rad = rad.min(hw).min(hh);
    let dx = (x - r.x as f32 - hw).abs() - hw + rad;
    let dy = (y - r.y as f32 - hh).abs() - hh + rad;
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - rad
}
