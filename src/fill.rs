//! Fills in the board in the background: who has queued with whom lately, everyone's last fifteen
//! games, then the rest of their ranked games this act. Riot limits how much can be asked for, so it
//! goes one at a time and leaves room for what the board needs right away.
use crate::riot::*;
use crate::tables::Tables;
use crate::tracker::*;
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

pub const PARTY_GAMES: usize = 25; // of any mode: how far back people who queued together are looked for
pub const PAGE: usize = 25; // the most games Riot lists at once
const TRIES: u8 = 2;

/// kills, deaths, headshots, shots that hit
type Line = [i64; 4];

/// What's kept on disk for a player, so meeting them again doesn't download their act again.
#[derive(Serialize, Deserialize, Default)]
struct Saved {
    games: HashMap<String, Line>,
}
fn saved_at(id: &str) -> std::path::PathBuf {
    act_cache().join(format!("{id}.json"))
}

pub enum News {
    Mates(HashSet<String>),
    Stats(Recent),
    Act(Tally),
}

#[derive(Default)]
struct One {
    ready: bool, // their last few games are on the board
    any: Option<Vec<Hist>>,
    list: Vec<Hist>, // ranked games this act, or their last RECENT if that's more
    asked: usize,
    listed: bool,
    at: usize,
    games: Vec<Game>,
    mates: HashSet<String>,
    sum: Tally,
    rows: HashMap<String, Line>,
    dirty: bool,
}
impl One {
    fn page(&mut self, h: Vec<Hist>, act: i64) {
        self.listed = h.len() < PAGE || h.last().is_some_and(|x| x.start < act);
        self.asked += h.len();
        for x in h {
            if x.start >= act || self.list.len() < RECENT {
                self.list.push(x);
            }
        }
    }
}

#[derive(Default)]
pub struct Fill {
    mid: String,
    pub who: Vec<(String, String)>, // everyone in the match and their team
    p: HashMap<String, One>,
    seen: HashSet<String>,
    links: HashMap<String, HashSet<String>>,
    fails: HashMap<String, u8>,
    unsaved: usize,
}

#[derive(Debug, PartialEq)]
enum Step {
    Any(String),
    Shared(String),
    Page(String, usize),
    Game(String, String),
    Idle,
}

impl Fill {
    /// Start over if this is another match.
    pub fn at(&mut self, mid: &str) -> &mut Fill {
        if self.mid != mid {
            self.save();
            *self = Fill { mid: mid.into(), ..Default::default() };
        }
        self
    }
    /// Their newest ranked games as already listed, once the first few are on the board.
    pub fn first(&mut self, id: &str, h: Option<Vec<Hist>>, act: i64) {
        let saved = std::fs::read(saved_at(id)).ok().and_then(|b| serde_json::from_slice::<Saved>(&b).ok()).unwrap_or_default();
        let one = self.p.entry(id.into()).or_default();
        one.ready = true;
        one.rows.extend(saved.games);
        if let Some(h) = h.filter(|_| one.asked == 0) {
            one.page(h, act);
        }
    }
    pub fn save(&mut self) {
        self.unsaved = 0;
        for (id, one) in self.p.iter_mut().filter(|(_, o)| o.dirty && o.ready) {
            one.dirty = false;
            // once the whole act is listed, anything else is from an act that's over
            let keep = |m: &String| !one.listed || one.list.iter().any(|h| h.mid == *m);
            let games = one.rows.iter().filter(|(m, _)| keep(m)).map(|(m, l)| (m.clone(), *l)).collect();
            if let Ok(j) = serde_json::to_vec(&Saved { games }) {
                let _ = write_atomic(&saved_at(id), &j);
            }
        }
    }
    fn failed(&mut self, key: &str) -> bool {
        let n = self.fails.entry(key.into()).or_default();
        *n += 1;
        *n >= TRIES
    }

    /// `lists`: can more history be asked for now? `blocked`: did Riot say to wait with those? If so,
    /// carry on with the games already listed: K/D and HS% come from them.
    fn next(&self, lists: bool, blocked: bool) -> Step {
        let one = |id: &String| self.p.get(id);
        let any = self.who.iter().find(|(id, _)| one(id).is_none_or(|o| o.any.is_none())).map(|(id, _)| Step::Any(id.clone()));
        if any.is_some() && !blocked {
            return any.unwrap_or(Step::Idle);
        }
        // if two teammates ever queued together, that game is in both their lists
        let mut shared: HashMap<(&str, &str), (i64, Vec<&String>)> = HashMap::new();
        for (id, team) in &self.who {
            for h in one(id).and_then(|o| o.any.as_ref()).into_iter().flatten().filter(|h| !self.seen.contains(&h.mid)) {
                let e = shared.entry((&h.mid, team)).or_default();
                e.0 = h.start;
                e.1.push(id);
            }
        }
        let linked = |a: &String, b: &String| self.links.get(a).is_some_and(|l| l.contains(b));
        let news = |v: &Vec<&String>| v.iter().enumerate().any(|(i, a)| v[i + 1..].iter().any(|b| !linked(a, b)));
        if let Some(((mid, _), _)) = shared.iter().filter(|(_, (_, v))| news(v)).max_by_key(|(k, (start, _))| (*start, **k)) {
            return Step::Shared(mid.to_string());
        }
        let ready = || self.who.iter().filter_map(|(id, _)| one(id).filter(|o| o.ready).map(|o| (id, o)));
        let page = ready().find(|(_, o)| !o.listed).map(|(id, o)| Step::Page(id.clone(), o.asked));
        if lists && page.is_some() {
            return page.unwrap_or(Step::Idle);
        }
        // everyone's newer games before anyone's older ones
        match ready().filter(|(_, o)| o.at < o.list.len()).min_by_key(|(_, o)| o.at) {
            Some((id, o)) => Step::Game(id.clone(), o.list[o.at].mid.clone()),
            None => page.or(any).unwrap_or(Step::Idle),
        }
    }
}

fn line(d: &Match, id: &str) -> Option<Line> {
    let s = d.players.iter().find(|p| p.subject == id)?.stats.clone().unwrap_or_default();
    let [h, b, l] = d.shots.get(id).copied().unwrap_or_default();
    Some([s.kills, s.deaths, h, h + b + l])
}

/// Do the next thing. Returns how many milliseconds to wait before the one after.
pub fn step(fill: &Mutex<Fill>, api: &dyn Api, t: &Tables, told: &dyn Fn(&str, News)) -> u64 {
    let (next, mid) = { let f = lock(fill); (f.next(api.room(true), api.blocked()), f.mid.clone()) };
    let mut news = vec![];
    match next {
        Step::Idle => {
            let mut f = lock(fill);
            if f.unsaved > 0 {
                f.save();
            }
            return 500;
        }
        Step::Any(id) => {
            let got = api.played(&id, PARTY_GAMES);
            let mut f = lock(fill);
            if f.mid != mid {
                return 0;
            }
            let any = match got {
                Ok(h) => Some(h),
                Err(_) => f.failed(&format!("any {id}")).then(Vec::new),
            };
            f.p.entry(id).or_default().any = any;
        }
        Step::Shared(m) => {
            let got = api.details(&m).ok().flatten();
            let mut f = lock(fill);
            if f.mid != mid || got.is_none() && !f.failed(&m) {
                return 0;
            }
            f.seen.insert(m);
            if let Some(d) = got {
                for (id, _) in f.who.clone() {
                    let with: HashSet<String> = party(&d, &id).into_iter().collect();
                    if !with.is_empty() {
                        f.links.entry(id.clone()).or_default().extend(with.iter().cloned());
                        news.push((id, News::Mates(with)));
                    }
                }
            }
        }
        Step::Page(id, from) => {
            if !api.room(true) {
                return 300;
            }
            let got = api.more(&id, from, PAGE);
            if got.is_err() && !api.room(true) {
                return 0; // Riot wants a break from these, not a failure
            }
            let act = api.act_start().unwrap_or(i64::MAX);
            let mut f = lock(fill);
            if f.mid != mid {
                return 0;
            }
            match got {
                Ok(h) => f.p.entry(id.clone()).or_default().page(h, act),
                Err(_) if f.failed(&format!("page {id}")) => f.p.entry(id.clone()).or_default().listed = true,
                Err(_) => {}
            }
            // no ranked games at all, or Riot wouldn't list them: nothing to wait for
            if f.p.get(&id).is_some_and(|o| o.listed && o.list.is_empty()) {
                news.push((id.clone(), News::Stats(Recent { full: true, ..Default::default() })));
            }
            // nothing more this act after all
            if let Some(o) = f.p.get_mut(&id).filter(|o| o.listed && o.at > RECENT && o.at == o.list.len()) {
                o.sum.done = true;
                news.push((id, News::Act(o.sum)));
            }
        }
        Step::Game(id, m) => {
            let (i, known) = { let f = lock(fill); f.p.get(&id).map_or((0, false), |o| (o.at, o.rows.contains_key(&m))) };
            let mut got = None;
            if i < RECENT || !known {
                if !api.has(&m) && !api.room(false) {
                    return 300;
                }
                // only the newest are worth keeping whole
                got = api.glance(&m, i < RECENT).ok().flatten();
                if got.is_none() && !api.room(false) {
                    return 300;
                }
            }
            let mut f = lock(fill);
            if f.mid != mid || got.is_none() && (i < RECENT || !known) && !f.failed(&m) {
                return 0;
            }
            if let Some(d) = &got {
                f.unsaved += 1;
                // it counts for everyone here who played in it
                for (q, _) in f.who.clone() {
                    if let Some(l) = line(d, &q) {
                        let o = f.p.entry(q).or_default();
                        o.rows.insert(m.clone(), l);
                        o.dirty = true;
                    }
                }
            }
            let one = f.p.entry(id.clone()).or_default();
            one.at += 1;
            if let Some(d) = got.filter(|_| i < RECENT) {
                one.games.extend(player_game(&d, &m, &id, t));
                one.mates.extend(party(&d, &id));
            }
            if let Some(l) = one.rows.get(&m) {
                one.sum.add(*l);
            }
            let n = one.list.len();
            (one.sum.total, one.sum.done) = (n, one.at == n && one.listed);
            // the numbers show from the first few games on, and settle once all RECENT are in
            let full = one.at == n.min(RECENT);
            if full || one.at >= FORM && one.at < RECENT {
                let r = Recent { full, ..recent(one.games.clone(), one.mates.clone()) };
                news.push((id.clone(), News::Stats(r)));
            }
            if n > RECENT && one.at >= RECENT && (one.at % 5 == 0 || one.at == n) {
                news.push((id, News::Act(one.sum)));
            }
            if f.unsaved >= 25 {
                f.save();
            }
        }
    }
    for (id, n) in news {
        told(&id, n);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn seat(id: &str, party: &str, k: i64) -> MatchPlayer {
        let stats = Some(Stats { kills: k, deaths: 10, ..Default::default() });
        MatchPlayer { subject: id.into(), party_id: Some(party.into()), stats, ..Default::default() }
    }
    fn hist(ids: impl Iterator<Item = (String, i64)>) -> Vec<Hist> {
        ids.map(|(mid, start)| Hist { mid, start }).collect()
    }
    fn run(f: &Mutex<Fill>, api: &fake::Fake, who: &[&str]) -> HashMap<String, Prof> {
        lock(f).at("now").who = who.iter().map(|i| (i.to_string(), "Blue".to_string())).collect();
        let out = Mutex::new(HashMap::<String, Prof>::new());
        for _ in 0..2000 {
            let told = |id: &str, n: News| lock(&out).entry(id.into()).or_default().take(n);
            if step(f, api, &Tables::default(), &told) == 500 {
                return out.into_inner().unwrap();
            }
        }
        panic!("never finished");
    }

    #[test]
    fn finds_a_duo_in_any_mode_without_downloading_everything() {
        // a and b queued together 24 games ago; a and c only met; nobody else shares the rest
        let own = |p: &str| (0..23).map(|i| (format!("{p}{i}"), 1000 - i as i64)).collect::<Vec<_>>();
        let list = |p: &str, more: &[(&str, i64)]| hist(own(p).into_iter().chain(more.iter().map(|x| (x.0.to_string(), x.1))));
        let api = fake::Fake {
            any: HashMap::from([
                ("a".into(), list("a", &[("met", 6), ("swift", 5)])),
                ("b".into(), list("b", &[("swift", 5)])),
                ("c".into(), list("c", &[("met", 6)])),
            ]),
            matches: HashMap::from([
                ("swift".into(), Match { players: vec![seat("a", "p", 1), seat("b", "p", 1)], ..Default::default() }),
                ("met".into(), Match { players: vec![seat("a", "q", 1), seat("c", "r", 1)], ..Default::default() }),
            ]),
            ..Default::default()
        };
        let got = run(&Mutex::default(), &api, &["a", "b", "c"]);
        assert_eq!((got["a"].mates.clone(), got["b"].mates.clone()), (["b".into()].into(), ["a".into()].into()));
        assert!(!got.contains_key("c"));
        assert_eq!(*lock(&api.asked), ["met", "swift"]);
    }

    #[test]
    fn adds_up_the_whole_act() {
        let _ = std::fs::remove_file(saved_at("fill-a")); // another test can move the data folder mid-run, leaving this behind
        // 60 games this act and 20 from before: 2.0 K/D in the newest RECENT, 1.0 in the rest
        let id = |i: usize| format!("g{i}");
        let api = fake::Fake {
            act: 1000,
            ranked: HashMap::from([("fill-a".into(), hist((0..80).map(|i| (id(i), if i < 60 { 5000 - i as i64 } else { 900 - i as i64 }))))]),
            matches: (0..80).map(|i| (id(i), Match { players: vec![seat("fill-a", "p", if i < RECENT { 20 } else { 10 })], ..Default::default() })).collect(),
            ..Default::default()
        };
        let f = Mutex::new(Fill::default());
        lock(&f).at("now").first("fill-a", None, 0);
        lock(&f).p.get_mut("fill-a").unwrap().rows.insert(id(30), [10, 10, 0, 0]); // from last time
        let got = &run(&f, &api, &["fill-a"])["fill-a"];
        assert_eq!(got.stats.as_ref().map(|s| (s.games.len(), s.kd)), Some((RECENT, Some(2.0))));
        let a = got.act.unwrap();
        assert_eq!((a.games, a.total, a.done, a.k, a.d), (60, 60, true, 600 + 10 * RECENT as i64, 600));
        let asked = lock(&api.asked).clone();
        assert!(asked.len() == 59 && !asked.contains(&id(30)) && !asked.contains(&id(60)));
        let _ = std::fs::remove_file(saved_at("fill-a"));
    }

    #[test]
    fn waits_for_room_and_drops_a_match_that_ended() {
        let api = fake::Fake {
            ranked: HashMap::from([("fill-b".into(), hist((0..12).map(|i| (format!("h{i}"), 9))))]),
            ..Default::default()
        };
        api.full.store(true, Ordering::Relaxed);
        let f = Mutex::new(Fill::default());
        lock(&f).at("now").first("fill-b", None, 0);
        lock(&f).who = vec![("fill-b".into(), "Blue".into())];
        assert_eq!(step(&f, &api, &Tables::default(), &|_, _| ()), 0); // parties never wait
        assert_eq!(step(&f, &api, &Tables::default(), &|_, _| ()), 300);
        api.full.store(false, Ordering::Relaxed);
        assert_eq!(step(&f, &api, &Tables::default(), &|_, _| ()), 0);
        assert!(matches!(lock(&f).next(true, false), Step::Game(..)));
        // more to list, but not now: the games already listed go on
        lock(&f).p.get_mut("fill-b").unwrap().listed = false;
        assert!(matches!(lock(&f).next(true, false), Step::Page(..)));
        assert!(matches!(lock(&f).next(false, false), Step::Game(..)));
        assert_eq!(lock(&f).at("another").next(true, false), Step::Idle);
    }

    #[test]
    fn numbers_show_before_every_game_is_in() {
        let _ = std::fs::remove_file(saved_at("fill-c"));
        let api = fake::Fake {
            act: 1000,
            ranked: HashMap::from([("fill-c".into(), hist((0..20).map(|i| (format!("c{i}"), 5000 - i as i64))))]),
            matches: (0..20).map(|i| (format!("c{i}"), Match { players: vec![seat("fill-c", "p", 20)], ..Default::default() })).collect(),
            ..Default::default()
        };
        let f = Mutex::new(Fill::default());
        lock(&f).at("now").first("fill-c", None, 0);
        lock(&f).who = vec![("fill-c".into(), "Blue".into())];
        let seen = Mutex::new(vec![]);
        while step(&f, &api, &Tables::default(), &|_, n| if let News::Stats(s) = n { lock(&seen).push((s.games.len(), s.kd, s.full)) }) != 500 {}
        let seen = seen.into_inner().unwrap();
        assert_eq!((seen[0], *seen.last().unwrap()), ((FORM, Some(2.0), false), (RECENT, Some(2.0), true)));
        let _ = std::fs::remove_file(saved_at("fill-c"));
    }

    #[test]
    fn no_ranked_games_stops_loading() {
        // one has none; for the other Riot never answers with a list
        let api = fake::Fake { act: 1000, ranked: HashMap::from([("none".into(), vec![])]), ..Default::default() };
        let f = Mutex::new(Fill::default());
        lock(&f).at("now").first("none", None, 0);
        let got = run(&f, &api, &["none"]);
        assert!(got["none"].stats.as_ref().is_some_and(|s| s.full && s.kd.is_none()));
    }

    #[test]
    fn games_go_on_while_riot_blocks_lists() {
        let f = Mutex::new(Fill::default());
        lock(&f).at("now").first("x", Some(hist([("g".to_string(), 5)].into_iter())), 0);
        lock(&f).who = vec![("x".into(), "Blue".into())];
        assert_eq!(lock(&f).next(true, false), Step::Any("x".into()));
        assert_eq!(lock(&f).next(true, true), Step::Game("x".into(), "g".into()));
    }

    #[test]
    fn few_games_this_act_means_the_last_ten() {
        let mut o = One::default();
        o.page(hist((0..25).map(|i| (i.to_string(), if i < 4 { 50 } else { 10 }))), 40);
        assert!(o.listed && o.list.len() == RECENT);
    }
}
