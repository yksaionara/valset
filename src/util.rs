//! Errors, paths, HTTP and small Windows helpers shared by everything else.
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GAME_EXE: &str = "VALORANT-Win64-Shipping.exe";

/// A message fit to show on screen. `status` is the HTTP status when Riot or GitHub answered.
#[derive(Debug, Clone)]
pub struct Err {
    pub msg: String,
    pub status: u16,
    pub retry: u64, // seconds the server asked us to wait
    pub code: String, // Riot's own name for what went wrong, if it gave one
}
pub type R<T> = Result<T, Err>;

pub fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(Err { msg: msg.into(), status: 0, retry: 0, code: String::new() })
}

impl From<std::io::Error> for Err {
    fn from(e: std::io::Error) -> Self {
        Err { msg: e.to_string(), status: 0, retry: 0, code: String::new() }
    }
}
impl From<serde_json::Error> for Err {
    fn from(e: serde_json::Error) -> Self {
        Err { msg: format!("couldn't read that data: {e}"), status: 0, retry: 0, code: String::new() }
    }
}

/// Lock that survives a panic in another thread: one bad reply mustn't freeze the window.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- paths

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Demo mode points this at a throwaway folder before anything else runs.
pub fn set_data_dir(p: PathBuf) {
    let _ = DATA_DIR.set(p);
}
pub fn is_demo() -> bool {
    DATA_DIR.get().is_some()
}
pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("valset.exe"))
}
/// Saves, notes and options live next to valset.exe.
pub fn app_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(|| exe_path().parent().map(|p| p.to_path_buf()).unwrap_or_default())
}
pub fn profiles() -> PathBuf {
    app_dir().join("profiles")
}
pub fn local_appdata() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default()
}
/// Downloaded pictures, name tables and finished matches: safe to delete.
pub fn cache_dir() -> PathBuf {
    local_appdata().join("valset")
}

/// Write through a temp file, so a crash halfway can't leave a broken file behind.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

// ---- time

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}
pub fn now_ms() -> i64 {
    (now() * 1000.0) as i64
}
/// "12m ago", "3h ago", "yesterday 21:04", "Nov 20"
pub fn when(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(dt) = Local.timestamp_millis_opt(ms).single() else { return String::new() };
    let now = Local::now();
    let mins = (now - dt).num_minutes();
    let days = (now.date_naive() - dt.date_naive()).num_days();
    if mins < 60 {
        format!("{}m ago", mins.max(1))
    } else if mins < 720 {
        format!("{}h ago", mins / 60)
    } else if days == 0 {
        dt.format("today %H:%M").to_string()
    } else if days == 1 {
        dt.format("yesterday %H:%M").to_string()
    } else if days < 7 {
        dt.format("%a %H:%M").to_string()
    } else {
        dt.format("%b %d").to_string()
    }
}

// ---- HTTP

pub type Headers = Vec<(String, String)>;

pub fn agent(local: bool) -> &'static ureq::Agent {
    static NET: OnceLock<ureq::Agent> = OnceLock::new();
    static LOCAL: OnceLock<ureq::Agent> = OnceLock::new();
    let build = |local: bool| {
        let mut tls = native_tls::TlsConnector::builder();
        if local {
            // the Riot Client uses a self-signed certificate, on 127.0.0.1 only
            tls.danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true);
        }
        ureq::AgentBuilder::new()
            // the Riot Client answers at once or it's busy starting: better to ask again than to wait
            .timeout(Duration::from_secs(if local { 4 } else { 20 }))
            .timeout_connect(Duration::from_secs(if local { 1 } else { 6 }))
            .max_idle_connections_per_host(4)
            .user_agent(&format!("valset/{VERSION}"))
            .redirects(if local { 0 } else { 3 })
            .tls_connector(Arc::new(tls.build().expect("Windows TLS")))
            .build()
    };
    if local { LOCAL.get_or_init(|| build(true)) } else { NET.get_or_init(|| build(false)) }
}

pub fn request(method: &str, url: &str, headers: &[(String, String)], body: Option<&Value>) -> R<ureq::Response> {
    let mut rq = agent(url.starts_with("https://127.0.0.1:")).request(method, url);
    for (k, v) in headers {
        rq = rq.set(k, v);
    }
    let res = match body {
        Some(b) => rq.set("Content-Type", "application/json").send_bytes(b.to_string().as_bytes()),
        None if method == "POST" => rq.send_bytes(&[]),
        None => rq.call(),
    };
    match res {
        Ok(r) => Ok(r),
        Err(ureq::Error::Status(code, r)) => {
            let retry = r.header("Retry-After").and_then(|s| s.parse().ok()).unwrap_or(0);
            let mut b = vec![];
            let _ = r.into_reader().take(64 * 1024).read_to_end(&mut b);
            let why = serde_json::from_slice::<Value>(&b).ok().and_then(|v| Some(v["errorCode"].as_str()?.to_string()));
            Err(Err { msg: format!("The server answered HTTP {code}."), status: code, retry, code: why.unwrap_or_default() })
        }
        Err(ureq::Error::Transport(t)) => {
            let host = url.split('/').nth(2).unwrap_or(url);
            err(format!("Couldn't reach {host} ({}).", t.kind()))
        }
    }
}

pub fn http_bytes(method: &str, url: &str, headers: &[(String, String)], body: Option<&Value>) -> R<Vec<u8>> {
    let mut out = Vec::new();
    request(method, url, headers, body)?.into_reader().read_to_end(&mut out)?;
    Ok(out)
}

/// JSON reply, or Null when the reply is empty or isn't JSON.
pub fn http(method: &str, url: &str, headers: &[(String, String)], body: Option<&Value>) -> R<Value> {
    Ok(serde_json::from_slice(&http_bytes(method, url, headers, body)?).unwrap_or(Value::Null))
}

// ---- Windows

static HWND_MAIN: AtomicIsize = AtomicIsize::new(0);
pub const WM_WAKE: u32 = 0x8001; // WM_APP + 1

pub fn set_window(h: HWND) {
    HWND_MAIN.store(h as isize, Ordering::Relaxed);
}
/// Tell the window something changed. Callable from any thread; does nothing without a window.
pub fn wake() {
    let h = HWND_MAIN.load(Ordering::Relaxed);
    if h != 0 {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h as HWND, WM_WAKE, 0, 0) };
    }
}
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub fn copy_text(s: &str) -> bool {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    let w = wide(s);
    unsafe {
        if OpenClipboard(HWND_MAIN.load(Ordering::Relaxed) as HWND) == 0 {
            return false;
        }
        EmptyClipboard();
        let m = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        let p = GlobalLock(m) as *mut u16;
        let mut ok = false;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            GlobalUnlock(m);
            ok = !SetClipboardData(13, m as _).is_null(); // 13 is Unicode text; Windows owns the memory now
        }
        CloseClipboard();
        ok
    }
}
pub fn beep(kind: u32) {
    unsafe { windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(kind) };
}

/// Is VALORANT open? Once found, its process handle is kept and asked directly (practically
/// free); the process list is only walked while the game is closed.
pub fn game_running() -> bool {
    use windows_sys::Win32::System::Threading::*;
    static HANDLE: Mutex<isize> = Mutex::new(0);
    let mut h = lock(&HANDLE);
    unsafe {
        if *h != 0 {
            if WaitForSingleObject(*h as HANDLE, 0) == WAIT_TIMEOUT {
                return true;
            }
            CloseHandle(*h as HANDLE);
            *h = 0;
        }
        let pid = find_process(GAME_EXE);
        if pid != 0 {
            *h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) as isize;
        }
        pid != 0
    }
}

/// Is the program with this process id still there?
pub fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::*;
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED; // it's there, but not ours to look at
        }
        let on = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        CloseHandle(h);
        on
    }
}
/// The first running program with this file name.
pub fn process(name: &str) -> Option<u32> {
    Some(unsafe { find_process(name) }).filter(|p| *p != 0)
}

unsafe fn find_process(name: &str) -> u32 {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if snap == INVALID_HANDLE_VALUE {
        return 0;
    }
    let mut e: PROCESSENTRY32W = std::mem::zeroed();
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut pid = 0;
    let mut ok = Process32FirstW(snap, &mut e);
    while ok != 0 {
        let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(260);
        if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case(name) {
            pid = e.th32ProcessID;
            break;
        }
        ok = Process32NextW(snap, &mut e);
    }
    CloseHandle(snap);
    pid
}
