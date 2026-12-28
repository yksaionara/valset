//! Appear offline to your Riot friends, the way Deceive does it
//! (https://github.com/molenzwiebel/deceive, by molenzwiebel): the Riot Client is started with its
//! settings coming through valset, which point its chat at this PC. Chat then runs through here to
//! Riot unchanged, except that what tells friends you're online or in a game is taken out.
//!
//! The chat connection is encrypted, so the client only accepts it from a name with a real
//! certificate. Deceive's author runs one that leads back to your own PC, and valset uses that.
use crate::live::spawn;
use crate::util::*;
use base64::{engine::general_purpose as b64, Engine};
use native_tls::{Identity, TlsAcceptor, TlsConnector, TlsStream};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::ops::Range;
use std::os::windows::io::AsRawSocket;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONFIG: &str = "https://clientconfig.rpg.riotgames.com";
const AFFINITY: &str = "https://riot-geo.pas.si.riotgames.com/pas/v1/service/chat";
const LOCAL: &str = "deceive-localhost.molenzwiebel.xyz"; // leads to 127.0.0.1
const CERT: &str = "https://mln.cx/deceive/localhost.pfx";
const CLIENT: &str = "RiotClientServices.exe";
const GAMES: [(&str, &str); 4] =
    [(GAME_EXE, "VALORANT"), ("LeagueClient.exe", "League of Legends"), ("TFTClient-Win64-Shipping.exe", "Teamfight Tactics"), ("LoR.exe", "Legends of Runeterra")];
const START_SECONDS: f64 = 180.0; // signing in by hand can take a while
const BIGGEST: usize = 8 << 20;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Off,
    /// the client was opened through here, but its chat hasn't connected yet
    Starting,
    Offline,
    /// through here, but showing you as you are
    Online,
}

struct Proxy {
    config_port: u16,
    chat_port: u16,
    tls: Mutex<TlsAcceptor>,
    host: Mutex<Option<(String, u16, bool)>>, // Riot's chat server; true: the one for this account
}
static PROXY: Mutex<Option<Arc<Proxy>>> = Mutex::new(None);
static SHOWN: AtomicBool = AtomicBool::new(false); // appear online for now
static CHATS: AtomicUsize = AtomicUsize::new(0);
static STARTED: Mutex<f64> = Mutex::new(0.0);
static ME: Mutex<Option<Value>> = Mutex::new(None);

pub fn state() -> State {
    if CHATS.load(SeqCst) > 0 {
        if SHOWN.load(SeqCst) { State::Online } else { State::Offline }
    } else if now() - *lock(&STARTED) < START_SECONDS {
        State::Starting
    } else {
        State::Off
    }
}
/// Switch between offline and online without restarting anything.
pub fn show(online: bool) {
    SHOWN.store(online, SeqCst);
    wake();
}
/// What VALORANT last said about you, before it was taken out. Friends' trackers don't get it, but
/// valset still needs the round score.
pub fn mine() -> Option<Value> {
    lock(&ME).clone()
}

// ---- the Riot Client

fn client_exe() -> R<PathBuf> {
    let root = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_default();
    let v: Value = std::fs::read(root.join("Riot Games/RiotClientInstalls.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let found = ["rc_default", "rc_live", "rc_beta"].iter().filter_map(|k| v[*k].as_str()).map(PathBuf::from).find(|p| p.exists());
    found.map_or_else(|| err("Couldn't find the Riot Client. Open any Riot game once, then try again."), Ok)
}
/// It outlives valset, so it mustn't hold on to anything of ours.
fn run(exe: PathBuf, arg: Option<String>) -> R<()> {
    use std::process::{Command, Stdio};
    Command::new(exe).args(arg).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}
/// Open the Riot Client, or wake it if it's asleep in the background.
pub fn open_client() -> R<String> {
    if is_demo() {
        return err("The demo doesn't touch your Riot Client.");
    }
    run(client_exe()?, None)?;
    Ok("Opening the Riot Client".into())
}
fn close_client() -> R<()> {
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::System::Threading::*;
    for _ in 0..10 {
        let Some(pid) = process(CLIENT) else { return Ok(()) };
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
            if h.is_null() {
                break;
            }
            TerminateProcess(h, 0);
            WaitForSingleObject(h, 5000);
            CloseHandle(h);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if process(CLIENT).is_none() { Ok(()) } else { err("Couldn't close the Riot Client. Quit it from its icon next to the clock, then try again.") }
}

/// Start the Riot Client again with its chat going through valset. Everything that can fail does so
/// before the running client is touched.
pub fn launch() -> R<String> {
    if is_demo() {
        return err("The demo doesn't touch your Riot Client.");
    }
    let open = || GAMES.iter().find(|g| process(g.0).is_some());
    let busy = |name: &str| err(format!("Close {name} first. The Riot Client has to restart for this."));
    if let Some(g) = open() {
        return busy(g.1);
    }
    let exe = client_exe()?;
    let to_me = (LOCAL, 443).to_socket_addrs().is_ok_and(|mut a| a.any(|a| a.ip().is_loopback()));
    if !to_me {
        return err(format!("Your internet provider blocks {LOCAL}. Switch your DNS to 1.1.1.1, then try again."));
    }
    let tls = certificate()?;
    let p = lock(&PROXY).clone();
    let p = match p {
        Some(p) => {
            *lock(&p.tls) = tls;
            p
        }
        None => start(tls, 0, 0)?,
    };
    if let Some(g) = open() {
        return busy(g.1); // opened while the certificate was coming
    }
    close_client()?;
    p.remember();
    show(false);
    *lock(&STARTED) = now();
    run(exe, Some(format!("--client-config-url=http://127.0.0.1:{}", p.config_port)))?;
    Ok("The Riot Client is opening. Friends will see you as offline.".into())
}

fn saved_at() -> PathBuf {
    cache_dir().join("deceive.json")
}
/// valset was closed or updated while the Riot Client ran through it: be there again, on the same
/// ports, so its chat reconnects by itself.
pub fn resume() {
    let Some(v) = std::fs::read(saved_at()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return };
    let port = |k: &str| v[k].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    let (Some(config), Some(chat), true) = (port("config"), port("chat"), process(CLIENT).is_some()) else { return };
    let Ok(p) = certificate().and_then(|c| start(c, config, chat)) else { return };
    if let (Some(h), Some(n)) = (v["host"].as_str(), port("port")) {
        lock(&p.host).get_or_insert((h.into(), n, false));
    }
}

/// Deceive's certificate, asked for again once a day: it's renewed every few weeks.
fn certificate() -> R<TlsAcceptor> {
    let file = cache_dir().join("localhost.pfx");
    let read = |b: &[u8]| Identity::from_pkcs12(b, "").and_then(TlsAcceptor::new).ok();
    let kept = std::fs::read(&file).ok();
    let age = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if let Some(c) = kept.as_deref().filter(|_| age.is_some_and(|a| a.as_secs() < 86400)).and_then(read) {
        return Ok(c);
    }
    if let Ok(b) = http_bytes("GET", CERT, &[], None) {
        if let Some(c) = read(&b) {
            let _ = write_atomic(&file, &b);
            return Ok(c);
        }
    }
    kept.as_deref().and_then(read).map_or_else(|| err("Couldn't get Deceive's certificate. Check your internet and try again."), Ok)
}

fn start(tls: TlsAcceptor, config: u16, chat: u16) -> R<Arc<Proxy>> {
    let mut cur = lock(&PROXY);
    if let Some(p) = cur.as_ref() {
        return Ok(p.clone());
    }
    let (config, chat) = (TcpListener::bind(("127.0.0.1", config))?, TcpListener::bind(("127.0.0.1", chat))?);
    let p = Arc::new(Proxy {
        config_port: config.local_addr()?.port(),
        chat_port: chat.local_addr()?.port(),
        tls: Mutex::new(tls),
        host: Mutex::new(None),
    });
    let me = p.clone();
    spawn(move || for s in config.incoming().flatten() {
        let me = me.clone();
        spawn(move || drop(me.answer_config(s)));
    });
    let me = p.clone();
    spawn(move || for s in chat.incoming().flatten() {
        let me = me.clone();
        spawn(move || if let Err(e) = me.chat(s) { note(|| format!("chat ended: {}", e.msg)) });
    });
    *cur = Some(p.clone());
    Ok(p)
}

// ---- the client's settings

impl Proxy {
    fn remember(&self) {
        let h = lock(&self.host).clone();
        let v = json!({"config": self.config_port, "chat": self.chat_port, "host": h.as_ref().map(|h| &h.0), "port": h.as_ref().map(|h| h.1)});
        let _ = write_atomic(&saved_at(), v.to_string().as_bytes());
    }

    /// One request for the client's settings: ask Riot the same, and change where chat goes.
    fn answer_config(&self, mut s: TcpStream) -> std::io::Result<()> {
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut head = vec![];
        let mut buf = [0; 8192];
        let end = loop {
            if let Some(i) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            let n = s.read(&mut buf)?;
            if n == 0 || head.len() > 256 * 1024 {
                return Ok(());
            }
            head.extend(&buf[..n]);
        };
        let head = String::from_utf8_lossy(&head[..end]).to_string();
        let mut lines = head.split("\r\n");
        let mut first = lines.next().unwrap_or("").split(' ');
        let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
        let (code, body) = if method != "GET" || !path.starts_with('/') {
            (405, b"{}".to_vec())
        } else {
            let skip = ["host", "connection", "accept-encoding", "content-length", "transfer-encoding"];
            let headers: Headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).filter(|(k, _)| !skip.contains(&k.as_str())).collect();
            self.config(path, &headers)
        };
        s.write_all(format!("HTTP/1.1 {code} \r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes())?;
        s.write_all(&body)
    }

    fn config(&self, path: &str, headers: &Headers) -> (u16, Vec<u8>) {
        let mut rq = agent(false).get(&format!("{CONFIG}{path}"));
        for (k, v) in headers {
            rq = rq.set(k, v);
        }
        // the client tries again by itself when Riot has a problem, so it gets to see that
        let (code, r) = match rq.call() {
            Ok(r) => (r.status(), r),
            Err(ureq::Error::Status(c, r)) => (c, r),
            Err(_) => return (502, b"{}".to_vec()),
        };
        let mut raw = vec![];
        if r.into_reader().read_to_end(&mut raw).is_err() {
            return (502, b"{}".to_vec());
        }
        let Some(mut v) = serde_json::from_slice::<Value>(&raw).ok().filter(|v| code == 200 && v.is_object()) else { return (code, raw) };
        let affinity = || {
            let auth: Headers = headers.iter().filter(|h| h.0 == "authorization").cloned().collect();
            let jwt = String::from_utf8(http_bytes("GET", AFFINITY, &auth, None).ok()?).ok()?;
            let body = b64::URL_SAFE_NO_PAD.decode(jwt.trim().split('.').nth(1)?.trim_end_matches('=')).ok()?;
            Some(serde_json::from_slice::<Value>(&body).ok()?["affinity"].as_str()?.to_string())
        };
        if let Some(new) = redirect(&mut v, self.chat_port, affinity) {
            let mut h = lock(&self.host);
            // the general server never replaces the one meant for this account
            if new.2 || h.as_ref().is_none_or(|h| !h.2) {
                *h = Some(new);
                drop(h);
                self.remember();
            }
        }
        (code, v.to_string().into_bytes())
    }
}

/// Point chat at this PC. Returns where Riot had it: host, port, and whether that's for this account.
fn redirect(v: &mut Value, port: u16, affinity: impl FnOnce() -> Option<String>) -> Option<(String, u16, bool)> {
    let mut host = v["chat.host"].as_str().map(|h| (h.to_string(), false));
    let real = v["chat.port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(5223);
    if v["chat.affinities"].is_object() {
        if v["chat.affinity.enabled"] == true {
            if let Some(h) = affinity().and_then(|a| v["chat.affinities"][a.as_str()].as_str().map(String::from)) {
                host = Some((h, true));
            }
        }
        v["chat.affinities"].as_object_mut()?.values_mut().for_each(|h| *h = json!(LOCAL));
    }
    if v.get("chat.host").is_some() {
        v["chat.host"] = json!(LOCAL);
    }
    if v.get("chat.port").is_some() {
        v["chat.port"] = json!(port);
    }
    host.map(|(h, sure)| (h, real, sure))
}

// ---- chat

/// One end of the chat. Nothing here waits: what can't be sent yet stays in `out`.
struct Leg {
    s: TlsStream<TcpStream>,
    out: Vec<u8>,
    trying: usize, // a write that didn't fit must be tried again with exactly the same bytes
}
impl Leg {
    fn new(s: TlsStream<TcpStream>) -> std::io::Result<Leg> {
        s.get_ref().set_nonblocking(true)?;
        Ok(Leg { s, out: vec![], trying: 0 })
    }
    /// Everything that has arrived. None: the other side hung up.
    fn read(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        let (mut all, mut buf) = (vec![], [0; 16384]);
        while all.len() < BIGGEST {
            match self.s.read(&mut buf) {
                Ok(0) => return Ok(if all.is_empty() { None } else { Some(all) }),
                Ok(n) => all.extend(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Some(all))
    }
    fn send(&mut self) -> std::io::Result<()> {
        while !self.out.is_empty() {
            let n = if self.trying > 0 { self.trying } else { self.out.len().min(8192) };
            match self.s.write(&self.out[..n]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(k) => {
                    self.out.drain(..k);
                    self.trying = 0;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    self.trying = n;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// Wait until either end has something, or a moment has passed.
fn wait(legs: [&Leg; 2]) {
    use windows_sys::Win32::Networking::WinSock::*;
    let mut p = legs.map(|l| WSAPOLLFD {
        fd: l.s.get_ref().as_raw_socket() as usize,
        events: POLLRDNORM | if l.out.is_empty() { 0 } else { POLLWRNORM },
        revents: 0,
    });
    if unsafe { WSAPoll(p.as_mut_ptr(), 2, 300) } < 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What went by, for the live test. Never what it said.
#[cfg(test)]
static NOTES: Mutex<Vec<String>> = Mutex::new(vec![]);
fn note(_f: impl FnOnce() -> String) {
    #[cfg(test)]
    lock(&NOTES).push(_f());
}
fn shape(x: &str) -> String {
    let name = std::str::from_utf8(tag_name(x.as_bytes())).unwrap_or("?");
    let kids = inside(x).map(|(v, _)| v.into_iter().map(|(n, at)| match n {
        "show" => x[at].to_string(),
        "games" => shape(&x[at]),
        _ => n.to_string(),
    }).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    format!("{name}{}({kids})", if to_someone(x) { "[to someone]" } else { "" })
}

/// Counts a chat that's running, however it ends.
struct Running;
impl Running {
    fn new() -> Running {
        CHATS.fetch_add(1, SeqCst);
        *lock(&STARTED) = 0.0;
        wake();
        Running
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if CHATS.fetch_sub(1, SeqCst) == 1 {
            *lock(&ME) = None;
        }
        wake();
    }
}

impl Proxy {
    fn chat(&self, s: TcpStream) -> R<()> {
        let bad = |e: String| err::<()>(e).unwrap_err();
        let limits = |s: &TcpStream| -> std::io::Result<()> {
            s.set_nodelay(true)?;
            s.set_read_timeout(Some(Duration::from_secs(15)))?;
            s.set_write_timeout(Some(Duration::from_secs(15)))
        };
        limits(&s)?;
        let tls = lock(&self.tls).clone();
        let client = tls.accept(s).map_err(|e| bad(e.to_string()))?;
        let Some((host, port, _)) = lock(&self.host).clone() else { return err("chat before settings") };
        let addr = (host.as_str(), port).to_socket_addrs()?.next().ok_or_else(|| bad("no chat server".into()))?;
        let s = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
        limits(&s)?;
        let server = TlsConnector::new().map_err(|e| bad(e.to_string()))?.connect(&host, s).map_err(|e| bad(e.to_string()))?;
        let _on = Running::new();
        relay(Leg::new(client)?, Leg::new(server)?)
    }
}

fn relay(mut client: Leg, mut server: Leg) -> R<()> {
    let mut parts = Stanzas::default();
    let mut last: Option<String> = None; // your status as the client last sent it
    let mut shown = SHOWN.load(SeqCst);
    let sent = |p: &str, shown: bool| if shown { Some(p.to_string()) } else { hide(p) };
    loop {
        wait([&client, &server]);
        let Some(b) = client.read()? else { break };
        for part in parts.push(&b)? {
            match part {
                Part::Other(b) => server.out.extend(b),
                Part::Presence(p) => {
                    if !to_someone(&p) {
                        *lock(&ME) = game(&p);
                        last = Some(p.clone());
                    }
                    // one that can't be read is dropped: better no news than telling friends
                    let new = sent(&p, shown).unwrap_or_default();
                    note(|| format!("client {} -> riot {}", shape(&p), if new.is_empty() { "nothing".into() } else { shape(&new) }));
                    server.out.extend(new.into_bytes());
                }
            }
        }
        let now = SHOWN.load(SeqCst);
        if now != shown {
            shown = now;
            let new = last.as_deref().and_then(|p| sent(p, shown)).unwrap_or_default();
            note(|| format!("switched -> riot {}", if new.is_empty() { "nothing".into() } else { shape(&new) }));
            server.out.extend(new.into_bytes());
        }
        let Some(b) = server.read()? else { break };
        client.out.extend(b);
        server.send()?;
        client.send()?;
        if client.out.len().max(server.out.len()) > BIGGEST {
            return err("one end stopped reading");
        }
    }
    let _ = (client.send(), server.send(), client.s.shutdown(), server.s.shutdown());
    Ok(())
}

// ---- just enough XML for chat, which has no comments, CDATA or processing instructions in it

/// Where the tag starting at `i` ends. None: the rest hasn't arrived.
fn tag_end(b: &[u8], i: usize) -> Option<usize> {
    let mut quote = 0;
    for (n, c) in b[i..].iter().enumerate() {
        match *c {
            c if quote != 0 => if c == quote { quote = 0 },
            b'"' | b'\'' => quote = *c,
            b'>' => return Some(i + n + 1),
            _ => {}
        }
    }
    None
}
fn tag_name(t: &[u8]) -> &[u8] {
    let t = &t[1..];
    &t[..t.iter().position(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/')).unwrap_or(t.len())]
}
/// Where the whole element starting at `i` ends.
fn element_end(b: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 0;
    loop {
        i += b[i..].iter().position(|c| *c == b'<')?;
        let end = tag_end(b, i)?;
        if b[i + 1] == b'/' {
            depth -= 1;
        } else if b[end - 2] != b'/' {
            depth += 1;
        }
        i = end;
        if depth <= 0 {
            return Some(end);
        }
    }
}
/// The elements directly inside this one, by name, and where its insides are.
fn inside(x: &str) -> Option<(Vec<(&str, Range<usize>)>, Range<usize>)> {
    let b = x.as_bytes();
    let mut i = tag_end(b, 0)?;
    if b[i - 2] == b'/' {
        return Some((vec![], i..i));
    }
    let end = x.rfind("</")?;
    let all = i..end;
    let mut v = vec![];
    while let Some(n) = b[i..end].iter().position(|c| *c == b'<') {
        let e = element_end(&b[..end], i + n)?;
        v.push((std::str::from_utf8(tag_name(&b[i + n..e])).ok()?, i + n..e));
        i = e;
    }
    Some((v, all))
}
fn child<'a>(x: &'a str, name: &str) -> Option<&'a str> {
    inside(x)?.0.into_iter().find(|c| c.0 == name).map(|c| &x[c.1])
}
fn has_attr(x: &str, name: &str, value: Option<&str>) -> bool {
    let mut rest = &x[..tag_end(x.as_bytes(), 0).unwrap_or(x.len())];
    rest = &rest[(1 + tag_name(rest.as_bytes()).len()).min(rest.len())..];
    // name='value' one after another; a value can hold spaces and = signs of its own
    while let Some((k, v)) = rest.split_once('=') {
        let v = v.trim_start();
        let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) else { return false };
        let Some((v, more)) = v[1..].split_once(q) else { return false };
        if k.trim() == name && value.is_none_or(|w| w == v) {
            return true;
        }
        rest = more;
    }
    false
}

#[derive(Debug, PartialEq)]
enum Part {
    Presence(String),
    Other(Vec<u8>),
}
/// Cuts what the client sends into whole messages, however it was split on the way.
#[derive(Default)]
struct Stanzas(Vec<u8>);
impl Stanzas {
    fn push(&mut self, more: &[u8]) -> R<Vec<Part>> {
        self.0.extend(more);
        let b = &self.0;
        let (mut out, mut i) = (vec![], 0);
        while i < b.len() {
            let end = if b[i] != b'<' {
                // the space it sends now and then to keep the connection open
                b[i..].iter().position(|c| *c == b'<').map_or(b.len(), |n| i + n)
            } else {
                // the stream itself opens at the start and closes at the very end
                let alone = b[i..].starts_with(b"<?") || b[i..].starts_with(b"</") || b[i..].starts_with(b"<stream:stream");
                let maybe = b.len() - i < 14; // too short to say
                match if alone { tag_end(b, i) } else if maybe { tag_end(b, i).and_then(|_| element_end(b, i)) } else { element_end(b, i) } {
                    Some(e) => e,
                    None => break,
                }
            };
            let part = b[i..end].to_vec();
            out.push(if part[0] == b'<' && tag_name(&part) == b"presence" {
                Part::Presence(String::from_utf8(part).unwrap_or_default())
            } else {
                Part::Other(part)
            });
            i = end;
        }
        self.0.drain(..i);
        if self.0.len() > BIGGEST { err("that isn't chat") } else { Ok(out) }
    }
}

/// Meant for one person or a lobby's chat rather than all friends: those pass, or you couldn't talk.
fn to_someone(p: &str) -> bool {
    has_attr(p, "to", None)
}

/// Your status the way friends should get it: offline, with no word about any game.
fn hide(p: &str) -> Option<String> {
    if p.is_empty() {
        return None;
    }
    if to_someone(p) || has_attr(p, "type", Some("unavailable")) {
        return Some(p.into());
    }
    let (parts, all) = inside(p)?;
    if parts.is_empty() {
        return Some(p.into()); // only says that chat is connected
    }
    let mut out = p[..all.start].to_string();
    for (name, at) in parts {
        match name {
            "show" => out += "<show>offline</show>",
            "games" => out += "<games/>",
            "status" => {}
            _ => out += &p[at],
        }
    }
    Some(out + &p[all.end..])
}

/// What VALORANT says about you in there, if it's running.
fn game(p: &str) -> Option<Value> {
    let v = child(child(child(p, "games")?, "valorant")?, "p")?;
    let (_, at) = inside(v)?;
    serde_json::from_slice(&b64::STANDARD.decode(v[at].trim()).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = "<presence id='presence_7'><games><keystone><st>chat</st><s.p>keystone</s.p><pty/></keystone><valorant><st>dnd</st><s.r>PC</s.r><p>eyJhIjoxfQ==</p></valorant><future_game><st>chat</st></future_game></games><show>dnd</show><platform>riot</platform><status>in &gt; game</status></presence>";

    #[test]
    fn friends_hear_nothing() {
        let h = hide(FULL).unwrap();
        assert_eq!(h, "<presence id='presence_7'><games/><show>offline</show><platform>riot</platform></presence>");
        assert_eq!(game(FULL), Some(json!({"a": 1}))); // valset still knows
        assert_eq!(game(&h), None);
        // lobbies and goodbyes go through untouched
        for p in ["<presence to='room@x/me'><show>chat</show></presence>", "<presence type='unavailable'/>", "<presence/>"] {
            assert_eq!(hide(p).as_deref(), Some(p));
        }
        assert_eq!(hide("<presence id='a to=b'><show>chat</show></presence>").unwrap(), "<presence id='a to=b'><show>offline</show></presence>");
        // broken: dropped, never passed on
        assert_eq!(hide("<presence><show>chat</presence>"), None);
        assert_eq!(hide(""), None);
    }

    /// Restarts the real Riot Client through here, and puts it back after:
    /// cargo test live_client -- --ignored --nocapture
    #[test]
    #[ignore = "restarts the Riot Client"]
    fn live_client() {
        assert!(!game_running());
        let t0 = std::time::Instant::now();
        println!("launch: {:?} after {:?}", launch().map_err(|e| e.msg), t0.elapsed());
        let mut was = State::Off;
        let mut flips = vec![(8, false), (4, true)]; // seconds after connecting, seconds after that
        let (mut next, mut signed_in, mut read) = (None::<std::time::Instant>, false, 0);
        while t0.elapsed().as_secs() < 55 {
            let s = state();
            if s != was {
                println!("{:5.1}s {s:?}, chat server {:?}", t0.elapsed().as_secs_f32(), lock(&PROXY).as_ref().and_then(|p| lock(&p.host).clone()));
                if was == State::Starting {
                    next = Some(std::time::Instant::now() + Duration::from_secs(flips.last().map_or(0, |f| f.0 + 4)));
                }
                was = s;
            }
            if !signed_in && crate::riot::get_session().is_ok() {
                signed_in = true;
                println!("{:5.1}s valset is signed in", t0.elapsed().as_secs_f32());
            }
            if next.is_some_and(|n| n <= std::time::Instant::now()) {
                let Some((_, on)) = flips.pop() else { break };
                show(on);
                next = Some(std::time::Instant::now() + Duration::from_secs(6));
            }
            let n = lock(&NOTES);
            n[read..].iter().for_each(|l| println!("{:5.1}s {l}", t0.elapsed().as_secs_f32()));
            read = n.len();
            drop(n);
            std::thread::sleep(Duration::from_millis(100));
        }
        // it has to come back without us
        close_client().unwrap();
        let _ = std::fs::remove_file(saved_at());
        println!("{:?}", open_client().map_err(|e| e.msg));
        assert!(was != State::Off && was != State::Starting && signed_in);
    }

    /// valset closing and coming back while the client is hidden. Run it twice, with
    /// VALSET_STAGE=1 and then 2: each run is one life of valset.
    #[test]
    #[ignore = "restarts the Riot Client"]
    fn live_restart() {
        assert!(!game_running());
        let first = std::env::var("VALSET_STAGE").is_ok_and(|s| s == "1");
        let t0 = std::time::Instant::now();
        if first { drop(launch().map_err(|e| e.msg).unwrap()) } else { resume() }
        while state() != State::Offline && t0.elapsed().as_secs() < 50 {
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("stage {}: {:?} after {:.1}s", if first { 1 } else { 2 }, state(), t0.elapsed().as_secs_f32());
        std::thread::sleep(Duration::from_secs(3));
        lock(&NOTES).iter().for_each(|l| println!("  {l}"));
        let ok = state() == State::Offline;
        if !first {
            close_client().unwrap();
            let _ = std::fs::remove_file(saved_at());
            open_client().unwrap();
        }
        assert!(ok);
    }

    #[test]
    fn a_status_is_caught_however_it_is_split() {
        let open = "<?xml version='1.0'?><stream:stream to='x' version='1.0'>";
        let iq = "<iq type='set' id='1'><query><a b='>'/></query></iq>";
        let all = format!("{open}{iq} {FULL}<message to='p'><body>presence &lt;presence&gt; hé</body></message>{FULL}</stream:stream>");
        for size in [1, 2, 7, 13, 64, 5000] {
            let mut s = Stanzas::default();
            let parts: Vec<Part> = all.as_bytes().chunks(size).flat_map(|c| s.push(c).unwrap()).collect();
            assert_eq!(parts.iter().filter(|p| **p == Part::Presence(FULL.into())).count(), 2, "{size}");
            let back: Vec<u8> = parts.into_iter().flat_map(|p| match p { Part::Presence(p) => p.into_bytes(), Part::Other(b) => b }).collect();
            assert_eq!(String::from_utf8(back).unwrap(), all, "{size}"); // nothing lost, nothing held back
        }
        // an unfinished one waits
        let mut s = Stanzas::default();
        assert_eq!(s.push(b"<presence><show>ch").unwrap(), vec![]);
    }

    #[test]
    fn chat_is_pointed_here() {
        let riot = json!({"chat.host": "general", "chat.port": 5223, "chat.affinity.enabled": true, "chat.affinities": {"eu": "eu.chat", "na": "na.chat"}, "x": 1});
        let mut v = riot.clone();
        assert_eq!(redirect(&mut v, 9, || Some("eu".into())), Some(("eu.chat".into(), 5223, true)));
        assert_eq!(v, json!({"chat.host": LOCAL, "chat.port": 9, "chat.affinity.enabled": true, "chat.affinities": {"eu": LOCAL, "na": LOCAL}, "x": 1}));
        assert_eq!(redirect(&mut riot.clone(), 9, || None), Some(("general".into(), 5223, false)));
        let mut other = json!({"x": 1});
        assert_eq!(redirect(&mut other, 9, || panic!("nothing to look up")), None);
        assert_eq!(other, json!({"x": 1}));
    }
}
