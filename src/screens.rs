//! Drawing the screens: type and one colour, on a window that's always the same size, so every
//! position here is fixed. Lists slide their highlight, numbers count up, and new things fade in.
use crate::anim::{ease_in_out, ease_out, lerp};
use crate::deceive::{self, State};
use crate::gfx::{Align::*, Face::*, *};
use crate::images::Fit;
use crate::live::{short_name, Kind, ARM_SECONDS};
use crate::mine::{Bar, Mine};
use crate::riot::Phase;
use crate::tables;
use crate::tracker::*;
use crate::ui::*;
use crate::updater;
use crate::util::*;
use std::f32::consts::TAU;
use std::sync::atomic::Ordering;

/// The window's size at 100% scaling: ten players and one player's details, with nothing to scroll.
pub const W: i32 = 760;
pub const H: i32 = 660;
const HEAD: f32 = 46.0;
const FOOT: f32 = 26.0;
/// Space left and right of everything.
const M: f32 = 20.0;
/// How long the start-up animation plays before the window fades in, and that part.
const SPLASH: f32 = 1.15;
const SPLASH_OUT: f32 = 0.35;

fn result_word(g: &Game) -> &'static str {
    if !g.counts() { "draw" } else if g.won { "won" } else { "lost" }
}
fn result_col(g: &Game) -> Col {
    if g.counts() && g.won { pal().blue } else { pal().dim }
}
fn times(n: usize) -> String {
    match n { 1 => "once".into(), 2 => "twice".into(), n => format!("{n} times") }
}
fn nth(n: usize) -> String {
    let end = match (n % 100, n % 10) { (11..=13, _) => "th", (_, 1) => "st", (_, 2) => "nd", (_, 3) => "rd", _ => "th" };
    format!("{n}{end}")
}
fn tier_name(t: i64) -> String {
    tables::loaded().map_or(String::new(), |x| x.tier_name(t))
}

struct Stat {
    name: &'static str,
    value: Option<f64>,
    col: Col, // the colour is good, grey is bad
}
impl Stat {
    /// `f` (0..1) of the number: it counts up when it appears.
    fn show(&self, f: f32) -> String {
        match self.value {
            None => "-".into(),
            Some(v) if self.name == "K/D" => format!("{:.2}", v * f as f64),
            Some(v) => format!("{:.0}", v * f as f64),
        }
    }
}
fn stats(p: &Player) -> [Stat; 3] {
    let stat = |name, value: Option<f64>, good: f64, bad: f64, sure: bool| {
        let col = match value {
            None => pal().dark,
            Some(v) if sure && v >= good => pal().blue,
            Some(v) if sure && v < bad => pal().dim,
            _ => pal().text,
        };
        Stat { name, value, col }
    };
    [
        // no colour until enough games are in to call it good or bad
        stat("K/D", p.kd, 1.2, 0.95, !p.early),
        stat("Headshot %", p.hs.map(|x| x as f64), 28.0, 15.0, !p.early),
        stat("Win %", p.wr.map(|x| x as f64), 55.0, 45.0, p.games >= 5),
    ]
}

/// A word or two about a player, with the longer story on hover.
struct Tag {
    label: String,
    tip: String,
    loud: bool, // a warning: dark on a light block
}
impl Tag {
    fn new(label: impl Into<String>, tip: impl Into<String>) -> Tag {
        Tag { label: label.into(), tip: tip.into(), loud: false }
    }
    fn loud(label: &str, tip: impl Into<String>) -> Tag {
        Tag { loud: true, ..Tag::new(label, tip) }
    }
}
fn mark(tag: &str) -> Option<Tag> {
    match tag {
        "avoid" => Some(Tag::loud("AVOID", "You marked them WinTrader/avoid")),
        "good" => Some(Tag::new("GOOD", "You marked them good")),
        _ => None,
    }
}
/// Most important first: only as many as fit are shown.
fn tags(p: &Player) -> Vec<Tag> {
    let mut v: Vec<Tag> = mark(&p.memo.tag).into_iter().collect();
    for f in &p.flags {
        match f {
            Flag::Trader { worst, games } => {
                v.push(Tag::loud("WIN TRADER?", format!("Might be losing on purpose: died up to {worst} more than they killed, in {games} losses")))
            }
            Flag::Smurf(why) => v.push(Tag::loud("SMURF?", format!("Looks like a new account playing above it: {why}"))),
            _ => {}
        }
    }
    if let Some((_, size)) = p.party {
        let label = match size { 2 => "DUO".into(), 3 => "TRIO".into(), n => format!("{n}-STACK") };
        v.push(Tag::new(label, "Queued together: the line on the left joins them"));
    }
    if !p.memo.note.is_empty() {
        let short: String = p.memo.note.chars().take(12).collect();
        let dots = if short.len() < p.memo.note.len() { ".." } else { "" };
        v.push(Tag::new(format!("\"{short}{dots}\""), format!("Your note: {}", p.memo.note)));
    }
    if p.memo.met > 0 {
        v.push(Tag::new("MET BEFORE", format!("You met them {}", times(p.memo.met))));
    }
    for f in &p.flags {
        match f {
            Flag::Hot(n) => v.push(Tag::new(format!("WON LAST {n}"), "On a winning streak")),
            Flag::Cold(n) => v.push(Tag::new(format!("LOST LAST {n}"), "On a losing streak")),
            Flag::Main { agent, .. } => v.push(Tag::new(format!("MAINS {}", agent.to_uppercase()), format!("Usually plays {agent}, not this agent"))),
            _ => {}
        }
    }
    v
}
/// What this match could do to their rank, in a sentence.
fn stakes(p: &Player) -> Option<String> {
    let k = p.rank.as_ref()?;
    let who = if p.me { "you" } else { "them" };
    match p.brink {
        Some(Brink::Up) => Some(format!("a win could rank {who} up to {}", tier_name(k.tier + 1).to_lowercase())),
        Some(Brink::Down) => Some(format!("a loss drops {who} to {}", tier_name(k.tier - 1).to_lowercase())),
        None if k.tier > 3 && k.tier <= 24 && k.rr == 0 && p.shields > 0 => {
            Some(format!("at 0 rr, but safe for {} more loss{}", p.shields, if p.shields == 1 { "" } else { "es" }))
        }
        None => None,
    }
}

/// Where the columns of the board start, and how wide they are.
const FACE: f32 = 20.0;
const NAME: (f32, f32) = (50.0, 128.0);
const RANK: (f32, f32) = (182.0, 88.0);
const RR: (f32, f32) = (272.0, 18.0);
const NUMS: [(f32, f32); 3] = [(306.0, 34.0), (346.0, 24.0), (378.0, 24.0)]; // K/D, headshot %, win %
const FORM_AT: (f32, f32) = (412.0, 40.0);
const TAGS: (f32, f32) = (460.0, 104.0);
const GUNS: [(f32, f32); 2] = [(572.0, 80.0), (660.0, 80.0)];
/// The RANK UP block in tonight's games.
const UP_W: f32 = 72.0;

impl Ui {
    fn d(&self, n: f32) -> i32 {
        (n * self.u).round() as i32
    }
    /// Something under the mouse; parts that are scrolled out of sight don't count.
    fn hit(&mut self, r: Rect, act: Act, tip: impl Into<String>) {
        let c = self.cv.clipped();
        let (x, y) = (r.x.max(c.x), r.y.max(c.y));
        let r = rect(x, y, (r.right().min(c.right()) - x).max(0), (r.bottom().min(c.bottom()) - y).max(0));
        self.hits.push(Hit { r, act, tip: tip.into() });
    }
    fn hot(&self, r: Rect) -> bool {
        r.has(self.mouse.0, self.mouse.1)
    }
    /// A picture centred in the box. False while there isn't one. It fades in once it's loaded.
    fn pic(&mut self, url: Option<&String>, r: Rect, fit: Fit, a: f32) -> bool {
        let Some(p) = url.and_then(|u| self.img.get(u, r.w, r.h, fit)) else { return false };
        let a = a * self.anim.enter(("pic", url, r.w, r.h), 0.0, 0.2);
        self.cv.pic(&p, r.x + (r.w - p.w) / 2, r.y + (r.h - p.h) / 2, a);
        true
    }
    fn face(&mut self, url: Option<&String>, r: Rect) {
        if !self.pic(url, r, Fit::Cover, 1.0) {
            self.cv.fill(r, pal().line);
            self.cv.text("?", r, self.d(12.0), Text, pal().dark, Center);
        }
    }
    /// Text at x; returns where the next thing goes.
    fn put(&self, x: i32, y: i32, h: i32, t: &str, size: f32, face: Face, c: Col) -> i32 {
        let size = self.d(size);
        let w = self.cv.width(t, size, face);
        self.cv.text(t, rect(x, y, w + 2, h), size, face, c, Left);
        x + w
    }
    fn small(&self, x: i32, y: i32, w: i32, t: &str, c: Col) {
        self.cv.text(t, rect(x, y, w, self.d(18.0)), self.d(12.0), Text, c, Left);
    }
    fn button_w(&self, label: &str) -> i32 {
        self.cv.width(label, self.d(13.0), Text) + self.d(16.0)
    }
    /// A word you can click: it turns into a block under the mouse. `on` ones are a block already.
    fn button(&mut self, r: Rect, label: &str, c: Col, on: bool, act: Act, tip: &str) {
        let hover = self.anim.glide_if(("button", label, r.x), self.hot(r), 24.0);
        let on = self.anim.glide_if(("buttonon", label, r.x), on, 18.0);
        let bg = mix(mix(pal().page, c, 0.22 * hover), mix(c, 0xffffff, 0.3 * hover), on);
        self.cv.fill(r, bg);
        self.cv.text(label, r, self.d(13.0), Text, mix(c, pal().page, on), Center);
        self.hit(r, act, tip);
    }
    /// Buttons in a row from x, their words lined up with everything above. Returns the end.
    fn buttons(&mut self, x: i32, y: i32, all: &[(&str, Col, bool, Act, &str)]) -> i32 {
        let mut x = x - self.d(8.0);
        for (label, c, on, act, tip) in all {
            let r = rect(x, y, self.button_w(label), self.d(26.0));
            self.button(r, label, *c, *on, act.clone(), tip);
            x = r.right() + self.d(8.0);
        }
        x
    }
    /// Buttons along the bottom of a list.
    fn button_bar(&mut self, a: Rect, all: &[(&str, Col, bool, Act, &str)]) {
        self.cv.fill(rect(a.x, a.y, a.w, 1), pal().line);
        self.buttons(a.x + self.d(M), a.y + (a.h - self.d(26.0)) / 2, all);
    }
    fn tag_w(&self, t: &Tag) -> i32 {
        self.cv.width(&t.label, self.d(11.0), Text) + if t.loud { self.d(10.0) } else { 0 }
    }
    fn tag(&mut self, r: Rect, t: &Tag, act: Act) {
        if t.loud {
            self.cv.fill(r, pal().text);
        }
        self.cv.text(&t.label, r, self.d(11.0), Text, if t.loud { pal().page } else { pal().blue }, Center);
        self.hit(r, act, t.tip.clone());
    }
    /// As many labels as fit in `w`, on the middle of the line.
    fn tag_row(&mut self, list: &[Tag], r: Rect, act: &Act) {
        let (mut x, h) = (r.x, self.d(17.0));
        for t in list {
            let w = self.tag_w(t);
            if x + w <= r.right() {
                self.tag(rect(x, r.y + (r.h - h) / 2, w, h), t, act.clone());
                x += w + self.d(8.0);
            }
        }
    }
    /// RANK UP or DERANK, with its triangle.
    fn draw_brink(&mut self, r: Rect, b: Brink) {
        let up = b == Brink::Up;
        let c = if up {
            self.cv.fill(r, pal().blue);
            pal().page
        } else {
            self.cv.outline(r, self.d(1.0).max(1), pal().text);
            pal().text
        };
        let (label, t) = (if up { "RANK UP" } else { "DERANK" }, self.d(8.0));
        let w = self.cv.width(label, self.d(11.0), Bold);
        let x = r.x + (r.w - w - t - self.d(4.0)) / 2;
        self.cv.tri(rect(x, r.y + (r.h - self.d(6.0)) / 2, t, self.d(6.0)), up, c);
        self.cv.text(label, rect(x + t + self.d(4.0), r.y, w + 2, r.h), self.d(11.0), Bold, c, Left);
    }
    /// A block that breathes, while something loads.
    fn waiting(&mut self, r: Rect, n: usize) {
        let k = 0.5 + 0.5 * ((self.anim.wave(1.1) - n as f32 * 0.09) * TAU).sin();
        let (w, h) = (self.d(14.0).min(r.w), self.d(8.0));
        self.cv.fill(rect(r.x, r.y + (r.h - h) / 2, w, h), mix(pal().line, pal().dark, k));
    }
    /// Twenty blocks that fill up to `to`.
    fn blocks(&mut self, key: &str, r: Rect, to: f32) {
        let f = self.anim.glide_from(("fill", key), 0.0, to.clamp(0.0, 1.0), 7.0) * 20.0;
        let gap = self.d(3.0);
        for i in 0..20 {
            let (x0, x1) = (r.x + (r.w + gap) * i / 20, r.x + (r.w + gap) * (i + 1) / 20 - gap);
            self.cv.fill(rect(x0, r.y, x1 - x0, r.h), mix(pal().track, pal().blue, (f - i as f32).clamp(0.0, 1.0)));
        }
    }
    /// Text over as many lines as it needs. Returns the y under it.
    fn wrap(&self, t: &str, r: Rect, size: f32, c: Col) -> i32 {
        let size = self.d(size);
        let (mut lines, mut cur) = (vec![], String::new());
        for w in t.split_whitespace() {
            let next = if cur.is_empty() { w.to_string() } else { format!("{cur} {w}") };
            if !cur.is_empty() && self.cv.width(&next, size, Text) > r.w {
                lines.push(std::mem::replace(&mut cur, w.to_string()));
            } else {
                cur = next;
            }
        }
        lines.push(cur);
        let lh = size * 15 / 10;
        for (i, l) in lines.iter().enumerate() {
            self.cv.text(l, rect(r.x, r.y + i as i32 * lh, r.w, lh), size, Text, c, Left);
        }
        r.y + lines.len() as i32 * lh
    }

    // ---- the frame around every screen

    pub fn draw(&mut self, w: i32, h: i32) {
        let on = self.flag("animations");
        self.anim.begin(on);
        self.cv.resize(w, h);
        self.cv.unclip();
        self.hits.clear();
        self.cv.fill(rect(0, 0, w, h), pal().page);
        let mut opening = 1.0;
        if let Some(at) = self.splash {
            let t = (self.anim.t - at) as f32;
            if t < SPLASH && on {
                self.anim.busy = true;
                self.draw_splash(w, h, t);
                return self.anim.end();
            }
            opening = if on { ((t - SPLASH) / SPLASH_OUT).clamp(0.0, 1.0) } else { 1.0 };
            if opening >= 1.0 {
                self.splash = None;
            }
        }
        if self.toast.as_ref().is_some_and(|t| t.2 <= self.anim.t) {
            self.toast = None;
        }
        let (head, foot) = (self.d(HEAD), self.d(FOOT));
        let body = rect(0, head, w, h - head - foot);
        self.cv.clip(body);
        let p = ease_out(self.anim.enter(("tab", self.tab as u8), 0.0, 0.25));
        match (self.tab, self.view.board.clone()) {
            (Tab::Live, Some(b)) => self.draw_board(body, &b),
            (Tab::Live, None) => self.draw_session(body),
            (Tab::You, _) => self.draw_you(body),
            (Tab::Players, _) => self.draw_players(body),
            (Tab::Saves, _) => self.draw_saves(body),
            (Tab::Options, _) => self.draw_options(body),
        }
        self.cv.clip(body);
        self.cv.tint(body, pal().page, 1.0 - p);
        self.draw_armed(body);
        self.cv.unclip();
        self.draw_header(w, head);
        self.draw_status(rect(0, h - foot, w, foot));
        self.draw_dialog(w, h);
        if opening < 1.0 {
            self.anim.busy = true;
            self.cv.tint(rect(0, 0, w, h), pal().page, 1.0 - opening);
        }
        self.hover = self.hit_at(self.mouse.0, self.mouse.1);
        self.draw_tip(w, h);
        self.anim.end();
    }

    fn draw_header(&mut self, w: i32, h: i32) {
        let s = self.d(3.0);
        let lr = rect(self.d(M), (h - 5 * s) / 2, 5 * s, 5 * s);
        self.cv.logo(lr.x, lr.y, s, 1.0);
        self.hit(lr, Act::Go(Tab::Live), format!("valset {VERSION}"));
        let names = [("Live", "Your match (1)"), ("You", "What your games say about you (2)"), ("Players", "Everyone you've met (3)"), ("Saves", "Your settings (4)"), ("Options", "Options (5)")];
        let (th, size) = (self.d(22.0), self.d(13.0));
        let y = (h - th) / 2;
        let mut x = lr.right() + self.d(14.0);
        let boxes: Vec<Rect> = names.iter().map(|n| {
            let r = rect(x, y, self.cv.width(n.0, size, Text) + self.d(14.0), th);
            x = r.right() + self.d(4.0);
            r
        }).collect();
        // the block glides over to the tab you picked
        let on = boxes[self.ti()];
        let bx = self.anim.glide("tabx", on.x as f32, 24.0).round() as i32;
        let bw = self.anim.glide("tabw", on.w as f32, 24.0).round() as i32;
        self.cv.fill(rect(bx, y, bw, th), pal().blue);
        for (i, t) in TABS.into_iter().enumerate() {
            let k = self.anim.glide_if(("tabon", i), self.tab == t, 24.0);
            let hover = self.anim.glide_if(("tabhot", i), self.hot(boxes[i]), 20.0);
            self.cv.text(names[i].0, boxes[i], size, Text, mix(mix(pal().dim, pal().text, hover), pal().page, k), Center);
            self.hit(boxes[i], Act::Go(t), names[i].1);
        }

        // on the right: tonight's score, problems, and an update
        let mut e = w - self.d(M);
        if let Some(s) = self.view.session.clone().filter(|s| !s.games.is_empty()) {
            let rr = s.rr.unwrap_or(0);
            // counts to the new total when a match ends
            let shown = self.anim.glide("rr", rr as f32, 6.0).round() as i64;
            let t = format!("{}-{} {shown:+}", s.w, s.l);
            let tw = self.cv.width(&t, size, Text);
            e -= tw;
            self.cv.text(&t, rect(e, 0, tw + 2, h), size, Text, pal().text, Left);
            self.hit(rect(e, 0, tw, h), Act::None, format!("Ranked tonight: {} won, {} lost, {rr:+} RR", s.w, s.l));
            e -= self.d(18.0);
        }
        if let (Tab::Live, Some(b)) = (self.tab, self.view.board.clone()) {
            if let Some(n) = b.edge {
                let v = self.anim.glide_from("edge", 50.0, n as f32, 5.0).round();
                let (a, z) = (format!("{v:.0}%"), " to win");
                let (aw, zw) = (self.cv.width(&a, size, Bold), self.cv.width(z, size, Text));
                e -= aw + zw;
                self.cv.text(&a, rect(e, 0, aw + 2, h), size, Bold, pal().blue, Left);
                self.cv.text(z, rect(e + aw, 0, zw + 2, h), size, Text, pal().text, Left);
                self.hit(rect(e, 0, aw + zw, h), Act::None, "Your team's chance: a rough guess from ranks, K/D and win rates");
                e -= self.d(18.0);
            }
            let side = match b.attack { Some(true) => ", attack first", Some(false) => ", defense first", None => "" };
            let map = format!("{}{side}", b.map.to_lowercase());
            let mw = self.cv.width(&map, size, Text);
            if e - mw > x {
                e -= mw;
                self.cv.text(&map, rect(e, 0, mw + 2, h), size, Text, pal().text, Left);
                e -= self.d(18.0);
            }
        }
        let up = match (&self.update, &self.release) {
            (Update::Downloading(p), Some(r)) => Some((format!("updating {:.0}%", p * 100.0), format!("Downloading {}", r.tag))),
            (Update::Done, _) => Some(("restarting".into(), "The new version opens by itself".into())),
            (_, Some(r)) => Some(("update".into(), format!("{} didn't install. Click to try again", r.tag))),
            _ => None,
        };
        let mut side: Vec<(&str, Col, Act, String)> = vec![];
        if self.view.connected == Some(false) {
            side.push(("offline", pal().text, Act::Go(Tab::Live), self.view.message.clone()));
        }
        if self.demo.is_none() && deceive::state() == State::Offline {
            side.push(("hidden", pal().blue, Act::Appear, "Friends see you as offline. Click to show you're on".into()));
        }
        if let Some((label, tip)) = &up {
            side.push((label.as_str(), pal().blue, Act::Update, tip.clone()));
        }
        if self.demo.is_some() {
            side.push(("skip", pal().blue, Act::Skip, "Demo: jump ahead (])".into()));
        }
        for (label, c, act, tip) in side {
            let bw = self.button_w(label);
            if e - bw > x {
                e -= bw;
                self.button(rect(e, y, bw, th), label, c, false, act, &tip);
                e -= self.d(6.0);
            }
        }
    }

    /// The bottom line of the window: what just happened, so a message never covers anything.
    fn draw_status(&mut self, r: Rect) {
        self.cv.fill(rect(r.x, r.y, r.w, 1), pal().line);
        let (size, tr) = (self.d(12.0), rect(r.x + self.d(M), r.y, r.w - 2 * self.d(M), r.h));
        if let Some(b) = self.busy {
            let lw = r.w / 4;
            let x = (self.anim.wave(1.0) * (r.w + lw) as f32) as i32 - lw;
            self.cv.fill(rect(x, r.y, lw, self.d(2.0)), pal().blue);
            return self.cv.text(&format!("{}...", b.to_lowercase()), tr, size, Text, pal().blue, Left);
        }
        let Some((k, t, _)) = self.toast.clone() else {
            let t = match self.view.board.as_ref().filter(|_| self.tab == Tab::Live) {
                Some(b) if b.phase == Phase::Select && self.flag("hotkey_enabled") => format!("{} twice to dodge", self.hotkey_label().to_lowercase()),
                Some(b) => format!("{}, click a player for more", queue_name(&b.queue).to_lowercase()),
                None if self.tab == Tab::You => match &self.view.mine {
                    Some(m) => format!("from your last {} ranked games. a dash means too few games", m.w + m.l),
                    None => String::new(),
                },
                None => format!("valset {VERSION}"),
            };
            return self.cv.text(&t, tr, size, Text, pal().dark, Left);
        };
        let c = if matches!(k, Kind::Ok | Kind::Info) { pal().blue } else { pal().text };
        // the block runs in from the left
        let p = ease_out(self.anim.enter(("toast", &t), 0.0, 0.3));
        let band = rect(r.x, r.y, (r.w as f32 * p) as i32, r.h);
        self.cv.fill(band, c);
        self.cv.clip(band);
        let t = if k == Kind::Avoid { format!("AVOID: {t}") } else { t };
        self.cv.text(&t, tr, size, Bold, pal().page, Left);
        self.cv.unclip();
        self.hit(r, Act::None, if self.cv.width(&t, size, Bold) > tr.w { t } else { String::new() });
    }

    fn draw_tip(&mut self, w: i32, h: i32) {
        let Some(t) = self.hover.map(|i| self.hits[i].tip.clone()).filter(|t| !t.is_empty()) else { return };
        // it waits a moment, so moving across the window doesn't flicker
        if self.anim.enter(("tip", &t), 0.25, 0.05) < 1.0 {
            return;
        }
        let (size, bh) = (self.d(12.0), self.d(24.0));
        let bw = (self.cv.width(&t, size, Text) + self.d(18.0)).min(w);
        let x = (self.mouse.0 - bw / 2).clamp(0, (w - bw).max(0));
        let below = self.mouse.1 + self.d(20.0);
        let y = if below + bh > h { (self.mouse.1 - bh - self.d(6.0)).max(0) } else { below };
        let r = rect(x, y, bw, bh);
        self.cv.fill(r, pal().well);
        self.cv.outline(r, 1, pal().edge);
        self.cv.text(&t, rect(r.x + self.d(9.0), r.y, bw - self.d(16.0), bh), size, Text, pal().text, Left);
    }

    /// The hotkey was pressed once: ask for the second press while the time runs out.
    fn draw_armed(&mut self, r: Rect) {
        let secs = self.view.armed_until - now();
        if secs <= 0.0 {
            return;
        }
        self.cv.fill(r, pal().text);
        let (m, y) = (self.d(M), r.y + r.h / 2);
        self.cv.text(&format!("{} again", self.hotkey_label().to_lowercase()), rect(m, y - self.d(50.0), r.w, self.d(36.0)), self.d(26.0), Bold, pal().page, Left);
        self.cv.text("to dodge this match", rect(m, y - self.d(12.0), r.w, self.d(26.0)), self.d(16.0), Text, pal().page, Left);
        let left = (secs / ARM_SECONDS).clamp(0.0, 1.0);
        self.cv.fill(rect(m, y + self.d(30.0), ((r.w - 2 * m) as f64 * left) as i32, self.d(12.0)), pal().page);
    }

    // ---- the match

    fn draw_board(&mut self, a: Rect, b: &Board) {
        self.max_scroll = 0;
        let all: Vec<&Player> = b.teams.iter().flat_map(|t| &t.players).collect();
        // someone's details are always open: yours until you pick a player
        let shown = all.iter().position(|p| Some(&p.puuid) == self.pick.as_ref()).or_else(|| all.iter().position(|p| p.me));
        let (head, gap, under) = (self.d(28.0), self.d(8.0), self.d(190.0));
        let row_h = ((a.h - under - 2 * head - gap) / (all.len() as i32).max(10)).clamp(1, self.d(32.0));
        let first = b.teams.first().map_or(0, |t| t.players.len());
        let top_of = |i: usize| a.y + head + i as i32 * row_h + if i >= first { gap + head } else { 0 };

        // the highlight slides from player to player
        if let Some(i) = shown {
            let y = self.anim.glide("sel", top_of(i) as f32, 24.0).round() as i32;
            let m = self.d(14.0);
            self.cv.fill(rect(m, y, a.w - 2 * m, row_h), pal().sel);
        }
        let mut n = 0;
        for (i, t) in b.teams.iter().enumerate() {
            let y = top_of(n) - head;
            self.draw_heading(y, head, t, i);
            for (k, p) in t.players.iter().enumerate() {
                let r = rect(0, top_of(n), a.w, row_h);
                // a line down the side joins players who queued together
                if let Some((g, _)) = p.party {
                    let same = |q: Option<&Player>| q.is_some_and(|q| q.party.is_some_and(|x| x.0 == g));
                    let y0 = if k > 0 && same(t.players.get(k - 1)) { r.y } else { r.y + self.d(5.0) };
                    let y1 = if same(t.players.get(k + 1)) { r.bottom() } else { r.bottom() - self.d(5.0) };
                    self.cv.fill(rect(self.d(8.0), y0, self.d(2.0), y1 - y0), pal().blue);
                }
                self.draw_player(r, p, n, Some(n) == shown);
                n += 1;
            }
        }
        if b.phase == Phase::Select {
            // the enemy team isn't known yet: their place shows which agent to pick
            let (x, y) = (self.d(M), top_of(first.max(5)) - head + self.d(4.0));
            let empty = b.teams.len() < 2;
            if let Some(m) = self.view.mine.clone().filter(|m| empty && !m.agents.is_empty()) {
                let team = || b.teams.iter().filter(|t| t.mine).flat_map(|t| &t.players);
                let on = team().find(|p| p.me).and_then(|p| p.agent.clone());
                let taken: Vec<String> = team().filter(|p| !p.me).filter_map(|p| p.agent.clone()).collect();
                self.draw_agents(x, y, &m, on.as_deref(), &taken, 3, self.d(29.0));
            }
            let y = a.bottom() - under - self.d(42.0);
            if empty {
                self.small(x, y + self.d(7.0), a.w - 2 * x, "the enemy team shows up when the match starts", pal().dim);
            }
            let r = rect(a.w - x - self.d(120.0), y, self.d(120.0), self.d(32.0));
            let hk = if self.flag("hotkey_enabled") { format!(", or {} twice", self.hotkey_label()) } else { String::new() };
            self.button(r, "dodge", pal().text, true, Act::Dodge, &format!("Leave this match (D{hk})"));
        }
        if let Some(p) = shown.map(|i| all[i]) {
            self.draw_details(rect(0, a.bottom() - under, a.w, under), p);
        }
    }

    /// The team's name, with the headings for the columns.
    fn draw_heading(&mut self, y: i32, h: i32, t: &Side, n: usize) {
        let e = ease_out(self.anim.enter(("strip", n), n as f32 * 0.1, 0.3));
        let c = mix(pal().page, pal().dim, e);
        let put = |ui: &Ui, x: f32, w: f32, s: &str, al| ui.cv.text(s, rect(ui.d(x), y, ui.d(w), h), ui.d(11.0), Text, c, al);
        let avg = t.avg.as_ref().map_or(String::new(), |a| format!(", avg {}", a.name.to_lowercase()));
        put(self, FACE, 240.0, &format!("{}{avg}", if t.mine { "your team" } else { "enemy team" }), Left);
        put(self, RR.0, RR.1, "rr", Right);
        put(self, NUMS[0].0, NUMS[0].1, "k/d", Right);
        put(self, NUMS[1].0, NUMS[1].1, "hs%", Right);
        put(self, NUMS[2].0 - 4.0, NUMS[2].1 + 4.0, "win%", Right);
        put(self, FORM_AT.0, FORM_AT.1 + 4.0, "last 3", Left);
        if self.flag("show_skins") {
            put(self, GUNS[0].0, GUNS[0].1, "vandal", Center);
            put(self, GUNS[1].0, GUNS[1].1, "phantom", Center);
        }
        for ((x, w), tip) in [
            (NUMS[0], "Kills per death in their last 15 ranked games"),
            (NUMS[1], "Headshot % in their last 15 ranked games"),
            (NUMS[2], "Win % over this whole act"),
            (FORM_AT, "Their last 3 ranked games, newest first"),
        ] {
            self.hit(rect(self.d(x), y, self.d(w), h), Act::None, tip);
        }
    }

    fn draw_player(&mut self, r: Rect, p: &Player, n: usize, picked: bool) {
        let id = p.puuid.as_str();
        let act = Act::Pick(p.puuid.clone());
        let hover = self.anim.glide_if(("row", id), self.hot(r) && self.dialog.is_none(), 24.0);
        // rows arrive one after another
        let wait = 0.04 + n as f32 * 0.03;
        let e = ease_out(self.anim.enter(("in", id), wait, 0.3));
        self.hit(r, act.clone(), "");
        let m = self.d(14.0);
        let inner = rect(m, r.y, r.w - 2 * m, r.h);
        if pal().stripes && n % 2 == 1 && !picked {
            self.cv.fill(inner, pal().well);
        }
        if !picked {
            self.cv.tint(inner, pal().text, 0.05 * hover);
        }
        self.cv.fill(rect(m, r.bottom() - 1, inner.w, 1), pal().line);
        let col = |ui: &Ui, c: (f32, f32)| rect(ui.d(c.0), r.y, ui.d(c.1), r.h);
        let size = self.d(13.0);

        let f = self.d(24.0).min(r.h - 2);
        let fr = rect(self.d(FACE), r.y + (r.h - f) / 2, f, f);
        self.face(p.agent_icon.as_ref(), fr);
        // their mastery on this agent, in the corner of its picture
        if let Some(lv) = p.mastery {
            let t = lv.to_string();
            let (bh, bs) = (self.d(11.0), self.d(9.0));
            let bw = self.cv.width(&t, bs, Bold) + self.d(4.0);
            let br = rect(fr.right() - bw + self.d(3.0), fr.bottom() - bh + self.d(2.0), bw, bh);
            self.cv.fill(br, pal().page);
            self.cv.text(&t, br, bs, Bold, pal().text, Center);
        }
        let agent = p.agent.clone().unwrap_or_default();
        let tip = match p.mastery { Some(lv) if !agent.is_empty() => format!("{agent}, mastery level {lv}"), _ => agent };
        self.hit(fr, act.clone(), tip);

        let nr = col(self, NAME);
        self.cv.text(short_name(&p.name), nr, size, Bold, if p.me { pal().blue } else if p.hidden { pal().dim } else { pal().text }, Left);
        if p.hidden {
            self.hit(nr, act.clone(), "They hide their name, so this is their agent");
        }

        // rank, RR, and whether this match could change it
        let kr = col(self, RANK);
        match &p.rank {
            Some(k) => {
                self.cv.text(&k.name, kr, size, Text, mix(pal().dim, pal().text, 0.35), Left);
                if k.tier > 2 {
                    let rr = rect(self.d(RR.0 - 8.0), r.y, self.d(RR.1 + 8.0), r.h);
                    self.cv.text(&k.rr.to_string(), rr, size, Text, if p.brink.is_some() { pal().text } else { pal().dim }, Right);
                }
                let mut tip = if k.tier > 2 { format!("{}, {} RR", k.name, k.rr) } else { k.name.clone() };
                if let Some(s) = stakes(p) {
                    tip += &format!(": {s}");
                }
                if let Some(b) = p.brink {
                    // up in blue, down in white, right after the RR
                    let k = ease_out(self.anim.enter(("brink", id, b == Brink::Up), wait + 0.25, 0.35));
                    let (up, h) = (b == Brink::Up, self.d(6.0));
                    let c = mix(pal().page, if up { pal().blue } else { pal().text }, k);
                    self.cv.tri(rect(self.d(RR.0 + RR.1 + 4.0), r.y + (r.h - h) / 2, self.d(8.0), h), up, c);
                }
                let end = self.d(RR.0 + RR.1 + 14.0);
                self.hit(rect(kr.x, r.y, end - kr.x, r.h), act.clone(), tip);
            }
            None if p.loading => self.waiting(kr, n),
            None => self.cv.text("-", kr, size, Text, pal().dark, Left),
        }

        // the numbers count up as they come in
        for (i, s) in stats(p).into_iter().enumerate() {
            let nr = col(self, NUMS[i]);
            if if i < 2 { p.stats_loading } else { p.loading } {
                self.waiting(nr, n + i * 2);
                continue;
            }
            let f = ease_out(self.anim.enter(("num", id, i), wait + 0.1, 0.5));
            self.cv.text(&s.show(f), nr, size, if i == 0 { Bold } else { Text }, s.col, Right);
            self.hit(nr, act.clone(), {
                let over = if i == 2 { format!("this act, {} games", p.games) } else {
                    let more = if p.early { " so far, more on the way" } else { "" };
                    let last = format!("last {} ranked games{more}", p.recent.len());
                    let whole = |a: &Tally| match i {
                        0 => Some(format!("{:.2}", a.k as f64 / a.d.max(1) as f64)),
                        _ => pct(a.head, a.hits).map(|h| format!("{h}%")),
                    };
                    match p.act.as_ref().filter(|a| a.k + a.d > 0) {
                        Some(a) if a.done => whole(a).map_or(last.clone(), |w| format!("{last}. This act: {w} over {} games", a.games)),
                        Some(a) => format!("{last}. This act still loading, {} of {} games", a.games, a.total),
                        None => last,
                    }
                };
                if s.value.is_some() { format!("{} {}, {over}", s.name, s.show(1.0)) } else { format!("{}: not known", s.name) }
            });
        }
        let form = col(self, FORM_AT);
        for (i, g) in p.recent.iter().take(FORM).enumerate() {
            let x = form.x + i as i32 * self.d(13.0);
            self.cv.text(if g.won { "W" } else { "L" }, rect(x, r.y, self.d(12.0), r.h), size, if g.won { Bold } else { Text }, if g.won { pal().text } else { pal().dark }, Left);
        }
        if !p.recent.is_empty() {
            self.hit(form, act.clone(), "Their last 3 ranked games, newest first");
        }
        let tr = col(self, TAGS);
        self.tag_row(&tags(p), tr, &act);

        // both guns, for everyone; the plain ones stay in the background
        if self.flag("show_skins") {
            for (c, s) in GUNS.into_iter().zip(&p.skins) {
                let g = col(self, c);
                let g = rect(g.x, g.y + self.d(3.0), g.w, g.h - self.d(6.0));
                // the plain gun stands in while a skin's picture loads, or if it can't be had
                if s.plain || !self.pic(s.icon.as_ref(), g, Fit::Contain, 1.0) {
                    self.pic(plain_gun(s.weapon).as_ref(), g, Fit::Contain, 0.5);
                }
                self.hit(g, act.clone(), s.name.clone());
            }
        }
        if e < 1.0 {
            self.cv.tint(rect(0, r.y, r.w, r.h), pal().page, 1.0 - e);
        }
    }

    /// Everything about one player, under the two teams.
    fn draw_details(&mut self, r: Rect, p: &Player) {
        if self.loadout {
            return self.draw_loadout(r, p);
        }
        let id = p.puuid.as_str();
        self.cv.fill(rect(r.x, r.y, r.w, 1), pal().edge);
        self.hit(r, Act::None, "");
        let (x, w) = (self.d(M), self.d(290.0));
        let mut y = r.y + self.d(12.0);

        let (name, tag) = p.name.split_once('#').map_or((p.name.as_str(), String::new()), |(a, b)| (a, format!("#{b}")));
        let h = self.d(24.0);
        let mut e = self.put(x, y, h, name, 17.0, Bold, if p.me { pal().blue } else { pal().text });
        if !tag.is_empty() && !p.hidden {
            e = self.put(e, y + self.d(2.0), h, &tag, 12.0, Text, pal().dim) + self.d(6.0);
            let bw = self.button_w("copy");
            if e + bw < self.d(330.0) {
                self.button(rect(e, y + self.d(2.0), bw, self.d(21.0)), "copy", pal().dim, false, Act::Copy(p.name.clone()), "Copy the name");
            }
        }
        y += self.d(28.0);
        if let Some(k) = &p.rank {
            let t = if k.tier > 2 { format!("{}, {} rr", k.name.to_lowercase(), k.rr) } else { "unranked".into() };
            let peak = p.peak.as_ref().filter(|k| k.tier > 2).map(|k| format!("peak {}", k.name.to_lowercase())).unwrap_or_default();
            self.small(x, y, w, &t, pal().text);
            self.cv.text(&peak, rect(x, y, w, self.d(18.0)), self.d(12.0), Text, pal().dim, Right);
            y += self.d(23.0);
            if k.tier > 2 {
                self.blocks(id, rect(x, y, w, self.d(10.0)), k.rr as f32 / 100.0);
            }
            y += self.d(16.0);
            if let Some(s) = stakes(p) {
                self.small(x, y, w, &s, if p.brink == Some(Brink::Up) { pal().blue } else { pal().text });
                y += self.d(18.0);
            }
        } else if p.loading {
            self.waiting(rect(x, y, w, self.d(18.0)), 0);
            y += self.d(39.0);
        }
        let mut about = vec![];
        if let Some(l) = p.level.filter(|l| *l > 0) {
            about.push(format!("level {l}"));
        }
        if let Some(m) = &p.memo.last {
            about.push(format!("met {}, last {} {}", times(p.memo.met), when(m.t), if m.same { "with you" } else { "against you" }));
        }
        self.small(x, y, w, &about.join(", "), pal().dim);
        if !p.memo.note.is_empty() {
            self.small(x, y + self.d(18.0), w, &format!("note: {}", p.memo.note), pal().text);
        }

        // their last games
        let (x2, w2) = (self.d(420.0), self.d(320.0));
        let mut y = r.y + self.d(14.0);
        if !p.recent.is_empty() || p.stats_loading {
            self.small(x2, y, w2, "last matches", pal().dim);
            let n = p.recent.len();
            if n > FORM {
                let t = format!("won {} of the last {n}", p.recent.iter().filter(|g| g.won).count());
                self.cv.text(&t, rect(x2, y, w2, self.d(18.0)), self.d(12.0), Text, pal().text, Right);
            }
        }
        y += self.d(24.0);
        if p.stats_loading {
            self.waiting(rect(x2, y, w2, self.d(18.0)), 0);
            y += self.d(60.0);
        }
        for g in p.recent.iter().take(FORM) {
            let c = if g.won { pal().text } else { pal().dim };
            self.small(x2, y, w2, &format!("{:<6}{}", g.score, g.map.to_lowercase()), c);
            self.cv.text(&g.kda(), rect(x2, y, w2, self.d(18.0)), self.d(12.0), Text, c, Right);
            let tip = format!("{} as {}, {}. Kills / deaths / assists: {}", if g.won { "Won" } else { "Lost" }, g.agent, when(g.start), g.kda());
            self.hit(rect(x2, y, w2, self.d(20.0)), Act::None, tip);
            y += self.d(20.0);
        }

        // what the guns on the board are called
        if self.flag("show_skins") {
            y += self.d(10.0);
            for s in &p.skins {
                self.small(x2, y, w2, &s.name.to_lowercase(), if s.plain { pal().dark } else { pal().dim });
                y += self.d(18.0);
            }
        }

        let bw = self.button_w("loadout");
        self.button(rect(r.right() - self.d(M) - bw, r.bottom() - self.d(34.0), bw, self.d(26.0)), "loadout", pal().text, false, Act::Loadout, "Every gun's skin and buddy, their sprays and card (L)");
        if !p.me {
            let tag = p.memo.tag.as_str();
            self.buttons(x, r.bottom() - self.d(34.0), &[
                ("note", pal().text, false, Act::Note, "Write something about them (N)"),
                ("good", pal().blue, tag == "good", Act::Tag("good"), "Mark them as a good player (T)"),
                ("wintrader/avoid", pal().text, tag == "avoid", Act::Tag("avoid"), "Warn me next time I'm with them (T)"),
            ]);
        }
    }

    /// Everything they have equipped: every gun with its skin and buddy, their card and sprays.
    fn draw_loadout(&mut self, r: Rect, p: &Player) {
        self.cv.fill(rect(r.x, r.y, r.w, 1), pal().edge);
        self.hit(r, Act::None, "");
        let (m, g) = (self.d(M), &p.gear);
        let side = self.d(150.0);
        let (gx, gw) = (m, r.w - 2 * m - side - self.d(12.0));
        let top = r.y + self.d(10.0);
        self.small(gx, top, gw, &format!("{}'s loadout. hover a gun for its skin", short_name(&p.name)).to_lowercase(), pal().dim);
        let (y0, y1) = (top + self.d(24.0), r.bottom() - self.d(40.0));
        if g.guns.is_empty() {
            self.small(gx, y0, gw, "riot hasn't sent their loadout yet", pal().dark);
        }
        let cols = 7;
        let rows = g.guns.len().div_ceil(cols).max(1) as i32;
        let (cw, ch) = (gw / cols as i32, ((y1 - y0) / rows).min(self.d(44.0)));
        for (i, gun) in g.guns.iter().enumerate() {
            let cell = rect(gx + (i % cols) as i32 * cw, y0 + (i / cols) as i32 * ch, cw - self.d(6.0), ch - self.d(4.0));
            if self.hot(cell) {
                self.cv.fill(cell, pal().well);
            }
            let pr = rect(cell.x + self.d(4.0), cell.y + self.d(2.0), cell.w - self.d(8.0), cell.h - self.d(4.0));
            // default guns stay faint, so the skins stand out
            if !self.pic(gun.icon.as_ref(), pr, Fit::Contain, if gun.plain { 0.4 } else { 1.0 }) {
                self.cv.text(&gun.weapon.to_lowercase(), pr, self.d(11.0), Text, pal().dark, Center);
            }
            let mut tip = gun.skin.clone();
            if let Some((name, icon)) = &gun.buddy {
                let bs = self.d(14.0);
                self.pic(icon.as_ref(), rect(cell.right() - bs, cell.bottom() - bs, bs, bs), Fit::Contain, 1.0);
                tip += &format!(", buddy: {name}");
            }
            self.hit(cell, Act::None, tip);
        }

        // their card, and their sprays under it
        let sx = r.right() - m - side;
        let cs = self.d(64.0);
        let cr = rect(sx, top, cs, cs);
        match &g.card {
            Some((name, icon)) => {
                if !self.pic(icon.as_ref(), cr, Fit::Contain, 1.0) {
                    self.cv.fill(cr, pal().line);
                }
                self.hit(cr, Act::None, format!("Card: {name}"));
            }
            None => self.small(sx, top, side, "no card", pal().dark),
        }
        let sy = top + cs + self.d(8.0);
        let ss = self.d(34.0);
        if g.sprays.is_empty() {
            self.small(sx, sy, side, "no sprays sent", pal().dark);
        }
        for (i, (name, icon)) in g.sprays.iter().take(4).enumerate() {
            let sr = rect(sx + i as i32 * (ss + self.d(4.0)), sy, ss, ss);
            if !self.pic(icon.as_ref(), sr, Fit::Contain, 1.0) {
                self.cv.fill(sr, pal().line);
            }
            self.hit(sr, Act::None, format!("Spray: {name}"));
        }
        let bw = self.button_w("back");
        self.button(rect(r.right() - m - bw, r.bottom() - self.d(34.0), bw, self.d(26.0)), "back", pal().text, false, Act::Loadout, "Back to their stats (L)");
    }

    // ---- between matches

    fn draw_session(&mut self, a: Rect) {
        self.max_scroll = 0;
        let v = self.view.clone();
        let x = self.d(M);
        if v.connected != Some(true) {
            let t = if v.connected.is_none() { "Connecting to the Riot Client...".to_string() } else { v.message };
            let s = self.d(12.0);
            let y = a.y + self.d(150.0);
            let beat = 0.65 + 0.35 * (self.anim.wave(1.6) * TAU).sin();
            self.cv.logo(x, y, s, beat);
            self.wrap(&t, rect(x, y + 5 * s + self.d(28.0), self.d(520.0), a.h), 16.0, pal().text);
            if v.connected == Some(false) && !v.game_open {
                self.buttons(x + self.d(8.0), y + 5 * s + self.d(84.0), &[
                    ("open riot client", pal().blue, true, Act::Client, "Opens it, or wakes it up"),
                    ("open and appear offline", pal().text, false, Act::Hide, "Friends won't see you're on"),
                ]);
            }
            return;
        }
        let Some(s) = v.session else { return self.waiting(rect(x, a.y, a.w, self.d(60.0)), 0) };

        // left: the ranks around yours, with a band on the one you're in
        let left = self.d(350.0);
        let line = self.d(34.0);
        if let Some(k) = &s.rank {
            let up = s.rank_up().map(|(mid, old, _)| (mid.to_string(), old.tier));
            let head = if up.is_some() { "you ranked up" } else { "your rank" };
            self.cv.text(head, rect(x, a.y + self.d(10.0), left, self.d(34.0)), self.d(20.0), Text, pal().text, Left);
            let band_h = self.d(54.0);
            let top = a.y + self.d(62.0);
            let ranked = k.tier > 2;
            // the band climbs from the old rank to the new one
            let climb = match &up {
                Some((mid, old)) => (k.tier - old) as f32 * (1.0 - ease_in_out(self.anim.enter(("climb", mid), 0.6, 0.9))),
                None => 0.0,
            };
            let by = top + line + (climb * line as f32).round() as i32;
            let settled = 1.0 - climb.clamp(0.0, 1.0);
            let row = |ui: &Ui, y: i32, h: i32, t: i64, size: f32, face, c| {
                if t > 2 && t <= 27 {
                    ui.put(x, y, h, &format!("{t:>2} {}", tier_name(t).to_lowercase()), size, face, c);
                }
            };
            if ranked {
                row(self, top, line, k.tier + 1, 16.0, Text, pal().dark);
                row(self, top + line + band_h, line, k.tier - 1, 16.0, Text, mix(pal().page, if up.is_some() { pal().text } else { pal().dark }, settled));
                row(self, top + 2 * line + band_h, line, k.tier - 2, 16.0, Text, mix(pal().page, pal().dark, settled));
                self.cv.fill(rect(0, by, left, band_h), pal().blue); // over the names it passes
                row(self, by, band_h, if settled < 0.5 { up.as_ref().map_or(k.tier, |u| u.1) } else { k.tier }, 26.0, Bold, pal().page);
            } else {
                self.cv.fill(rect(0, by, left, band_h), pal().blue);
                self.put(x, by, band_h, "unranked", 26.0, Bold, pal().page);
            }
            if ranked {
                let y = top + 3 * line + band_h + self.d(20.0);
                self.blocks("me", rect(x, y, left - x, self.d(16.0)), if s.next_rank.is_some() { k.rr as f32 / 100.0 } else { 1.0 });
                let v = self.anim.glide_from("myrr", 0.0, k.rr as f32, 6.0).round();
                let t = match &s.next_rank {
                    Some(n) => format!("{v:.0} rr, {} to {}", 100 - k.rr, n.name.to_lowercase()),
                    None => format!("{v:.0} rr"),
                };
                self.cv.text(&t, rect(x, y + self.d(24.0), left - x, self.d(22.0)), self.d(14.0), Text, pal().text, Left);
            }
        }

        // right: your last match, then tonight's games
        let (x, w) = (self.d(400.0), a.w - self.d(400.0) - self.d(M));
        let mut y = a.y + self.d(18.0);
        if let Some(l) = &s.last {
            let g = &l.game;
            self.small(x, y, w, "last ranked match", pal().dim);
            y += self.d(24.0);
            let h = self.d(26.0);
            let e = self.put(x, y, h, &format!("{} {}", result_word(g), g.score), 18.0, Bold, result_col(g)) + self.d(12.0);
            let t = g.rr.map_or(String::new(), |n| format!("{n:+} rr"));
            self.put(e, y + self.d(2.0), h, &t, 13.0, Text, pal().text);
            self.hit(rect(x, y, w, h), Act::None, format!("{}, {} average combat score", when(g.start), g.acs));
            y += self.d(32.0);
            let place = if l.place == 1 { "best in the match".into() } else { format!("{} in the match", nth(l.place)) };
            let who = |t: &Top| if t.you { "you".to_string() } else { t.name.as_deref().map_or(t.game.agent.clone(), |n| short_name(n).to_string()) };
            let mut lines = vec![format!("{}, {}", g.map.to_lowercase(), g.agent.to_lowercase()), format!("{}, {place}", g.kda())];
            for (t, side) in [(&l.best_mate, "best teammate"), (&l.best_enemy, "best enemy")] {
                if let Some(t) = t {
                    lines.push(format!("{side} {}, {}", who(t), t.game.kda()));
                }
            }
            for (i, t) in lines.iter().enumerate() {
                self.small(x, y, w, t, if i < 2 { pal().text } else { pal().dim });
                y += self.d(20.0);
            }
            y += self.d(24.0);
        }
        let foot = a.bottom() - self.d(40.0);
        if s.games.is_empty() {
            self.wrap("No ranked games tonight. Players show up here when your next ranked match starts.", rect(x, y, w, a.h), 13.0, pal().dim);
        } else {
            self.small(x, y, w, &format!("tonight, {} won, {} lost", s.w, s.l), pal().dim);
            y += self.d(24.0);
        }
        for (i, g) in s.games.iter().enumerate() {
            let r = rect(x, y, w, self.d(22.0));
            if r.bottom() > foot {
                break;
            }
            let e = ease_out(self.anim.enter(("game", &g.mid), 0.1 + i as f32 * 0.05, 0.3));
            let c = mix(pal().page, if g.won { pal().text } else { pal().dim }, e);
            let rr = g.rr.map_or("  ?".into(), |n| format!("{n:+}"));
            self.cv.text(&format!("{rr:<5}{:<10}{}", g.agent.to_lowercase(), g.map.to_lowercase()), r, self.d(13.0), Text, c, Left);
            if g.up.is_some() {
                let (bw, bh) = (self.d(UP_W), self.d(18.0));
                self.draw_brink(rect(r.right() - bw, r.y + (r.h - bh) / 2, bw, bh), Brink::Up);
            } else {
                self.cv.text(&g.score, r, self.d(13.0), Text, c, Right);
            }
            let up = g.up.as_ref().map(|u| format!("Ranked up to {}, ", u.1.name)).unwrap_or_default();
            self.hit(r, Act::None, format!("{up}{}, {}, {}, {}", g.map, g.score, g.kda(), when(g.start)));
            y += r.h;
        }
        let bw = self.button_w("refresh");
        self.button(rect(a.w - self.d(M) - bw + self.d(8.0), a.bottom() - self.d(34.0), bw, self.d(26.0)), "refresh", pal().dim, false, Act::Refresh, "Look for new games (R)");
        // while hidden, the label at the top switches it
        if self.demo.is_some() || matches!(deceive::state(), State::Off | State::Online) {
            let hw = self.button_w("appear offline");
            self.button(rect(a.w - self.d(M) - bw - hw, a.bottom() - self.d(34.0), hw, self.d(26.0)), "appear offline", pal().dim, false, Act::Appear, "Friends won't see you're on. Riot chat runs through valset, like Deceive");
        }
    }

    // ---- you

    /// A name, a bar for the win rate, the number and how many games it's from.
    /// `top` is the one to point out. `cols`: where the bar, the number and the games start.
    fn bar_row(&mut self, x: i32, y: i32, h: i32, b: &Bar, top: bool, cols: (f32, f32, f32)) {
        let (bx, px, gx) = (x + self.d(cols.0), x + self.d(cols.1), x + self.d(cols.2));
        let sure = b.sure();
        self.cv.text(&b.name, rect(x, y, bx - x - self.d(6.0), h), self.d(12.0), Text, if sure { pal().text } else { pal().dim }, Left);
        let full = px - bx - self.d(8.0);
        let f = self.anim.glide_from(("bar", &b.name, x, y), 0.0, b.pct() as f32 / 100.0, 7.0);
        let (bh, c) = (self.d(10.0), if top { pal().blue } else if sure { pal().dark } else { pal().track });
        self.cv.fill(rect(bx, y + (h - bh) / 2, (full as f32 * f) as i32, bh), c);
        let t = if sure { format!("{}%", b.pct()) } else { "-".into() };
        self.cv.text(&t, rect(px, y, self.d(36.0), h), self.d(13.0), if top { Bold } else { Text }, if top { pal().blue } else { pal().text }, Right);
        self.small(gx, y + (h - self.d(18.0)) / 2, self.d(80.0), &format!("{} game{}", b.games, if b.games == 1 { "" } else { "s" }), pal().dark);
        self.hit(rect(x, y, gx + self.d(76.0) - x, h), Act::None, format!("{}: {} won, {} lost", b.name, b.wins, b.games - b.wins));
    }

    /// Your agents, with a word on which one to pick. Used here and in agent select.
    fn draw_agents(&mut self, x: i32, y: i32, m: &Mine, on: Option<&str>, taken: &[String], n: usize, h: i32) {
        let (say, top) = m.agent_tip(on, taken);
        let top = top.map(|b| b.name.clone());
        self.small(x, y, self.d(300.0), "your agents", pal().dim);
        self.cv.text(&say, rect(x, y + self.d(20.0), self.d(530.0), self.d(20.0)), self.d(13.0), Bold, pal().text, Left);
        // most played first, but the one to pick and the one you're on are always there
        let must = |b: &Bar| Some(&b.name) == top.as_ref() || Some(b.name.as_str()) == on;
        let mut left = n.saturating_sub(m.agents.iter().filter(|b| must(b)).count());
        let show: Vec<&Bar> = m.agents.iter().filter(|b| must(b) || left > 0 && { left -= 1; true }).collect();
        for (i, b) in show.into_iter().take(n).enumerate() {
            let y = y + self.d(43.0) + i as i32 * h;
            let f = self.d(26.0).min(h - 2);
            let icon = self.agent_icon(&b.name);
            self.face(icon.as_ref(), rect(x, y + (h - f) / 2, f, f));
            let x = x + self.d(38.0);
            self.bar_row(x, y, h, b, Some(&b.name) == top.as_ref(), (80.0, 220.0, 268.0));
            self.small(x + self.d(350.0), y + (h - self.d(18.0)) / 2, self.d(90.0), &format!("{:.2} k/d", b.kd), pal().dim);
        }
    }

    fn draw_you(&mut self, a: Rect) {
        self.max_scroll = 0;
        let (x, x2) = (self.d(M), self.d(420.0));
        let Some(m) = self.view.mine.clone() else {
            let t = if self.view.connected == Some(false) { self.view.message.clone() } else { "Adding up your games...".into() };
            self.wrap(&t, rect(x, a.y + self.d(16.0), a.w - 2 * x, a.h), 13.0, pal().dim);
            return;
        };
        if m.w + m.l == 0 {
            self.wrap("Your ranked games show up here once you've played some.", rect(x, a.y + self.d(16.0), a.w - 2 * x, a.h), 13.0, pal().dim);
            return;
        }
        let say = |ui: &Ui, x: i32, y: i32, head: &str, t: &str| {
            ui.small(x, y, ui.d(320.0), head, pal().dim);
            ui.cv.text(t, rect(x, y + ui.d(20.0), ui.d(330.0), ui.d(20.0)), ui.d(13.0), Bold, pal().text, Left);
        };

        // how far the next rank is
        let y = a.y + self.d(12.0);
        let w = self.d(350.0);
        match (&m.road, &m.rank) {
            (Some(r), Some(k)) => {
                let to = r.to.name.to_lowercase();
                let (head, big) = match r.games {
                    Some(n) => (format!("{to} is about"), format!("{n} game{} away", if n == 1 { "" } else { "s" })),
                    None => (to.clone(), "not at this pace".into()),
                };
                self.cv.text(&head, rect(x, y, w, self.d(20.0)), self.d(13.0), Text, pal().text, Left);
                self.cv.text(&big, rect(x, y + self.d(20.0), w, self.d(36.0)), self.d(26.0), Bold, if r.games.is_some() { pal().blue } else { pal().text }, Left);
                let t = match (r.best, r.worst) {
                    (Some(b), Some(w)) => format!("{b} if you're lucky, {w} if you're not"),
                    (Some(b), None) => format!("{b} if you're lucky. if you're not, it won't happen."),
                    _ => "win more than you do now and it starts counting down".into(),
                };
                self.small(x, y + self.d(60.0), self.d(390.0), &t, pal().dim);
                // the ranks on the way, ten blocks each
                let n = (r.to.tier - k.tier) as i32;
                let (gap, by) = (self.d(3.0), y + self.d(88.0));
                let f = self.anim.glide_from("road", 0.0, k.rr as f32 / 10.0, 7.0);
                for i in 0..n * 10 {
                    let at = |i: i32| x + (w + gap) * i / (n * 10) + i / 10 * gap;
                    self.cv.fill(rect(at(i), by, at(i + 1) - at(i) - gap - if i % 10 == 9 { gap } else { 0 }, self.d(12.0)), mix(pal().track, pal().blue, (f - i as f32).clamp(0.0, 1.0)));
                }
                for i in 0..n {
                    let name = tier_name(k.tier + i as i64).to_lowercase();
                    let t = if i == 0 && n < 3 { format!("{name}, {} rr", k.rr) } else { name };
                    self.cv.text(&t, rect(x + (w + gap) * i / n, by + self.d(15.0), w / n, self.d(18.0)), self.d(11.0), Text, pal().dim, Left);
                }
                self.small(x, by + self.d(35.0), w, &format!("{to} needs {} rr", r.need), pal().text);
            }
            (None, Some(k)) if k.tier >= 24 => {
                say(self, x, y, "next rank", &format!("{}, {} rr", k.name.to_lowercase(), k.rr));
                self.wrap("From Immortal up, ranks depend on the leaderboard, so there's no forecast.", rect(x, y + self.d(48.0), w, a.h), 12.0, pal().dim);
            }
            _ => {
                say(self, x, y, "next rank", "not enough games yet");
                self.wrap("valset needs a few ranked wins and losses with their RR first. Riot only shares the newest ones, so this fills in as you play.", rect(x, y + self.d(48.0), w, a.h), 12.0, pal().dim);
            }
        }

        // whether your wins outweigh your losses
        if let Some(h) = &m.health {
            let t = match h.per_game { g if g >= 3.0 => "climbing", g if g >= 0.5 => "climbing slowly", g if g > -0.5 => "holding steady", _ => "sinking" };
            say(self, x2, y, "rr health", t);
            let ly = y + self.d(46.0);
            let e = self.put(x2, ly, self.d(20.0), &format!("{:+.0}", h.win), 13.0, Bold, pal().blue);
            let e = self.put(e + self.d(8.0), ly, self.d(20.0), "a win", 12.0, Text, pal().dim);
            let e = self.put(e + self.d(30.0), ly, self.d(20.0), &format!("{:+.0}", h.loss), 13.0, Bold, pal().text);
            self.put(e + self.d(8.0), ly, self.d(20.0), "a loss", 12.0, Text, pal().dim);
            let (bw, by, bh) = (self.d(320.0), y + self.d(78.0), self.d(10.0));
            let f = self.anim.glide_from("health", 0.0, h.wr as f32, 7.0);
            self.cv.fill(rect(x2, by, bw, bh), pal().line);
            self.cv.fill(rect(x2, by, (bw as f32 * f) as i32, bh), if h.wr >= h.even { pal().blue } else { pal().dark });
            self.cv.fill(rect(x2 + (bw as f64 * h.even) as i32, by - self.d(6.0), self.d(2.0).max(1), bh + self.d(12.0)), pal().text);
            self.hit(rect(x2, by - self.d(6.0), bw, bh + self.d(12.0)), Act::None, "The bar is how often you win. The line is where you'd stay in place.");
            self.small(x2, y + self.d(98.0), bw, &format!("you win {:.0}%. you need {:.0}% to climb.", h.wr * 100.0, h.even * 100.0), pal().text);
            self.small(x2, y + self.d(118.0), bw, &format!("{:+.1} rr per game on average", h.per_game), pal().dim);
        } else {
            say(self, x2, y, "rr health", "not enough games yet");
        }

        // when you win, and with whom
        let y = a.y + self.d(166.0);
        self.cv.fill(rect(a.x, y, a.w, 1), pal().line);
        let (y, h) = (y + self.d(10.0), self.d(24.0));
        say(self, x, y, "best hours", &m.hours_say);
        say(self, x2, y, "who you win with", &m.mates_say);
        let lead = |v: &[Bar]| v.iter().filter(|b| b.sure()).max_by_key(|b| (b.pct(), b.games)).map(|b| b.name.clone());
        let hour = lead(&m.hours).filter(|_| m.hours_say.starts_with("you win most"));
        for (i, b) in m.hours.iter().enumerate() {
            self.bar_row(x, y + self.d(48.0) + i as i32 * h, h, b, Some(&b.name) == hour.as_ref(), (72.0, 212.0, 260.0));
        }
        let mate = lead(&m.mates).filter(|_| m.mates_say.starts_with("better") || m.mates_say.starts_with("you win most with") || m.mates_say.ends_with("more solo"));
        for (i, b) in m.mates.iter().enumerate() {
            self.bar_row(x2, y + self.d(48.0) + i as i32 * h, h, b, Some(&b.name) == mate.as_ref(), (90.0, 200.0, 246.0));
        }

        let y = a.y + self.d(356.0);
        self.cv.fill(rect(a.x, y, a.w, 1), pal().line);
        self.draw_agents(x, y + self.d(10.0), &m, None, &[], 5, self.d(34.0));
        say(self, self.d(560.0), y + self.d(10.0), &format!("last {} games", m.w + m.l), &format!("{} won, {} lost", m.w, m.l));
    }

    // ---- lists: players, saves, options

    /// Scrolls the list, draws the band on the picked row, and returns each visible row's index,
    /// box, and how much of the band is on it (0..1).
    fn list(&mut self, a: Rect, n: usize, h: i32) -> Vec<(usize, Rect, f32)> {
        let t = self.ti();
        self.max_scroll = (n as i32 * h - a.h).max(0);
        self.sel[t] = self.sel[t].min(n.saturating_sub(1));
        if std::mem::take(&mut self.follow) {
            let y = self.sel[t] as i32 * h;
            self.scroll[t] = self.scroll[t].clamp((y + h - a.h).max(0), y);
        }
        self.scroll[t] = self.scroll[t].clamp(0, self.max_scroll);
        let first = a.y - self.anim.glide(("lscroll", t), self.scroll[t] as f32, 18.0).round() as i32;
        let band = first + self.anim.glide(("lsel", t), (self.sel[t] as i32 * h) as f32, 26.0).round() as i32;
        let row = |i: usize| rect(a.x, first + i as i32 * h, a.w, h);
        let rows: Vec<_> = (0..n).map(|i| (i, row(i))).filter(|(_, r)| r.bottom() > a.y && r.y < a.bottom()).collect();
        if pal().stripes {
            for (_, r) in rows.iter().filter(|(i, _)| i % 2 == 1) {
                self.cv.fill(*r, pal().well);
            }
        }
        if n > 0 {
            self.cv.fill(rect(a.x, band, a.w, h), pal().blue);
        }
        rows.into_iter().map(|(i, r)| {
            let k = 1.0 - ((band - r.y).abs() as f32 / h.max(1) as f32).min(1.0);
            let hot = self.anim.glide_if(("lrow", t, i), self.hot(r) && self.dialog.is_none(), 24.0);
            self.cv.tint(r, pal().text, 0.05 * hot * (1.0 - k));
            self.hit(r, Act::Row(i), "");
            (i, r, k)
        }).collect()
    }
    /// Two lines of text in a list row.
    fn lines(&self, x: i32, r: Rect, w: i32, a: (&str, Col), b: (&str, Col), k: f32) {
        self.cv.text(a.0, rect(x, r.y + r.h * 10 / 100, w, r.h * 44 / 100), self.d(14.0), Text, mix(a.1, pal().page, k), Left);
        self.cv.text(b.0, rect(x, r.y + r.h * 52 / 100, w, r.h * 36 / 100), self.d(11.0), Text, mix(b.1, pal().page, k), Left);
    }

    fn draw_players(&mut self, a: Rect) {
        let (bar, h, m) = (self.d(38.0), self.d(44.0), self.d(M));
        let rows: Vec<_> = self.shown_people().into_iter().cloned().collect();
        let foot = if rows.is_empty() { 0 } else { self.d(44.0) };
        let list = rect(a.x, a.y + bar, a.w, a.h - bar - foot);
        self.cv.clip(list);
        if rows.is_empty() {
            let t = if self.filter.is_empty() { "Players you meet show up here." } else { "Nobody matches your search." };
            self.wrap(t, rect(m, list.y + self.d(16.0), list.w - 2 * m, list.h), 14.0, pal().dim);
        }
        for (i, r, k) in self.list(list, rows.len(), h) {
            let p = &rows[i].1;
            let last = p.met.first();
            let icon = last.and_then(|m| m.agent.as_deref()).and_then(|a| self.agent_icon(a));
            let f = self.d(30.0);
            self.face(icon.as_ref(), rect(m, r.y + (h - f) / 2, f, f));
            let x = m + f + self.d(12.0);
            let mut e = r.right() - m;
            if let Some(t) = mark(&p.tag) {
                let (w, th) = (self.cv.width(&t.label, self.d(11.0), Text) + self.d(10.0), self.d(18.0));
                e -= w;
                let c = if t.loud { pal().text } else { pal().blue };
                let tr = rect(e, r.y + (h - th) / 2, w, th);
                if t.loud {
                    self.cv.fill(tr, mix(c, pal().page, k));
                }
                self.cv.text(&t.label, tr, self.d(11.0), Text, if t.loud { mix(pal().page, c, k) } else { mix(c, pal().page, k) }, Center);
                e -= self.d(12.0);
            }
            let name = p.name.as_deref().map_or("Hidden name", short_name);
            let (under, c) = if !p.note.is_empty() {
                (format!("note: {}", p.note), pal().text)
            } else if let Some(m) = last {
                (format!("met {}, last {} {}", times(p.met.len()), when(m.t), if m.same { "with you" } else { "against you" }), pal().dim)
            } else {
                (String::new(), pal().dim)
            };
            self.lines(x, r, e - x, (name, pal().text), (&under, c), k);
        }
        self.cv.clip(a);
        if foot > 0 {
            self.button_bar(rect(a.x, a.bottom() - foot, a.w, foot), &[
                ("note", pal().blue, false, Act::Note, "Write something about them (N)"),
                ("good", pal().text, false, Act::Tag("good"), "Mark them as a good player (T)"),
                ("wintrader/avoid", pal().text, false, Act::Tag("avoid"), "Warn me next time I'm with them (T)"),
                ("clear", pal().dim, false, Act::Clear, "Remove the note and mark (Del)"),
            ]);
        }
        let r = rect(a.x, a.y, a.w, bar);
        let hot = self.anim.glide_if("search", self.hot(r), 20.0);
        let (t, c) = if self.filter.is_empty() { ("/ search by name or note".to_string(), pal().dim) } else { (format!("/ {}", self.filter), pal().blue) };
        self.cv.text(&t, rect(m, r.y, r.w - 2 * m, bar), self.d(13.0), Text, mix(c, pal().text, hot), Left);
        self.hit(r, Act::Search, "");
    }

    fn draw_saves(&mut self, a: Rect) {
        let (h, m) = (self.d(48.0), self.d(M));
        let Some(l) = self.saves.clone() else { return self.waiting(rect(m, a.y, a.w, self.d(60.0)), 0) };
        let rows: Vec<_> = self.save_rows().into_iter().cloned().collect();
        let sel = self.sel[self.ti()].min(rows.len());
        let mut a = a;
        if self.view.game_open {
            let b = self.d(32.0);
            self.cv.text("Close VALORANT before loading a save.", rect(m, a.y, a.w - 2 * m, b), self.d(13.0), Text, pal().text, Left);
            a = rect(a.x, a.y + b, a.w, a.h - b);
        }
        let mut bar = vec![];
        if sel > 0 {
            bar.push(("load", pal().blue, false, Act::Open, "Put these settings on your account (Enter)"));
            bar.push(("delete", pal().text, false, Act::Delete, "Del"));
            if let Some(x) = rows.get(sel - 1).filter(|x| !x.auto) {
                let on = self.default_save(x);
                let tip = if on { "Stop loading it by itself (D)" } else { "Load it by itself when you sign in to an account that never opened VALORANT (D)" };
                bar.push((if on { "default: on" } else { "make default" }, if on { pal().blue } else { pal().text }, on, Act::Default, tip));
            }
        }
        if l.can_undo {
            bar.push(("undo load", pal().text, false, Act::Undo, "Put your settings back how they were before the last load (U)"));
        }
        let foot = if bar.is_empty() { 0 } else { self.d(44.0) };
        let list = rect(a.x, a.y, a.w, a.h - foot);
        self.cv.clip(list);
        for (i, r, k) in self.list(list, rows.len() + 1, h) {
            let w = r.w - 2 * m;
            let Some(s) = i.checked_sub(1).map(|i| &rows[i]) else {
                self.cv.text("+ save my settings now", rect(m, r.y, w, h), self.d(14.0), Text, mix(pal().blue, pal().page, k), Left);
                continue;
            };
            let date = chrono::NaiveDateTime::parse_from_str(&s.created, "%Y-%m-%dT%H:%M:%S").map(|d| d.format("%b %d, %H:%M").to_string());
            let mut under = date.unwrap_or_default();
            if s.auto {
                under += ", automatic backup";
            }
            if s.video {
                under += ", with video";
            }
            if s.puuid != l.puuid {
                under += &format!(", from {}", s.account);
            }
            if self.default_save(s) {
                under += ", loads by itself on new accounts";
            }
            self.lines(m, r, w, (s.title(), if s.auto { pal().dim } else { pal().text }), (&under, pal().dim), k);
        }
        self.cv.clip(a);
        if foot > 0 {
            self.button_bar(rect(a.x, a.bottom() - foot, a.w, foot), &bar);
        }
    }

    fn draw_options(&mut self, a: Rect) {
        let (h, m, size) = (self.d(48.0), self.d(M), self.d(14.0));
        for (i, r, k) in self.list(a, OPTIONS.len(), h) {
            let o = &OPTIONS[i];
            let (t, c) = match o.name {
                _ if !o.flag.is_empty() => if self.flag(o.flag) { ("on".into(), pal().blue) } else { ("off".into(), pal().dim) },
                "Hotkey" if self.hotkey.failed.load(Ordering::SeqCst) => (format!("{} is taken", self.hotkey_label()), pal().text),
                "Hotkey" => (self.hotkey_label().to_string(), pal().text),
                "Look" => (pal().name.to_lowercase(), pal().blue),
                "Appear offline" => match if self.demo.is_some() { State::Off } else { deceive::state() } {
                    State::Off => ("off".into(), pal().dim),
                    State::Starting => ("starting".into(), pal().text),
                    State::Offline => ("on".into(), pal().blue),
                    State::Online => ("showing online".into(), pal().text),
                },
                _ => (String::new(), pal().dim),
            };
            let w = self.cv.width(&t, size, Bold);
            let e = r.right() - m - w;
            self.cv.text(&t, rect(e, r.y, w + 2, h), size, Bold, mix(c, pal().page, k), Left);
            let about = if o.name == "Look" { pal().about } else { o.about };
            self.lines(m, r, e - m - self.d(8.0), (&o.name.to_lowercase(), pal().text), (&about.to_lowercase(), pal().dim), k);
        }
        let y = a.y + OPTIONS.len() as i32 * h + self.d(16.0) - self.scroll[self.ti()];
        let about = if updater::from_checkout() { "built from source: update with git pull" } else { "updates itself every time it starts" };
        self.small(m, y, a.w - 2 * m, &format!("valset v{VERSION}, {about}"), pal().dark);
    }

    // ---- questions

    fn draw_dialog(&mut self, w: i32, h: i32) {
        // the window behind it dims and comes back
        let dim = self.anim.glide_if("dim", self.dialog.is_some(), 20.0);
        self.cv.tint(rect(0, 0, w, h), pal().page, 0.75 * dim);
        if self.dialog.is_none() {
            return;
        }
        self.hit(rect(0, 0, w, h), Act::None, "");
        let (pad, line) = (self.d(20.0), self.d(28.0));
        let load = matches!(self.dialog, Some(Dialog::Load { .. }));
        let cw = (w - self.d(16.0)).min(self.d(480.0));
        let bh = self.d(26.0);
        let ch = pad * 2 + line * 2 + self.d(12.0) + bh + if load { line * 6 + self.d(8.0) } else { 0 };
        let r = rect((w - cw) / 2, (h - ch) / 2, cw, ch);
        self.cv.fill(r, pal().page);
        self.cv.outline(r, self.d(1.0).max(1), pal().blue);
        let (x0, iw) = (r.x + pad, cw - 2 * pad);
        let mut y = r.y + pad - self.d(4.0);

        // take what's needed out first: drawing needs the rest of `self`
        let mut parts = vec![];
        let mut typing = None;
        let (title, second, col) = match self.dialog.as_ref().unwrap() {
            Dialog::Confirm { title, detail, .. } => (title.clone(), detail.clone(), pal().dim),
            Dialog::Input { title, hint, buf, .. } => {
                typing = Some(buf.is_empty());
                (title.clone(), if buf.is_empty() { hint.clone() } else { buf.clone() }, if buf.is_empty() { pal().dark } else { pal().text })
            }
            Dialog::Load { title, diff, on, .. } => {
                let names = ["sensitivity", "crosshair", "keybinds", "audio", "general", "video"];
                let changes = |i: usize| diff.as_ref()?.as_ref().ok()?.parts.get(i).map(|x| x.1);
                parts.extend((0..6).map(|i| (names[i], on[i], changes(i))));
                let any = (0..6).any(|i| changes(i).flatten().unwrap_or(0) > 0);
                match diff {
                    None => (title.clone(), "checking what would change...".into(), pal().dim),
                    Some(Err(e)) => (title.clone(), format!("couldn't compare: {}", e.msg), pal().text),
                    Some(Ok(d)) if d.fresh => (title.clone(), "this account's first settings: nothing to undo to".into(), pal().dim),
                    Some(Ok(_)) if any => (title.clone(), "backed up first, so you can undo".into(), pal().dim),
                    Some(Ok(_)) => (title.clone(), "same as your settings now".into(), pal().blue),
                }
            }
        };
        self.cv.text(&title, rect(x0, y, iw, line), self.d(16.0), Bold, pal().text, Left);
        y += line;
        let size = self.d(13.0);
        if let Some(empty) = typing {
            // while typing, keep the end of a long line in view
            let mut shown = second.as_str();
            while self.cv.width(shown, size, Text) > iw - self.d(28.0) && shown.chars().count() > 1 {
                shown = &shown[shown.chars().next().map_or(0, char::len_utf8)..];
            }
            let x = self.put(x0, y, line, "> ", 13.0, Text, pal().blue);
            let cursor = rect(x + if empty { 0 } else { self.cv.width(shown, size, Text) }, y + self.d(6.0), self.d(8.0), line - self.d(12.0));
            self.cv.fill(cursor, pal().blue);
            self.cv.text(shown, rect(if empty { cursor.right() + self.d(6.0) } else { x }, y, iw, line), size, Text, col, Left);
            self.cv.fill(rect(x0, y + line, iw, 1), pal().edge);
        } else {
            self.cv.text(&second, rect(x0, y, iw, line), size, Text, col, Left);
        }
        y += line + self.d(4.0);
        for (i, (name, on, n)) in parts.into_iter().enumerate() {
            let pr = rect(x0 - self.d(8.0), y + i as i32 * line, iw + self.d(16.0), line);
            let hot = self.anim.glide_if(("parth", i), self.hot(pr), 24.0);
            self.cv.tint(pr, pal().text, 0.06 * hot);
            let t = format!("[{}] {name}", if on { "x" } else { " " });
            self.cv.text(&t, rect(x0, pr.y, iw, line), size, Text, if on { pal().text } else { pal().dark }, Left);
            let (t, c) = match n {
                Some(Some(0)) => ("same".to_string(), pal().dark),
                Some(Some(1)) => ("1 change".to_string(), pal().blue),
                Some(Some(n)) => (format!("{n} changes"), pal().blue),
                Some(None) => ("not saved".into(), pal().dark),
                None => (String::new(), pal().dark),
            };
            self.cv.text(&t, rect(x0, pr.y, iw, line), size, Text, c, Right);
            self.hit(pr, Act::Part(i), if on { "Click to leave this out" } else { "Click to load this too" });
        }
        let (yes, danger) = match self.dialog.as_ref().unwrap() {
            Dialog::Confirm { act: Act::Dodge, .. } => ("dodge (y)", true),
            Dialog::Confirm { act: Act::Delete, .. } => ("delete (y)", true),
            Dialog::Confirm { act: Act::Undo, .. } => ("undo", false),
            Dialog::Confirm { act: Act::Clear, .. } => ("clear", false),
            Dialog::Confirm { act: Act::Quit, .. } => ("quit", false),
            Dialog::Confirm { act: Act::Hide, .. } => ("restart it", false),
            Dialog::Confirm { .. } => ("yes", false),
            Dialog::Input { then: Then::Search, .. } => ("search", false),
            Dialog::Input { .. } => ("save", false),
            Dialog::Load { .. } => ("load", false),
        };
        let c = if danger { pal().text } else { pal().blue };
        self.buttons(x0 + self.d(8.0), r.bottom() - pad - bh + self.d(4.0), &[(yes, c, true, Act::Yes, ""), ("cancel", pal().text, false, Act::No, "")]);
    }

    // ---- start-up

    /// The logo's squares drop in one by one, the blue one lands last, and the name types itself.
    fn draw_splash(&mut self, w: i32, h: i32, t: f32) {
        let span = |a: f32, b: f32| ease_out((t - a) / (b - a));
        let s = self.d(18.0).max(1);
        let size = 44.0;
        let word = "valset";
        let tw = self.cv.width(word, self.d(size), Text);
        let gap = self.d(30.0);
        let (x, y) = ((w - 5 * s - gap - tw) / 2, (h - 5 * s) / 2);
        for (i, (cx, cy)) in LOGO.into_iter().enumerate() {
            let last = i + 1 == LOGO.len();
            let at = if last { 0.42 } else { i as f32 * 0.04 };
            let p = span(at, at + 0.3);
            if p > 0.0 {
                let drop = lerp(-3.0 * s as f32, 0.0, p) as i32;
                self.cv.fill(rect(x + cx * s, y + cy * s + drop, s, s), mix(pal().page, if last { pal().blue } else { pal().text }, p));
            }
        }
        let n = (((t - 0.5) / 0.06).max(0.0) as usize).min(word.len());
        let e = self.put(x + 5 * s + gap, y, 5 * s, &word[..n], size, Text, pal().text);
        if t > 0.4 {
            self.cv.fill(rect(e + self.d(4.0), y + s, self.d(4.0), 3 * s), pal().blue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{isolate, Demo};
    use crate::live::Live;
    use std::sync::Arc;
    use std::time::Duration;

    /// Draws every screen at every scaling on the simulated match, moving the mouse over all of it.
    /// Set VALSET_SHOTS to a folder to look at the pictures.
    #[test]
    fn every_screen_draws_at_every_size() {
        isolate();
        let demo = Arc::new(Demo::new());
        let mut ui = Ui::new(Live::start(demo.clone()), Some(demo.clone()), 1.0);
        ui.splash = None;
        ui.anim.fake = Some(now()); // time is stepped by hand, so nothing has to be waited for
        let shots = std::env::var_os("VALSET_SHOTS").map(std::path::PathBuf::from);
        let shot = |ui: &Ui, name: &str| {
            if let Some(d) = &shots {
                ui.cv.save_png(&d.join(format!("{name}.png")));
            }
        };
        let draw = |ui: &mut Ui, u: f32| {
            ui.u = u;
            ui.draw((W as f32 * u) as i32, (H as f32 * u) as i32);
        };
        // long enough for everything to arrive and stop moving
        let step = |ui: &mut Ui, u: f32| {
            for _ in 0..60 {
                ui.img.collect();
                ui.anim.fake = ui.anim.fake.map(|t| t + 0.05);
                draw(ui, u);
                std::thread::sleep(Duration::from_millis(if shots.is_some() { 5 } else { 0 }));
            }
            ui.toast = None;
            draw(ui, u);
        };
        let sweep = |ui: &mut Ui, u: f32| {
            draw(ui, u);
            for y in (0..(H as f32 * u) as i32).step_by(37) {
                for x in (0..(W as f32 * u) as i32).step_by(89) {
                    if ui.mouse_move(x, y) {
                        draw(ui, u);
                    }
                }
            }
            ui.mouse_move(-1, -1);
        };
        let full = |ui: &Ui| ui.view.board.as_ref().is_some_and(|b| b.teams.len() == 2 && b.teams.iter().flat_map(|t| &t.players).all(|p| !p.loading && !p.stats_loading));
        let until = std::time::Instant::now() + Duration::from_secs(25);
        let mut skip = 0;
        let mut selecting = false;
        while !full(&ui) {
            assert!(std::time::Instant::now() < until, "the simulated match never filled in");
            ui.on_wake();
            let phase = ui.view.board.as_ref().map(|b| b.phase);
            if phase == Some(Phase::Select) && !selecting && !ui.view.board.as_ref().unwrap().teams[0].players.iter().any(|p| p.loading) {
                selecting = true;
                step(&mut ui, 1.0);
                shot(&ui, "select");
            }
            if skip % 60 == 0 && phase != Some(Phase::Game) {
                demo.skip();
            }
            skip += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
        // the simulated match has both kinds on both sides
        let board = ui.view.board.clone().unwrap();
        let marks: Vec<Vec<_>> = board.teams.iter().map(|t| t.players.iter().filter_map(|p| p.brink).collect()).collect();
        assert!(marks.iter().all(|m| m.contains(&Brink::Up) && m.contains(&Brink::Down)), "{marks:?}");

        let scales = [0.5, 1.0, 1.25, 1.5, 2.0];
        for skins in [false, true] {
            ui.prefs["show_skins"] = skins.into();
            for u in scales {
                sweep(&mut ui, u);
            }
        }
        step(&mut ui, 1.0);
        shot(&ui, "board");
        step(&mut ui, 2.0);
        shot(&ui, "board_2x");
        if shots.is_some() {
            for (i, p) in board.teams.iter().flat_map(|t| &t.players).enumerate() {
                ui.pick = Some(p.puuid.clone());
                step(&mut ui, 1.0);
                shot(&ui, &format!("who_{i}"));
            }
            ui.pick = None;
            let n = std::time::Instant::now();
            for _ in 0..60 {
                ui.anim.fake = ui.anim.fake.map(|t| t + 0.016);
                draw(&mut ui, 2.0);
            }
            println!("frame at 200%: {:.2} ms", n.elapsed().as_secs_f64() * 1000.0 / 60.0);
        }
        // nothing may be drawn outside its own column: the widest of everything at once
        let mut wide = (*board).clone();
        for p in wide.teams.iter_mut().flat_map(|t| &mut t.players) {
            p.name = "WWWWWWWWWWWWWWWW#WWWWW".into();
            p.rank = Some(Rank { tier: 23, name: "Ascendant 3".into(), rr: 99, icon: None });
            (p.brink, p.kd, p.hs, p.wr) = (Some(Brink::Up), Some(3.14), Some(100), Some(100));
        }
        ui.view.board = Some(Arc::new(wide));
        step(&mut ui, 1.0);
        shot(&ui, "board_widest");
        for (name, c, size, face) in [("WWWWWWWWWWWWWWWW", NAME, 13.0, Bold), ("Ascendant 3", RANK, 13.0, Text), ("3.14", NUMS[0], 13.0, Bold), ("Platinum 3", (0.0, RR.0 - RANK.0), 13.0, Text), ("100", NUMS[1], 13.0, Text), ("WIN TRADER?", (0.0, TAGS.1 - 10.0), 11.0, Text)] {
            assert!(ui.cv.width(name, size as i32, face) <= c.1 as i32, "{name} is wider than its column");
        }
        ui.view.board = Some(board.clone());
        // a window that isn't the right size (minimised, or for a moment while it opens)
        for (w, h) in [(1, 1), (120, 60), (300, 900), (1900, 200)] {
            ui.draw(w, h);
        }

        ui.mouse_move(340, 110);
        step(&mut ui, 1.0);
        assert!(ui.hover.is_some());
        shot(&ui, "tip");
        ui.mouse_move(-1, -1);
        ui.say(Kind::Avoid, "Sl0wHands is on your team (throws when losing)");
        for _ in 0..12 {
            ui.anim.fake = ui.anim.fake.map(|t| t + 0.05);
            draw(&mut ui, 1.0);
        }
        shot(&ui, "toast");
        ui.toast = None;
        ui.view.armed_until = now() + 2.0;
        draw(&mut ui, 1.0);
        shot(&ui, "armed");
        ui.view.armed_until = 0.0;

        let parts = crate::saves::Diff { parts: vec![("sens", Some(0)), ("crosshair", Some(3)), ("keybinds", Some(12)), ("audio", Some(0)), ("general", Some(1)), ("video", None)], fresh: false };
        let load = |diff| Dialog::Load { id: "x".into(), title: "Load \"main\" onto You?".into(), diff, on: [false, true, true, false, true, false], touched: false };
        for t in TABS {
            ui.tab = t;
            for u in scales {
                for d in [None, Some(load(None)), Some(load(Some(Ok(parts.clone())))), Some(load(Some(err("no"))))] {
                    ui.dialog = d;
                    draw(&mut ui, u);
                }
            }
            ui.dialog = None;
            sweep(&mut ui, 1.0);
        }
        ui.tab = Tab::Saves;
        ui.dialog = Some(load(Some(Ok(parts.clone()))));
        step(&mut ui, 1.0);
        shot(&ui, "load");
        ui.dialog = Some(Dialog::Input { title: "Note on mochi".into(), hint: String::new(), buf: "great comms".into(), then: Then::Search });
        step(&mut ui, 1.0);
        shot(&ui, "input");
        ui.dialog = None;
        let save = |label: &str, puuid: &str, account: &str, auto| crate::saves::Snap {
            path: Default::default(), id: label.into(), label: label.into(), puuid: puuid.into(), account: account.into(),
            created: "2026-12-20T18:30:00".into(), auto, video: !auto,
        };
        let saves = vec![save("main", "a", "You#one", false), save("low sens", "b", "Alt#two", false), save("Before your last load", "a", "You#one", true)];
        // your own games: from the file on disk, however little there is to say
        assert!(ui.view.mine.as_ref().is_some_and(|m| m.w + m.l > 50 && m.road.is_some() && m.mates.iter().any(|b| b.name == "Kiwi")));
        ui.go(Tab::You);
        step(&mut ui, 1.0);
        shot(&ui, "you");
        let mine = ui.view.mine.clone();
        let rank = |tier| Some(Rank { tier, name: tier_name(tier), rr: 40, icon: None });
        for (i, m) in [None, Some(Mine::default()), Some(Mine { w: 3, rank: rank(13), hours_say: "not enough games yet".into(), ..Default::default() }), Some(Mine { rank: rank(25), road: None, ..(**mine.as_ref().unwrap()).clone() })].into_iter().enumerate() {
            ui.view.mine = m.map(Arc::new);
            for u in scales {
                draw(&mut ui, u);
            }
            step(&mut ui, 1.0);
            shot(&ui, &format!("you_{i}"));
        }
        ui.view.mine = mine;
        for (t, n) in [(Tab::Players, "players"), (Tab::Saves, "saves"), (Tab::Options, "options")] {
            ui.go(t);
            for _ in 0..20 {
                ui.on_wake();
                std::thread::sleep(Duration::from_millis(5));
            }
            if t == Tab::Saves {
                ui.saves = Some(crate::saves::Listing { account: Some("You#one".into()), puuid: "a".into(), saves: saves.clone(), can_undo: true });
                ui.sel[ui.ti()] = 1;
                step(&mut ui, 1.0);
                shot(&ui, "saves_no_default");
                ui.prefs["default_save"] = serde_json::json!({"puuid": "b", "label": "low sens"});
                ui.sel[ui.ti()] = 2;
            }
            step(&mut ui, 1.0);
            shot(&ui, n);
        }
        // agent select: which agent to pick, where the enemy team will be
        let mut select = (*board).clone();
        select.phase = Phase::Select;
        select.teams.truncate(1);
        select.teams[0].players.iter_mut().filter(|p| p.me).for_each(|p| p.agent = Some("Jett".into()));
        ui.go(Tab::Live);
        ui.view.board = Some(Arc::new(select));
        for u in scales {
            sweep(&mut ui, u);
        }
        step(&mut ui, 1.0);
        shot(&ui, "select_agents");
        // three games first, the rest of the ten a little later
        assert!(board.teams.iter().flat_map(|t| &t.players).any(|p| p.recent.len() == FORM));
        let until = std::time::Instant::now() + Duration::from_secs(25);
        let id = loop {
            assert!(std::time::Instant::now() < until, "nobody's last ten games arrived");
            ui.on_wake();
            let b = ui.view.board.as_ref().map(|b| b.teams.iter().flat_map(|t| &t.players));
            if let Some(p) = b.and_then(|mut v| v.find(|p| p.recent.len() == RECENT)) {
                break p.puuid.clone();
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        ui.pick = Some(id);
        step(&mut ui, 1.0);
        shot(&ui, "last_ten");
        ui.pick = None;
        // then the whole act
        let until = std::time::Instant::now() + Duration::from_secs(45);
        while !ui.view.board.as_ref().is_some_and(|b| b.teams.iter().flat_map(|t| &t.players).any(|p| p.act.is_some_and(|a| a.done && a.games == 34))) {
            assert!(std::time::Instant::now() < until, "nobody's act was added up");
            std::thread::sleep(Duration::from_millis(50));
            ui.on_wake();
        }
        // the menus come round again after the match
        ui.go(Tab::Live);
        ui.view.board = None;
        step(&mut ui, 1.0);
        shot(&ui, "menu");
        (ui.view.connected, ui.view.message) = (Some(false), "Riot Client isn't running. Open it and log in.".into());
        ui.view.game_open = false; // so it offers to open the client
        for u in scales {
            draw(&mut ui, u);
        }
        step(&mut ui, 1.0);
        shot(&ui, "offline");
        // the first simulated match ranks you up
        let until = std::time::Instant::now() + Duration::from_secs(25);
        demo.skip();
        while ui.view.session.as_ref().is_none_or(|s| s.rank_up().is_none()) {
            assert!(std::time::Instant::now() < until, "the rank up never showed");
            ui.on_wake();
            std::thread::sleep(Duration::from_millis(50));
        }
        ui.view.board = None;
        ui.toast = None;
        for u in scales {
            draw(&mut ui, u);
        }
        ui.go(Tab::Options);
        draw(&mut ui, 1.0);
        ui.go(Tab::Live);
        for i in 0..40 {
            ui.img.collect();
            ui.anim.fake = ui.anim.fake.map(|t| t + 0.05);
            draw(&mut ui, 1.0);
            if [2, 18, 22, 39].contains(&i) {
                shot(&ui, &format!("rankup_{i:02}"));
            }
        }
        // the whole start-up
        for u in scales {
            let t0 = ui.anim.fake.unwrap();
            ui.splash = Some(t0);
            for i in 0..=16 {
                ui.anim.fake = Some(t0 + i as f64 * 0.1);
                draw(&mut ui, u);
                if u == 1.0 {
                    shot(&ui, &format!("splash_{i:02}"));
                }
            }
            assert!(ui.splash.is_none());
        }
        ui.hotkey.stop();
    }
}
