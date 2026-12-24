//! valset: a live VALORANT match tracker and settings saver in one small native window.
#![windows_subsystem = "windows"]

mod anim;
mod cli;
mod demo;
mod gfx;
mod images;
mod live;
mod people;
mod riot;
mod saves;
mod screens;
mod tables;
mod tracker;
mod ui;
mod updater;
mod util;

use serde_json::json;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use ui::{Key, Ui};
use util::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

thread_local!(static UI: RefCell<Option<Ui>> = const { RefCell::new(None) });
thread_local!(static MOVING: Cell<bool> = const { Cell::new(false) }); // the last frame wants another one
const TIMER: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Run `f` on the window's state. None if there is none yet, or if Windows called back into us
/// while it was already in use.
fn with<T>(f: impl FnOnce(&mut Ui) -> T) -> Option<T> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut u| u.as_mut().map(f)))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let demo = args.first().is_some_and(|a| a == "demo");
    if !args.is_empty() && !demo {
        std::process::exit(cli::run(&args));
    }
    std::process::exit(window(demo));
}

fn window(demo: bool) -> i32 {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let (back, sim): (Arc<dyn riot::Backend>, _) = if demo {
        demo::isolate();
        let d = Arc::new(demo::Demo::new());
        (d.clone(), Some(d))
    } else {
        live::spawn(updater::cleanup);
        (Arc::new(riot::RealBackend), None)
    };
    let live = live::Live::start(back);
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let class = wide("valset");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(proc),
            hInstance: inst,
            hIcon: LoadIconW(inst, 1 as _), // the icon build.rs puts in the exe
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let title = wide(if demo { "valset demo" } else { "valset" });
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT,
                                   440, 560, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null());
        if hwnd.is_null() {
            return 1;
        }
        let dark: i32 = 1;
        DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as _, 4); // dark title bar
        let ui = Ui::new(live, sim, GetDpiForWindow(hwnd) as f32 / 96.0);
        let max = place(hwnd, &ui);
        UI.with(|u| *u.borrow_mut() = Some(ui));
        set_window(hwnd);
        ShowWindow(hwnd, if max { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        wake(); // anything that finished before the window existed
        frames(hwnd);
    }
    set_window(std::ptr::null_mut());
    with(|u| u.hotkey.stop());
    if with(|u| u.restart) == Some(true) {
        let _ = std::process::Command::new(exe_path()).spawn();
    }
    0
}

/// Runs until the window closes. While something moves, a frame is drawn for every refresh of the
/// screen (60 a second at most while the game is open); otherwise this sleeps until something happens.
unsafe fn frames(hwnd: HWND) {
    let mut m: MSG = std::mem::zeroed();
    let mut last = std::time::Instant::now();
    loop {
        while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            if m.message == WM_QUIT {
                return;
            }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        if !MOVING.replace(false) || IsIconic(hwnd) != 0 {
            WaitMessage();
            continue;
        }
        let least = if with(|u| u.view.game_open && u.demo.is_none()) == Some(true) { 15 } else { 6 };
        loop {
            if DwmFlush() != 0 {
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            if last.elapsed().as_millis() >= least {
                break;
            }
        }
        last = std::time::Instant::now();
        InvalidateRect(hwnd, std::ptr::null(), 0);
        UpdateWindow(hwnd); // draws right now, and says if there's more to come
        if with(|u| u.quit) == Some(true) {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

/// Put the window back where it was last time, if that's still on a screen. True if maximised.
unsafe fn place(hwnd: HWND, ui: &Ui) -> bool {
    let w = &ui.prefs["window"];
    let n = |i: usize| w[i].as_i64().map(|v| v as i32);
    if let (Some(left), Some(top), Some(right), Some(bottom)) = (n(0), n(1), n(2), n(3)) {
        let r = RECT { left, top, right, bottom };
        if !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_null() {
            let mut p: WINDOWPLACEMENT = std::mem::zeroed();
            p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            p.showCmd = SW_HIDE as u32;
            p.rcNormalPosition = r;
            SetWindowPlacement(hwnd, &p);
            return w[4] == true;
        }
    }
    let d = ui.dpi;
    SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, (520.0 * d) as i32, (620.0 * d) as i32, SWP_NOMOVE | SWP_NOZORDER);
    false
}

unsafe fn remember_place(hwnd: HWND) {
    let mut p: WINDOWPLACEMENT = std::mem::zeroed();
    p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
    if GetWindowPlacement(hwnd, &mut p) != 0 {
        let r = p.rcNormalPosition;
        let max = IsZoomed(hwnd) != 0;
        with(|u| u.set_pref("window", json!([r.left, r.top, r.right, r.bottom, max])));
    }
}

/// After anything that may have changed the picture.
unsafe fn changed(hwnd: HWND) {
    InvalidateRect(hwnd, std::ptr::null(), 0);
    if with(|u| u.quit) == Some(true) {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
}

fn down(k: u16) -> bool {
    unsafe { GetKeyState(k as i32) < 0 }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16 & 0xffff) as i16 as i32);
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut r);
            let next = with(|u| {
                u.draw(r.right, r.bottom);
                u.cv.show(dc);
                u.next_redraw()
            });
            EndPaint(hwnd, &ps);
            let next = next.flatten();
            MOVING.set(next == Some(0.0));
            match next {
                // `frames` draws the next one; the timer steps in while Windows holds the loop (resizing)
                Some(0.0) => drop(SetTimer(hwnd, TIMER, 30, None)),
                Some(s) => drop(SetTimer(hwnd, TIMER, (s * 1000.0) as u32 + 1, None)),
                None => drop(KillTimer(hwnd, TIMER)),
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            KillTimer(hwnd, TIMER);
            changed(hwnd);
            0
        }
        WM_WAKE => {
            // many can queue up while players load: handle them as one
            let mut m: MSG = std::mem::zeroed();
            while PeekMessageW(&mut m, hwnd, WM_WAKE, WM_WAKE, PM_REMOVE) != 0 {}
            with(|u| u.on_wake());
            changed(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut t);
            if with(|u| u.mouse_move(x, y)) == Some(true) {
                changed(hwnd);
            }
            0
        }
        WM_MOUSELEAVE => {
            if with(|u| u.mouse_move(-1, -1)) == Some(true) {
                changed(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            with(|u| {
                u.mouse_move(x, y);
                u.click(x, y)
            });
            changed(hwnd);
            0
        }
        WM_MOUSEWHEEL => {
            let up = (wp >> 16) as u16 as i16 > 0;
            with(|u| u.wheel(up, down(VK_CONTROL)));
            changed(hwnd);
            0
        }
        WM_KEYDOWN => {
            let k = match wp as u16 {
                VK_UP => Key::Up,
                VK_DOWN => Key::Down,
                VK_LEFT => Key::Left,
                VK_RIGHT => Key::Right,
                VK_PRIOR => Key::PgUp,
                VK_NEXT => Key::PgDn,
                VK_HOME => Key::Home,
                VK_END => Key::End,
                VK_DELETE => Key::Del,
                _ => return DefWindowProcW(hwnd, msg, wp, lp),
            };
            with(|u| u.key(k));
            changed(hwnd);
            0
        }
        WM_CHAR => {
            let k = match wp as u32 {
                8 => Key::Back,
                9 if down(VK_SHIFT) => Key::BackTab,
                9 => Key::Tab,
                13 => Key::Enter,
                27 => Key::Esc,
                c => match char::from_u32(c).filter(|c| !c.is_control()) {
                    Some(c) => Key::Char(c),
                    None => return 0,
                },
            };
            with(|u| u.key(k));
            changed(hwnd);
            0
        }
        WM_GETMINMAXINFO => {
            let m = &mut *(lp as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT { x: 260, y: 220 };
            0
        }
        WM_DPICHANGED => {
            with(|u| u.set_scale((wp & 0xffff) as f32 / 96.0));
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            0
        }
        WM_CLOSE => {
            remember_place(hwnd);
            DestroyWindow(hwnd);
            0
        }
        WM_ENDSESSION if wp != 0 => {
            remember_place(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
