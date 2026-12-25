//! Your own ranked games, kept for good, and what they say about you: how far the next rank is,
//! when you play best, who you win with and which agent to pick. Riot forgets the RR of older
//! games and the match cache is cleaned after three weeks, so each game is written down here.
use crate::riot::{Match, RrMove, RANKED};
use crate::tables::Tables;
use crate::tracker::{party, player_game, rank, Rank};
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// How many of your newest games the numbers come from.
const WINDOW: usize = 100;
/// Fewer games than this say nothing: they show a dash.
pub const ENOUGH: usize = 8;
/// Points of win rate that make one thing worth recommending over another.
const CLEARLY: i64 = 8;

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct One {
    pub mid: String,
    pub start: i64,
    pub agent: String,
    pub won: bool,
    pub draw: bool,
    pub k: i64,
    pub d: i64,
    pub rr: Option<i64>,
    pub party: Vec<String>,
}

fn file(me: &str) -> PathBuf {
    profiles().join(format!("games-{me}.json"))
}
pub fn load(me: &str) -> Vec<One> {
    std::fs::read(file(me)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
/// Newest first.
pub fn save(me: &str, log: &mut Vec<One>) {
    log.sort_by_key(|g| -g.start);
    log.truncate(3000);
    if let Ok(b) = serde_json::to_vec(log) {
        let _ = write_atomic(&file(me), &b);
    }
}

/// Write a finished match down, if it's ranked, you were in it and it isn't there yet.
pub fn add(log: &mut Vec<One>, me: &str, mid: &str, d: &Match, t: &Tables) -> bool {
    if d.info.queue.as_deref() != Some(RANKED) || log.iter().any(|g| g.mid == mid) {
        return false;
    }
    let Some(g) = player_game(d, mid, me, t) else { return false };
    log.push(One {
        mid: mid.into(),
        start: g.start,
        agent: g.agent,
        won: g.won,
        draw: !d.teams.iter().any(|t| t.won == Some(true)),
        k: g.k,
        d: g.d,
        rr: None,
        party: party(d, me),
    });
    true
}
/// Fill in the RR Riot still knows. True if anything was new.
pub fn add_rr(log: &mut [One], moves: &HashMap<String, RrMove>) -> bool {
    let mut any = false;
    for g in log.iter_mut().filter(|g| g.rr.is_none()) {
        g.rr = moves.get(&g.mid).map(|m| m.rr);
        any |= g.rr.is_some();
    }
    any
}

// ---- what they say

/// One bar: a time of day, a friend or an agent.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Bar {
    pub name: String,
    pub wins: usize,
    pub games: usize,
    pub kd: f64,
}
impl Bar {
    fn of<'a>(name: impl Into<String>, games: impl Iterator<Item = &'a One>) -> Bar {
        let (mut b, mut k, mut d) = (Bar { name: name.into(), ..Default::default() }, 0, 0);
        for g in games {
            (b.games, b.wins, k, d) = (b.games + 1, b.wins + g.won as usize, k + g.k, d + g.d);
        }
        b.kd = k as f64 / d.max(1) as f64;
        b
    }
    pub fn sure(&self) -> bool {
        self.games >= ENOUGH
    }
    pub fn pct(&self) -> i64 {
        (100.0 * self.wins as f64 / self.games.max(1) as f64).round() as i64
    }
}

/// What your RR does over many games.
#[derive(Clone, PartialEq, Debug)]
pub struct Health {
    pub win: f64,
    pub loss: f64,
    /// your win rate, and the one where you'd stay in place (0..1)
    pub wr: f64,
    pub even: f64,
    pub per_game: f64,
}
/// The way to the next rank (Gold to Platinum, not Gold 1 to Gold 2).
#[derive(Clone, PartialEq, Debug)]
pub struct Road {
    pub to: Rank,
    pub need: i64,
    /// by when it's as likely as not, and how few games if you're lucky. None: not at this pace
    pub games: Option<i64>,
    pub best: Option<i64>,
    /// and if you're unlucky
    pub worst: Option<i64>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Mine {
    pub w: usize,
    pub l: usize,
    pub rank: Option<Rank>,
    pub health: Option<Health>,
    pub road: Option<Road>,
    pub hours: Vec<Bar>,
    pub hours_say: String,
    pub mates: Vec<Bar>, // the one called "solo" is you alone
    pub mates_say: String,
    pub agents: Vec<Bar>, // most played first
}

/// The best one worth naming: enough games, and clearly above `than`.
fn best(v: &[Bar], than: i64) -> Option<&Bar> {
    v.iter().filter(|b| b.sure() && b.pct() >= than + CLEARLY).max_by_key(|b| (b.pct(), b.games))
}

fn health(games: &[&One]) -> Option<Health> {
    let avg = |won: bool| {
        let v: Vec<i64> = games.iter().filter(|g| g.won == won).filter_map(|g| g.rr).collect();
        (v.len() >= 3).then(|| v.iter().sum::<i64>() as f64 / v.len() as f64)
    };
    let (win, loss) = (avg(true)?, avg(false)?);
    if games.len() < ENOUGH || win <= 0.0 || loss >= 0.0 {
        return None;
    }
    let wr = games.iter().filter(|g| g.won).count() as f64 / games.len() as f64;
    Some(Health { win, loss, wr, even: -loss / (win - loss), per_game: wr * win + (1.0 - wr) * loss })
}

/// After how many games the chance of having gained `need` RR at least once passes each of
/// `odds`. None: not within 300 games. An average would be far off: near a rank up, a short
/// streak is enough even for someone who's standing still.
fn arrive(need: i64, h: &Health, odds: [f64; 3]) -> [Option<i64>; 3] {
    let (up, down) = ((h.win.round() as usize).max(1), (-h.loss.round()) as usize);
    let mut at = vec![0.0f64; need.max(1) as usize + 1500]; // chance to be this far from the goal
    at[need.max(1) as usize] = 1.0;
    let last = at.len() - 1;
    let (mut there, mut out) = (0.0, [None; 3]);
    for n in 1..=300 {
        let mut next = vec![0.0; at.len()];
        for (left, p) in at.iter().enumerate().filter(|x| *x.1 > 0.0) {
            if left <= up { there += p * h.wr } else { next[left - up] += p * h.wr }
            next[(left + down).min(last)] += p * (1.0 - h.wr);
        }
        at = next;
        for (o, x) in out.iter_mut().zip(odds) {
            if o.is_none() && there >= x {
                *o = Some(n);
            }
        }
    }
    out
}

fn road(r: &Rank, h: &Health, t: &Tables) -> Option<Road> {
    // from Immortal up a rank isn't 100 RR any more
    if !(3..24).contains(&r.tier) {
        return None;
    }
    let to = (r.tier / 3 + 1) * 3;
    let need = (to - r.tier) * 100 - r.rr;
    let [best, games, worst] = arrive(need, h, [0.2, 0.5, 0.8]);
    Some(Road { to: rank(t, to, 0), need, games, best, worst })
}

const HOURS: [(&str, &str); 8] = [
    ("12-3 am", "midnight to 3 am"), ("3-6 am", "3 to 6 am"), ("6-9 am", "6 to 9 am"), ("9-12 am", "9 am to noon"),
    ("12-3 pm", "noon to 3 pm"), ("3-6 pm", "3 to 6 pm"), ("6-9 pm", "6 to 9 pm"), ("9-12 pm", "9 pm to midnight"),
];

/// Everything on the You screen. `hour` turns a game's start into the hour on your clock.
pub fn sum(log: &[One], now: Option<Rank>, names: &HashMap<String, String>, t: &Tables, hour: impl Fn(i64) -> usize) -> Mine {
    let mut all: Vec<&One> = log.iter().filter(|g| !g.draw).collect();
    all.sort_by_key(|g| -g.start);
    all.truncate(WINDOW);
    let me = Bar::of("", all.iter().copied());
    let mut out = Mine { w: me.wins, l: me.games - me.wins, health: health(&all), ..Default::default() };
    out.road = now.as_ref().zip(out.health.as_ref()).and_then(|(r, h)| road(r, h, t));
    out.rank = now;

    // the five times of day you play most, in the order of a day that starts at 6 am
    let slot = |g: &One| hour(g.start) % 24 / 3;
    let mut hours: Vec<(usize, Bar)> = (0..8).map(|i| (i, Bar::of(HOURS[i].0, all.iter().copied().filter(|g| slot(g) == i)))).collect();
    hours.retain(|h| h.1.games > 0);
    hours.sort_by_key(|h| std::cmp::Reverse(h.1.games));
    hours.truncate(5);
    hours.sort_by_key(|h| (h.0 + 6) % 8);
    let bars: Vec<Bar> = hours.iter().map(|h| h.1.clone()).collect();
    let sure = bars.iter().filter(|b| b.sure()).count();
    out.hours_say = match best(&bars, me.pct() - CLEARLY / 2) {
        _ if sure < 2 => "not enough games yet".into(),
        Some(b) => format!("you win most from {}", HOURS.iter().find(|h| h.0 == b.name).map_or("", |h| h.1)),
        None => "about the same at any time".into(),
    };
    out.hours = bars;

    // friends you queue with, against playing alone
    let mut count: HashMap<&str, usize> = HashMap::new();
    all.iter().flat_map(|g| &g.party).for_each(|p| *count.entry(p.as_str()).or_default() += 1);
    let mut ids: Vec<(&str, usize)> = count.into_iter().collect();
    ids.sort_by_key(|x| (std::cmp::Reverse(x.1), x.0));
    let solo = Bar::of("solo", all.iter().copied().filter(|g| g.party.is_empty()));
    out.mates = ids.iter().take(4).map(|(id, _)| {
        let name = names.get(*id).map_or("a friend", |n| crate::live::short_name(n));
        Bar::of(name, all.iter().copied().filter(|g| g.party.iter().any(|p| p == id)))
    }).collect();
    let good: Option<&Bar> = best(&out.mates, solo.pct());
    let sure: Vec<&Bar> = out.mates.iter().filter(|b| b.sure()).collect();
    out.mates_say = if out.mates.is_empty() {
        "you've only queued alone".into()
    } else if let Some(b) = best(&out.mates, me.pct()).filter(|_| !solo.sure() && sure.len() > 1) {
        format!("you win most with {}", b.name)
    } else if sure.is_empty() || !solo.sure() {
        "not enough games yet".into()
    } else if let Some(b) = good {
        format!("better with {} than solo", b.name)
    } else if sure.iter().all(|b| b.pct() + CLEARLY <= solo.pct()) {
        "you win more solo".into()
    } else {
        "about the same as solo".into()
    };
    if solo.games > 0 {
        out.mates.push(solo);
    }

    let mut agents: Vec<&str> = all.iter().map(|g| g.agent.as_str()).filter(|a| *a != "?").collect();
    agents.sort();
    agents.dedup();
    out.agents = agents.iter().map(|a| Bar::of(*a, all.iter().copied().filter(|g| g.agent == *a))).collect();
    out.agents.sort_by_key(|b| std::cmp::Reverse(b.games));
    out
}

/// The hour on this PC's clock.
pub fn local_hour(ms: i64) -> usize {
    use chrono::{Local, TimeZone, Timelike};
    Local.timestamp_millis_opt(ms).single().map_or(0, |d| d.hour() as usize)
}

impl Mine {
    /// What to say about your agents, and the one to pick. `on` is the one you're on now, and
    /// `taken` the ones your teammates have.
    pub fn agent_tip(&self, on: Option<&str>, taken: &[String]) -> (String, Option<&Bar>) {
        let free: Vec<Bar> = self.agents.iter().filter(|b| !taken.contains(&b.name)).cloned().collect();
        let find = |b: Option<&Bar>| b.and_then(|b| self.agents.iter().find(|x| x.name == b.name));
        let top = find(best(&free, 0));
        let Some(top) = top else { return ("not enough games on one agent yet".into(), None) };
        if let Some(cur) = on {
            let known = self.agents.iter().find(|b| b.name == cur && b.sure());
            return match known {
                _ if cur == top.name => (format!("{cur} is your best agent"), Some(top)),
                Some(c) if top.pct() >= c.pct() + CLEARLY => (format!("you're on {cur}. you win more on {}.", top.name), Some(top)),
                Some(_) => (format!("{cur} is a fine pick for you"), None),
                None => (format!("few games on {cur}. you win most on {}.", top.name), Some(top)),
            };
        }
        let low = free.iter().filter(|b| b.sure()).min_by_key(|b| b.pct()).filter(|b| b.pct() + CLEARLY <= top.pct());
        match low {
            Some(l) => (format!("pick {} over {}", top.name, l.name), Some(top)),
            None => (format!("you win most on {}", top.name), Some(top)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `wins` of `n` games, `hour` o'clock, one after another from `day` on
    fn games(n: usize, wins: usize, hour: i64, agent: &str, with: &[&str]) -> Vec<One> {
        (0..n).map(|i| One {
            mid: format!("{agent}{hour}{with:?}{i}"),
            start: (i as i64 * 24 + hour) * 3_600_000,
            agent: agent.into(),
            won: i < wins,
            k: 15,
            d: 10,
            rr: Some(if i < wins { 20 } else { -20 }),
            party: with.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }).collect()
    }
    fn look(log: &[One], tier: i64, rr: i64) -> Mine {
        let t = Tables::default();
        let names = HashMap::from([("k".to_string(), "Kiwi#duo".to_string())]);
        sum(log, Some(rank(&t, tier, rr)), &names, &t, |ms| (ms / 3_600_000 % 24) as usize)
    }

    #[test]
    fn the_way_to_the_next_rank() {
        let m = look(&games(20, 12, 19, "Omen", &[]), 13, 86); // Gold 2 is tier 13
        let (h, r) = (m.health.unwrap(), m.road.unwrap());
        assert!((h.per_game - 4.0).abs() < 1e-9 && (h.even - 0.5).abs() < 1e-9);
        assert_eq!((r.to.tier, r.need, r.games), (15, 114, r.games));
        // six more wins than losses at 60%: 30 games on average, a little less half the time
        let (b, n, w) = (r.best.unwrap(), r.games.unwrap(), r.worst.unwrap());
        assert!(b < n && n < w && (20..=30).contains(&n), "{b} {n} {w}");
        // 30 RR away while standing still: a short streak does it
        let close = look(&games(20, 10, 19, "Omen", &[]), 23, 70).road.unwrap();
        assert!(close.need == 30 && close.games == Some(8) && close.best == Some(2), "{close:?}");
        let losing = look(&games(20, 8, 19, "Omen", &[]), 13, 86).road.unwrap();
        assert_eq!(losing.games, None);
        assert!(look(&games(20, 12, 19, "Omen", &[]), 25, 40).road.is_none()); // Immortal
        assert!(look(&games(4, 2, 19, "Omen", &[]), 13, 0).health.is_none());
    }

    #[test]
    fn times_friends_and_agents() {
        let mut log = games(20, 14, 19, "Omen", &["k"]);
        log.extend(games(20, 8, 1, "Jett", &[]));
        log.extend(games(3, 3, 13, "Sage", &["k", "x"]));
        let m = look(&log, 13, 0);
        assert_eq!((m.w, m.l), (25, 18));
        assert_eq!(m.hours.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["12-3 pm", "6-9 pm", "12-3 am"]);
        assert_eq!(m.hours_say, "you win most from 6 to 9 pm");
        assert_eq!(m.mates.iter().map(|b| (b.name.as_str(), b.games)).collect::<Vec<_>>(), [("Kiwi", 23), ("a friend", 3), ("solo", 20)]);
        assert_eq!(m.mates_say, "better with Kiwi than solo");
        // three wins out of three isn't enough to recommend Sage
        assert_eq!(m.agent_tip(None, &[]).0, "pick Omen over Jett");
        assert_eq!(m.agent_tip(Some("Jett"), &[]).0, "you're on Jett. you win more on Omen.");
        assert_eq!(m.agent_tip(Some("Omen"), &[]).0, "Omen is your best agent");
        // a teammate already has Omen
        assert_eq!(m.agent_tip(Some("Jett"), &["Omen".into()]).0, "Jett is your best agent");
        // hardly ever alone: friends are compared with each other
        let mut log = games(20, 14, 19, "Omen", &["k"]);
        log.extend(games(20, 8, 1, "Jett", &["x"]));
        assert_eq!(look(&log, 13, 0).mates_say, "you win most with Kiwi");
        assert_eq!(look(&[], 13, 0).agent_tip(None, &[]).1, None);
    }

    #[test]
    fn a_draw_is_neither() {
        let mut log = games(10, 5, 19, "Omen", &[]);
        log.push(One { draw: true, start: i64::MAX, ..Default::default() });
        let m = look(&log, 13, 0);
        assert_eq!((m.w, m.l), (5, 5));
    }

    #[test]
    fn rr_is_filled_in_once() {
        let mut log = vec![One { mid: "a".into(), ..Default::default() }, One { mid: "b".into(), rr: Some(5), ..Default::default() }];
        let moves = HashMap::from(["a", "b"].map(|m| (m.to_string(), RrMove { rr: 18, before: 13, after: 13 })));
        assert!(add_rr(&mut log, &moves));
        assert_eq!((log[0].rr, log[1].rr), (Some(18), Some(5)));
        assert!(!add_rr(&mut log, &moves));
    }
}
