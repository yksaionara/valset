//! Your Discord status: what you're doing in VALORANT, through the Discord app on this PC (its
//! local pipe, no internet and no Discord login). Off when Discord isn't running.
//!
//! Discord shows it under an "application" made on discord.com/developers: its name is what
//! your status says you're playing. Put that application's id in APP_ID; empty turns this off.
use crate::live::spawn;
use crate::riot::Phase;
use crate::tracker::{Board, Game, Rank, Tonight};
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
    pub image: Option<String>, // a picture's URL: the map, or your rank in the menus
    pub image_text: String,
    pub small: Option<String>, // the agent
    pub small_text: String,
    pub since: Option<i64>, // unix seconds: Discord counts up from here
}

fn join(parts: impl IntoIterator<Item = Option<String>>, with: &str) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(with)
}
fn rank_line(r: Option<&Rank>) -> Option<String> {
    r.filter(|r| r.tier > 2).map(|r| format!("{}, {} RR", r.name, r.rr))
}
/// "+22 tonight (3W 1L)"
fn tonight(s: Option<&Tonight>) -> Option<String> {
    let s = s.filter(|s| !s.games.is_empty())?;
    Some(match s.rr {
        Some(rr) => format!("{rr:+} tonight ({}W {}L)", s.w, s.l),
        None => format!("{}W {}L tonight", s.w, s.l),
    })
}

/// In agent select or a match. `score` is the rounds so far, your team's first.
pub fn in_match(b: &Board, s: Option<&Tonight>, score: Option<(i64, i64)>, since: i64) -> Status {
    let me = b.teams.iter().flat_map(|t| &t.players).find(|p| p.me);
    let game = b.phase == Phase::Game;
    let agent = me.and_then(|p| p.agent.clone());
    let what = if game { "Ranked" } else { "Agent select" }; // only ranked matches get a board
    let rounds = score.filter(|_| game).map(|(us, them)| format!("{us}-{them}"));
    let rank = me.and_then(|p| p.rank.as_ref()).or(s.and_then(|s| s.rank.as_ref()));
    let picking = (!game).then(|| "Picking an agent".to_string());
    Status {
        details: join([Some(what.into()), Some(b.map.clone()), rounds], " · "),
        state: join([agent.clone().or(picking), rank_line(rank)], " · "),
        image: b.map_icon.clone(),
        image_text: join([Some(b.map.clone()), tonight(s)], ", "),
        small: me.and_then(|p| p.agent_icon.clone()),
        small_text: join([agent, me.and_then(|p| p.kd).map(|k| format!("{k:.2} K/D")), me.and_then(|p| p.hs).map(|h| format!("{h}% HS"))], ", "),
        since: Some(since),
    }
}

/// In the menus. `last` is the match you just finished, while it's still news.
pub fn in_menus(s: Option<&Tonight>, last: Option<&Game>, since: i64) -> Status {
    let rank = s.and_then(|s| s.rank.as_ref());
    let state = join([rank_line(rank), tonight(s)], " · ");
    let Some(g) = last else {
        let rank = rank.filter(|r| r.tier > 2);
        return Status {
            details: "In the menus".into(),
            state,
            image: rank.and_then(|r| r.icon.clone()),
            image_text: rank.map(|r| r.name.clone()).unwrap_or_default(),
            since: Some(since),
            ..Default::default()
        };
    };
    let draw = g.score.split_once('-').is_some_and(|(a, b)| a == b);
    let word = if draw { "Drew" } else if g.won { "Won" } else { "Lost" };
    Status {
        details: format!("{word} {} on {} · {}", g.score, g.map, g.kda()),
        state,
        image: g.map_icon.clone(),
        image_text: g.map.clone(),
        small: g.agent_icon.clone(),
        small_text: g.agent.clone(),
        since: Some(since),
    }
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
    let mut a = json!({"details": s.details, "type": 0});
    if !s.state.is_empty() {
        a["state"] = json!(s.state); // Discord refuses an empty one
    }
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
    use crate::tracker::{Player, Side};

    fn diamond() -> Rank {
        Rank { tier: 19, name: "Diamond 2".into(), rr: 45, icon: Some("rank.png".into()) }
    }
    fn night() -> Tonight {
        Tonight { games: vec![Game::default()], w: 3, l: 1, rr: Some(22), rank: Some(diamond()), ..Default::default() }
    }
    fn abyss(phase: Phase, agent: Option<&str>) -> Board {
        let me = Player { me: true, agent: agent.map(Into::into), rank: Some(diamond()), kd: Some(1.214), hs: Some(27), ..Default::default() };
        Board {
            phase,
            mid: "m".into(),
            map: "Abyss".into(),
            map_icon: None,
            queue: "competitive".into(),
            teams: vec![Side { mine: true, avg: None, players: vec![me] }],
            edge: None,
            attack: Some(true),
        }
    }

    #[test]
    fn a_match_shows_the_score() {
        let s = in_match(&abyss(Phase::Game, Some("Chamber")), Some(&night()), Some((7, 5)), 9);
        assert_eq!((s.details.as_str(), s.state.as_str()), ("Ranked · Abyss · 7-5", "Chamber · Diamond 2, 45 RR"));
        assert_eq!((s.image_text.as_str(), s.small_text.as_str()), ("Abyss, +22 tonight (3W 1L)", "Chamber, 1.21 K/D, 27% HS"));
        assert_eq!(in_match(&abyss(Phase::Game, None), None, None, 9).details, "Ranked · Abyss");
    }
    #[test]
    fn agent_select_has_no_score() {
        let s = in_match(&abyss(Phase::Select, None), None, Some((13, 9)), 9);
        assert_eq!((s.details.as_str(), s.state.as_str()), ("Agent select · Abyss", "Picking an agent · Diamond 2, 45 RR"));
    }
    #[test]
    fn the_menus_show_your_last_match_and_tonight() {
        let mut g = Game { k: 21, d: 14, a: 5, won: true, score: "13-9".into(), map: "Abyss".into(), ..Default::default() };
        let s = in_menus(Some(&night()), Some(&g), 9);
        assert_eq!((s.details.as_str(), s.state.as_str()), ("Won 13-9 on Abyss · 21/14/5", "Diamond 2, 45 RR · +22 tonight (3W 1L)"));
        (g.won, g.score) = (false, "14-14".into());
        assert!(in_menus(None, Some(&g), 9).details.starts_with("Drew 14-14"));
        let s = in_menus(None, None, 9);
        assert_eq!(s.details, "In the menus");
        assert!(activity(Some(&s))["args"]["activity"]["state"].is_null()); // never an empty line
    }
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
