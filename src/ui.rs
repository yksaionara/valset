//! The window's state and everything you can do in it. Screens are drawn in screens.rs.
use crate::anim::Anim;
use crate::demo::Demo;
use crate::gfx::*;
use crate::images::Images;
use crate::live::*;
use crate::people::{self, Person};
use crate::saves::{self, Listing, Snap, CATEGORIES};
use crate::tables;
use crate::tray::Score;
use crate::updater::{self, Release};
use crate::util::*;
use serde_json::{json, Value};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// The whole look: light grey type on near-black, and one colour for what matters.
pub const PAGE: Col = 0x0e0f10;
pub const TEXT: Col = 0xd9d6cf;
pub const DIM: Col = 0x85888e;
pub const DARK: Col = 0x63666c;
pub const LINE: Col = 0x222426;
pub const EDGE: Col = 0x3a3c40;
pub const SEL: Col = 0x1b2732;
pub const BLUE: Col = 0x8cc7ff;

/// ctrl, alt, shift, key, label
const HOTKEYS: [(bool, bool, bool, u32, &str); 6] = [
    (true, false, true, 0x44, "Ctrl+Shift+D"),
    (true, true, false, 0x44, "Ctrl+Alt+D"),
    (false, false, false, 0x77, "F8"),
    (false, false, false, 0x78, "F9"),
    (false, false, false, 0x79, "F10"),
    (true, false, true, 0x7B, "Ctrl+Shift+F12"),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Live,
    You,
    Players,
    Saves,
    Options,
}
pub const TABS: [Tab; 5] = [Tab::Live, Tab::You, Tab::Players, Tab::Saves, Tab::Options];

#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    None, // only there for its tooltip
    Go(Tab),
    Pick(String),
    Copy(String),
    Dodge,
    Note,
    Tag(&'static str),
    Clear,
    Row(usize),
    Open,
    Delete,
    Undo,
    Search,
    Refresh,
    Part(usize),
    Yes,
    No,
    Skip,
}

pub struct Hit {
    pub r: Rect,
    pub act: Act,
    pub tip: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    PgUp,
    PgDn,
    Home,
    End,
    Del,
    Tab,
    BackTab,
    Enter,
    Esc,
    Back,
    Char(char),
}

pub enum Dialog {
    Confirm { title: String, detail: String, yes_key: Key, act: Act },
    Input { title: String, hint: String, buf: String, then: Then },
    Load { id: String, title: String, diff: Option<R<Vec<(&'static str, Option<usize>)>>>, on: [bool; 6], touched: bool },
}
/// What a typed line is for.
#[derive(Clone, PartialEq)]
pub enum Then {
    Note(String),
    Search,
    Save,
}

#[derive(Clone, PartialEq)]
pub enum Update {
    Idle,
    Checking,
    Downloading(f64),
    Done,
}

type Task = Box<dyn FnOnce(&mut Ui) + Send>;

pub struct Ui {
    pub anim: Anim,
    pub cv: Canvas,
    pub img: Images,
    pub u: f32, // pixels per unit
    pub live: Arc<Live>,
    pub view: View,
    pub demo: Option<Arc<Demo>>,
    pub hotkey: Hotkey,
    pub prefs: Value,
    pub tab: Tab,
    pub scroll: [i32; 5],
    pub max_scroll: i32,
    pub sel: [usize; 5],
    pub follow: bool, // the highlighted row moved: scroll to it on the next draw
    pub pick: Option<String>,
    pub hits: Vec<Hit>,
    pub mouse: (i32, i32),
    pub hover: Option<usize>,
    pub toast: Option<(Kind, String, f64)>,
    pub saves: Option<Listing>,
    pub people: Vec<(String, Person)>,
    pub filter: String,
    pub busy: Option<&'static str>,
    pub dialog: Option<Dialog>,
    pub release: Option<Release>,
    pub update: Update,
    pub update_note: String,
    pub splash: Option<f64>, // when it started
    pub quit: bool,
    pub restart: bool,
    tx: Sender<Task>,
    rx: Receiver<Task>,
}

fn load_prefs() -> Value {
    let mut p = json!({
        "v": 5, "show_skins": true, "animations": true, "auto_update": true, "hotkey_enabled": true, "splash": true, "tray": true,
        "hotkey": {"ctrl": true, "alt": false, "shift": true, "vk": 0x44, "label": "Ctrl+Shift+D"},
    });
    let saved: Option<Value> =
        std::fs::read(app_dir().join("valset-window.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(Value::Object(mut o)) = saved {
        if o.get("v").and_then(|v| v.as_i64()).unwrap_or(0) < 5 {
            // one look and one size now
            o.remove("theme");
            o.remove("zoom");
            o.remove("v");
        }
        for (k, v) in o {
            p[k] = v;
        }
    }
    p
}

impl Ui {
    pub fn new(live: Arc<Live>, demo: Option<Arc<Demo>>, scale: f32) -> Ui {
        let (tx, rx) = channel();
        let mut ui = Ui {
            anim: Anim::new(),
            cv: Canvas::new(),
            img: Images::new(),
            u: scale,
            view: live.view(),
            live,
            demo,
            hotkey: Hotkey::default(),
            prefs: load_prefs(),
            tab: Tab::Live,
            scroll: [0; 5],
            max_scroll: 0,
            sel: [0; 5],
            follow: false,
            pick: None,
            hits: vec![],
            mouse: (-1, -1),
            hover: None,
            toast: None,
            saves: None,
            people: vec![],
            filter: String::new(),
            busy: None,
            dialog: None,
            release: None,
            update: Update::Idle,
            update_note: String::new(),
            splash: None,
            quit: false,
            restart: false,
            tx,
            rx,
        };
        if ui.flag("splash") && ui.flag("animations") {
            ui.splash = Some(now());
        }
        ui.apply_hotkey();
        if ui.demo.is_none() && ui.flag("auto_update") {
            ui.check_update(false);
        }
        ui
    }

    // ---- options

    pub fn flag(&self, k: &str) -> bool {
        self.prefs[k] == true
    }
    pub fn set_pref(&mut self, k: &str, v: Value) {
        self.prefs[k] = v;
        if let Ok(b) = serde_json::to_vec_pretty(&self.prefs) {
            let _ = write_atomic(&app_dir().join("valset-window.json"), &b);
        }
    }
    fn apply_hotkey(&mut self) {
        if !self.flag("hotkey_enabled") {
            return self.hotkey.stop();
        }
        let h = &self.prefs["hotkey"];
        let bit = |k: &str, b: u32| if h[k] == true { b } else { 0 };
        let mods = bit("alt", 1) | bit("ctrl", 2) | bit("shift", 4);
        self.hotkey.start(mods, h["vk"].as_u64().unwrap_or(0x44) as u32, self.live.clone());
        if self.hotkey.failed.load(std::sync::atomic::Ordering::SeqCst) {
            self.say(Kind::Warn, "Another app uses that dodge hotkey. Pick a different one in Options.");
        }
    }
    pub fn hotkey_label(&self) -> &str {
        self.prefs["hotkey"]["label"].as_str().unwrap_or("?")
    }

    /// What the icon next to the clock should show. None: no icon.
    pub fn tray_score(&self) -> Option<Score> {
        if !self.flag("tray") {
            return None;
        }
        let s = self.view.session.as_ref();
        let rank = s.and_then(|s| s.rank.as_ref()).filter(|r| r.tier > 2).map(|r| format!("\n{}, {} RR", r.name, r.rr)).unwrap_or_default();
        Some(match s.filter(|s| !s.games.is_empty()) {
            Some(s) => Score { rr: s.rr, tip: format!("valset: {} won, {} lost, {:+} RR{rank}", s.w, s.l, s.rr.unwrap_or(0)) },
            None => Score { rr: None, tip: format!("valset: no ranked games tonight{rank}") },
        })
    }

    // ---- background work

    pub fn say(&mut self, k: Kind, t: impl Into<String>) {
        let secs = if matches!(k, Kind::Error | Kind::Avoid) { 9.0 } else { 5.0 };
        self.toast = Some((k, t.into(), now() + secs));
    }

    /// Run `work` off the window thread, then `then` back on it with the result.
    fn bg<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut Ui, T) + Send + 'static) {
        let tx = self.tx.clone();
        spawn(move || {
            let r = work();
            let _ = tx.send(Box::new(move |ui: &mut Ui| then(ui, r)));
            wake();
        });
    }

    /// Something changed in the background: take it in.
    pub fn on_wake(&mut self) {
        while let Ok(t) = self.rx.try_recv() {
            t(self);
        }
        self.img.collect();
        for (k, t) in self.live.take_events() {
            // a warning about someone you tagged avoid stays up until it runs out
            let keep = matches!(&self.toast, Some((Kind::Avoid, _, until)) if *until > now() && k != Kind::Avoid);
            if !keep {
                self.say(k, t);
            }
        }
        self.view = self.live.view();
        let gone = |b: &crate::tracker::Board, id: &str| !b.teams.iter().any(|t| t.players.iter().any(|p| p.puuid == id));
        if let Some(id) = &self.pick {
            if self.view.board.as_ref().is_none_or(|b| gone(b, id)) {
                self.pick = None;
            }
        }
    }

    /// Seconds until the window has to redraw by itself, if ever.
    pub fn next_redraw(&self) -> Option<f64> {
        if self.anim.busy {
            return Some(0.0);
        }
        let t = now();
        let mut at = vec![];
        at.extend(self.toast.as_ref().map(|x| x.2));
        if self.view.armed_until > t {
            return Some(0.0); // the "again?" countdown moves
        }
        at.into_iter().map(|a| (a - t).max(0.01)).reduce(f64::min)
    }

    // ---- updates

    pub fn check_update(&mut self, force: bool) {
        self.update = Update::Checking;
        self.bg(move || updater::check(force), move |ui, r| {
            ui.update = Update::Idle;
            match r {
                Ok(Some(rel)) => {
                    ui.say(Kind::Info, format!("{} is out. Install it in Options.", rel.tag));
                    ui.release = Some(rel);
                }
                Ok(None) => ui.update_note = "Newest version".into(),
                Err(e) if force => ui.say(Kind::Error, e.msg),
                Err(_) => {}
            }
        });
    }
    fn install_update(&mut self) {
        let Some(rel) = self.release.clone() else { return };
        self.update = Update::Downloading(0.0);
        let tx = self.tx.clone();
        self.bg(
            move || {
                let last = std::cell::Cell::new(0.0);
                updater::install(&rel, |p| {
                    if p - last.get() >= 0.02 {
                        last.set(p);
                        let _ = tx.send(Box::new(move |ui: &mut Ui| ui.update = Update::Downloading(p)));
                        wake();
                    }
                })
            },
            |ui, r| match r {
                Ok(()) => {
                    ui.update = Update::Done;
                    (ui.restart, ui.quit) = (true, true);
                }
                Err(e) => {
                    ui.update = Update::Idle;
                    ui.say(Kind::Error, e.msg);
                }
            },
        );
    }

    // ---- moving around

    pub fn go(&mut self, t: Tab) {
        self.tab = t;
        self.follow = true;
        match t {
            Tab::Saves => self.load_saves(),
            Tab::Players => self.people = people::listing(),
            _ => {}
        }
    }
    pub fn ti(&self) -> usize {
        self.tab as usize
    }
    pub fn rows(&self) -> usize {
        match self.tab {
            Tab::Live | Tab::You => 0,
            Tab::Players => self.shown_people().len(),
            Tab::Saves => self.save_rows().len() + 1, // the first row is "save my settings"
            Tab::Options => OPTIONS.len(),
        }
    }
    pub fn shown_people(&self) -> Vec<&(String, Person)> {
        let q = self.filter.to_lowercase();
        let hit = |p: &Person| p.name.as_deref().unwrap_or("").to_lowercase().contains(&q) || p.note.to_lowercase().contains(&q);
        self.people.iter().filter(|(_, p)| q.is_empty() || hit(p)).collect()
    }
    /// This account's saves, then other accounts', then automatic backups.
    pub fn save_rows(&self) -> Vec<&Snap> {
        let Some(l) = &self.saves else { return vec![] };
        let mut v: Vec<&Snap> = l.saves.iter().collect();
        v.sort_by_key(|x| (x.auto, x.puuid != l.puuid));
        v
    }

    /// The player that notes and tags apply to right now: id, name, note, tag.
    fn target(&self) -> Option<(String, String, String, String)> {
        if self.tab == Tab::Players {
            let v = self.shown_people();
            let (id, p) = v.get(self.sel[self.ti()])?;
            return Some((id.clone(), p.name.clone().unwrap_or_else(|| "this player".into()), p.note.clone(), p.tag.clone()));
        }
        let b = self.view.board.as_ref()?;
        let p = b.teams.iter().flat_map(|t| &t.players).find(|p| Some(&p.puuid) == self.pick.as_ref())?;
        (!p.me).then(|| (p.puuid.clone(), short_name(&p.name).to_string(), p.memo.note.clone(), p.memo.tag.clone()))
    }
    fn people_changed(&mut self) {
        self.people = people::listing();
        let l = self.live.clone();
        spawn(move || l.rebuild());
    }

    fn load_saves(&mut self) {
        self.bg(saves::listing, |ui, l| {
            ui.saves = Some(l);
            let i = Tab::Saves as usize;
            ui.sel[i] = ui.sel[i].min(ui.save_rows().len());
        });
    }
    fn run_save(&mut self, busy: &'static str, f: impl FnOnce() -> R<String> + Send + 'static) {
        self.busy = Some(busy);
        self.bg(f, |ui, r| {
            ui.busy = None;
            match r {
                Ok(m) => ui.say(Kind::Ok, m),
                Err(e) => ui.say(Kind::Error, e.msg),
            }
            ui.load_saves();
        });
    }

    // ---- doing things

    pub fn act(&mut self, a: Act) {
        match a {
            Act::None => {}
            Act::Go(t) => self.go(t),
            Act::Pick(id) => {
                self.pick = if self.pick.as_ref() == Some(&id) { None } else { Some(id) };
            }
            Act::Copy(name) => {
                if copy_text(&name) {
                    self.say(Kind::Ok, format!("Copied {name}"));
                }
            }
            Act::Refresh => {
                self.live.refresh_session();
                self.say(Kind::Info, "Refreshing");
            }
            Act::Skip => {
                if let Some(d) = self.demo.clone() {
                    spawn(move || d.skip());
                }
            }
            Act::Dodge => self.dialog = Some(Dialog::Confirm {
                title: "Dodge?".into(),
                detail: "Costs RR in ranked, plus a queue cooldown".into(),
                yes_key: Key::Char('y'),
                act: a,
            }),
            Act::Note => match self.target() {
                Some((id, name, note, _)) => self.ask(format!("Note on {name}"), "", note, Then::Note(id)),
                None => self.say(Kind::Info, "Pick a player first"),
            },
            Act::Tag(t) => match self.target() {
                Some((id, ..)) => {
                    if t.is_empty() { people::cycle_tag(&id) } else { people::toggle_tag(&id, t) };
                    self.people_changed();
                }
                None => self.say(Kind::Info, "Pick a player first"),
            },
            Act::Clear => {
                if let Some((_, name, note, tag)) = self.target() {
                    if !note.is_empty() || !tag.is_empty() {
                        self.confirm(format!("Clear note and tag on {name}?"), "", Key::Enter, a);
                    }
                }
            }
            Act::Search => self.ask("Search".into(), "name or note", self.filter.clone(), Then::Search),
            Act::Row(i) => {
                let t = self.ti();
                // options change on the first click; elsewhere a second click opens
                let again = self.sel[t] == i;
                self.sel[t] = i;
                if self.tab == Tab::Options || again {
                    self.act(Act::Open);
                }
            }
            Act::Open => self.open(),
            Act::Delete => {
                if let Some(x) = self.picked_save() {
                    self.confirm(format!("Delete \"{}\"?", x.title()), "This can't be undone", Key::Char('y'), a);
                }
            }
            Act::Undo => {
                if self.busy.is_none() && self.saves.as_ref().is_some_and(|l| l.can_undo) {
                    self.confirm("Undo the last load?".into(), "Puts your settings back how they were", Key::Enter, a);
                }
            }
            Act::Part(i) => {
                if let Some(Dialog::Load { on, touched, .. }) = &mut self.dialog {
                    (on[i], *touched) = (!on[i], true);
                }
            }
            Act::Yes => self.answer_yes(),
            Act::No => self.dialog = None,
        }
    }

    fn confirm(&mut self, title: String, detail: &str, yes_key: Key, act: Act) {
        self.dialog = Some(Dialog::Confirm { title, detail: detail.into(), yes_key, act });
    }
    fn ask(&mut self, title: String, hint: &str, buf: String, then: Then) {
        self.dialog = Some(Dialog::Input { title, hint: hint.into(), buf, then });
    }
    fn picked_save(&self) -> Option<Snap> {
        if self.tab != Tab::Saves || self.busy.is_some() {
            return None;
        }
        let i = self.sel[self.ti()].checked_sub(1)?;
        self.save_rows().get(i).map(|x| (*x).clone())
    }

    fn open(&mut self) {
        match self.tab {
            Tab::Live | Tab::You => {}
            Tab::Players => self.act(Act::Note),
            Tab::Options => (OPTIONS[self.sel[self.ti()]].run)(self),
            Tab::Saves => {
                if self.busy.is_some() {
                    return;
                }
                let Some(l) = &self.saves else { return };
                let Some(me) = l.account.clone() else {
                    let why = if is_demo() { "Saving and loading is off in the demo" } else { "Sign in to the Riot Client first" };
                    return self.say(Kind::Warn, why);
                };
                let Some(x) = self.picked_save() else {
                    return self.ask("Name this save".into(), &me, String::new(), Then::Save);
                };
                if self.view.game_open {
                    return self.say(Kind::Warn, "Close VALORANT first. It overwrites your settings when it closes.");
                }
                let title = format!("Load \"{}\" onto {}?", x.title(), short_name(&me));
                self.dialog = Some(Dialog::Load { id: x.id.clone(), title, diff: None, on: [true; 6], touched: false });
                let (id, id2) = (x.id.clone(), x.id);
                self.bg(move || saves::do_diff(&id), move |ui, r| {
                    if let Some(Dialog::Load { id, diff, on, touched, .. }) = &mut ui.dialog {
                        if *id == id2 {
                            // start with just the parts that would change
                            if let (Ok(d), false) = (&r, *touched) {
                                if d.iter().any(|x| x.1.unwrap_or(0) > 0) {
                                    d.iter().enumerate().for_each(|(i, x)| on[i] = x.1.unwrap_or(0) > 0);
                                }
                            }
                            *diff = Some(r);
                        }
                    }
                });
            }
        }
    }

    fn answer_yes(&mut self) {
        match self.dialog.take() {
            None => {}
            Some(Dialog::Confirm { act, .. }) => match act {
                Act::Dodge => {
                    let l = self.live.clone();
                    spawn(move || l.dodge());
                }
                Act::Clear => {
                    if let Some((id, ..)) = self.target() {
                        people::forget(&id);
                        self.people_changed();
                    }
                }
                Act::Delete => {
                    if let Some(x) = self.picked_save() {
                        self.run_save("Deleting", move || saves::do_delete(&x.id));
                    }
                }
                Act::Undo => self.run_save("Undoing", saves::do_undo),
                Act::Open => self.install_update(),
                _ => {}
            },
            Some(Dialog::Input { buf, then, .. }) => match then {
                Then::Note(id) => {
                    people::set_note(&id, &buf);
                    self.people_changed();
                }
                Then::Search => {
                    self.filter = buf.trim().into();
                    self.sel[Tab::Players as usize] = 0;
                }
                Then::Save => self.run_save("Saving", move || saves::do_save(&buf)),
            },
            Some(Dialog::Load { id, on, title, diff, touched }) => {
                let cats: Vec<&'static str> = CATEGORIES.iter().zip(on).filter(|(_, o)| *o).map(|(c, _)| *c).collect();
                if cats.is_empty() {
                    self.dialog = Some(Dialog::Load { id, on, title, diff, touched });
                    return self.say(Kind::Warn, "Pick at least one part");
                }
                self.run_save("Loading", move || saves::do_load(&id, &cats));
            }
        }
    }

    // ---- input

    pub fn hit_at(&self, x: i32, y: i32) -> Option<usize> {
        self.hits.iter().rposition(|h| h.r.has(x, y))
    }
    /// True if what's under the mouse changed.
    pub fn mouse_move(&mut self, x: i32, y: i32) -> bool {
        self.mouse = (x, y);
        let h = self.hit_at(x, y);
        std::mem::replace(&mut self.hover, h) != h
    }
    pub fn click(&mut self, x: i32, y: i32) {
        if self.splash.take().is_some() {
            return;
        }
        let act = self.hit_at(x, y).map(|i| self.hits[i].act.clone());
        // with a question open, only the question can be clicked
        if self.dialog.is_some() && !matches!(act, Some(Act::Yes | Act::No | Act::Part(_))) {
            return;
        }
        if let Some(a) = act {
            self.act(a);
        }
    }
    pub fn wheel(&mut self, up: bool) {
        let (t, step) = (self.ti(), (60.0 * self.u) as i32);
        self.scroll[t] = (self.scroll[t] + if up { -step } else { step }).clamp(0, self.max_scroll);
    }

    pub fn key(&mut self, k: Key) {
        if self.splash.take().is_some() {
            return;
        }
        if self.dialog.is_some() {
            return self.dialog_key(k);
        }
        let t = self.ti();
        let k = if let Key::Char(c) = k { Key::Char(c.to_ascii_lowercase()) } else { k };
        let turn = |by: usize| TABS[(t + by) % TABS.len()];
        match k {
            Key::Char(c @ '1'..='5') => return self.go(TABS[c as usize - '1' as usize]),
            Key::Tab | Key::Right => return self.go(turn(1)),
            Key::BackTab | Key::Left => return self.go(turn(TABS.len() - 1)),
            Key::Char('q') => return self.quit = true,
            Key::Char(']') => return self.act(Act::Skip),
            _ => {}
        }
        if self.tab == Tab::Live {
            return self.live_key(k);
        }
        let last = self.rows().saturating_sub(1);
        let s = self.sel[t].min(last);
        let to = match k {
            Key::Up => s.saturating_sub(1),
            Key::Down => s + 1,
            Key::PgUp => s.saturating_sub(10),
            Key::PgDn => s + 10,
            Key::Home => 0,
            Key::End => last,
            _ => {
                match (self.tab, k) {
                    (_, Key::Enter | Key::Char(' ')) => self.act(Act::Open),
                    (Tab::Players, Key::Char('n')) => self.act(Act::Note),
                    (Tab::Players, Key::Char('t')) => self.act(Act::Tag("")),
                    (Tab::Players, Key::Del) => self.act(Act::Clear),
                    (Tab::Players, Key::Char('/')) => self.act(Act::Search),
                    (Tab::Players, Key::Esc) => self.filter.clear(),
                    (Tab::Saves, Key::Del) => self.act(Act::Delete),
                    (Tab::Saves, Key::Char('u')) => self.act(Act::Undo),
                    _ => {}
                }
                return;
            }
        };
        (self.sel[t], self.follow) = (to.min(last), true);
    }

    fn live_key(&mut self, k: Key) {
        let ids: Vec<String> =
            self.view.board.iter().flat_map(|b| &b.teams).flat_map(|t| &t.players).map(|p| p.puuid.clone()).collect();
        let at = self.pick.as_ref().and_then(|p| ids.iter().position(|i| i == p));
        match k {
            Key::Up | Key::Down if !ids.is_empty() => {
                let n = match (at, k) {
                    (None, Key::Down) => 0,
                    (None, _) => ids.len() - 1,
                    (Some(i), Key::Down) => (i + 1).min(ids.len() - 1),
                    (Some(i), _) => i.saturating_sub(1),
                };
                self.pick = Some(ids[n].clone());
            }
            Key::Esc => self.pick = None,
            Key::Char('r') if ids.is_empty() => self.act(Act::Refresh),
            Key::Char('n') => self.act(Act::Note),
            Key::Char('t') => self.act(Act::Tag("")),
            Key::Char('d') => {
                if self.view.board.as_ref().is_some_and(|b| b.phase == crate::riot::Phase::Select) {
                    self.act(Act::Dodge);
                } else {
                    self.say(Kind::Info, "You can only dodge here in ranked agent select");
                }
            }
            _ => {}
        }
    }

    fn dialog_key(&mut self, k: Key) {
        match (&mut self.dialog, k) {
            (_, Key::Esc) => self.dialog = None,
            (Some(Dialog::Input { buf, .. }), Key::Back) => drop(buf.pop()),
            (Some(Dialog::Input { buf, .. }), Key::Char(c)) if buf.chars().count() < 120 => buf.push(c),
            (Some(Dialog::Input { .. } | Dialog::Load { .. }), Key::Enter) => self.answer_yes(),
            (Some(Dialog::Load { .. }), Key::Char(c @ '1'..='6')) => self.act(Act::Part(c as usize - '1' as usize)),
            (Some(Dialog::Confirm { yes_key, .. }), k) => {
                let k = if let Key::Char(c) = k { Key::Char(c.to_ascii_lowercase()) } else { k };
                if k == *yes_key { self.answer_yes() } else { self.dialog = None }
            }
            _ => {}
        }
    }

    pub fn agent_icon(&self, name: &str) -> Option<String> {
        tables::loaded()?.agent_named(name)?.icon.clone()
    }
}

// ---- the Options screen's rows

/// A line in Options: `flag` is the on/off setting it shows, if it is one.
pub struct OptionRow {
    pub name: &'static str,
    pub about: &'static str,
    pub flag: &'static str,
    run: fn(&mut Ui),
}

fn toggle(ui: &mut Ui, k: &str) {
    let v = !ui.flag(k);
    ui.set_pref(k, json!(v));
}
pub const OPTIONS: [OptionRow; 8] = [
    OptionRow { name: "Animations", about: "Smooth movement everywhere", flag: "animations", run: |ui| toggle(ui, "animations") },
    OptionRow { name: "Gun skins", about: "Show everyone's Vandal and Phantom", flag: "show_skins", run: |ui| toggle(ui, "show_skins") },
    OptionRow { name: "Tray score", about: "Tonight's RR next to the clock while valset is open", flag: "tray", run: |ui| toggle(ui, "tray") },
    OptionRow { name: "Startup animation", about: "Plays when valset opens, any key skips it", flag: "splash", run: |ui| toggle(ui, "splash") },
    OptionRow { name: "Dodge hotkey", about: "Press it twice in agent select to leave the match", flag: "hotkey_enabled", run: |ui| {
        toggle(ui, "hotkey_enabled");
        ui.apply_hotkey();
    } },
    OptionRow { name: "Hotkey", about: "Click for another key", flag: "", run: |ui| {
        let i = HOTKEYS.iter().position(|h| h.4 == ui.hotkey_label()).map_or(0, |i| (i + 1) % HOTKEYS.len());
        let (ctrl, alt, shift, vk, label) = HOTKEYS[i];
        ui.set_pref("hotkey", json!({"ctrl": ctrl, "alt": alt, "shift": shift, "vk": vk, "label": label}));
        ui.apply_hotkey();
    } },
    OptionRow { name: "Check for updates", about: "Looks for a new version when valset starts", flag: "auto_update", run: |ui| toggle(ui, "auto_update") },
    OptionRow { name: "Update", about: "Click to check now", flag: "", run: |ui| match (&ui.update, &ui.release) {
        (Update::Idle, Some(r)) => {
            let title = format!("Install {}?", r.tag);
            ui.confirm(title, "valset restarts by itself", Key::Enter, Act::Open);
        }
        (Update::Idle, None) => ui.check_update(true),
        _ => {}
    } },
];
