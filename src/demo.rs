//! `valset demo`: the whole window on a simulated VALORANT. A made-up lobby goes round and
//! round (menus, agent select, match, result) and shows every hint there is. Your notes, saves
//! and options are copies in a throwaway folder, so nothing real changes.
use crate::people;
use crate::riot::*;
use crate::tables::{tables, Tables};
use crate::util::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ME: &str = "00000000-0000-4000-8000-00000000dead";
const PARTY: &str = "demo-party-you";
const MAPS: [&str; 8] = ["Ascent", "Bind", "Haven", "Split", "Lotus", "Sunset", "Icebox", "Breeze"];

// name, tier, rr, peak, level (0: hidden), K/D, HS%, form, main agent, what they show
type P = (&'static str, i64, i64, i64, i64, f64, i64, &'static str, &'static str, &'static str);
const POOL: [P; 17] = [
    ("Kiwi#duo", 14, 61, 15, 212, 1.12, 24, "WLW", "Sage", "friend"),
    ("Sl0wHands#000", 12, 0, 13, 88, 0.71, 14, "LLL", "Reyna", "avoid"),
    ("mochi#cat", 13, 45, 16, 340, 1.05, 21, "WLL", "Killjoy", "good"),
    ("throwbot#4you", 13, 0, 16, 140, 0.25, 12, "LLW", "Chamber", "trader"),
    ("pocketsand#lol", 14, 0, 14, 129, 1.18, 25, "LWW", "Sova", "trio"),
    ("pocketlint#lol", 12, 90, 13, 118, 0.92, 19, "LWW", "Viper", "trio"),
    ("pocketwatch#lol", 15, 40, 16, 203, 1.25, 26, "LWW", "Fade", "trio"),
    ("fresh_acct#x1", 19, 44, 19, 23, 1.92, 34, "WWW", "Jett", "smurf"),
    ("quietstorm#ghost", 14, 55, 15, 260, 1.15, 23, "LWL", "Cypher", "incognito"),
    ("tapdancer#7777", 0, 0, 14, 156, 0.0, 0, "", "", "unranked"),
    ("Hollowpoint#NA1", 21, 82, 24, 97, 1.31, 27, "WWW", "Raze", ""),
    ("Glasswing#777", 13, 70, 14, 401, 0.97, 20, "WLW", "Jett", "offmain"),
    ("nightowl#EUW", 27, 33, 27, 0, 1.09, 31, "WWL", "Omen", ""),
    ("brimbo#smoke", 5, 5, 8, 64, 0.88, 17, "LWL", "Brimstone", ""),
    ("tiltproof#zen", 8, 77, 11, 75, 1.0, 19, "WLW", "Skye", ""),
    ("snackbreak#afk", 11, 66, 12, 51, 0.79, 15, "LLL", "Phoenix", ""),
    ("echo#echo", 17, 0, 19, 310, 1.08, 24, "WWL", "Astra", ""),
];

/// Small repeatable random numbers; the demo needs variety, not quality.
fn rnd() -> f64 {
    static S: Mutex<u64> = Mutex::new(0);
    let mut s = lock(&S);
    if *s == 0 {
        *s = now_ms() as u64 | 1;
    }
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    (*s >> 11) as f64 / (1u64 << 53) as f64
}
fn pick<T: Clone>(v: &[T]) -> Option<T> {
    v.get((rnd() * v.len() as f64) as usize).cloned()
}
fn between(a: f64, b: f64) -> f64 {
    a + (b - a) * rnd()
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Menus,
    Select,
    Game,
}

struct Seat {
    id: String,
    team: &'static str,
    agent: String,
    lock: f64,
}

struct World {
    step: Step,
    since: f64,
    until: f64,
    round: usize,
    mid: String,
    map: String,
    seats: Vec<Seat>,
    details: HashMap<String, Arc<Match>>,
    history: HashMap<String, Vec<Hist>>,
    rr: HashMap<String, RrMove>,
    skins: HashMap<String, Skins>,
    my_tier: i64,
    my_rr: i64,
    hold: bool, // stay on each part until it's skipped
}

pub struct Demo {
    w: Arc<Mutex<World>>,
}

fn who(id: &str) -> Option<&'static P> {
    POOL.iter().find(|p| p.0 == id)
}
fn agent(t: &Tables, want: &str, taken: &[String]) -> String {
    let free: Vec<String> = t.agents.keys().filter(|k| !taken.contains(k)).cloned().collect();
    let hit = free.iter().find(|k| t.agents[*k].name == want).cloned();
    hit.or_else(|| pick(&free)).unwrap_or_default()
}

/// A finished match. seats: (id, team, agent, party, K/D or 0, HS% or 0)
fn finished(map: &str, start: i64, seats: &[(String, &str, String, String, f64, i64)], won: bool) -> Match {
    let lost = between(4.0, 11.9) as i64;
    let mut m = Match {
        v: MATCH_FORMAT,
        info: MatchInfo { map_id: Some(map.into()), queue: Some("competitive".into()), game_start_millis: Some(start) },
        teams: [("Blue", won), ("Red", !won)]
            .map(|(t, w)| Team { team_id: t.into(), won: Some(w), rounds_won: Some(if w { 13 } else { lost }) })
            .to_vec(),
        ..Default::default()
    };
    for (id, team, agent, party, kd, hs) in seats {
        let deaths = if *kd > 0.0 && *kd < 0.4 { between(17.0, 22.0) } else { between(11.0, 19.0) }.round();
        let kd = if *kd > 0.0 { *kd } else { between(0.6, 1.4) };
        let kills = (deaths * kd * between(0.85, 1.15)).round().max(2.0);
        let hits = kills * between(5.0, 8.0);
        let head = hits * if *hs > 0 { *hs as f64 } else { between(14.0, 30.0) } / 100.0;
        m.shots.insert(id.clone(), [head.round() as i64, (hits * 0.94 - head).round() as i64, (hits * 0.06).round() as i64]);
        m.players.push(MatchPlayer {
            subject: id.clone(),
            team_id: Some(team.to_string()),
            character_id: Some(agent.clone()),
            party_id: Some(party.clone()),
            stats: Some(Stats {
                kills: kills as i64,
                deaths: deaths as i64,
                assists: between(2.0, 10.0) as i64,
                score: (kills * between(210.0, 260.0) + 1000.0) as i64,
                rounds_played: 13 + lost,
            }),
        });
    }
    m
}

impl World {
    fn new(t: &Tables) -> World {
        let mut w = World {
            step: Step::Menus,
            since: now(),
            until: now() + 12.0,
            round: 0,
            mid: String::new(),
            map: String::new(),
            seats: vec![],
            details: HashMap::new(),
            history: HashMap::new(),
            rr: HashMap::new(),
            skins: HashMap::new(),
            my_tier: 13,
            my_rr: 86,
            hold: false,
        };
        for id in POOL.iter().map(|p| p.0).chain([ME]) {
            let mut s = Skins::new();
            for (weapon, wid) in SHOWN_WEAPONS {
                let nice = |n: &str| n.ends_with(weapon) && !n.starts_with("Standard");
                let all: Vec<String> = t.skins.iter().filter(|(_, x)| nice(&x.name)).map(|(k, _)| k.clone()).collect();
                if rnd() < 0.7 {
                    s.extend(pick(&all).map(|k| (wid.to_string(), k)));
                }
            }
            w.skins.insert(id.into(), s);
        }
        let fill = |n: usize| (0..n).map(|i| (format!("filler-{i}"), if i < 4 { "Blue" } else { "Red" }));
        for p in POOL.iter() {
            // the form everyone sees, then older games that K/D and the rest come from
            let older: String = (3..34).map(|_| if rnd() < 0.35 + (p.5 - 0.7) * 0.3 { 'W' } else { 'L' }).collect();
            for (i, res) in p.7.chars().chain(older.chars()).enumerate() {
                // the trio's games are the same three matches
                let trio = p.9 == "trio";
                let mid = if trio { format!("past-trio-{i}") } else { format!("past-{}-{i}", p.0) };
                let start = now_ms() - (i as i64 + 1) * 86_400_000;
                if !w.details.contains_key(&mid) {
                    let team: Vec<&P> = POOL.iter().filter(|q| if trio { q.9 == "trio" } else { q.0 == p.0 }).collect();
                    let mut seats: Vec<_> = team
                        .iter()
                        .map(|q| (q.0.to_string(), "Blue", agent(t, q.8, &[]), format!("party-{mid}"), q.5, q.6))
                        .collect();
                    seats.extend(fill(9).map(|(id, tm)| (id.clone(), tm, agent(t, "", &[]), id, 0.0, 0)));
                    let m = finished(&w.map_url(t), start, &seats, res == 'W');
                    w.details.insert(mid.clone(), Arc::new(m));
                }
                w.history.entry(p.0.into()).or_default().push(Hist { mid, start });
            }
        }
        // two months of your own ranked games, already on disk like they'd be for real
        for i in 0..64usize {
            let (hour, name) = ([13, 16, 19, 20, 22, 1][i % 6], ["Omen", "Jett", "Omen", "Clove", "Jett"][i % 5]);
            let friend = [Some("Kiwi#duo"), None, Some("mochi#cat"), None, Some("Kiwi#duo"), None, None][i % 7];
            let day = chrono::Local::now().date_naive() - chrono::Days::new(i as u64 + 2);
            let at = day.and_hms_opt(hour, 10, 0).and_then(|d| d.and_local_timezone(chrono::Local).earliest());
            let start = at.map_or(0, |d| d.timestamp_millis());
            let odds = 0.5 + if hour == 19 || hour == 20 { 0.12 } else if hour == 1 { -0.2 } else { 0.0 }
                + if name == "Omen" { 0.1 } else { -0.07 } + if friend == Some("Kiwi#duo") { 0.1 } else { 0.0 };
            let won = rnd() < odds;
            let mut seats = vec![(ME.to_string(), "Blue", agent(t, name, &[]), PARTY.to_string(), if name == "Jett" { 0.9 } else { 1.15 }, 22)];
            seats.extend(friend.map(|f| (f.to_string(), "Blue", agent(t, "Sage", &[]), PARTY.to_string(), 1.1, 23)));
            seats.extend(fill(9).skip(friend.is_some() as usize).map(|(id, tm)| (id.clone(), tm, agent(t, "", &[]), id, 0.0, 0)));
            let mid = format!("mine-{i}");
            if let Ok(j) = serde_json::to_vec(&finished(&w.map_url(t), start, &seats, won)) {
                let _ = write_atomic(&match_cache().join(format!("{mid}.json")), &j);
            }
            let rr = if won { between(17.0, 24.0) } else { -between(14.0, 21.0) } as i64;
            w.rr.insert(mid, RrMove { rr, before: 13, after: 13 });
        }
        for (i, (won, rr)) in [(true, 21), (false, -17), (true, 18)].into_iter().enumerate() {
            let (mid, start) = (format!("tonight-{i}"), now_ms() - (40 + 45 * i as i64) * 60_000);
            let mut seats = vec![(ME.to_string(), "Blue", agent(t, ["Omen", "Clove", "Omen"][i], &[]), PARTY.into(), 1.15, 22)];
            seats.extend(fill(9).map(|(id, tm)| (id.clone(), tm, agent(t, "", &[]), id, 0.0, 0)));
            let m = finished(&w.map_url(t), start, &seats, won);
            w.details.insert(mid.clone(), Arc::new(m));
            w.history.entry(ME.into()).or_default().push(Hist { mid: mid.clone(), start });
            w.rr.insert(mid, RrMove { rr, before: 13, after: 13 });
        }
        w
    }

    fn map_url(&self, t: &Tables) -> String {
        let v: Vec<String> = t.maps.iter().filter(|(_, m)| MAPS.contains(&m.name.as_str())).map(|(k, _)| k.clone()).collect();
        pick(&v).unwrap_or_default()
    }

    fn advance(&mut self, t: &Tables, force: bool) {
        if (self.hold || now() < self.until) && !force {
            return;
        }
        self.since = now();
        match self.step {
            Step::Menus => {
                self.round += 1;
                (self.mid, self.map) = (format!("live-{}-{}", self.round, now_ms()), self.map_url(t));
                let kind = |k: &str| POOL.iter().filter(|p| p.9 == k).map(|p| p.0).collect::<Vec<_>>();
                let (mut blue, mut red) = (vec![ME], vec![]);
                if self.round % 2 == 1 {
                    for k in ["friend", "avoid", "good", "trader"] {
                        blue.extend(kind(k));
                    }
                    for k in ["trio", "smurf", "incognito"] {
                        red.extend(kind(k));
                    }
                } else {
                    blue.extend(["Kiwi#duo", "tapdancer#7777", "Hollowpoint#NA1", "Glasswing#777"]);
                    red.extend(["nightowl#EUW", "brimbo#smoke", "tiltproof#zen", "snackbreak#afk", "echo#echo"]);
                }
                self.seats.clear();
                for (team, ids) in [("Blue", blue), ("Red", red)] {
                    let mut taken = vec![];
                    for id in ids {
                        let p = who(id);
                        let want = p.map_or("Omen", |p| if p.9 == "offmain" { "Sage" } else { p.8 });
                        let a = agent(t, want, &taken);
                        taken.push(a.clone());
                        self.seats.push(Seat { id: id.into(), team, agent: a, lock: between(3.0, 25.0) });
                    }
                }
                (self.step, self.until) = (Step::Select, now() + 40.0);
            }
            Step::Select => (self.step, self.until) = (Step::Game, now() + 90.0),
            Step::Game => {
                let won = self.round == 1 || rnd() < 0.55; // the first one ranks you up
                let seats: Vec<_> = self.seats.iter().map(|s| {
                    let p = who(&s.id);
                    let party = if s.id == ME || p.is_some_and(|p| p.9 == "friend") { PARTY.into() } else { s.id.clone() };
                    (s.id.clone(), s.team, s.agent.clone(), party, p.map_or(1.1, |p| p.5), p.map_or(22, |p| p.6))
                }).collect();
                let start = now_ms() - 60_000;
                self.details.insert(self.mid.clone(), Arc::new(finished(&self.map, start, &seats, won)));
                self.history.entry(ME.into()).or_default().insert(0, Hist { mid: self.mid.clone(), start });
                let gain = if won { between(15.0, 24.0) } else { -between(12.0, 21.0) } as i64;
                let before = self.my_tier;
                self.my_rr = (self.my_rr + gain).max(0);
                if self.my_rr >= 100 && self.my_tier < 23 {
                    (self.my_tier, self.my_rr) = (self.my_tier + 1, (self.my_rr - 100).max(10));
                }
                self.rr.insert(self.mid.clone(), RrMove { rr: gain, before, after: self.my_tier });
                (self.step, self.until) = (Step::Menus, now() + 30.0);
            }
        }
    }
}

impl Demo {
    pub fn new() -> Demo {
        let w = World::new(&tables());
        for (kind, tag, note) in [("avoid", "avoid", "throws when losing"), ("good", "good", "great comms")] {
            let p = POOL.iter().find(|p| p.9 == kind).unwrap();
            people::record("demo-old", now_ms() - 3 * 86_400_000, vec![people::Seen {
                puuid: p.0.into(),
                same: true,
                agent: Some(p.8.into()),
                map: Some("Ascent".into()),
                name: Some(p.0.into()),
                won: Some(tag == "good"),
            }]);
            people::set_note(p.0, note);
            people::toggle_tag(p.0, tag);
        }
        Demo { w: Arc::new(Mutex::new(w)) }
    }
    /// Go straight to a match and stay there, to look around in peace.
    pub fn hold(&self) {
        let mut w = lock(&self.w);
        w.hold = true;
        w.advance(&tables(), true);
        w.advance(&tables(), true);
    }
    pub fn skip(&self) {
        lock(&self.w).advance(&tables(), true);
    }
}

impl Backend for Demo {
    fn connect(&self) -> R<Arc<dyn Api>> {
        let s = Session { puuid: ME.into(), name: Some("You".into()), tag: Some("DEMO".into()), ..Default::default() };
        Ok(Arc::new(DemoApi { s, w: self.w.clone() }))
    }
    fn game_running(&self) -> bool {
        true
    }
    fn client(&self, _: &str) -> Option<Client> {
        let mut w = lock(&self.w);
        w.advance(&tables(), false);
        let state = match w.step { Step::Menus => "MENUS", Step::Select => "PREGAME", Step::Game => "INGAME" };
        Some(Client { state: state.into(), score: None })
    }
    fn party_ids(&self) -> HashMap<String, String> {
        HashMap::new()
    }
}

struct DemoApi {
    s: Session,
    w: Arc<Mutex<World>>,
}

/// Ranks and stats trickle in like they do for real.
fn lag() {
    std::thread::sleep(Duration::from_secs_f64(between(0.1, 0.5)));
}

impl Api for DemoApi {
    fn session(&self) -> &Session {
        &self.s
    }
    fn current(&self) -> R<Option<Current>> {
        let w = lock(&self.w);
        if w.step == Step::Menus {
            return Ok(None);
        }
        let game = w.step == Step::Game;
        let seat = |s: &Seat| {
            let p = who(&s.id);
            Row {
                puuid: s.id.clone(),
                team: s.team.into(),
                agent: if game || now() - w.since > s.lock { s.agent.clone() } else { String::new() },
                incognito: p.is_some_and(|p| p.9 == "incognito"),
                level: p.map(|p| p.4).or(Some(166)).filter(|l| *l > 0),
                mastery: Some(1 + s.id.len() as i64 * 3 % 25),
                ..Default::default()
            }
        };
        Ok(Some(Current {
            phase: if game { Phase::Game } else { Phase::Select },
            mid: w.mid.clone(),
            map_id: w.map.clone(),
            queue: "competitive".into(),
            players: w.seats.iter().filter(|s| game || s.team == "Blue").map(seat).collect(),
        }))
    }
    fn my_party(&self) -> R<HashMap<String, String>> {
        Ok([ME, "Kiwi#duo"].map(|k| (k.to_string(), PARTY.to_string())).into())
    }
    fn in_agent_select(&self) -> bool {
        lock(&self.w).step == Step::Select
    }
    fn dodge(&self) -> R<()> {
        let mut w = lock(&self.w);
        if w.step != Step::Select {
            return err("You can only dodge during agent select.");
        }
        (w.step, w.until) = (Step::Menus, now() + 20.0);
        Ok(())
    }
    fn loadouts(&self, _: &Current) -> R<HashMap<String, Skins>> {
        Ok(lock(&self.w).skins.clone())
    }
    fn names(&self, ids: &[String]) -> R<HashMap<String, String>> {
        Ok(ids.iter().map(|i| (i.clone(), if i == ME { "You#DEMO".into() } else { i.clone() })).collect())
    }
    fn mmr(&self, id: &str) -> R<Option<Mmr>> {
        lag();
        let (my_tier, my_rr) = { let w = lock(&self.w); (w.my_tier, w.my_rr) };
        Ok(Some(match who(id) {
            Some(p) if p.1 > 0 => {
                let games = 24 + p.4 % 20;
                let wins = (games as f64 * (0.5 + (p.5 - 1.0) * 0.18).clamp(0.3, 0.7)) as i64;
                Mmr { tier: p.1, rr: p.2, peak: p.3, wins, games, career: games + p.4 * 9, shields: if p.1 % 3 == 0 { 2 } else { 0 } }
            }
            Some(p) => Mmr { peak: p.3, ..Default::default() },
            None => Mmr { tier: my_tier, rr: my_rr, peak: my_tier.max(15), wins: 22, games: 41, career: 400, shields: 0 },
        }))
    }
    fn history(&self, id: &str, from: usize, n: usize) -> R<Vec<Hist>> {
        Ok(lock(&self.w).history.get(id).map(|h| h.iter().skip(from).take(n).cloned().collect()).unwrap_or_default())
    }
    fn played(&self, id: &str, n: usize) -> R<Vec<Hist>> {
        self.history(id, 0, n)
    }
    fn act_start(&self) -> R<i64> {
        Ok(0)
    }
    fn rr_updates(&self) -> R<HashMap<String, RrMove>> {
        Ok(lock(&self.w).rr.clone())
    }
    fn details(&self, mid: &str) -> R<Option<Arc<Match>>> {
        std::thread::sleep(Duration::from_secs_f64(between(0.03, 0.15)));
        Ok(lock(&self.w).details.get(mid).cloned())
    }
}

fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::create_dir_all(to);
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let (p, dest) = (e.path(), to.join(e.file_name()));
        if p.is_dir() {
            copy_dir(&p, &dest);
        } else if !e.file_name().to_string_lossy().starts_with("players.") && !e.file_name().to_string_lossy().starts_with("games-") {
            let _ = std::fs::copy(&p, dest);
        }
    }
}

/// Point everything at a throwaway folder. Call before anything reads a file.
pub fn isolate() {
    let dir = std::env::temp_dir().join("valset-demo-window");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&profiles(), &dir.join("profiles"));
    let _ = std::fs::copy(app_dir().join("valset-window.json"), dir.join("valset-window.json"));
    set_data_dir(dir);
}
