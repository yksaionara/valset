//! valset: a live VALORANT match tracker and settings saver in one small native window.
#![windows_subsystem = "windows"]

mod anim;
mod cli;
mod deceive;
mod demo;
mod discord;
mod fill;
mod gfx;
mod images;
mod live;
mod mine;
mod people;
mod riot;
mod saves;
mod screens;
mod tables;
mod tracker;
mod tray;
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
/// A title bar with close and minimise, and no way to resize.
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
const TIMER: usize = 1;
thread_local!(static TRAY: RefCell<tray::Tray> = RefCell::new(tray::Tray::default()));
thread_local!(static TASKBAR: Cell<u32> = const { Cell::new(0) }); // Explorer sends this when it (re)starts
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_SHOW: u32 = 0x8003; // WM_APP + 3: another copy was started, so this one shows itself
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;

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
    std::process::exit(window(demo, args.get(1).is_some_and(|a| a == "match")));
}

fn window(demo: bool, hold: bool) -> i32 {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let (back, sim): (Arc<dyn riot::Backend>, _) = if demo {
        demo::isolate();
        let d = Arc::new(demo::Demo::new());
        if hold {
            d.hold();
        }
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
        // already running, maybe in the tray: bring that one up instead of a second window
        if !demo {
            let other = FindWindowW(class.as_ptr(), title.as_ptr());
            if !other.is_null() {
                PostMessageW(other, WM_SHOW, 0, 0);
                return 0;
            }
        }
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), STYLE, CW_USEDEFAULT, CW_USEDEFAULT,
                                   screens::W, screens::H, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null());
        if hwnd.is_null() {
            return 1;
        }
        if !demo {
            live::spawn(deceive::resume); // only the one that's really running
        }
        let dark: i32 = 1;
        DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as _, 4); // dark title bar
        let ui = Ui::new(live, sim, GetDpiForWindow(hwnd) as f32 / 96.0);
        UI.with(|u| *u.borrow_mut() = Some(ui));
        place(hwnd);
        set_window(hwnd);
        TASKBAR.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
        ShowWindow(hwnd, SW_SHOWNORMAL);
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
        if !MOVING.replace(false) || IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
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

/// Put the window back where it was last time, if that's still on a screen.
unsafe fn place(hwnd: HWND) {
    let at = with(|u| {
        let n = |i: usize| u.prefs["window"][i].as_i64().map(|v| v as i32);
        n(0).zip(n(1))
    });
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut r);
    let (mut x, mut y) = (r.left, r.top);
    if let Some((l, t)) = at.flatten() {
        let r = RECT { left: l, top: t, right: l + screens::W, bottom: t + screens::H };
        if !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_null() {
            (x, y) = (l, t);
            SetWindowPos(hwnd, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    fit(hwnd, x, y, true);
}

/// Give the window its one size: scaled like everything else on that screen, or a little less if
/// it wouldn't fit there. `inside` also keeps all of it on the screen.
unsafe fn fit(hwnd: HWND, x: i32, y: i32, inside: bool) {
    let dpi = GetDpiForWindow(hwnd).max(96);
    let mut f: RECT = std::mem::zeroed();
    AdjustWindowRectExForDpi(&mut f, STYLE, 0, 0, dpi);
    let (fw, fh) = (f.right - f.left, f.bottom - f.top);
    let at = RECT { left: x, top: y, right: x + screens::W, bottom: y + screens::H };
    let mut m: MONITORINFO = std::mem::zeroed();
    m.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromRect(&at, MONITOR_DEFAULTTONEAREST), &mut m);
    let s = m.rcWork;
    let most = ((s.right - s.left - fw) as f32 / screens::W as f32).min((s.bottom - s.top - fh) as f32 / screens::H as f32);
    let scale = (dpi as f32 / 96.0).min(most.max(0.5));
    with(|u| u.u = scale);
    let (w, h) = ((screens::W as f32 * scale).round() as i32 + fw, (screens::H as f32 * scale).round() as i32 + fh);
    let (x, y) = if inside { (x.min(s.right - w).max(s.left), y.min(s.bottom - h).max(s.top)) } else { (x, y) };
    SetWindowPos(hwnd, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
}

unsafe fn remember_place(hwnd: HWND) {
    let mut p: WINDOWPLACEMENT = std::mem::zeroed();
    p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
    if GetWindowPlacement(hwnd, &mut p) != 0 {
        let r = p.rcNormalPosition;
        with(|u| u.set_pref("window", json!([r.left, r.top])));
    }
}

/// After anything that may have changed the picture.
unsafe fn changed(hwnd: HWND) {
    InvalidateRect(hwnd, std::ptr::null(), 0);
    if with(|u| u.quit) == Some(true) {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
}

/// Back from the tray, or to the front.
unsafe fn show(hwnd: HWND) {
    ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
    SetForegroundWindow(hwnd);
    with(|u| u.hidden = false);
    tray(hwnd); // the icon goes again if it's off in Options
    changed(hwnd);
}

/// The menu on the icon next to the clock.
unsafe fn tray_menu(hwnd: HWND) {
    let m = CreatePopupMenu();
    AppendMenuW(m, MF_STRING, MENU_OPEN, wide("Open valset").as_ptr());
    AppendMenuW(m, MF_STRING, MENU_QUIT, wide("Quit").as_ptr());
    let mut p: POINT = std::mem::zeroed();
    GetCursorPos(&mut p);
    SetForegroundWindow(hwnd); // or the menu won't close when clicking elsewhere
    let pick = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, p.x, p.y, 0, hwnd, std::ptr::null());
    DestroyMenu(m);
    match pick as usize {
        MENU_OPEN => show(hwnd),
        MENU_QUIT => {
            with(|u| u.ask_quit());
            if with(|u| u.quit) == Some(true) {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            } else {
                show(hwnd); // it has a question first
            }
        }
        _ => {}
    }
}

/// Bring the icon next to the clock up to date.
unsafe fn tray(hwnd: HWND) {
    let Some(score) = with(|u| u.tray_score()) else { return };
    let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(hwnd).max(96)).max(16);
    let app = LoadIconW(GetModuleHandleW(std::ptr::null()), 1 as _);
    TRAY.with(|t| if let Ok(mut t) = t.try_borrow_mut() { t.set(hwnd, score, app, size) });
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
                // `frames` draws the next one; the timer steps in while Windows holds the loop (moving the window)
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
            tray(hwnd);
            changed(hwnd);
            0
        }
        tray::WM_TRAY => {
            match lp as u32 {
                WM_LBUTTONUP => show(hwnd),
                WM_RBUTTONUP => tray_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_SHOW => {
            show(hwnd);
            0
        }
        m if m != 0 && m == TASKBAR.get() => {
            TRAY.with(|t| if let Ok(mut t) = t.try_borrow_mut() { t.lost() });
            tray(hwnd);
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
            tray(hwnd); // it can be turned off in Options
            changed(hwnd);
            0
        }
        WM_MOUSEWHEEL => {
            let up = (wp >> 16) as u16 as i16 > 0;
            with(|u| u.wheel(up));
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
            tray(hwnd);
            changed(hwnd);
            0
        }
        WM_DPICHANGED => {
            let r = &*(lp as *const RECT);
            fit(hwnd, r.left, r.top, false);
            0
        }
        WM_CLOSE => {
            remember_place(hwnd);
            // the X only hides it; Quit on the tray icon, q, or an update really closes it
            if with(|u| u.quit) != Some(true) {
                ShowWindow(hwnd, SW_HIDE);
                with(|u| u.hidden = true);
                tray(hwnd);
                TRAY.with(|t| {
                    if let Ok(t) = t.try_borrow() {
                        t.notify(hwnd, "valset is in the system tray", "It keeps tracking your matches. Click the icon to open it, right-click it to quit.");
                    }
                });
                return 0;
            }
            DestroyWindow(hwnd);
            0
        }
        WM_ENDSESSION if wp != 0 => {
            remember_place(hwnd);
            0
        }
        WM_DESTROY => {
            TRAY.with(|t| if let Ok(mut t) = t.try_borrow_mut() { t.remove(hwnd) });
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
