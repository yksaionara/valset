//! Your Discord status: what you're doing in VALORANT, through the Discord app on this PC (its
//! local pipe, no internet and no Discord login). Off when Discord isn't running.
//!
//! Discord shows it under an "application" made on discord.com/developers: its name is what
//! your status says you're playing. Put that application's id in APP_ID; empty turns this off.
use crate::live::spawn;
use crate::util::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

pub const APP_ID: &str = "1586771235801407741";
const AGAIN: Duration = Duration::from_secs(15); // re-send, and notice a Discord that was closed

/// What the status says. None clears it.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Status {
    pub details: String,
    pub state: String,
    pub image: Option<String>, // a picture's URL: the map
    pub image_text: String,
    pub small: Option<String>, // the agent, or your rank in the menus
    pub small_text: String,
    pub since: Option<i64>, // unix seconds: Discord counts up from here
}

pub struct Discord {
    tx: Sender<Option<Status>>,
}

impl Discord {
    pub fn start() -> Discord {
        let (tx, rx) = channel();
        if !APP_ID.is_empty() {
            spawn(move || run(rx));
        }
        Discord { tx }
    }
    /// Show this, or nothing. Cheap: only a change goes to Discord.
    pub fn set(&self, s: Option<Status>) {
        let _ = self.tx.send(s);
    }
}

fn run(rx: Receiver<Option<Status>>) {
    let mut pipe: Option<std::fs::File> = None;
    let mut want: Option<Status> = None;
    let mut sent: Option<Option<Status>> = None; // what Discord shows now, as far as we know
    loop {
        match rx.recv_timeout(AGAIN) {
            Ok(s) => want = s,
            Err(RecvTimeoutError::Timeout) => sent = None, // send it again: a closed Discord shows up as an error
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(s) = rx.try_recv() {
            want = s;
        }
        if sent.as_ref() == Some(&want) {
            continue;
        }
        if pipe.is_none() {
            if want.is_none() {
                continue; // nothing to show and nothing shown
            }
            pipe = connect();
        }
        let Some(p) = pipe.as_mut() else { continue };
        if send(p, 1, &activity(want.as_ref())).is_ok() {
            sent = Some(want.clone());
        } else {
            (pipe, sent) = (None, None); // Discord was closed; try again in a while
        }
    }
}

/// Discord listens on the first free one of ten pipes.
fn connect() -> Option<std::fs::File> {
    for i in 0..10 {
        let Ok(mut p) = std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{i}")) else { continue };
        if send(&mut p, 0, &json!({"v": 1, "client_id": APP_ID})).is_ok() {
            return Some(p);
        }
    }
    None
}

/// One message each way: an opcode, the length, then JSON.
fn send(p: &mut std::fs::File, op: u32, body: &Value) -> R<Value> {
    let b = body.to_string().into_bytes();
    let mut msg = Vec::with_capacity(8 + b.len());
    msg.extend(op.to_le_bytes());
    msg.extend((b.len() as u32).to_le_bytes());
    msg.extend(b);
    p.write_all(&msg)?;
    let mut head = [0u8; 8];
    p.read_exact(&mut head)?;
    let n = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    let mut reply = vec![0u8; n.min(1 << 20)];
    p.read_exact(&mut reply)?;
    let v: Value = serde_json::from_slice(&reply).unwrap_or_default();
    // opcode 2 is Discord closing on us, for a wrong id for example
    if u32::from_le_bytes([head[0], head[1], head[2], head[3]]) == 2 || v["evt"] == "ERROR" {
        return err(v["data"]["message"].as_str().unwrap_or("Discord said no").to_string());
    }
    Ok(v)
}

fn activity(s: Option<&Status>) -> Value {
    let pid = std::process::id();
    let nonce = format!("{}", (now() * 1000.0) as u64);
    let Some(s) = s else { return json!({"cmd": "SET_ACTIVITY", "args": {"pid": pid}, "nonce": nonce}) };
    let mut a = json!({"details": s.details, "state": s.state, "type": 0});
    let mut assets = json!({});
    if let Some(i) = &s.image {
        assets["large_image"] = json!(i);
        assets["large_text"] = json!(s.image_text);
    }
    if let Some(i) = &s.small {
        assets["small_image"] = json!(i);
        assets["small_text"] = json!(s.small_text);
    }
    if assets.as_object().is_some_and(|o| !o.is_empty()) {
        a["assets"] = assets;
    }
    if let Some(t) = s.since {
        a["timestamps"] = json!({"start": t});
    }
    json!({"cmd": "SET_ACTIVITY", "args": {"pid": pid, "activity": a}, "nonce": nonce})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn says_what_you_are_doing() {
        let s = Status { details: "Ranked on Ascent".into(), state: "as Jett".into(), image: Some("https://x/map.png".into()), since: Some(5), ..Default::default() };
        let v = activity(Some(&s));
        assert_eq!(v["args"]["activity"]["details"], "Ranked on Ascent");
        assert_eq!(v["args"]["activity"]["assets"]["large_image"], "https://x/map.png");
        assert!(v["args"]["activity"]["assets"]["small_image"].is_null());
        assert_eq!(v["args"]["activity"]["timestamps"]["start"], 5);
        assert!(activity(None)["args"]["activity"].is_null()); // clears it
    }
}
