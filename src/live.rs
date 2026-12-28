//! Watches for a match on a background thread and keeps the board, your session and the dodge
//! hotkey going. The window only redraws when something here changes, so idling costs nothing.
//!
//! In the menus only the Riot Client on this PC is asked, no internet. In a match, names and
//! loadouts are fetched once, ranks load first, then everyone's last three games, then K/D and HS% from their last fifteen.
//! The rest of their act and who queues with whom is filled in behind that, see `fill`.
use crate::fill::{self, Fill, PAGE};
use crate::mine::{self, Mine};
use crate::people;
use crate::riot::*;
use crate::tables::tables;
use crate::tracker::{self, *};
use crate::util::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const ARM_SECONDS: f64 = 3.0; // the second hotkey press must come within this
const SESSION_TRIES: u32 = 24; // Riot can take a few minutes to list a finished match
const SIGN_IN: f64 = 45.0 * 60.0; // a sign-in works for about an hour, whatever happens to the Riot Client
const RANKS_AGAIN: f64 = 180.0; // Riot can be late with someone's last game, so ranks are read again

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Info,
    Ok,
    Warn,
    Error,
    Avoid,
}

/// What the window reads.
#[derive(Clone, Default)]
pub struct View {
    pub connected: Option<bool>, // None while still looking
    pub message: String,
    pub account: String, // who's signed in
    pub game_open: bool,
    pub board: Option<Arc<Board>>,
    pub score: Option<(i64, i64)>, // rounds so far, your team's first
    pub session: Option<Arc<Tonight>>,
    pub mine: Option<Arc<Mine>>,
    pub armed_until: f64,
    pub events: Vec<(Kind, String)>,
}

#[derive(Default)]
struct State {
    api: Option<Arc<dyn Api>>,
    api_made: f64,
    api_again: f64, // the client didn't answer mid-game: carry on with this sign-in until then
    // this match
    cur: Option<Current>,
    cache: HashMap<String, Prof>,
    queued: HashSet<String>,
    names: HashMap<String, String>,
    loadouts: HashMap<String, Skins>,
    loadout_phase: Option<Phase>,
    loadout_at: f64,
    ranks_phase: Option<Phase>,
    ranks_at: f64,
    parties: HashMap<String, String>,
    parties_at: f64,
    my_party: Option<HashMap<String, String>>,
    // your session
    due: Option<f64>,
    wait: Option<String>,
    tries: u32,
    busy: bool,
    announce: Option<String>,
    seeded: bool,
    // across matches
    seen: HashMap<String, String>,
    recorded: HashSet<String>,
    alerted: HashSet<(String, String)>,
    skipped: String, // the last match that was left out because it isn't ranked
}

impl State {
    fn new_match(&mut self) {
        self.cur = None;
        self.cache.clear();
        self.queued.clear();
        self.names.clear();
        self.loadouts.clear();
        self.parties.clear();
        (self.loadout_phase, self.ranks_phase, self.my_party) = (None, None, None);
        (self.loadout_at, self.ranks_at, self.parties_at) = (0.0, 0.0, 0.0);
    }
    fn mid(&self) -> &str {
        self.cur.as_ref().map_or("", |c| &c.mid)
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// A few threads working through a queue, so loading ten players never floods Riot.
fn pool(n: usize) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..n {
        let rx = rx.clone();
        spawn(move || loop {
            let job = lock(&rx).recv();
            match job {
                Ok(j) => drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(j))),
                Err(_) => return,
            }
        });
    }
    tx
}

pub fn spawn(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().stack_size(512 * 1024).spawn(f);
}

pub struct Live {
    pub back: Arc<dyn Backend>,
    view: Mutex<View>,
    st: Mutex<State>,
    ranks: Mutex<Sender<Job>>,
    stats: Mutex<Sender<Job>>,
    fill: Mutex<Fill>,
    /// names of people you queue with
    friends: Mutex<HashMap<String, String>>,
}

impl Live {
    pub fn start(back: Arc<dyn Backend>) -> Arc<Live> {
        let l = Arc::new(Live {
            back,
            view: Mutex::new(View::default()),
            st: Mutex::new(State { due: Some(0.0), ..Default::default() }),
            ranks: Mutex::new(pool(5)),
            stats: Mutex::new(pool(3)),
            fill: Mutex::default(),
            friends: Mutex::new(HashMap::new()),
        });
        let me = l.clone();
        spawn(move || loop {
            let wait = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.fill_tick())).unwrap_or(3000);
            std::thread::sleep(Duration::from_millis(wait));
        });
        spawn(warm_up); // on its own: connecting doesn't need the names and pictures
        let me = l.clone();
        spawn(move || {
            loop {
                let wait = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.tick())).unwrap_or(3.0);
                std::thread::sleep(Duration::from_secs_f64(wait));
            }
        });
        l
    }

    pub fn view(&self) -> View {
        lock(&self.view).clone()
    }
    pub fn take_events(&self) -> Vec<(Kind, String)> {
        std::mem::take(&mut lock(&self.view).events)
    }
    pub fn event(&self, k: Kind, t: impl Into<String>) {
        lock(&self.view).events.push((k, t.into()));
        wake();
    }

    fn api(&self, max_age: f64) -> R<Arc<dyn Api>> {
        {
            let st = lock(&self.st);
            // tokens last about an hour; a fresh session every few minutes keeps them valid
            if let Some(a) = st.api.as_ref().filter(|_| now() - st.api_made < max_age || now() < st.api_again) {
                return Ok(a.clone());
            }
        }
        let a = match self.back.connect() {
            Ok(a) => a,
            Err(e) => {
                // mid-game the client can hang for a moment: the sign-in from before still works
                let mut st = lock(&self.st);
                let old = st.api.clone().filter(|_| now() - st.api_made < SIGN_IN && self.back.game_running());
                let Some(old) = old else { return Err(e) };
                st.api_again = now() + 15.0;
                return Ok(old);
            }
        };
        let mut st = lock(&self.st);
        if st.api.as_ref().is_none_or(|old| old.session().puuid != a.session().puuid) {
            if st.api.is_some() {
                // another account: its own session and recap
                (st.due, st.wait, st.announce, st.tries, st.seeded) = (Some(0.0), None, None, 0, false);
                let mut v = lock(&self.view);
                (v.session, v.mine) = (None, None);
            }
            st.new_match();
        }
        let mut v = lock(&self.view);
        if v.account != a.session().puuid {
            v.account = a.session().puuid.clone();
            wake();
        }
        drop(v);
        st.api = Some(a.clone());
        st.api_made = now();
        Ok(a)
    }

    fn set_status(&self, connected: bool, message: &str, game_open: bool) {
        let mut v = lock(&self.view);
        if v.connected != Some(connected) || v.message != message || v.game_open != game_open {
            (v.connected, v.message, v.game_open) = (Some(connected), message.into(), game_open);
            wake();
        }
    }

    fn set_score(&self, s: Option<(i64, i64)>) {
        let mut v = lock(&self.view);
        if v.score != s {
            v.score = s;
            wake();
        }
    }

    fn set_board(&self, b: Option<Board>) {
        let old = {
            let mut v = lock(&self.view);
            if v.board.as_deref() == b.as_ref() {
                return;
            }
            std::mem::replace(&mut v.board, b.clone().map(Arc::new))
        };
        wake();
        if let (Some(o), None) = (old, b) {
            if o.phase == Phase::Game {
                let mut st = lock(&self.st);
                (st.wait, st.announce, st.tries) = (Some(o.mid.clone()), Some(o.mid.clone()), 0);
                st.due = Some(now() + 3.0);
            }
        }
    }

    fn lost(&self, e: Err, game: bool) -> f64 {
        {
            let mut st = lock(&self.st);
            (st.api, st.api_again) = (None, 0.0);
        }
        self.set_status(false, &e.msg, game);
        1.0 // only this PC is asked, so looking often is free
    }

    /// One look at what's going on. Returns how many seconds to wait before the next.
    fn tick(self: &Arc<Self>) -> f64 {
        let game = self.back.game_running();
        // game closed: you may switch accounts, so check who's signed in often
        let api = match self.api(if game { 300.0 } else { 10.0 }) {
            Ok(a) => a,
            Err(e) => {
                self.set_board(None);
                return self.lost(e, game);
            }
        };
        self.set_status(true, "", game);
        self.session_tick(&api);
        if !game {
            self.set_score(None);
            self.set_board(None);
            return 3.0;
        }
        let client = self.back.client(&api.session().puuid);
        if let Some(c) = &client {
            self.set_score(c.score); // no answer: keep the last one
        }
        if client.is_some_and(|c| c.state == "MENUS") {
            self.set_board(None);
            return 1.0;
        }
        match self.match_tick(&api) {
            Ok(w) => w,
            Err(e) if e.status == BLIP => 1.5, // the board stays as it is
            Err(e) => self.lost(e, game),
        }
    }

    fn match_tick(self: &Arc<Self>, api: &Arc<dyn Api>) -> R<f64> {
        let Some(cur) = api.current()? else {
            self.set_board(None);
            return Ok(1.0);
        };
        // a ranked match that's already on the board stays, even if Riot leaves the mode out later
        if cur.queue != RANKED && lock(&self.st).mid() != cur.mid {
            self.set_board(None);
            let mut st = lock(&self.st);
            st.new_match();
            if st.skipped != cur.mid {
                st.skipped = cur.mid;
                self.event(Kind::Info, format!("{} isn't ranked, so this match is skipped", queue_name(&cur.queue)));
            }
            return Ok(3.0);
        }
        let t = tables();
        let ids: Vec<String> = cur.players.iter().map(|p| p.puuid.clone()).collect();
        let (fresh, ranks, missing, want_loadouts);
        {
            let mut st = lock(&self.st);
            if st.mid() != cur.mid {
                st.new_match();
                if cur.phase == Phase::Select {
                    self.event(Kind::Warn, format!("Match found: {}", t.map_name(&cur.map_id)));
                }
            }
            st.cur = Some(cur.clone());
            fresh = ids.iter().filter(|i| st.queued.insert((*i).clone())).cloned().collect::<Vec<_>>();
            // everyone new; everyone again when the match starts and every few minutes; and soon
            // again whoever's rank couldn't be read
            let age = now() - st.ranks_at;
            let all = st.ranks_phase != Some(cur.phase) || age > RANKS_AGAIN;
            let failed = |i: &String| age > 20.0 && st.cache.get(i).is_some_and(|p| matches!(p.mmr, Some(None)));
            ranks = ids.iter().filter(|i| all || fresh.contains(*i) || failed(i)).cloned().collect::<Vec<_>>();
            if !ranks.is_empty() {
                (st.ranks_phase, st.ranks_at) = (Some(cur.phase), now());
            }
            missing = ids.iter().filter(|i| !st.names.contains_key(*i)).cloned().collect::<Vec<_>>();
            // Riot can hand back empty loadouts early on, so ask again until everyone's are in
            let have = ids.iter().filter(|i| st.loadouts.get(*i).is_some_and(|s| !s.is_empty())).count();
            want_loadouts = st.loadout_phase != Some(cur.phase) || have < ids.len() && now() - st.loadout_at > 10.0;
        }
        for id in ranks {
            let (me, api, mid) = (self.clone(), api.clone(), cur.mid.clone());
            let _ = lock(&self.ranks).send(Box::new(move || {
                if lock(&me.st).mid() != mid {
                    return;
                }
                let m = api.mmr(&id).unwrap_or(None);
                // a failed try never replaces a rank that's already known
                me.learned(&mid, &id, |p| if m.is_some() || p.mmr.is_none() { p.mmr = Some(m) });
            }));
        }
        for id in fresh {
            let (me, api, mid) = (self.clone(), api.clone(), cur.mid.clone());
            let _ = lock(&self.stats).send(Box::new(move || {
                // match details are big downloads: let the ranks go first
                for _ in 0..50 {
                    let st = lock(&me.st);
                    if st.mid() != mid {
                        return;
                    }
                    if st.cur.iter().flat_map(|c| &c.players).all(|p| st.cache.get(&p.puuid).is_some_and(|x| x.mmr.is_some())) {
                        break;
                    }
                    drop(st);
                    std::thread::sleep(Duration::from_millis(100));
                }
                let t = tables();
                let hist = api.history(&id, 0, PAGE).ok();
                let newest = hist.as_deref().unwrap_or_default();
                let mut s = recent_stats(&*api, &id, &newest[..newest.len().min(FORM)], &t).unwrap_or_default();
                // three or fewer ranked games at all: that's everything, nothing more to wait for
                s.full = hist.is_some() && newest.len() <= FORM;
                me.learned(&mid, &id, |p| p.stats = Some(s));
                // the older games wait until everyone has something to show
                let act = api.act_start().unwrap_or(i64::MAX);
                if lock(&me.st).mid() == mid {
                    lock(&me.fill).at(&mid).first(&id, hist, act);
                }
            }));
        }
        if !missing.is_empty() {
            let got = api.names(&missing)?;
            lock(&self.st).names.extend(got);
        }
        if want_loadouts {
            let got = api.loadouts(&cur).unwrap_or_default();
            let mut st = lock(&self.st);
            let full = |m: &HashMap<String, Skins>| m.values().filter(|s| !s.is_empty()).count();
            if st.loadout_phase != Some(cur.phase) || full(&got) >= full(&st.loadouts) {
                st.loadouts = got;
            }
            (st.loadout_phase, st.loadout_at) = (Some(cur.phase), now());
        }
        self.refresh_parties(&**api);
        self.rebuild();
        // agent select changes by the second; in game the board is fixed once everyone's loaded,
        // so just check now and then for the match ending
        let st = lock(&self.st);
        let loading = ids.iter().any(|i| st.cache.get(i).is_none_or(|p| p.stats.is_none() || p.mmr.is_none()));
        Ok(if cur.phase == Phase::Select || loading { 1.5 } else { 4.0 })
    }

    /// Who's queued together right now, every 10 seconds. Your own party is asked for until Riot
    /// answers, then kept for the match.
    fn refresh_parties(&self, api: &dyn Api) {
        let (mid, want_mine) = {
            let st = lock(&self.st);
            if now() - st.parties_at <= 10.0 {
                return;
            }
            (st.mid().to_string(), st.my_party.is_none())
        };
        let mine = if want_mine { api.my_party().ok() } else { None };
        let mut p = self.back.party_ids();
        let mut st = lock(&self.st);
        if st.mid() != mid {
            return;
        }
        if mine.is_some() {
            st.my_party = mine;
        }
        p.extend(st.my_party.clone().unwrap_or_default()); // yours is exact, even for non-friends
        (st.parties, st.parties_at) = (p, now());
    }

    /// One more thing for the board from behind the scenes. Stops when the match is over.
    fn fill_tick(&self) -> u64 {
        let on = lock(&self.view).board.is_some();
        let now = {
            let st = lock(&self.st);
            st.cur.as_ref().zip(st.api.clone()).filter(|_| on).map(|(c, api)| {
                (api, c.mid.clone(), c.players.iter().map(|p| (p.puuid.clone(), p.team.clone())).collect())
            })
        };
        let Some((api, mid, who)) = now else {
            lock(&self.fill).save();
            return 500;
        };
        lock(&self.fill).at(&mid).who = who;
        fill::step(&self.fill, &*api, &tables(), &|id, n| self.learned(&mid, id, |p| p.take(n)))
    }

    fn learned(&self, mid: &str, id: &str, f: impl FnOnce(&mut Prof)) {
        {
            let mut st = lock(&self.st);
            if st.mid() != mid {
                return;
            }
            f(st.cache.entry(id.into()).or_default());
        }
        self.rebuild();
    }

    /// Redraw with what's known now. Also called when you change a note or tag.
    pub fn rebuild(&self) {
        let t = tables();
        let mut st = lock(&self.st);
        let (Some(cur), Some(api)) = (&st.cur, &st.api) else { return };
        let me = api.session().puuid.clone();
        let mine = st.my_party.as_ref().and_then(|p| p.values().next()).map(String::as_str);
        let snap = Snap { me: &me, cur, names: &st.names, parties: &st.parties, mine, loadouts: &st.loadouts, cache: &st.cache };
        let b = tracker::board(&snap, &t, |id| people::summary(id, &cur.mid));
        self.after_board(&mut st, &b);
        drop(st);
        self.set_board(Some(b));
    }

    /// Remember who's in this match, and warn once about players you tagged avoid.
    fn after_board(&self, st: &mut State, b: &Board) {
        for (side, p) in b.teams.iter().flat_map(|s| s.players.iter().map(move |p| (s, p))) {
            if !p.hidden && !p.me && p.name != "Unknown" {
                st.seen.insert(p.puuid.clone(), p.name.clone());
            }
            if p.memo.tag == "avoid" && st.alerted.insert((b.mid.clone(), p.puuid.clone())) {
                let side = if side.mine { "your team" } else { "enemy team" };
                let note = if p.memo.note.is_empty() { String::new() } else { format!(": {}", p.memo.note) };
                self.event(Kind::Avoid, format!("{} ({side}){note}", short_name(&p.name)));
            }
        }
        let n = b.teams.iter().map(|s| s.players.len()).sum::<usize>();
        let picked = b.teams.iter().all(|s| s.players.iter().all(|p| p.agent.is_some()));
        if b.phase == Phase::Game && n >= 2 && picked && st.recorded.insert(b.mid.clone()) {
            let rows = b.teams.iter().flat_map(|s| s.players.iter().filter(|p| !p.me).map(|p| people::Seen {
                puuid: p.puuid.clone(),
                same: s.mine,
                agent: p.agent.clone(),
                map: Some(b.map.clone()),
                name: (!p.hidden && p.name != "Unknown").then(|| p.name.clone()),
                won: None,
            }));
            people::record(&b.mid, now_ms(), rows.collect());
        }
    }

    // ---- your session

    pub fn refresh_session(&self) {
        let mut st = lock(&self.st);
        (st.due, st.tries) = (Some(0.0), 0);
    }

    fn session_tick(self: &Arc<Self>, api: &Arc<dyn Api>) {
        {
            let mut st = lock(&self.st);
            if st.busy || st.due.is_none_or(|d| d > now()) {
                return;
            }
            (st.busy, st.due) = (true, None);
        }
        let (me, api) = (self.clone(), api.clone());
        spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.load_session(&api)));
            let mut st = lock(&me.st);
            st.busy = false;
            if !matches!(r, Ok(Ok(()))) {
                st.due = Some(now() + 60.0);
            }
        });
    }

    fn load_session(&self, api: &Arc<dyn Api>) -> R<()> {
        let t = tables();
        let me = api.session().puuid.clone();
        let (first, seen) = {
            let mut st = lock(&self.st);
            (!std::mem::replace(&mut st.seeded, true), st.seen.clone())
        };
        let mut log = mine::load(&me);
        let mut new = false;
        if first {
            // everyone you met in matches already on disk, and your own games among them
            let files = std::fs::read_dir(match_cache()).into_iter().flatten().flatten();
            let ids = files.filter_map(|f| f.path().file_stem().map(|s| s.to_string_lossy().to_string()));
            people::seed(&me, ids.filter_map(|m| cached_match(&m).map(|d| {
                new |= mine::add(&mut log, &me, &m, &d, &t);
                (m, Box::new(d))
            })), &t);
        }
        let s = tracker::session(&**api, &seen, &t)?;
        let sum = self.my_games(api, &me, log, new, s.rank.clone(), &t);
        let tonight = s.games.iter().filter_map(|g| Some((g.mid.clone(), api.details(&g.mid).ok()??)));
        people::seed(&me, tonight, &t);
        let mut st = lock(&self.st);
        if st.api.as_ref().is_some_and(|a| a.session().puuid != me) {
            return Ok(()); // switched accounts meanwhile
        }
        // the match can be listed a little before its RR and your new rank are
        let there = s.newest == st.wait && s.last.as_ref().is_some_and(|l| l.game.rr.is_some());
        if st.wait.is_some() && !there && st.tries < SESSION_TRIES {
            st.tries += 1;
            st.due = Some(now() + if st.tries <= 12 { 5.0 } else { 20.0 });
        } else {
            st.wait = None;
        }
        let done = s.last.as_ref().filter(|l| st.wait.is_none() && st.announce.as_ref() == Some(&l.game.mid)).cloned();
        if done.is_some() {
            st.announce = None;
        }
        drop(st);
        {
            let mut v = lock(&self.view);
            (v.session, v.mine) = (Some(Arc::new(s)), Some(Arc::new(sum)));
        }
        wake();
        if let Some(g) = done.map(|l| l.game) {
            let rr = g.rr.map(|r| format!("  {r:+} RR")).unwrap_or_default();
            let word = if !g.counts() { "Done" } else if g.won { "Won" } else { "Lost" };
            let up = g.up.as_ref().map(|(_, new)| format!("Ranked up to {}!  ", new.name)).unwrap_or_default();
            self.event(if g.won { Kind::Ok } else { Kind::Info }, format!("{up}{word} {}{rr}", g.score));
        }
        Ok(())
    }

    /// Write down your newest games and what they did to your RR, and add everything up.
    fn my_games(&self, api: &Arc<dyn Api>, me: &str, mut log: Vec<mine::One>, mut new: bool, now: Option<Rank>, t: &crate::tables::Tables) -> Mine {
        for h in api.history(me, 0, 15).unwrap_or_default() {
            if !log.iter().any(|g| g.mid == h.mid) {
                if let Ok(Some(d)) = api.details(&h.mid) {
                    new |= mine::add(&mut log, me, &h.mid, &d, t);
                }
            }
        }
        if log.iter().any(|g| g.rr.is_none()) {
            new |= mine::add_rr(&mut log, &api.rr_updates().unwrap_or_default());
        }
        if new {
            mine::save(me, &mut log);
        }
        // the names of friends you queued with, asked for once
        let mut ids: Vec<String> = log.iter().take(200).flat_map(|g| g.party.clone()).collect();
        ids.sort();
        ids.dedup();
        let mut names = lock(&self.friends);
        ids.retain(|i| !names.contains_key(i));
        for part in ids.chunks(50) {
            names.extend(api.names(part).unwrap_or_default());
        }
        mine::sum(&log, now, &names, t, mine::local_hour)
    }

    // ---- dodge

    pub fn dodge(&self) {
        match self.api(300.0).and_then(|a| a.dodge()) {
            Ok(()) => {
                beep(0);
                self.event(Kind::Ok, "Dodged");
            }
            Err(e) => self.event(Kind::Error, e.msg),
        }
        lock(&self.view).armed_until = 0.0;
        wake();
    }

    /// First press arms it and beeps, a second one within 3 seconds dodges.
    pub fn hotkey_pressed(&self) {
        let armed = lock(&self.view).armed_until > now();
        if !self.api(300.0).is_ok_and(|a| a.in_agent_select()) {
            lock(&self.view).armed_until = 0.0;
            return self.event(Kind::Info, "The dodge hotkey only works in agent select");
        }
        if armed {
            return self.dodge();
        }
        lock(&self.view).armed_until = now() + ARM_SECONDS;
        beep(0x30);
        wake();
    }
}

/// "Kiwi#duo" -> "Kiwi"
pub fn short_name(n: &str) -> &str {
    n.rsplit_once('#').map_or(n, |x| x.0)
}

// ---- system-wide hotkey (works while the game has focus)

#[derive(Default)]
pub struct Hotkey {
    thread: Arc<AtomicU32>,
    pub failed: Arc<AtomicBool>,
}

impl Hotkey {
    pub fn stop(&self) {
        let id = self.thread.swap(0, Ordering::SeqCst);
        if id != 0 {
            unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
        }
        self.failed.store(false, Ordering::SeqCst);
    }

    pub fn start(&self, mods: u32, vk: u32, live: Arc<Live>) {
        self.stop();
        let (thread, failed) = (self.thread.clone(), self.failed.clone());
        let (tx, rx) = channel();
        spawn(move || unsafe {
            let id = GetCurrentThreadId();
            // the previous hotkey's thread may still be letting go of the same keys
            let ok = (0..10).any(|_| {
                let r = RegisterHotKey(std::ptr::null_mut(), 1, mods | MOD_NOREPEAT, vk) != 0;
                if !r {
                    std::thread::sleep(Duration::from_millis(30));
                }
                r
            });
            failed.store(!ok, Ordering::SeqCst);
            thread.store(if ok { id } else { 0 }, Ordering::SeqCst);
            let _ = tx.send(());
            let mut m: MSG = std::mem::zeroed();
            while ok && GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
                if m.message == WM_HOTKEY {
                    let l = live.clone();
                    spawn(move || l.hotkey_pressed());
                }
            }
            UnregisterHotKey(std::ptr::null_mut(), 1);
        });
        let _ = rx.recv_timeout(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Off;
    impl Backend for Off {
        fn connect(&self) -> R<Arc<dyn Api>> { err("off") }
        fn game_running(&self) -> bool { false }
        fn client(&self, _: &str) -> Option<Client> { None }
        fn party_ids(&self) -> HashMap<String, String> { HashMap::new() }
    }

    /// Signs in once, then the Riot Client stops answering.
    struct Hangs {
        game: AtomicBool,
        tries: AtomicU32,
    }
    impl Backend for Hangs {
        fn connect(&self) -> R<Arc<dyn Api>> {
            if self.tries.fetch_add(1, Ordering::SeqCst) == 0 { Ok(Arc::new(fake::Fake::default())) } else { err("busy") }
        }
        fn game_running(&self) -> bool { self.game.load(Ordering::SeqCst) }
        fn client(&self, _: &str) -> Option<Client> { None }
        fn party_ids(&self) -> HashMap<String, String> { HashMap::new() }
    }

    #[test]
    fn a_client_that_hangs_mid_game_changes_nothing() {
        let back = Arc::new(Hangs { game: AtomicBool::new(true), tries: AtomicU32::new(0) });
        let l = Live {
            back: back.clone(),
            view: Mutex::default(),
            st: Mutex::default(),
            ranks: Mutex::new(pool(0)),
            stats: Mutex::new(pool(0)),
            fill: Mutex::default(),
            friends: Mutex::default(),
        };
        assert!(l.api(300.0).is_ok());
        assert!(l.api(0.0).is_ok() && l.api(0.0).is_ok()); // too old, but still good
        assert_eq!(back.tries.load(Ordering::SeqCst), 2); // and it isn't asked again right away
        lock(&l.st).api_again = 0.0;
        back.game.store(false, Ordering::SeqCst);
        assert!(l.api(0.0).is_err()); // the game is closed: signed out means signed out
    }

    #[test]
    fn your_party_is_asked_for_until_riot_answers() {
        let l = Live {
            back: Arc::new(Off),
            view: Mutex::default(),
            st: Mutex::default(),
            ranks: Mutex::new(pool(0)),
            stats: Mutex::new(pool(0)),
            fill: Mutex::default(),
            friends: Mutex::default(),
        };
        let duo = HashMap::from(["me", "duo"].map(|i| (i.to_string(), "p".to_string())));
        // fails, then answers; asking a third time would panic
        let api = fake::Fake { parties: Mutex::new(vec![Ok(duo.clone()), err("busy")]), ..Default::default() };
        let later = || lock(&l.st).parties_at = 0.0;
        l.refresh_parties(&api);
        assert!(lock(&l.st).my_party.is_none() && lock(&l.st).parties.is_empty());
        l.refresh_parties(&api); // too soon to ask again
        assert_eq!(lock(&api.parties).len(), 1);
        later();
        l.refresh_parties(&api);
        assert_eq!(lock(&l.st).parties, duo);
        later();
        l.refresh_parties(&api);
        assert_eq!(lock(&l.st).parties, duo);
        // being alone is an answer too
        lock(&l.st).new_match();
        let solo = HashMap::from([("me".to_string(), "q".to_string())]);
        lock(&api.parties).push(Ok(solo.clone()));
        l.refresh_parties(&api);
        later();
        l.refresh_parties(&api);
        assert_eq!(lock(&l.st).my_party, Some(solo));
    }
}
