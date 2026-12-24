//! Players you've met: who was in your matches, how those games went, and your own notes and
//! tags. Everything stays on this PC in profiles/players.json, next to your saves. The name of
//! someone who hides it is never stored.
use crate::riot::{Match, RANKED};
use crate::tables::Tables;
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

const MAX_MET: usize = 25;
const MAX_PLAYERS: usize = 4000;

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Met {
    pub mid: String,
    #[serde(default)]
    pub t: i64,
    #[serde(default)]
    pub same: bool,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub map: Option<String>,
    #[serde(default)]
    pub won: Option<bool>,
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Person {
    #[serde(default)]
    pub met: Vec<Met>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub last: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
}
#[derive(Serialize, Deserialize)]
struct Data {
    v: i64,
    players: HashMap<String, Person>,
    #[serde(default)]
    seeded: BTreeSet<String>,
}

/// What the board shows about someone you met before this match.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Memo {
    pub met: usize,
    pub last: Option<Met>,
    pub note: String,
    pub tag: String,
    pub with: usize,
    pub against: usize,
}

static DATA: Mutex<Option<Data>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Data) -> (T, bool)) -> T {
    let mut g = lock(&DATA);
    let file = profiles().join("players.json");
    let d = g.get_or_insert_with(|| {
        let raw = std::fs::read(&file).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_else(|_| {
            if !raw.is_empty() {
                // unreadable: keep a copy instead of writing over your notes
                let _ = std::fs::copy(&file, file.with_extension("broken.json"));
            }
            Data { v: 1, players: HashMap::new(), seeded: BTreeSet::new() }
        })
    });
    let (out, save) = f(d);
    if save {
        if d.players.len() > MAX_PLAYERS {
            let mut loose: Vec<_> = d
                .players
                .iter()
                .filter(|(_, p)| p.note.is_empty() && p.tag.is_empty())
                .map(|(k, p)| (p.last, k.clone()))
                .collect();
            loose.sort();
            for (_, k) in loose.into_iter().take(d.players.len() - MAX_PLAYERS) {
                d.players.remove(&k);
            }
        }
        if let Ok(j) = serde_json::to_vec(d) {
            let _ = write_atomic(&file, &j);
        }
    }
    out
}

pub struct Seen {
    pub puuid: String,
    pub same: bool,
    pub agent: Option<String>,
    pub map: Option<String>,
    pub name: Option<String>,
    pub won: Option<bool>,
}

fn add(d: &mut Data, mid: &str, start: i64, rows: Vec<Seen>) {
    for r in rows {
        let e = d.players.entry(r.puuid).or_default();
        if r.name.is_some() {
            e.name = r.name;
        }
        if let Some(hit) = e.met.iter_mut().find(|m| m.mid == mid) {
            hit.won = hit.won.or(r.won); // adding a match twice only fills in gaps
            continue;
        }
        e.met.push(Met { mid: mid.into(), t: start, same: r.same, agent: r.agent, map: r.map, won: r.won });
        e.met.sort_by_key(|m| -m.t);
        e.met.truncate(MAX_MET);
        e.last = e.last.max(e.met[0].t);
    }
}

pub fn record(mid: &str, start: i64, rows: Vec<Seen>) {
    with(|d| (add(d, mid, start, rows), true))
}

pub fn set_note(id: &str, note: &str) {
    with(|d| {
        d.players.entry(id.into()).or_default().note = note.trim().chars().take(120).collect();
        ((), true)
    })
}
/// Set a tag, or take it off if it's already that one. Returns the tag now.
pub fn toggle_tag(id: &str, tag: &str) -> String {
    with(|d| {
        let e = d.players.entry(id.into()).or_default();
        e.tag = if e.tag == tag { String::new() } else { tag.into() };
        (e.tag.clone(), true)
    })
}
/// good -> avoid -> none
pub fn cycle_tag(id: &str) -> String {
    let cur = with(|d| (d.players.get(id).map(|p| p.tag.clone()).unwrap_or_default(), false));
    toggle_tag(id, match cur.as_str() { "" => "good", "good" => "avoid", x => x })
}
/// Clear the note and tag; the history of meeting them stays.
pub fn forget(id: &str) {
    with(|d| {
        if let Some(e) = d.players.get_mut(id) {
            e.note.clear();
            e.tag.clear();
        }
        ((), true)
    })
}

pub fn summary(id: &str, current: &str) -> Memo {
    with(|d| {
        let Some(e) = d.players.get(id) else { return (Memo::default(), false) };
        let met: Vec<&Met> = e.met.iter().filter(|m| m.mid != current).collect();
        let same = met.iter().filter(|m| m.same).count();
        let memo = Memo {
            met: met.len(),
            last: met.first().map(|m| (*m).clone()),
            note: e.note.clone(),
            tag: e.tag.clone(),
            with: same,
            against: met.len() - same,
        };
        (memo, false)
    })
}

/// Everyone worth listing: tagged or noted players first, then the most recently met.
pub fn listing() -> Vec<(String, Person)> {
    with(|d| {
        let noted = |p: &Person| !p.note.is_empty() || !p.tag.is_empty();
        let mut v: Vec<_> = d
            .players
            .iter()
            .filter(|(_, p)| noted(p) || p.name.is_some() && !p.met.is_empty())
            .map(|(k, p)| (k.clone(), p.clone()))
            .collect();
        v.sort_by_key(|(_, p)| (!noted(p), -p.last));
        (v, false)
    })
}

/// Fill in the people from finished matches, with results. Only ranked matches you played in count.
pub fn seed<M: std::ops::Deref<Target = Match>>(me: &str, matches: impl Iterator<Item = (String, M)>, t: &Tables) {
    let done = with(|d| (d.seeded.clone(), false));
    let mut fresh = vec![];
    for (mid, m) in matches.filter(|(mid, _)| !done.contains(mid)) {
        let ranked = m.info.queue.as_deref() == Some(RANKED);
        let Some(mine) = m.players.iter().find(|p| ranked && p.subject == me) else {
            fresh.push((mid, 0, vec![]));
            continue;
        };
        let won = m.teams.iter().find(|x| Some(&x.team_id) == mine.team_id.as_ref()).and_then(|x| x.won);
        let map = m.info.map_id.as_ref().and_then(|u| t.maps.get(u)).map(|x| x.name.clone());
        let rows = m.players.iter().filter(|p| p.subject != me && !p.subject.is_empty()).map(|p| Seen {
            puuid: p.subject.clone(),
            same: p.team_id == mine.team_id,
            agent: p.character_id.as_deref().and_then(|a| t.agent(a)).map(|a| a.name.clone()),
            map: map.clone(),
            name: None,
            won,
        });
        fresh.push((mid, m.info.game_start_millis.unwrap_or_else(now_ms), rows.collect()));
    }
    if fresh.is_empty() {
        return;
    }
    with(|d| {
        for (mid, start, rows) in fresh {
            add(d, &mid, start, rows);
            d.seeded.insert(mid);
        }
        ((), true)
    })
}
