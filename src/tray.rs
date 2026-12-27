//! Tonight's RR in an icon next to the clock, with the whole score on hover. It's there while
//! valset is open; a click brings the window back.
use crate::gfx::Col;
use crate::ui::pal;
use crate::util::wide;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = 0x8002; // WM_APP + 2

/// What the icon says: tonight's RR (None before the first game), and the text on hover.
#[derive(Clone, PartialEq, Default)]
pub struct Score {
    pub rr: Option<i64>,
    pub tip: String,
}

/// Digits, 3 wide and 5 high, a row in each number.
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7], [2, 6, 2, 2, 7], [7, 1, 7, 4, 7], [7, 1, 7, 1, 7], [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7], [7, 4, 7, 5, 7], [7, 1, 1, 1, 1], [7, 5, 7, 5, 7], [7, 5, 7, 1, 7],
];
const PLUS: [u8; 5] = [0, 2, 7, 2, 0];
const MINUS: [u8; 5] = [0, 0, 7, 0, 0];

/// The icon's pixels: the number on a blue block, or a light one when you're down.
pub fn paint(rr: i64, size: i32) -> Vec<Col> {
    let (bg, fg) = if rr < 0 { (pal().text, pal().page) } else { (pal().blue, pal().page) };
    let mut px = vec![bg; (size * size) as usize];
    let sign = match rr { 0 => None, n if n > 0 => Some(PLUS), _ => Some(MINUS) };
    let digits = rr.abs().min(999).to_string();
    let glyphs: Vec<[u8; 5]> = sign.into_iter().chain(digits.bytes().map(|b| DIGITS[(b - b'0') as usize])).collect();
    let w = glyphs.len() as i32 * 4 - 1;
    let sx = (size / w).clamp(1, (size / 8).max(1));
    let sy = (size * 6 / 10 / 5).max(sx);
    let (x0, y0) = ((size - w * sx) / 2, (size - 5 * sy) / 2);
    for (n, g) in glyphs.iter().enumerate() {
        for y in 0..5 * sy {
            for x in 0..3 * sx {
                let (px_x, px_y) = (x0 + n as i32 * 4 * sx + x, y0 + y);
                if g[(y / sy) as usize] >> (2 - x / sx) & 1 == 1 && (0..size).contains(&px_x) && (0..size).contains(&px_y) {
                    px[(px_y * size + px_x) as usize] = fg;
                }
            }
        }
    }
    px
}

unsafe fn icon(rr: i64, size: i32) -> HICON {
    let px: Vec<u32> = paint(rr, size).into_iter().map(|c| c | 0xff00_0000).collect();
    let color = CreateBitmap(size, size, 1, 32, px.as_ptr() as _);
    let mask = CreateBitmap(size, size, 1, 1, vec![0u8; (size * size) as usize].as_ptr() as _);
    let i = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let h = CreateIconIndirect(&i);
    DeleteObject(color as _);
    DeleteObject(mask as _);
    h
}

#[derive(Default)]
pub struct Tray {
    shown: Option<Score>,
}

impl Tray {
    unsafe fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = std::mem::zeroed();
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d
    }

    /// Show this score, or nothing. Only talks to Windows when something changed.
    pub unsafe fn set(&mut self, hwnd: HWND, s: Option<Score>, app_icon: HICON, size: i32) {
        if self.shown == s {
            return;
        }
        let Some(s) = s else { return self.remove(hwnd) };
        let mut d = Self::data(hwnd);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        let own = s.rr.map(|n| icon(n, size)).filter(|h| !h.is_null());
        d.hIcon = own.unwrap_or(app_icon);
        let tip = wide(&s.tip);
        let n = tip.len().min(127); // the last one stays 0
        d.szTip[..n].copy_from_slice(&tip[..n]);
        let ok = Shell_NotifyIconW(if self.shown.is_some() { NIM_MODIFY } else { NIM_ADD }, &d) != 0;
        if let Some(h) = own {
            DestroyIcon(h); // Windows keeps its own copy
        }
        if ok {
            self.shown = Some(s);
        }
    }
    pub unsafe fn remove(&mut self, hwnd: HWND) {
        if self.shown.take().is_some() {
            Shell_NotifyIconW(NIM_DELETE, &Self::data(hwnd));
        }
    }
    /// A Windows notification from the icon, which has to be there already.
    pub unsafe fn notify(&self, hwnd: HWND, title: &str, text: &str) {
        if self.shown.is_none() {
            return;
        }
        let mut d = Self::data(hwnd);
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        let (t, b) = (wide(title), wide(text));
        let (nt, nb) = (t.len().min(d.szInfoTitle.len() - 1), b.len().min(d.szInfo.len() - 1));
        d.szInfoTitle[..nt].copy_from_slice(&t[..nt]);
        d.szInfo[..nb].copy_from_slice(&b[..nb]);
        Shell_NotifyIconW(NIM_MODIFY, &d);
    }
    /// Explorer restarted and lost every icon: the next `set` adds it again.
    pub fn lost(&mut self) {
        self.shown = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_fit_the_icon() {
        for size in [16, 20, 24, 32] {
            for rr in [0, 7, 22, -18, 104, -999, 5000] {
                let px = paint(rr, size);
                let ink = |x: i32, y: i32| px[(y * size + x) as usize] == pal().page;
                let used = (0..size * size).filter(|i| ink(i % size, i / size)).count();
                assert!(used > 6, "{rr} at {size} is empty");
                assert!((0..size).all(|i| !ink(i, 0) && !ink(i, size - 1)), "{rr} at {size} touches the top or bottom");
            }
        }
        assert_ne!(paint(5, 16)[0], paint(-5, 16)[0]); // up and down look different
    }
}
