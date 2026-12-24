//! Drawing the screens. Plain words and numbers, real pictures, and everything moves: things slide
//! and fade in when they show up, numbers count up, and whatever changes glides to its new place.
use crate::anim::{ease_in_out, ease_out, ease_pop, lerp};
use crate::gfx::{Align::*, Face::*, *};
use crate::images::Fit;
use crate::live::{short_name, Kind, ARM_SECONDS};
use crate::riot::Phase;
use crate::tracker::*;
use crate::ui::*;
use crate::updater;
use crate::util::*;
use std::f32::consts::TAU;
use std::sync::atomic::Ordering;

const ALLY: Col = 0x35efb0;
const ENEMY: Col = 0xff7085;
const RANKS: [Col; 9] = [0x9aa4ad, 0xc08a56, 0xc9d4dc, 0xf0c24f, 0x4fe3e0, 0xc792f5, 0x3fd68b, 0xff6b86, 0xffe27a];
/// How long the start-up animation plays before the window opens up behind it, and that part.
const SPLASH: f32 = 1.55;
const SPLASH_OUT: f32 = 0.65;

fn rank_col(t: i64) -> Col {
    if t < 3 { MUTED } else { RANKS[((t - 3) / 3).min(8) as usize] }
}
fn good_bad(v: f64, good: f64, bad: f64) -> Col {
    if v >= good { GOOD } else if v < bad { BAD } else { TEXT }
}
fn result_col(g: &Game) -> Col {
    if !g.counts() { MUTED } else if g.won { GOOD } else { BAD }
}
fn result_word(g: &Game) -> &'static str {
    if !g.counts() { "Draw" } else if g.won { "Won" } else { "Lost" }
}
fn rank_text(k: &Rank) -> String {
    if k.tier > 2 { format!("{} · {} RR", k.name, k.rr) } else { k.name.clone() }
}
fn times(n: usize) -> String {
    match n { 1 => "once".into(), 2 => "twice".into(), n => format!("{n} times") }
}
/// An agent's full-size artwork sits next to its icon.
fn artwork(icon: Option<&String>) -> Option<String> {
    icon.map(|i| i.replace("displayicon.png", "fullportrait.png"))
}

/// Scenery of a map instead of the narrow strip from the game's menus.
fn scenery(icon: Option<&String>) -> Option<String> {
    icon.map(|i| i.replace("listviewicon.png", "splash.png"))
}

struct Stat {
    name: &'static str,
    value: Option<f64>,
    percent: bool,
    col: Col, // green is good, red is bad
}
impl Stat {
    /// `f` (0..1) of the number: it counts up when it appears.
    fn show(&self, f: f32) -> String {
        match self.value {
            None => "-".into(),
            Some(v) if self.percent => format!("{:.0}%", v * f as f64),
            Some(v) => format!("{:.2}", v * f as f64),
        }
    }
}
fn stats(p: &Player) -> [Stat; 3] {
    let (hs, wr) = (p.hs.map(|x| x as f64), p.wr.map(|x| x as f64));
    let known = wr.filter(|_| p.games >= 5).unwrap_or(50.0);
    [
        Stat { name: "K/D", value: p.kd, percent: false, col: good_bad(p.kd.unwrap_or(1.0), 1.2, 0.9) },
        Stat { name: "Headshots", value: hs, percent: true, col: good_bad(hs.unwrap_or(20.0), 28.0, 15.0) },
        Stat { name: "Win rate", value: wr, percent: true, col: good_bad(known, 55.0, 45.0) },
    ]
}

/// A word or two about a player, with the longer story on hover.
struct Tag {
    label: String,
    col: Col,
    tip: String,
    big: bool, // worth showing even in the smallest window
}
impl Tag {
    fn new(label: impl Into<String>, col: Col, tip: impl Into<String>) -> Tag {
        Tag { label: label.into(), col, tip: tip.into(), big: false }
    }
}
/// Most important first: only as many as fit are shown.
fn tags(p: &Player) -> Vec<Tag> {
    let mut v = vec![];
    let big = |t: Tag| Tag { big: true, ..t };
    match p.memo.tag.as_str() {
        "avoid" => v.push(big(Tag::new("AVOID", ACCENT, "You marked them WinTrader/avoid"))),
        "good" => v.push(big(Tag::new("GOOD", GOOD, "You marked them good"))),
        _ => {}
    }
    for f in &p.flags {
        match f {
            Flag::Trader { worst, games } => {
                let tip = format!("Might be losing on purpose: died up to {worst} more than they killed, in {games} losses");
                v.push(big(Tag::new("WIN TRADER?", TRADE, tip)))
            }
            Flag::Smurf => v.push(big(Tag::new("SMURF?", SMURF, "Plays very well for a new account"))),
            _ => {}
        }
    }
    if p.me {
        v.push(Tag::new("YOU", GOOD, "This is you"));
    }
    if let Some((n, size)) = p.party {
        let label = match size { 2 => "DUO".into(), 3 => "TRIO".into(), n => format!("{n}-STACK") };
        v.push(Tag::new(label, PARTY[n % PARTY.len()], "Queued together with the players who have the same colour"));
    }
    if !p.memo.note.is_empty() {
        let short: String = p.memo.note.chars().take(18).collect();
        let dots = if short.len() < p.memo.note.len() { "..." } else { "" };
        v.push(Tag::new(format!("\u{201c}{short}{dots}\u{201d}"), WARN, format!("Your note: {}", p.memo.note)));
    }
    if p.memo.met > 0 {
        v.push(Tag::new("MET BEFORE", INFO, format!("You met them {}", times(p.memo.met))));
    }
    for f in &p.flags {
        match f {
            Flag::Hot(n) => v.push(Tag::new(format!("WON LAST {n}"), GOOD, "On a winning streak")),
            Flag::Cold(n) => v.push(Tag::new(format!("LOST LAST {n}"), BAD, "On a losing streak")),
            Flag::Main { agent, .. } => v.push(Tag::new(format!("MAINS {}", agent.to_uppercase()), MUTED, format!("Usually plays {agent}, not this agent"))),
            _ => {}
        }
    }
    v
}

/// Where everything on a row goes; the headings use the same places.
#[derive(Default, Clone, Copy)]
struct Cols {
    two: bool, // rows are tall enough for labels under the name
    face: i32,
    name: i32,  // where the name starts
    name_w: i32,
    rank: i32,
    rank_w: i32,
    rank_text: bool,
    gun: i32, // one-line rows show a label or a gun here
    gun_w: i32,
    num: i32,
    num_w: i32,
    nums: i32,
    form: i32,
    form_w: i32,
}

impl Ui {
    fn d(&self, n: f32) -> i32 {
        (n * self.u).round() as i32
    }
    fn hit(&mut self, r: Rect, act: Act, tip: impl Into<String>) {
        self.hits.push(Hit { r, act, tip: tip.into() });
    }
    fn hot(&self, r: Rect) -> bool {
        r.has(self.mouse.0, self.mouse.1)
    }
    /// A picture centred in the box. False while there isn't one. It fades in once it's loaded.
    fn pic(&mut self, url: Option<&String>, r: Rect, fit: Fit, alpha: f32) -> bool {
        let Some(p) = url.and_then(|u| self.img.get(u, r.w, r.h, fit)) else { return false };
        let a = self.anim.enter(("pic", url, r.w, r.h), 0.0, 0.2);
        self.cv.pic(&p, r.x + (r.w - p.w) / 2, r.y + (r.h - p.h) / 2, alpha * a);
        true
    }
    /// Like `pic`, but lifts a little under the mouse, with a streak of light over it.
    fn shiny(&mut self, key: (&str, &str), url: Option<&String>, r: Rect, hover: Rect, first: f32) {
        let Some(p) = url.and_then(|u| self.img.get(u, r.w, r.h, Fit::Contain)) else { return };
        let hot = self.hot(hover);
        let up = self.anim.glide_if(("up", key), hot, 16.0);
        let a = self.anim.enter(("pic", url, r.w, r.h), 0.0, 0.2);
        let (cx, cy) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
        self.cv.sprite(&p, cx, cy, (1.0 + 0.07 * up) * lerp(0.9, 1.0, ease_out(a)), a);
        let at = if hot { self.anim.enter(("glint", key), 0.0, 0.6) } else if first > 0.0 { self.anim.enter(("glint1", key), first, 0.8) } else { 0.0 };
        self.cv.glint(&p, r.x + (r.w - p.w) / 2, r.y + (r.h - p.h) / 2, at, 0.75);
    }
    fn face(&mut self, url: Option<&String>, r: Rect) {
        self.cv.fill(r, self.theme().chip);
        if !self.pic(url, r, Fit::Cover, 1.0) {
            let c = self.theme().dim;
            self.cv.text("\u{E77B}", r, r.h / 2, Icon, c, Center);
        }
    }

    /// A button that says what it does. `full` buttons are filled with their colour.
    fn button(&mut self, r: Rect, icon: &str, label: &str, c: Col, full: bool, act: Act, tip: &str) {
        let key = ("button", label, r.w);
        let hover = self.anim.glide_if((key, 0), self.hot(r), 20.0);
        let fill = self.anim.glide_if((key, 1), full, 16.0);
        let base = mix(self.theme().panel, c, 0.12 + 0.14 * hover);
        let bg = mix(base, mix(c, 0xffffff, 0.2 * hover), fill);
        let rad = self.d(6.0);
        self.cv.round(r, rad, bg, 1.0);
        self.cv.ring_box(r, rad, self.u.max(1.0), c, lerp(0.35, 0.9, hover));
        let size = self.d(13.0).min(r.h * 7 / 10);
        let fg = mix(c, INK, fill);
        let w = self.cv.width(label, size, Bold);
        let iw = if icon.is_empty() || w + size * 2 > r.w { 0 } else { size * 3 / 2 };
        let x = r.x + (r.w - w - iw) / 2;
        if iw > 0 {
            self.cv.text(icon, rect(x, r.y, size, r.h), size, Icon, fg, Left);
        }
        self.cv.text(label, rect((x + iw).max(r.x + 2), r.y, r.w, r.h), size, Bold, fg, Left);
        self.hit(r, act, tip);
    }
    fn button_w(&self, label: &str) -> i32 {
        self.cv.width(label, self.d(13.0), Bold) + self.d(22.0)
    }
    /// A row of buttons along the bottom of a list, equally wide if every label fits; it slides up.
    fn button_bar(&mut self, area: Rect, all: &[(&str, &str, Col, Act, &str)]) {
        let e = ease_out(self.anim.enter(("bar", self.tab as u8, all.len()), 0.1, 0.35));
        let area = rect(area.x, area.y + ((1.0 - e) * area.h as f32) as i32, area.w, area.h);
        let (gap, th) = (self.d(8.0), self.theme());
        self.cv.fill(area, th.panel);
        self.cv.fill(rect(area.x, area.y, area.w, 1), th.line);
        let n = all.len().max(1) as i32;
        let room = area.w - gap * (n + 1);
        let mut ws: Vec<i32> = all.iter().map(|b| self.button_w(b.1)).collect();
        if ws.iter().any(|w| *w > room / n) {
            let extra = (room - ws.iter().sum::<i32>()) / n;
            ws.iter_mut().for_each(|w| *w += extra);
        } else {
            ws.fill((room / n).min(self.d(190.0)));
        }
        let mut x = area.x + (area.w - ws.iter().sum::<i32>() - gap * (n - 1)) / 2;
        for (i, (icon, label, c, act, tip)) in all.iter().enumerate() {
            let r = rect(x, area.y + gap, ws[i], area.h - 2 * gap);
            x += ws[i] + gap;
            self.button(r, icon, label, *c, false, act.clone(), tip);
        }
    }
    fn chip_w(&self, label: &str, h: i32) -> i32 {
        self.cv.width(label, h * 66 / 100, Bold) + h * 8 / 10
    }
    fn chip(&mut self, r: Rect, t: &Tag, act: Act) {
        let hover = self.hot(r) as i32 as f32 * 0.12;
        self.cv.round(r, r.h / 4, mix(self.theme().page, t.col, 0.24 + hover), 1.0);
        self.cv.ring_box(r, r.h / 4, 1.0, t.col, 0.45);
        self.cv.text(&t.label, r, r.h * 66 / 100, Bold, mix(t.col, 0xffffff, 0.15), Center);
        self.hit(r, act, t.tip.clone());
    }
    /// As many labels as fit, popping in one after another. Returns where the next would go.
    fn chips(&mut self, id: &str, list: &[Tag], x: i32, y: i32, room: i32, h: i32, delay: f32, act: &Act) -> i32 {
        let (mut at, bg) = (x, self.theme().page);
        for (i, t) in list.iter().enumerate() {
            let w = self.chip_w(&t.label, h);
            if at + w > x + room {
                continue; // a shorter one may still fit
            }
            let p = ease_out(self.anim.enter(("chip", id, &t.label), delay + i as f32 * 0.06, 0.3));
            let r = rect(at, y + ((1.0 - p) * h as f32 * 0.5) as i32, w, h);
            if p > 0.0 {
                self.chip(r, t, act.clone());
                self.cv.tint(r, bg, 1.0 - p);
            }
            at += w + self.d(5.0);
        }
        at
    }
    /// Text at x; returns where the next thing goes.
    fn put(&self, x: i32, y: i32, h: i32, t: &str, size: i32, c: Col) -> i32 {
        let w = self.cv.width(t, size, Bold);
        self.cv.text(t, rect(x, y, w + 2, h), size, Bold, c, Left);
        x + w + self.d(10.0)
    }
    /// A soft bar with light running through it, while something loads.
    fn waiting(&mut self, r: Rect, n: i32) {
        let (w, h) = ((r.w * 6 / 10).min(self.d(34.0)), self.d(8.0));
        let k = 0.5 + 0.5 * ((self.anim.wave(1.1) - n as f32 * 0.09) * TAU).sin();
        let c = mix(self.theme().chip, BLUE, 0.35 * k);
        self.cv.round(rect(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h), h / 2, c, 1.0);
    }
    /// A bar that fills up when it appears.
    fn bar(&mut self, key: &str, r: Rect, to: f32, c: Col) {
        self.cv.round(r, r.h / 2, self.theme().line, 1.0);
        let f = self.anim.glide_from(("fill", key), 0.0, to.clamp(0.0, 1.0), 7.0);
        let w = (r.w as f32 * f) as i32;
        if w > 0 {
            self.cv.round(rect(r.x, r.y, w.max(r.h), r.h), r.h / 2, c, 1.0);
            self.cv.glow((r.x + w) as f32 - r.h as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0, r.h as f32 * 2.2, c, 0.45);
        }
    }

    // ---- the frame around every screen

    pub fn draw(&mut self, w: i32, h: i32) {
        let on = self.flag("animations");
        self.anim.begin(on);
        // a question that was just answered sinks away: the canvas still has it
        if let (None, Some(r)) = (&self.dialog, self.sheet.take()) {
            if on && (w, h) == (self.cv.w, self.cv.h) {
                let (pic, x, y) = self.cv.grab(r);
                self.ghosts.push(Ghost { pic, x, y, drop: self.d(40.0), start: self.anim.t });
            }
        }
        // everything grows in a big window, in steps so pictures aren't redone for every pixel
        let big = (w as f32 / self.base / 1000.0).min(h as f32 / self.base / 625.0).clamp(1.0, 2.0);
        self.u = self.base * (big * 20.0).floor() / 20.0;
        self.cv.resize(w, h);
        self.cv.unclip();
        self.hits.clear();
        self.cv.fill(rect(0, 0, w, h), self.theme().page);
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
        let head = self.d(38.0);
        let body = rect(0, head, w, h - head);
        self.cv.clip(body);
        // a new tab slides in from the side it's on
        let p = ease_out(self.anim.enter(("tab", self.tab as u8), 0.0, 0.32));
        let slid = rect(body.x + (self.tab_dir * (1.0 - p) * self.d(44.0) as f32) as i32, body.y, body.w, body.h);
        match (self.tab, self.view.board.clone()) {
            (Tab::Live, Some(b)) => self.draw_board(slid, &b),
            (Tab::Live, None) => self.draw_session(slid),
            (Tab::Players, _) => self.draw_players(slid),
            (Tab::Saves, _) => self.draw_saves(slid),
            (Tab::Options, _) => self.draw_options(slid),
        }
        self.cv.clip(body);
        self.cv.tint(body, self.theme().page, 1.0 - p);
        self.cv.unclip();
        // rows scrolled under the header mustn't catch its clicks
        for x in &mut self.hits {
            let y0 = x.r.y.max(body.y);
            x.r = rect(x.r.x, y0, x.r.w, (x.r.bottom() - y0).max(0));
        }
        self.draw_header(w, head, opening);
        self.draw_armed(body);
        self.draw_ripple();
        self.draw_toast(w, h);
        self.draw_dialog(w, h);
        self.draw_ghosts();
        if opening < 1.0 {
            self.anim.busy = true;
            self.draw_opening(w, h, opening);
        }
        self.hover = self.hit_at(self.mouse.0, self.mouse.1);
        self.draw_tip(w, h);
        self.anim.end();
    }

    fn draw_ghosts(&mut self) {
        let t = self.anim.t;
        self.ghosts.retain(|g| t - g.start < 0.22);
        for g in &self.ghosts {
            let x = ((t - g.start) / 0.22) as f32;
            self.cv.pic(&g.pic, g.x, g.y + (x * x * g.drop as f32) as i32, 1.0 - x);
            self.anim.busy = true;
        }
    }
    /// A ring of light where you clicked.
    fn draw_ripple(&mut self) {
        let Some((r, x, y, at)) = self.ripple else { return };
        let t = ((self.anim.t - at) / 0.45) as f32;
        if t >= 1.0 || !self.anim.on {
            self.ripple = None;
            return;
        }
        self.anim.busy = true;
        self.cv.clip(r);
        let rad = self.d(12.0) as f32 + ease_out(t) * (r.w as f32 * 0.6).min(self.d(220.0) as f32);
        self.cv.disc(x as f32, y as f32, rad, 0xffffff, 0.13 * (1.0 - t));
        self.cv.unclip();
    }

    /// Where the logo sits in the header: centre and size. None if there's no room for it.
    fn logo_spot(&self, w: i32, h: i32) -> Option<(f32, f32, f32)> {
        (w >= self.d(400.0)).then(|| (self.d(22.0) as f32, h as f32 / 2.0, h as f32 * 0.3))
    }

    fn draw_header(&mut self, w: i32, h: i32, opening: f32) {
        let th = self.theme();
        self.cv.fill(rect(0, 0, w, h), th.panel);
        self.cv.fill(rect(0, h - 1, w, 1), th.line);
        let size = self.d(14.0);
        let names = [("Live", "Your match (1)"), ("Players", "Everyone you've met (2)"), ("Saves", "Your settings (3)"), ("Options", "Options (4)")];
        let words: i32 = names.iter().map(|n| self.cv.width(n.0, size, Bold)).sum();
        let mut x = 0;
        if let Some((cx, cy, rad)) = self.logo_spot(w, h) {
            x = (cx * 2.0) as i32;
            if opening >= 1.0 {
                // it turns its lines out a little under the mouse
                let r = rect(0, 0, x, h);
                let out = self.anim.glide_if("logo", self.hot(r), 14.0);
                self.cv.logo((cx, cy), rad, BLUE, TEXT, 1.0, 1.0, out * 0.18, 1.0 + out * 0.3);
                self.hit(r, Act::Go(Tab::Live), format!("valset {VERSION}"));
            }
        }
        let pad = ((w - x - words) / 9).clamp(self.d(3.0), self.d(if w >= self.d(720.0) { 18.0 } else { 9.0 }));
        let mut on = rect(0, 0, 0, 0);
        for (i, t) in TABS.into_iter().enumerate() {
            let r = rect(x, 0, self.cv.width(names[i].0, size, Bold) + pad * 2, h);
            let hover = self.hot(r);
            let lit = self.anim.glide(("lit", i), if self.tab == t { 1.0 } else if hover { 0.7 } else { 0.0 }, 16.0);
            self.cv.text(names[i].0, r, size, Bold, mix(MUTED, 0xffffff, lit), Center);
            if self.tab == t {
                on = r;
            }
            self.hit(r, Act::Go(t), names[i].1);
            x = r.right();
        }
        // the line under the tab glides over to the one you picked
        let (ux, uw) = (self.anim.glide("ux", on.x as f32, 20.0), self.anim.glide("uw", on.w as f32, 20.0));
        let line = rect(ux.round() as i32, h - self.d(3.0), uw.round() as i32, self.d(3.0));
        self.cv.clip(rect(0, 0, w, h));
        self.cv.glow(ux + uw / 2.0, h as f32, uw * 0.7, BLUE, 0.22);
        self.cv.unclip();
        self.cv.fill(line, BLUE);

        // on the right, as far as there's room: problems, an update, tonight's score
        let mut e = w - self.d(8.0);
        let bh = h - self.d(13.0);
        let mut side: Vec<(&str, Col, Act, String)> = vec![];
        if self.view.connected == Some(false) {
            side.push(("Offline", BAD, Act::Go(Tab::Live), self.view.message.clone()));
        }
        if let Some(r) = &self.release {
            side.push(("Update", GOOD, Act::Go(Tab::Options), format!("{} is out", r.tag)));
        }
        if self.demo.is_some() {
            side.push(("Skip", BLUE, Act::Skip, "Demo: jump ahead (])".into()));
        }
        for (label, c, act, tip) in side {
            let bw = self.button_w(label);
            if e - bw > x {
                e -= bw;
                self.button(rect(e, self.d(6.0), bw, bh), "", label, c, false, act, &tip);
                e -= self.d(10.0);
            }
        }
        if let Some(s) = self.view.session.clone().filter(|s| !s.games.is_empty()) {
            let rr = s.rr.unwrap_or(0);
            // counts to the new total when a match ends
            let shown = self.anim.glide("rr", rr as f32, 6.0).round() as i64;
            let parts = [(format!("{}W", s.w), GOOD), (format!("{}L", s.l), BAD), (format!("{shown:+} RR"), if rr >= 0 { GOOD } else { BAD })];
            let ws: Vec<i32> = parts.iter().map(|p| self.cv.width(&p.0, size, Bold) + self.d(9.0)).collect();
            let n = if e - ws.iter().sum::<i32>() > x { 3 } else { 2 };
            let total: i32 = ws[..n].iter().sum();
            if e - total > x {
                let at = e - total;
                let mut px = at;
                for i in 0..n {
                    self.cv.text(&parts[i].0, rect(px, 0, ws[i], h), size, Bold, parts[i].1, Left);
                    px += ws[i];
                }
                self.hit(rect(at, 0, total, h), Act::None, format!("Ranked tonight: {} won, {} lost, {rr:+} RR", s.w, s.l));
            }
        }
    }

    /// A message slides up at the bottom, and sinks away when its time is up.
    fn draw_toast(&mut self, w: i32, h: i32) {
        let (text, col, left) = match (&self.busy, &self.toast) {
            (Some(b), _) => (format!("{b}..."), INFO, 9.0),
            (None, Some((k, t, until))) => {
                let c = match k {
                    Kind::Ok => GOOD,
                    Kind::Error => BAD,
                    Kind::Warn => WARN,
                    Kind::Avoid => ACCENT,
                    Kind::Info => BLUE,
                };
                (if *k == Kind::Avoid { format!("AVOID: {t}") } else { t.clone() }, c, until - self.anim.t)
            }
            _ => return,
        };
        let out = (left / 0.25).clamp(0.0, 1.0) as f32;
        self.anim.busy |= out < 1.0;
        let p = ease_out(self.anim.enter(("toast", &text), 0.0, 0.35)) * out;
        let (size, bh, m) = (self.d(13.0), self.d(34.0), self.d(10.0));
        let bw = (self.cv.width(&text, size, Bold) + self.d(36.0)).min(w - 2 * m);
        let r = rect((w - bw) / 2, h - ((bh + m) as f32 * p) as i32, bw, bh);
        let (before, bx, by) = if p < 1.0 { self.cv.grab(r) } else { (Pic { w: 0, h: 0, px: vec![] }, 0, 0) };
        self.cv.round(r, self.d(8.0), mix(self.theme().panel, col, 0.2), 1.0);
        self.cv.ring_box(r, self.d(8.0), self.u.max(1.0), col, 0.8);
        if self.busy.is_some() {
            // a light runs along the bottom while it works
            let f = self.anim.wave(1.0);
            let lw = bw / 3;
            let x = r.x as f32 - lw as f32 + f * (bw + lw) as f32;
            self.cv.clip(r.inset(self.d(3.0)));
            self.cv.fill(rect(x as i32, r.bottom() - self.d(5.0), lw, self.d(2.0)), col);
            self.cv.unclip();
        } else {
            self.cv.dot((r.x + self.d(14.0)) as f32, (r.y + bh / 2) as f32, 3.5 * self.u, col);
        }
        self.cv.text(&text, rect(r.x + self.d(25.0), r.y, bw - self.d(33.0), bh), size, Bold, TEXT, Left);
        self.cv.pic(&before, bx, by, 1.0 - p);
    }

    fn draw_tip(&mut self, w: i32, h: i32) {
        let Some(t) = self.hover.map(|i| self.hits[i].tip.clone()).filter(|t| !t.is_empty()) else { return };
        // it waits a moment, so moving across the window doesn't flicker
        let p = ease_out(self.anim.enter(("tip", &t), 0.25, 0.18));
        if p <= 0.0 {
            return;
        }
        let size = self.d(13.0);
        let (th, bh) = (self.theme(), self.d(26.0));
        let bw = (self.cv.width(&t, size, Bold) + self.d(18.0)).min(w);
        let x = (self.mouse.0 - bw / 2).clamp(0, (w - bw).max(0));
        let below = self.mouse.1 + self.d(20.0);
        let up = below + bh > h;
        let y = if up { (self.mouse.1 - bh - self.d(6.0)).max(0) } else { below };
        let r = rect(x, y + ((1.0 - p) * self.d(6.0) as f32) as i32, bw, bh);
        let (before, bx, by) = self.cv.grab(if p < 1.0 { r } else { rect(0, 0, 0, 0) });
        self.cv.round(r, self.d(6.0), th.chip, 1.0);
        self.cv.ring_box(r, self.d(6.0), 1.0, BLUE, 0.5);
        self.cv.text(&t, rect(r.x + self.d(9.0), r.y, bw - self.d(16.0), bh), size, Bold, TEXT, Left);
        self.cv.pic(&before, bx, by, 1.0 - p);
    }

    /// The hotkey was pressed once: ask for the second press while the time runs out.
    fn draw_armed(&mut self, r: Rect) {
        let secs = self.view.armed_until - now();
        let p = self.anim.glide_if("armed", secs > 0.0, 18.0);
        if p < 0.01 {
            return;
        }
        self.cv.tint(r, 0x000000, 0.75 * p);
        if secs <= 0.0 {
            return;
        }
        let beat = 0.5 + 0.5 * (self.anim.wave(0.8) * TAU).sin();
        let size = self.d(22.0);
        self.cv.glow((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32, r.w as f32 * 0.5, ACCENT, 0.18 + 0.2 * beat);
        let t = format!("Press {} again to dodge", self.hotkey_label());
        let pad = self.d(12.0);
        let y = r.y + r.h / 2 - size * 2 + ((1.0 - p) * self.d(20.0) as f32) as i32;
        self.wrap(&t, rect(r.x + pad, y, r.w - 2 * pad, size * 4), size);
        let left = (secs / ARM_SECONDS).clamp(0.0, 1.0);
        self.cv.fill(rect(r.x, r.bottom() - self.d(6.0), (r.w as f64 * left) as i32, self.d(6.0)), ACCENT);
    }

    // ---- the match

    fn draw_board(&mut self, area: Rect, b: &Board) {
        let all: Vec<&Player> = b.teams.iter().flat_map(|t| &t.players).collect();
        let wide = area.w >= self.d(720.0);
        if wide && self.greeted != b.mid && !all.is_empty() {
            // there's room for the side panel: open it on you
            self.greeted = b.mid.clone();
            if self.pick.is_none() {
                self.pick = all.iter().find(|p| p.me).map(|p| p.puuid.clone());
            }
        }
        let picked = all.iter().position(|p| Some(&p.puuid) == self.pick.as_ref());
        if let Some(i) = picked {
            self.last_pick = Some(all[i].clone());
        }
        let open = self.anim.glide_if(("open", wide), picked.is_some(), 13.0);
        // the details: beside the list if there's room, otherwise a sheet over the bottom of it
        let side = if wide { (area.w * 373 / 1000).clamp(self.d(290.0), self.d(420.0)) } else { 0 };
        let sheet = if wide { 0 } else { (area.h * 64 / 100).min(self.d(400.0)) };
        let list_w = area.w - (side as f32 * open) as i32;
        let m = if area.w >= self.d(400.0) { self.d(8.0) } else { self.d(3.0) };
        let list = rect(area.x + m, area.y, list_w - 2 * m, area.h);

        let bh = self.d(if area.h >= self.d(500.0) { 52.0 } else { 28.0 });
        self.draw_banner(rect(list.x, area.y + m, list.w, bh), b);
        let top = area.y + m + bh;
        let room = rect(area.x, top + self.d(4.0), list_w, area.bottom() - top - self.d(6.0));
        let (strip, gap) = (self.d(if area.h >= self.d(500.0) { 25.0 } else { 19.0 }), self.d(if area.h >= self.d(500.0) { 7.0 } else { 3.0 }));
        let (strips, rows) = (b.teams.len() as i32, all.len().max(1) as i32);
        let row_h = ((room.h - strips * (strip + gap)) / rows).clamp(self.d(24.0), self.d(46.0));
        let guns = self.flag("show_skins") && all.iter().any(|p| !p.skins.is_empty());
        let cols = self.columns(list.w, row_h, guns);

        // scrolling glides too
        let full = strips * (strip + gap) + rows * row_h;
        let seen = room.h - if picked.is_some() { sheet } else { 0 };
        self.max_scroll = (full - seen).max(0);
        let top_of = |i: usize| {
            let first = b.teams.first().map_or(0, |t| t.players.len());
            i as i32 * row_h + strip + if i >= first { strip + gap } else { 0 }
        };
        if std::mem::take(&mut self.follow) {
            let y = picked.map_or(0, top_of);
            self.scroll[0] = self.scroll[0].clamp((y + row_h + gap - seen).max(0), (y - strip).max(0));
        }
        self.scroll[0] = self.scroll[0].clamp(0, self.max_scroll);
        let y0 = room.y - self.anim.glide("scroll", self.scroll[0] as f32, 18.0).round() as i32;

        self.cv.clip(room);
        let first = self.hits.len();
        // the highlight slides from player to player
        let glow = self.anim.glide_if("sel", picked.is_some(), 18.0);
        let sel_y = self.anim.glide("sely", picked.map_or(0, top_of) as f32, 22.0);
        let sel = rect(list.x, y0 + sel_y.round() as i32, list.w, row_h);
        if picked.is_some() && glow > 0.01 {
            self.cv.round(sel, self.d(4.0), mix(self.theme().page, self.theme().sel, glow), 1.0);
        }
        let mut n = 0;
        for (i, t) in b.teams.iter().enumerate() {
            let y = y0 + n as i32 * row_h + i as i32 * (strip + gap);
            self.draw_strip(rect(list.x, y, list.w, strip), t, cols, i);
            for p in &t.players {
                self.draw_player(rect(list.x, y0 + top_of(n), list.w, row_h), p, cols, n);
                n += 1;
            }
        }
        if picked.is_some() && glow > 0.01 {
            self.cv.ring_box(sel, self.d(4.0), self.u.max(1.0), BLUE, 0.75 * glow);
            self.cv.fill(rect(sel.x, sel.y + self.d(3.0), self.d(4.0), (sel.h as f32 * glow) as i32 - self.d(6.0)), BLUE);
        }
        self.cv.clip(area);
        for x in &mut self.hits[first..] {
            // rows scrolled out of sight can't be clicked
            let (y0, y1) = (x.r.y.max(room.y), x.r.bottom().min(room.bottom()));
            x.r = rect(x.r.x, y0, x.r.w, (y1 - y0).max(0));
        }
        if open < 0.004 {
            self.last_pick = None;
        }
        if let Some(p) = self.last_pick.clone() {
            if wide {
                let r = rect(area.x + list_w, area.y, side, area.h);
                self.draw_panel(r, &p, true);
                if picked.is_some() && sel.y >= room.y {
                    let ah = row_h * 4 / 10;
                    self.cv.arrow(rect(sel.right() + 1, sel.y + (row_h - ah) / 2, m.min(self.d(8.0)), ah), BLUE, 0.9 * glow);
                }
            } else {
                let r = rect(area.x, area.bottom() - (sheet as f32 * open) as i32, area.w, sheet);
                self.cv.fade_down(rect(r.x, r.y - self.d(24.0), r.w, self.d(24.0)), 0x000000, 0.0, 0.5 * open);
                self.draw_panel(r, &p, false);
            }
        }
    }

    fn draw_banner(&mut self, r: Rect, b: &Board) {
        let th = self.theme();
        let p = ease_out(self.anim.enter(("banner", &b.mid), 0.0, 0.5));
        let rad = self.d(6.0);
        self.cv.round(r, rad, th.panel, 1.0);
        // the map drifts in from the left and melts into the box
        let pw = (r.h * 40 / 10).min(r.w * 36 / 100);
        let clip = self.cv.clipped();
        self.cv.clip_more(r);
        self.pic(scenery(b.map_icon.as_ref()).as_ref(), rect(r.x - ((1.0 - p) * pw as f32 * 0.3) as i32, r.y, pw, r.h), Fit::Cover, p);
        self.cv.fade(rect(r.x + pw * 6 / 10, r.y, pw - pw * 6 / 10, r.h), th.panel, 0.0, 1.0);
        self.cv.clip(clip);
        self.cv.ring_box(r, rad, 1.0, th.line, 1.0);

        let mut x = r.x + pw + self.d(10.0);
        let two = r.h >= self.d(40.0);
        let slide = ((1.0 - p) * self.d(16.0) as f32) as i32;
        let queue = queue_name(&b.queue);
        let mut e = r.right() - self.d(10.0);
        if b.phase == Phase::Select {
            // the button breathes, so it's easy to find in a hurry
            let bw = self.button_w("DODGE") + self.d(8.0);
            let bh = r.h.min(self.d(34.0)) - self.d(4.0);
            e -= bw;
            let br = rect(e, r.y + (r.h - bh) / 2, bw, bh);
            let hk = if self.flag("hotkey_enabled") { format!(", or press {} twice", self.hotkey_label()) } else { String::new() };
            self.button(br, "", "DODGE", ACCENT, true, Act::Dodge, &format!("Leave this match (D{hk})"));
            e -= self.d(12.0);
        }
        if let Some(n) = b.edge {
            let c = if n >= 53 { GOOD } else if n <= 47 { BAD } else { TEXT };
            let v = self.anim.glide_from("edge", 50.0, n as f32, 5.0).round();
            let full = format!("Win chance {v:.0}%");
            let size = self.d(if two { 16.0 } else { 13.0 });
            let short = e - self.cv.width(&full, size, Bold) < x + self.cv.width(&b.map, size, Bold) + self.d(16.0);
            let t = if short { format!("{v:.0}%") } else { full };
            let w = self.cv.width(&t, size, Bold);
            e -= w;
            self.cv.text(&t, rect(e, r.y, w + 2, r.h), size, Bold, c, Left);
            self.hit(rect(e, r.y, w, r.h), Act::None, format!("Win chance {n}%: a rough guess from ranks, K/D and win rates"));
            e -= self.d(10.0);
        }
        x += slide;
        let c = mix(th.panel, 0xffffff, p);
        if two {
            self.cv.text(&b.map, rect(x, r.y + r.h * 12 / 100, e - x, r.h * 45 / 100), self.d(18.0), Bold, c, Left);
            self.cv.text(queue, rect(x, r.y + r.h * 54 / 100, e - x, r.h * 34 / 100), self.d(13.0), Bold, mix(th.panel, MUTED, p), Left);
        } else {
            let x = self.put(x, r.y, r.h, &b.map, self.d(14.0), c);
            if e > x + self.cv.width(queue, self.d(12.0), Bold) {
                self.cv.text(queue, rect(x, r.y, e - x, r.h), self.d(12.0), Bold, MUTED, Left);
            }
        }
    }

    /// Lay the columns out in this width. What matters most mid-game is placed first.
    fn columns(&self, w: i32, h: i32, guns: bool) -> Cols {
        let d = |n: f32| self.d(n);
        let two = h >= d(33.0);
        let roomy = w >= d(540.0);
        let face = h - d(4.0);
        let mut c = Cols { two, face, name: d(8.0) + face + d(8.0), num_w: d(if roomy { 51.0 } else if w >= d(400.0) { 40.0 } else { 36.0 }), form_w: d(if roomy { 74.0 } else { 58.0 }), ..Default::default() };
        let mut left = w - c.name - h - d(4.0) - d(if two { 92.0 } else { 74.0 });
        let mut take = |n: i32| {
            let ok = left >= n;
            if ok {
                left -= n;
            }
            ok
        };
        c.nums += take(c.num_w) as i32;
        // skins come early, so they show without a wide window; one-line rows also put labels here
        let gun = d(74.0);
        if (!two || guns) && take(gun) {
            c.gun_w = gun;
        }
        for _ in 0..2 {
            c.nums += take(c.num_w) as i32;
        }
        if !take(c.form_w) {
            c.form_w = 0;
        }
        c.rank_text = take(d(78.0));
        c.rank_w = h + if c.rank_text { d(78.0) } else { 0 };
        // from the right edge inwards
        c.form = w - d(4.0) - c.form_w;
        c.num = c.form - c.nums * c.num_w;
        c.gun = c.num - c.gun_w - if c.gun_w > 0 { d(2.0) } else { 0 };
        c.rank = c.gun - c.rank_w - d(2.0);
        c.name_w = c.rank - c.name - d(4.0);
        c
    }

    /// The team's name, with the headings for the columns.
    fn draw_strip(&mut self, r: Rect, t: &Side, c: Cols, n: usize) {
        let col = if t.mine { ALLY } else { ENEMY };
        let p = ease_out(self.anim.enter(("strip", n), n as f32 * 0.12, 0.45));
        let page = self.theme().page;
        // the band grows out from the left
        let band = rect(r.x, r.y, (r.w as f32 * p) as i32, r.h);
        self.cv.round(band, self.d(4.0), mix(page, col, 0.15), 1.0);
        let h = self.d(12.0);
        let grey = mix(page, MUTED, p);
        for (i, s) in ["K/D", "HS%", "WIN%"].into_iter().take(c.nums as usize).enumerate() {
            self.cv.text(s, rect(r.x + c.num + i as i32 * c.num_w, r.y, c.num_w, r.h), h, Bold, grey, Center);
        }
        if c.form_w > 0 {
            self.cv.text("LAST 3", rect(r.x + c.form, r.y, c.form_w, r.h), h, Bold, grey, Center);
        }
        let mut end = r.x + c.num;
        if c.gun_w > 0 && c.two {
            self.cv.text("SKIN", rect(r.x + c.gun, r.y, c.gun_w, r.h), h, Bold, grey, Center);
            end = r.x + c.gun;
        }
        let big = self.d(if r.h >= self.d(24.0) { 14.0 } else { 12.0 });
        let x = self.put(r.x + self.d(10.0), r.y, r.h, if t.mine { "YOUR TEAM" } else { "ENEMY TEAM" }, big, mix(page, col, p));
        if let Some(a) = &t.avg {
            let s = format!("Avg {}", a.name);
            if x + self.cv.width(&s, h, Bold) + self.d(12.0) < end {
                self.cv.dot((x - self.d(1.0)) as f32, (r.y + r.h / 2) as f32 + 1.0, 1.8 * self.u, grey);
                self.put(x + self.d(8.0), r.y, r.h, &s, h, grey);
            }
        }
    }

    fn draw_player(&mut self, r: Rect, p: &Player, c: Cols, n: usize) {
        let th = self.theme();
        let id = p.puuid.as_str();
        let act = Act::Pick(p.puuid.clone());
        let picked = self.pick.as_ref() == Some(&p.puuid);
        let hover = self.anim.glide_if(("row", id), self.hot(r) && self.dialog.is_none(), 20.0);
        // rows arrive one after another
        let wait = 0.08 + n as f32 * 0.035;
        let raw = self.anim.enter(("in", id), wait, 0.45);
        let e = ease_out(raw);
        self.hit(r, act.clone(), if picked { "" } else { "Click for more" });
        if raw <= 0.0 {
            return;
        }
        if p.memo.tag == "avoid" {
            // glows a few times, then stays red
            let t = self.anim.enter(("avoid", id), wait, 2.4);
            self.cv.tint(r, ACCENT, 0.14 + 0.16 * (1.0 - t) * (0.5 - 0.5 * (t * 3.0 * TAU).cos()));
        }
        self.cv.tint(r, 0xffffff, 0.05 * hover * (1.0 - picked as i32 as f32));
        if !picked {
            self.cv.fill(rect(r.x, r.bottom() - 1, r.w, 1), th.line);
        }
        let x0 = r.x + ((1.0 - e) * -(self.d(26.0) as f32)) as i32;
        let h = r.h;

        // a coloured bar joins players who queued together
        if let Some((n, _)) = p.party {
            let c = PARTY[n % PARTY.len()];
            self.cv.fill(rect(x0 + self.d(3.0), r.y + 1, self.d(3.0), h - 2), c);
        }
        let fr = rect(x0 + self.d(8.0), r.y + (h - c.face) / 2, c.face, c.face);
        self.face(p.agent_icon.as_ref(), fr);
        if p.me {
            self.cv.ring_box(fr, 0, 2.0 * self.u, GOOD, 1.0);
        }
        if let Some(a) = &p.agent {
            self.hit(fr, act.clone(), a.clone());
        }

        // name, with what to know about them underneath
        let list = tags(p);
        let list = if p.me { &list[list.iter().position(|t| t.label == "YOU").map_or(0, |i| i + 1)..] } else { &list[..] };
        let under = c.two && !list.is_empty();
        let name = if p.hidden { format!("{} (hidden)", short_name(&p.name)) } else { short_name(&p.name).to_string() };
        let nc = if p.me { GOOD } else if p.hidden { MUTED } else { TEXT };
        let nx = x0 + c.name + (hover * self.d(3.0) as f32) as i32;
        let ny = rect(nx, r.y + if under { h * 6 / 100 } else { 0 }, c.name_w, if under { h * 50 / 100 } else { h });
        self.cv.text(&name, ny, self.d(14.0), Bold, nc, Left);
        if under {
            let ch = (h * 37 / 100).min(self.d(17.0));
            self.chips(id, list, nx, r.y + h * 57 / 100, c.name_w, ch, wait + 0.12, &act);
        }

        // rank
        let s = h * 84 / 100;
        let rr = rect(x0 + c.rank + (h - s) / 2, r.y + (h - s) / 2, s, s);
        match &p.rank {
            Some(k) => {
                self.shiny(("rank", id), k.icon.as_ref(), rr, rect(rr.x, rr.y, c.rank_w, rr.h), 0.0);
                if c.rank_text {
                    let t = rect(x0 + c.rank + h + self.d(4.0), r.y, c.rank_w - h - self.d(4.0), h);
                    self.cv.text(&k.name, t, self.d(13.0), Text, mix(TEXT, MUTED, 0.45), Left);
                }
                self.hit(rect(rr.x, rr.y, c.rank_w, rr.h), act.clone(), rank_text(k));
            }
            None if p.loading => self.waiting(rr, n as i32),
            None => self.cv.text("-", rr, self.d(13.0), Bold, th.dim, Center),
        }

        // their Vandal (or Phantom); one-line rows put an important label here instead
        if c.gun_w > 0 {
            let gr = rect(r.x + c.gun, r.y, c.gun_w, h);
            if let Some(t) = list.iter().find(|t| t.big).filter(|_| !c.two) {
                let ch = self.d(16.0).min(h - 4);
                let w = self.chip_w(&t.label, ch).min(gr.w);
                self.chip(rect(gr.right() - w, r.y + (h - ch) / 2, w, ch), t, act.clone());
            } else if let Some(s) = p.skins.first().filter(|_| self.flag("show_skins")) {
                let g = gr.inset(self.d(4.0));
                let clip = self.cv.clipped();
                self.cv.clip_more(rect(r.x, r.y, r.w, h - 1));
                self.cv.glow((g.x + g.w / 2) as f32, (g.y + g.h / 2) as f32, g.w as f32 * 0.55, 0x9db4e8, 0.16);
                self.cv.clip(clip);
                self.shiny(("gun", id), s.icon.as_ref(), g, gr, 0.0);
                self.hit(gr, act.clone(), s.name.clone());
            }
        }

        // the numbers count up as they come in
        for (i, s) in stats(p).into_iter().take(c.nums as usize).enumerate() {
            let nr = rect(r.x + c.num + i as i32 * c.num_w, r.y, c.num_w, h);
            if if i < 2 { p.stats_loading } else { p.loading } {
                self.waiting(nr, n as i32 + i as i32 * 2);
                continue;
            }
            let f = ease_out(self.anim.enter(("num", id, i), wait + 0.1 + i as f32 * 0.05, 0.6));
            let col = if s.value.is_some() { s.col } else { th.dim };
            self.cv.text(&s.show(f), nr, self.d(15.0), Bold, mix(th.page, col, f), Center);
            self.hit(nr, act.clone(), format!("{}: {}", s.name, if s.value.is_some() { s.show(1.0) } else { "not known".into() }));
        }
        if c.form_w > 0 {
            let (s, gap) = ((h * 48 / 100).min(self.d(20.0)).min(c.form_w * 30 / 100), self.d(3.0));
            let w = 3 * s + 2 * gap;
            for (i, g) in p.recent.iter().take(3).enumerate() {
                let k = self.anim.enter(("wl", id, i), wait + 0.2 + i as f32 * 0.07, 0.35);
                if k <= 0.0 {
                    continue;
                }
                let k = ease_pop(k);
                let z = (s as f32 * k).round() as i32;
                let mid = (r.x + c.form + (c.form_w - w) / 2 + i as i32 * (s + gap) + s / 2, r.y + h / 2);
                let br = rect(mid.0 - z / 2, mid.1 - z / 2, z, z);
                self.cv.round(br, z / 4, if g.won { GOOD } else { BAD }, 1.0);
                self.cv.text(if g.won { "W" } else { "L" }, br, z * 70 / 100, Bold, INK, Center);
            }
            if !p.recent.is_empty() {
                self.hit(rect(r.x + c.form, r.y, c.form_w, h), act, "Their last ranked games, newest first");
            }
        }
        if e < 1.0 {
            self.cv.tint(rect(r.x - self.d(30.0), r.y, r.w + self.d(30.0), h), th.page, 1.0 - e);
        }
    }

    /// Everything about the picked player.
    fn draw_panel(&mut self, r: Rect, p: &Player, wide: bool) {
        let th = self.theme();
        let id = p.puuid.as_str();
        let before = self.cv.clipped();
        self.cv.clip_more(r);
        self.cv.fill(r, th.panel);
        self.hit(r, Act::None, "");
        let u = self.u;
        let d = move |n: f32| (n * u).round() as i32;
        let pad = d(if r.w >= d(330.0) { 18.0 } else { 12.0 });
        let (x0, w) = (r.x + pad, r.w - 2 * pad);

        // share the height out: the artwork gets what's left over
        let guns: Vec<&Skin> = if self.flag("show_skins") { p.skins.iter().take(2).collect() } else { vec![] };
        let list: Vec<Tag> = tags(p).into_iter().filter(|t| t.label != "YOU").collect();
        let (name_h, rank_h, stat_h) = (d(30.0), d(48.0), d(48.0));
        let foot = if p.me { d(10.0) } else { d(50.0) };
        let left = std::cell::Cell::new(r.h - name_h - rank_h - stat_h - foot - d(56.0));
        let take = |n: i32| {
            let n = if left.get() >= n { n.max(0) } else { 0 };
            left.set(left.get() - n);
            n
        };
        let tag_h = if list.is_empty() { 0 } else { take(d(24.0)) };
        let mut gun_h = if guns.is_empty() { 0 } else { take(d(52.0)) };
        let mut games = 0;
        if !p.recent.is_empty() && take(d(24.0) + d(25.0)) > 0 {
            games = 1;
            while games < p.recent.len().min(3) && take(d(25.0)) > 0 {
                games += 1;
            }
        }
        let known = p.memo.last.is_some() || !p.memo.note.is_empty();
        let met_h = if known { take(d(22.0)) } else { 0 };
        if gun_h > 0 {
            gun_h += take((left.get() * 3 / 10).min(d(40.0)));
        }
        let art_h = (left.get() + d(56.0)).max(0);

        // the agent, sliding in, and following the mouse a little
        let e = ease_out(self.anim.enter(("art", id), 0.0, 0.6));
        let look = if self.hot(r) { (self.mouse.0 - r.x) as f32 / r.w as f32 - 0.5 } else { 0.0 };
        let look = self.anim.glide("look", look, 7.0);
        let (aw, ah) = if wide { (r.w * 106 / 100, art_h + name_h) } else { ((art_h * 2).min(r.w * 106 / 100), art_h + name_h) };
        let art = artwork(p.agent_icon.as_ref()).and_then(|u| self.img.get(&u, aw, ah, Fit::Bust));
        let (gx, gy) = ((r.right() - aw / 2) as f32, (r.y + ah / 2) as f32);
        let inside = self.cv.clipped();
        self.cv.clip_more(rect(r.x, r.y, r.w, ah));
        if let Some(a) = &art {
            let f = self.anim.enter(("artin", id), 0.0, 0.45);
            let c = a.mood();
            self.cv.glow(gx, gy, aw as f32 * 0.75, c, 0.5 * f);
            self.cv.glow(gx - aw as f32 * 0.3, gy * 0.8, aw as f32 * 0.4, BLUE, 0.2 * f);
            let cx = if wide { r.x as f32 + r.w as f32 / 2.0 } else { gx + aw as f32 * 0.03 };
            let dx = (1.0 - e) * d(60.0) as f32 - look * d(14.0) as f32;
            self.cv.sprite(a, cx + dx, (r.y + ah / 2) as f32, 1.0, f);
            if !wide {
                self.cv.fade(rect(r.right() - aw - d(4.0), r.y, aw / 3, ah), th.panel, 1.0, 0.0);
            }
        }
        self.cv.fade_down(rect(r.x, r.y + ah * 45 / 100, r.w, ah - ah * 45 / 100), th.panel, 0.0, 1.0);
        self.cv.clip(inside);
        let edge = if wide { rect(r.x, r.y, 1, r.h) } else { rect(r.x, r.y, r.w, d(2.0)) };
        self.cv.fill(edge, if wide { mix(th.line, BLUE, 0.4) } else { BLUE });

        let cs = d(26.0);
        let cr = rect(r.right() - cs - d(8.0), r.y + d(8.0), cs, cs);
        let ch = self.anim.glide_if("close", self.hot(cr), 18.0);
        self.cv.disc((cr.x + cs / 2) as f32, (cr.y + cs / 2) as f32, cs as f32 / 2.0, 0xffffff, 0.16 * ch);
        self.cv.text("\u{E711}", cr, d(13.0), Icon, TEXT, Center);
        self.hit(cr, Act::Unpick, "Close (Esc)");

        // each part follows the one above it in
        let part = |ui: &mut Ui, n: i32| {
            let e = ease_out(ui.anim.enter(("part", id, n), 0.06 + n as f32 * 0.05, 0.45));
            (e, ((1.0 - e) * d(22.0) as f32) as i32)
        };
        let mut y = r.y + art_h;

        // name
        let (e, dx) = part(self, 0);
        let (name, tag) = p.name.split_once('#').map_or((p.name.as_str(), String::new()), |(a, b)| (a, format!("#{b}")));
        let mut size = d(24.0);
        while size > d(14.0) && self.cv.width(name, size, Bold) > w - d(70.0) {
            size -= 1;
        }
        let c = if p.me { GOOD } else { 0xffffff };
        let x = self.put(x0 + dx, y, name_h, name, size, mix(th.panel, c, e));
        if !tag.is_empty() && !p.hidden {
            let x = self.put(x - d(4.0), y + d(3.0), name_h, &tag, d(13.0), mix(th.panel, MUTED, e));
            let br = rect(x - d(4.0), y + d(5.0), d(22.0), d(22.0));
            if br.right() < r.right() {
                let hot = self.anim.glide_if("copy", self.hot(br), 18.0);
                self.cv.text("\u{E8C8}", br, d(14.0), Icon, mix(mix(th.panel, MUTED, e), 0xffffff, hot), Center);
                self.hit(br, Act::Copy(p.name.clone()), "Copy the name");
            }
        }
        y += name_h;
        if tag_h > 0 {
            self.chips(&format!("panel{id}"), &list, x0, y + d(3.0), w, d(17.0), 0.15, &Act::None);
            y += tag_h;
        }

        // rank
        let (e, dx) = part(self, 1);
        if let Some(k) = &p.rank {
            let s = d(42.0);
            self.shiny(("prank", id), k.icon.as_ref(), rect(x0 + dx, y + (rank_h - s) / 2, s, s), rect(x0, y, w, rank_h), 0.45);
            let tx = x0 + dx + s + d(12.0);
            let peak = p.peak.as_ref().filter(|k| k.tier > 2).map(|k| format!("Peak {}", k.name)).unwrap_or_default();
            let rr = if k.tier > 2 { format!("{} / 100 RR", k.rr) } else { String::new() };
            let small = d(12.0);
            let sw = self.cv.width(&peak, small, Text).max(self.cv.width(&rr, small, Text)) + 2;
            let end = x0 + w;
            self.cv.text(&k.name, rect(tx, y + d(3.0), end - sw - tx, d(22.0)), d(16.0), Bold, TEXT, Left);
            self.cv.text(&peak, rect(end - sw, y + d(4.0), sw, d(20.0)), small, Text, MUTED, Right);
            self.cv.text(&rr, rect(end - sw, y + d(24.0), sw, d(18.0)), small, Text, MUTED, Right);
            if k.tier > 2 {
                self.bar(id, rect(tx, y + d(30.0), end - sw - d(12.0) - tx, d(7.0)), k.rr as f32 / 100.0, rank_col(k.tier));
            }
        } else if p.loading {
            self.waiting(rect(x0, y, d(60.0), rank_h), 0);
        }
        self.cv.tint(rect(r.x + 1, y, r.w, rank_h), th.panel, 1.0 - e);
        y += rank_h;

        // the three numbers
        let (e, _) = part(self, 2);
        self.cv.fill(rect(x0, y, (w as f32 * e) as i32, 1), th.line);
        let cell = w / 3;
        for (i, s) in stats(p).into_iter().enumerate() {
            let cr = rect(x0 + i as i32 * cell, y, cell, stat_h);
            if i > 0 {
                self.cv.fill(rect(cr.x, y + stat_h / 4, 1, stat_h / 2), th.line);
            }
            if if i < 2 { p.stats_loading } else { p.loading } {
                self.waiting(cr, i as i32 * 2);
            } else {
                let f = ease_out(self.anim.enter(("pnum", id, i), 0.15 + i as f32 * 0.08, 0.7));
                let c = if s.value.is_some() { s.col } else { th.dim };
                self.cv.text(&s.show(f), rect(cr.x, y + d(4.0), cell, d(25.0)), d(20.0), Bold, mix(th.panel, c, f), Center);
            }
            let label = ["K/D", "Headshots", "Wins"][i];
            self.cv.text(label, rect(cr.x, y + d(28.0), cell, d(16.0)), d(12.0), Text, mix(th.panel, MUTED, e), Center);
        }
        y += stat_h;
        self.cv.fill(rect(x0, y - 1, (w as f32 * e) as i32, 1), th.line);

        // last games
        if games > 0 {
            let (e, _) = part(self, 3);
            let t = if p.level.is_some_and(|l| l > 0) { format!("Level {}", p.level.unwrap_or(0)) } else { String::new() };
            self.cv.text("Recent matches", rect(x0, y, w, d(24.0)), d(13.0), Bold, mix(th.panel, MUTED, e), Left);
            self.cv.text(&t, rect(x0, y, w, d(24.0)), d(12.0), Text, mix(th.panel, MUTED, e), Right);
            y += d(24.0);
            let line = d(25.0);
            for (i, g) in p.recent.iter().take(games).enumerate() {
                let (e, dx) = part(self, 4 + i as i32);
                let gr = rect(x0, y, w, line);
                let hot = self.anim.glide_if(("game", id, i), self.hot(gr), 18.0);
                self.cv.tint(gr, 0xffffff, 0.06 * hot);
                let mw = d(58.0);
                self.pic(scenery(g.map_icon.as_ref()).as_ref(), rect(x0 + dx, y + 1, mw, line - 3), Fit::Cover, 0.9);
                self.cv.text(&g.map, rect(x0 + dx + mw + d(10.0), y, w / 3, line), d(13.0), Bold, TEXT, Left);
                self.cv.text(&g.score, rect(x0 + w / 2, y, w / 5, line), d(13.0), Bold, result_col(g), Center);
                self.cv.text(&g.kda(), rect(x0, y, w - d(4.0), line), d(13.0), Bold, TEXT, Right);
                self.cv.fill(rect(x0, y + line - 1, w, 1), th.line);
                self.cv.tint(gr, th.panel, 1.0 - e);
                self.hit(gr, Act::None, format!("{} as {}, {}. Kills / deaths / assists: {}", result_word(g), g.agent, when(g.start), g.kda()));
                y += line;
            }
        }

        // their guns slide in from the right, then catch the light
        if gun_h > 0 {
            let n = guns.len() as i32;
            let gw = w / n;
            let name_h = d(18.0);
            for (i, s) in guns.iter().enumerate() {
                let e = ease_out(self.anim.enter(("gunin", id, i), 0.25 + i as f32 * 0.1, 0.55));
                let gx = x0 + i as i32 * gw;
                let box_ = rect(gx, y, gw, gun_h);
                let g = rect(gx + d(6.0) + ((1.0 - e) * d(90.0) as f32) as i32, y + d(5.0), gw - d(12.0), gun_h - name_h - d(8.0));
                self.cv.glow((g.x + g.w / 2) as f32, (g.y + g.h / 2) as f32, g.w as f32 * 0.55, 0x86a2e8, 0.22 * e);
                self.shiny(("pgun", &format!("{id}{i}")), s.icon.as_ref(), g, box_, 0.75 + i as f32 * 0.15);
                self.cv.tint(rect(gx, y, gw + d(90.0), gun_h), th.panel, 1.0 - e);
                let al = if n == 1 { Left } else { Center };
                self.cv.text(&s.name, rect(gx, y + gun_h - name_h, gw - d(6.0), name_h), d(12.0), Bold, mix(th.panel, TEXT, e), al);
                self.hit(box_, Act::None, s.name.clone());
            }
            y += gun_h;
        }

        // your note, then when you met
        if met_h > 0 {
            let (e, dx) = part(self, 7);
            let mut x = x0 + dx;
            let size = d(12.0);
            if !p.memo.note.is_empty() {
                x = self.put(x, y, met_h, &format!("Note: {}", p.memo.note), size, mix(th.panel, WARN, e));
            }
            if let Some(m) = &p.memo.last {
                let side = if m.same { "on your team" } else { "against you" };
                let t = format!("Met {}, last {} {side}", times(p.memo.met), when(m.t));
                self.cv.text(&t, rect(x, y, x0 + w - x, met_h), size, Text, mix(th.panel, MUTED, e), Left);
            }
        }

        if !p.me {
            let e = ease_out(self.anim.enter(("pbuttons", wide), 0.2, 0.45));
            let (gap, bh) = (d(8.0), d(32.0));
            // the long label gets the room it needs, the other two share the rest
            let long = (self.button_w("WinTrader/avoid") + d(20.0)).min(w * 6 / 10);
            let bw = (w - 2 * gap - long) / 2;
            let y = r.bottom() - d(12.0) - bh + ((1.0 - e) * d(50.0) as f32) as i32;
            let tag = p.memo.tag.as_str();
            for (i, (icon, label, c, on, act, tip)) in [
                ("\u{E70F}", "Note", 0xc3d0f2, false, Act::Note, "Write something about them (N)"),
                ("\u{E8E1}", "Good", GOOD, tag == "good", Act::Tag("good"), "Mark them as a good player (T)"),
                ("\u{E8E0}", "WinTrader/avoid", ACCENT, tag == "avoid", Act::Tag("avoid"), "Warn me next time I'm with them (T)"),
            ].into_iter().enumerate() {
                self.button(rect(x0 + i as i32 * (bw + gap), y, if i == 2 { long } else { bw }, bh), icon, label, c, on, act, tip);
            }
        }
        self.cv.clip(before);
    }

    // ---- between matches

    fn draw_session(&mut self, area: Rect) {
        self.max_scroll = 0;
        let v = self.view.clone();
        let pad = self.d(12.0);
        if v.connected != Some(true) {
            // the crosshair searches while it waits
            let t = if v.connected.is_none() { "Connecting to the Riot Client...".to_string() } else { v.message };
            let k = self.anim.wave(1.8);
            let (cx, cy, rad) = ((area.x + area.w / 2) as f32, area.y as f32 + area.h as f32 * 0.32, self.d(30.0) as f32);
            self.cv.circle(cx, cy, rad * (1.2 + 1.3 * k), 1.5 * self.u, BLUE, 0.5 * (1.0 - k));
            self.cv.logo((cx, cy), rad, BLUE, TEXT, 0.9, 1.0, 0.12 * (k * TAU).sin().abs(), 1.0);
            return self.wrap(&t, rect(area.x + pad, cy as i32 + self.d(66.0), area.w - 2 * pad, area.h), self.d(15.0));
        }
        let Some(s) = v.session else {
            return self.waiting(area, 0);
        };
        let th = self.theme();
        let cw = (area.w - 2 * pad).min(self.d(680.0));
        let r = rect(area.x + (area.w - cw) / 2, area.y + pad, cw, 0);
        let (mut y, size, head) = (r.y, self.d(14.0), self.d(26.0));
        let page = th.page;
        let part = |ui: &mut Ui, n: i32| {
            let e = ease_out(ui.anim.enter(("menu", n), n as f32 * 0.09, 0.5));
            (e, ((1.0 - e) * ui.d(24.0) as f32) as i32)
        };

        // your rank, filling up towards the next one
        if let Some(k) = &s.rank {
            let (e, dy) = part(self, 0);
            let h = (area.h / 5).clamp(self.d(56.0), self.d(96.0));
            let b = rect(r.x, y + dy, r.w, h);
            self.cv.round(b, self.d(8.0), th.panel, 1.0);
            let c = rank_col(k.tier);
            let i = h - self.d(14.0);
            let clip = self.cv.clipped();
            self.cv.clip_more(b);
            self.cv.glow((b.x + h / 2 + pad) as f32, (b.y + h / 2) as f32, h as f32 * 1.5, c, 0.3);
            self.cv.clip(clip);
            self.cv.ring_box(b, self.d(8.0), 1.0, th.line, 1.0);
            self.shiny(("me", "rank"), k.icon.as_ref(), rect(b.x + pad, b.y + self.d(7.0), i, i), b, 0.5);
            let (x, end) = (b.x + 2 * pad + i, b.right() - pad);
            let ty = b.y + h / 2 - self.d(27.0);
            self.cv.text(&k.name, rect(x, ty, end - x, self.d(26.0)), self.d(19.0), Bold, TEXT, Left);
            if k.tier > 2 {
                let v = self.anim.glide_from("myrr", 0.0, k.rr as f32, 6.0).round();
                self.cv.text(&format!("{v:.0} RR"), rect(x, ty, end - x, self.d(26.0)), self.d(17.0), Bold, c, Right);
                self.bar("me", rect(x, ty + self.d(29.0), end - x, self.d(8.0)), if s.next_rank.is_some() { k.rr as f32 / 100.0 } else { 1.0 }, c);
                if let Some(n) = &s.next_rank {
                    let t = format!("{} RR to {}", 100 - k.rr, n.name);
                    self.cv.text(&t, rect(x, ty + self.d(39.0), end - x, self.d(18.0)), self.d(12.0), Text, MUTED, Left);
                }
            }
            self.cv.tint(rect(r.x, b.y, r.w, h), page, 1.0 - e);
            y += h;
        }
        if let Some(l) = &s.last {
            let (e, dy) = part(self, 1);
            let h = self.d(88.0);
            self.cv.text("Last ranked match", rect(r.x, y + dy, r.w, head), self.d(13.0), Bold, MUTED, Left);
            self.draw_recap(rect(r.x, y + head + dy, r.w, h), l);
            self.cv.tint(rect(r.x, y + dy, r.w, head + h), page, 1.0 - e);
            y += head + h;
        }
        if s.games.is_empty() {
            let t = "No ranked games tonight. Players show up here when your next ranked match starts.";
            self.wrap(t, rect(r.x, y + pad, r.w, area.bottom() - y), size);
        } else {
            let t = format!("Ranked tonight: {} won, {} lost", s.w, s.l);
            self.cv.text(&t, rect(r.x, y, r.w, head), self.d(13.0), Bold, MUTED, Left);
            y += head;
        }
        // tonight's games pop in, newest first
        let (tw, tile) = (self.d(54.0), self.d(8.0));
        let th_ = tw + self.d(36.0);
        let per = ((r.w + tile) / (tw + tile)).max(1);
        for (i, g) in s.games.iter().enumerate() {
            let (cx, cy) = (r.x + i as i32 % per * (tw + tile), y + i as i32 / per * (th_ + tile));
            if cy + th_ > area.bottom() {
                break;
            }
            let k = self.anim.enter(("tile", &g.mid), 0.25 + i as f32 * 0.06, 0.4);
            let e = ease_out(k);
            let b = rect(cx, cy, tw, th_);
            let hot = self.anim.glide_if(("tileup", &g.mid), self.hot(b), 18.0);
            let up = ((1.0 - e) * self.d(20.0) as f32 - hot * self.d(3.0) as f32) as i32;
            let q = rect(cx, cy + up, tw, th_);
            let c = result_col(g);
            self.cv.round(q, self.d(5.0), mix(th.panel, c, 0.1 + 0.1 * hot), 1.0);
            self.face(g.agent_icon.as_ref(), rect(cx + 1, q.y + 1, tw - 2, tw - 2));
            self.cv.fill(rect(cx + 1, q.y + tw - self.d(3.0), tw - 2, self.d(3.0)), c);
            self.cv.text(result_word(g), rect(cx, q.y + tw + self.d(1.0), tw, self.d(17.0)), self.d(12.0), Bold, c, Center);
            if let Some(n) = g.rr {
                self.cv.text(&format!("{n:+} RR"), rect(cx, q.y + tw + self.d(16.0), tw, self.d(17.0)), self.d(11.0), Bold, MUTED, Center);
            }
            self.cv.tint(q, page, 1.0 - e);
            self.hit(b, Act::None, format!("{}, {}, {}, {}", g.map, g.score, g.kda(), when(g.start)));
        }
        let bw = self.button_w("Refresh") + self.d(18.0);
        let b = rect(area.right() - bw - self.d(8.0), area.bottom() - self.d(34.0), bw, self.d(26.0));
        self.button(b, "\u{E72C}", "Refresh", 0xc3d0f2, false, Act::Refresh, "Look for new games (R)");
    }

    /// Last match, on its map.
    fn draw_recap(&mut self, r: Rect, l: &Recap) {
        let (th, g) = (self.theme(), &l.game);
        let c = result_col(g);
        let clip = self.cv.clipped();
        self.cv.fill(r, th.panel);
        self.cv.clip_more(r);
        let pw = r.w * 6 / 10;
        self.pic(scenery(g.map_icon.as_ref()).as_ref(), rect(r.right() - pw, r.y, pw, r.h), Fit::Cover, 0.75);
        self.cv.fade(rect(r.right() - pw, r.y, pw, r.h), th.panel, 1.0, 0.15);
        self.cv.clip(clip);
        self.cv.fill(rect(r.x, r.y, self.d(4.0), r.h), c);
        self.hit(r, Act::None, format!("{}, {}, {} average combat score", queue_name(&g.queue), when(g.start), g.acs));
        let f = r.h - self.d(14.0);
        let x = r.x + self.d(12.0);
        self.face(g.agent_icon.as_ref(), rect(x, r.y + self.d(7.0), f, f));
        let x = x + f + self.d(12.0);
        let (line, small) = (f / 3, self.d(13.0));
        let mut y = r.y + self.d(7.0);
        let mut e = self.put(x, y, line, &format!("{} {}", result_word(g), g.score), self.d(18.0), c);
        if let Some(n) = g.rr {
            e = self.put(e, y, line, &format!("{n:+} RR"), small, if n >= 0 { GOOD } else { BAD });
        }
        self.cv.text(&g.map, rect(e, y, r.right() - e - self.d(10.0), line), small, Bold, TEXT, Right);
        y += line;
        let place = if l.place == 1 { "Best player in the match".to_string() } else { format!("#{} in the match", l.place) };
        let e = self.put(x, y, line, &format!("K/D/A {}", g.kda()), small, TEXT);
        self.cv.text(&place, rect(e, y, r.right() - e, line), small, Bold, if l.place == 1 { WARN } else { MUTED }, Left);
        y += line;
        // the best player on each side
        let mut x = x;
        for (t, c, side) in [(&l.best_mate, ALLY, "Best teammate"), (&l.best_enemy, ENEMY, "Best enemy")] {
            let Some(t) = t else { continue };
            let who = if t.you { "you" } else { t.name.as_deref().map_or(t.game.agent.as_str(), short_name) };
            let s = format!("{side}: {who}");
            let w = self.cv.width(&s, self.d(12.0), Bold);
            if x + w < r.right() {
                self.hit(rect(x, y, w, line), Act::None, format!("{who}: {}", t.game.kda()));
                x = self.put(x, y, line, &s, self.d(12.0), c);
            }
        }
    }

    /// Centred text over as many lines as it needs.
    fn wrap(&mut self, t: &str, r: Rect, size: i32) {
        let (mut lines, mut cur) = (vec![], String::new());
        for w in t.split_whitespace() {
            let next = if cur.is_empty() { w.to_string() } else { format!("{cur} {w}") };
            if !cur.is_empty() && self.cv.width(&next, size, Bold) > r.w {
                lines.push(std::mem::replace(&mut cur, w.to_string()));
            } else {
                cur = next;
            }
        }
        lines.push(cur);
        let lh = size * 14 / 10;
        for (i, l) in lines.iter().enumerate() {
            self.cv.text(l, rect(r.x, r.y + i as i32 * lh, r.w, lh), size, Bold, TEXT, Center);
        }
    }

    // ---- lists: players, saves, options

    /// Scrolls the list, draws the highlight, and returns each visible row's index and box.
    fn list(&mut self, area: Rect, n: usize, h: i32) -> Vec<(usize, Rect)> {
        let t = self.ti();
        self.max_scroll = (n as i32 * h - area.h).max(0);
        self.sel[t] = self.sel[t].min(n.saturating_sub(1));
        if std::mem::take(&mut self.follow) {
            let y = self.sel[t] as i32 * h;
            self.scroll[t] = self.scroll[t].clamp((y + h - area.h).max(0), y);
        }
        self.scroll[t] = self.scroll[t].clamp(0, self.max_scroll);
        let first = area.y - self.anim.glide(("lscroll", t), self.scroll[t] as f32, 18.0).round() as i32;
        if n > 0 {
            let y = self.anim.glide(("lsel", t), (self.sel[t] as i32 * h) as f32, 22.0).round() as i32;
            let s = rect(area.x + self.d(6.0), first + y, area.w - self.d(12.0), h);
            self.cv.round(s, self.d(5.0), self.theme().sel, 1.0);
            self.cv.ring_box(s, self.d(5.0), self.u.max(1.0), BLUE, 0.7);
            self.cv.fill(rect(s.x, s.y + self.d(4.0), self.d(4.0), h - self.d(8.0)), BLUE);
        }
        let row = |i: usize| (i, rect(area.x + self.d(6.0), first + i as i32 * h, area.w - self.d(12.0), h));
        (0..n).map(row).filter(|(_, r)| r.bottom() > area.y && r.y < area.bottom()).collect()
    }
    /// The row's background; returns how far to push its contents while it slides in.
    fn row_bg(&mut self, i: usize, n: usize, r: Rect) -> i32 {
        let t = self.ti();
        let hot = self.anim.glide_if(("lrow", t, i), self.hot(r) && self.dialog.is_none(), 20.0);
        if self.sel[t] != i {
            self.cv.tint(r, 0xffffff, 0.05 * hot);
            self.cv.fill(rect(r.x, r.bottom() - 1, r.w, 1), self.theme().line);
        }
        self.hit(r, Act::Row(i), "");
        ((1.0 - self.row_in(n)) * -(self.d(26.0) as f32) + hot * self.d(3.0) as f32) as i32
    }
    fn row_in(&mut self, n: usize) -> f32 {
        let t = self.ti();
        ease_out(self.anim.enter(("lin", t, n), 0.04 + n.min(14) as f32 * 0.03, 0.4))
    }
    fn row_done(&mut self, n: usize, r: Rect) {
        let e = self.row_in(n);
        self.cv.tint(rect(r.x - self.d(30.0), r.y, r.w + self.d(30.0), r.h), self.theme().page, 1.0 - e);
    }
    /// Two lines of text in a list row.
    fn lines(&self, x: i32, r: Rect, w: i32, a: &str, ac: Col, b: &str, bc: Col) {
        self.cv.text(a, rect(x, r.y + r.h * 8 / 100, w, r.h * 46 / 100), self.d(14.0), Bold, ac, Left);
        self.cv.text(b, rect(x, r.y + r.h * 52 / 100, w, r.h * 38 / 100), self.d(12.0), Text, bc, Left);
    }

    fn draw_players(&mut self, area: Rect) {
        let (bar, h, pad) = (self.d(42.0), self.d(42.0), self.d(10.0));
        let rows: Vec<_> = self.shown_people().into_iter().cloned().collect();
        let foot = if rows.is_empty() { 0 } else { self.d(46.0) };
        let list = rect(area.x, area.y + bar, area.w, area.h - bar - foot);
        self.cv.clip(list);
        if rows.is_empty() {
            let t = if self.filter.is_empty() { "Players you meet show up here" } else { "Nobody matches your search" };
            self.wrap(t, rect(list.x + pad, list.y + list.h / 3, list.w - 2 * pad, self.d(60.0)), self.d(15.0));
        }
        for (n, (i, r)) in self.list(list, rows.len(), h).into_iter().enumerate() {
            let p = &rows[i].1;
            let last = p.met.first();
            let dx = self.row_bg(i, n, r);
            let mut x = r.x + self.d(10.0) + dx;
            let icon = last.and_then(|m| m.agent.as_deref()).and_then(|a| self.agent_icon(a));
            let f = h - self.d(8.0);
            self.face(icon.as_ref(), rect(x, r.y + self.d(4.0), f, f));
            x += f + self.d(10.0);
            let mut e = r.right() - pad;
            let tag = match p.tag.as_str() {
                "avoid" => Some(Tag::new("AVOID", ACCENT, "You marked them WinTrader/avoid")),
                "good" => Some(Tag::new("GOOD", GOOD, "You marked them good")),
                _ => None,
            };
            if let Some(t) = tag {
                let ch = self.d(18.0);
                let w = self.chip_w(&t.label, ch);
                e -= w;
                self.chip(rect(e, r.y + (h - ch) / 2, w, ch), &t, Act::Row(i));
                e -= pad;
            }
            let name = p.name.as_deref().map_or("Hidden name", short_name);
            let (under, c) = if !p.note.is_empty() {
                (format!("Note: {}", p.note), WARN)
            } else if let Some(m) = last {
                (format!("Met {}, last {} {}", times(p.met.len()), when(m.t), if m.same { "on your team" } else { "against you" }), MUTED)
            } else {
                (String::new(), MUTED)
            };
            self.lines(x, r, e - x, name, TEXT, &under, c);
            self.row_done(n, r);
        }
        self.cv.clip(area);
        if foot > 0 {
            self.button_bar(rect(area.x, area.bottom() - foot, area.w, foot), &[
                ("\u{E70F}", "Note", 0xc3d0f2, Act::Note, "Write something about them (N)"),
                ("\u{E8E1}", "Good", GOOD, Act::Tag("good"), "Mark them as a good player (T)"),
                ("\u{E8E0}", "WinTrader/avoid", ACCENT, Act::Tag("avoid"), "Warn me next time I'm with them (T)"),
                ("\u{E74D}", "Clear", MUTED, Act::Clear, "Remove the note and mark (Del)"),
            ]);
        }
        let th = self.theme();
        let r = rect(area.x, area.y, area.w, bar);
        self.cv.fill(r, th.page);
        let sr = rect(r.x + self.d(6.0), r.y + self.d(7.0), r.w - self.d(12.0), bar - self.d(13.0));
        let hot = self.anim.glide_if("search", self.hot(sr), 18.0);
        self.cv.round(sr, self.d(6.0), mix(th.panel, th.chip, hot), 1.0);
        self.cv.ring_box(sr, self.d(6.0), 1.0, mix(th.line, BLUE, hot), 1.0);
        let (t, c) = if self.filter.is_empty() { ("Search by name or note", MUTED) } else { (self.filter.as_str(), WARN) };
        self.cv.text("\u{E721}", rect(sr.x + pad, sr.y, self.d(16.0), sr.h), self.d(13.0), Icon, MUTED, Left);
        self.cv.text(t, rect(sr.x + pad + self.d(22.0), sr.y, sr.w - 2 * pad - self.d(22.0), sr.h), self.d(13.0), Bold, c, Left);
        self.hit(r, Act::Search, "");
    }

    fn draw_saves(&mut self, area: Rect) {
        let (h, pad) = (self.d(46.0), self.d(14.0));
        let Some(l) = self.saves.clone() else { return self.waiting(area, 0) };
        let rows: Vec<_> = self.save_rows().into_iter().cloned().collect();
        let sel = self.sel[self.ti()].min(rows.len());
        let mut area = rect(area.x, area.y + self.d(6.0), area.w, area.h - self.d(6.0));
        if self.view.game_open {
            let b = self.d(28.0);
            let t = "Close VALORANT before loading a save";
            self.cv.text(t, rect(area.x + pad, area.y, area.w - 2 * pad, b), self.d(13.0), Bold, WARN, Left);
            area = rect(area.x, area.y + b, area.w, area.h - b);
        }
        let mut bar = vec![];
        if sel > 0 {
            bar.push(("\u{E896}", "Load", GOOD, Act::Open, "Put these settings on your account (Enter)"));
            bar.push(("\u{E74D}", "Delete", BAD, Act::Delete, "Del"));
        }
        if l.can_undo {
            bar.push(("\u{E7A7}", "Undo load", WARN, Act::Undo, "Put your settings back how they were before the last load (U)"));
        }
        let foot = if bar.is_empty() { 0 } else { self.d(46.0) };
        let list = rect(area.x, area.y, area.w, area.h - foot);
        self.cv.clip(list);
        for (n, (i, r)) in self.list(list, rows.len() + 1, h).into_iter().enumerate() {
            let x = r.x + pad + self.row_bg(i, n, r);
            let w = r.right() - x - pad;
            if i == 0 {
                self.cv.text("+ Save my settings now", rect(x, r.y, w, h), self.d(14.0), Bold, GOOD, Left);
            } else {
                let s = &rows[i - 1];
                let date = chrono::NaiveDateTime::parse_from_str(&s.created, "%Y-%m-%dT%H:%M:%S").map(|d| d.format("%b %d, %H:%M").to_string());
                let mut under = date.unwrap_or_default();
                if s.auto {
                    under += " · automatic backup";
                }
                if s.video {
                    under += " · with video";
                }
                if s.puuid != l.puuid {
                    under += &format!(" · from {}", s.account);
                }
                self.lines(x, r, w, s.title(), if s.auto { MUTED } else { TEXT }, &under, MUTED);
            }
            self.row_done(n, r);
        }
        self.cv.clip(rect(area.x, area.y, area.w, area.h));
        if foot > 0 {
            self.button_bar(rect(area.x, area.bottom() - foot, area.w, foot), &bar);
        }
    }

    fn draw_options(&mut self, area: Rect) {
        let (h, pad) = (self.d(46.0), self.d(14.0));
        let size = self.d(14.0);
        let area = rect(area.x, area.y + self.d(6.0), area.w, area.h - self.d(6.0));
        for (n, (i, r)) in self.list(area, OPTIONS.len(), h).into_iter().enumerate() {
            let o = &OPTIONS[i];
            let x = r.x + pad + self.row_bg(i, n, r);
            let mut e = r.right() - pad;
            if !o.flag.is_empty() {
                // the knob slides over and the colour follows
                let on = self.anim.glide_if(("knob", o.flag), self.flag(o.flag), 20.0);
                let vh = self.d(22.0);
                let (vy, w) = (r.y + (h - vh) / 2, vh * 9 / 5);
                e -= w;
                self.cv.round(rect(e, vy, w, vh), vh / 2, mix(self.theme().chip, GOOD, on), 1.0);
                let half = vh as f32 / 2.0;
                self.cv.dot(lerp(e as f32 + half, (e + w) as f32 - half, on), vy as f32 + half, vh as f32 * 0.36, mix(MUTED, INK, on));
            } else {
                let mut load = None;
                let (t, c) = match o.name {
                    "Background" => (self.theme().name.to_string(), TEXT),
                    "Hotkey" if self.hotkey.failed.load(Ordering::SeqCst) => (format!("{} is taken", self.hotkey_label()), BAD),
                    "Hotkey" => (self.hotkey_label().to_string(), TEXT),
                    _ => match (&self.update, &self.release) {
                        (Update::Checking, _) => ("Checking".into(), MUTED),
                        (Update::Downloading(p), _) => {
                            load = Some(*p as f32);
                            (format!("{:.0}%", p * 100.0), INFO)
                        }
                        (Update::Done, _) => ("Installed".into(), GOOD),
                        (_, Some(n)) => (format!("Get {}", n.tag), INFO),
                        _ if !self.update_note.is_empty() => (self.update_note.clone(), GOOD),
                        _ => (format!("v{VERSION}"), MUTED),
                    },
                };
                if let Some(p) = load {
                    self.bar("update", rect(r.x + pad, r.bottom() - self.d(5.0), r.w - 2 * pad, self.d(3.0)), p, INFO);
                }
                let w = self.cv.width(&t, size, Bold);
                e -= w;
                let p = ease_out(self.anim.enter(("value", o.name, &t), 0.0, 0.3));
                let dy = ((1.0 - p) * self.d(8.0) as f32) as i32;
                self.cv.text(&t, rect(e, r.y + dy, w + 2, h), size, Bold, mix(self.theme().page, c, p), Left);
            }
            self.lines(x, r, e - x - self.d(6.0), o.name, TEXT, o.about, MUTED);
            self.row_done(n, r);
        }
        let y = area.y + OPTIONS.len() as i32 * h + self.d(10.0) - self.scroll[self.ti()];
        if let Some(n) = self.release.as_ref().map(|r| r.notes.clone()) {
            let lh = self.d(20.0);
            let clean = |l: &str| l.trim_matches(|c: char| "#*-• ".contains(c)).replace("**", "").replace('`', "");
            for (i, l) in n.lines().map(clean).filter(|l| !l.is_empty()).take(5).enumerate() {
                self.cv.text(&l, rect(area.x + pad, y + i as i32 * lh, area.w - 2 * pad, lh), self.d(13.0), Text, MUTED, Left);
            }
        } else if updater::from_checkout() {
            let r = rect(area.x + pad, y, area.w - 2 * pad, self.d(20.0));
            self.cv.text("Built from source: update with git pull", r, self.d(12.0), Text, self.theme().dim, Left);
        }
    }

    // ---- questions

    fn draw_dialog(&mut self, w: i32, h: i32) {
        // the window behind it dims and comes back
        let dim = self.anim.glide_if("dim", self.dialog.is_some(), 16.0);
        self.cv.tint(rect(0, 0, w, h), 0x04060d, 0.62 * dim);
        if self.dialog.is_none() {
            return;
        }
        let th = self.theme();
        self.hit(rect(0, 0, w, h), Act::None, "");
        let (pad, line, size) = (self.d(16.0), self.d(26.0), self.d(14.0));
        let load = matches!(self.dialog, Some(Dialog::Load { .. }));
        let cw = (w - self.d(16.0)).min(self.d(440.0));
        let (per, tile_h) = (3, self.d(50.0));
        let tile = (cw - 2 * pad) / per;
        let bh = self.d(34.0);
        let ch = pad * 2 + line * 2 + self.d(12.0) + bh + if load { tile_h * 2 + self.d(8.0) } else { 0 };
        let e = ease_out(self.anim.enter("dialog", 0.0, 0.32));
        let r = rect((w - cw) / 2, (h - ch) / 2 + ((1.0 - e) * self.d(46.0) as f32) as i32, cw, ch);
        let (before, bx, by) = self.cv.grab(if e < 1.0 { r } else { rect(0, 0, 0, 0) });
        self.sheet = Some(r);
        self.cv.round(r, self.d(10.0), th.panel, 1.0);
        self.cv.ring_box(r, self.d(10.0), self.u.max(1.0), BLUE, 0.6);
        let mut y = r.y + pad;
        let (x0, iw) = (r.x + pad, cw - 2 * pad);
        let row = |y: i32| rect(x0, y, iw, line);

        // take what's needed out first: drawing needs the rest of `self`
        let mut tiles = vec![];
        let (title, second, col) = match self.dialog.as_ref().unwrap() {
            Dialog::Confirm { title, detail, .. } => (title.clone(), detail.clone(), MUTED),
            Dialog::Input { title, hint, buf, .. } if buf.is_empty() => (title.clone(), format!("|{hint}"), th.dim),
            Dialog::Input { title, buf, .. } => (title.clone(), format!("{buf}|"), WARN),
            Dialog::Load { title, diff, on, .. } => {
                let names = ["Sensitivity", "Crosshair", "Keybinds", "Audio", "General", "Video"];
                let changes = |i: usize| diff.as_ref()?.as_ref().ok()?.get(i).map(|x| x.1);
                for i in 0..6 {
                    tiles.push((names[i], on[i], changes(i)));
                }
                let any = (0..6).any(|i| changes(i).flatten().unwrap_or(0) > 0);
                match diff {
                    None => (title.clone(), "Checking what would change...".into(), INFO),
                    Some(Err(e)) => (title.clone(), format!("Couldn't compare: {}", e.msg), WARN),
                    Some(Ok(_)) if any => (title.clone(), "Backed up first, so you can undo".into(), MUTED),
                    Some(Ok(_)) => (title.clone(), "Same as your settings now".into(), GOOD),
                }
            }
        };
        self.cv.text(&title, row(y), size + self.d(2.0), Bold, TEXT, Left);
        y += line;
        // while typing, keep the end of a long line in view
        let typing = matches!(self.dialog, Some(Dialog::Input { .. }));
        let mut shown = second.as_str();
        if typing {
            while self.cv.width(shown, size, Bold) > iw - self.d(16.0) && shown.chars().count() > 1 {
                shown = &shown[shown.chars().next().map_or(0, char::len_utf8)..];
            }
            let f = row(y + self.d(3.0));
            self.cv.round(f, self.d(5.0), th.page, 1.0);
            self.cv.ring_box(f, self.d(5.0), 1.0, BLUE, 0.8);
            self.cv.text(shown, rect(f.x + self.d(8.0), f.y, f.w - self.d(12.0), f.h), size, Bold, col, Left);
        } else {
            self.cv.text(shown, row(y), size, Text, col, Left);
        }
        y += line + self.d(4.0);
        for (i, (name, on, n)) in tiles.into_iter().enumerate() {
            let k = i as i32;
            let tr = rect(x0 + k % per * tile, y + k / per * tile_h, tile, tile_h).inset(self.d(3.0));
            let lit = self.anim.glide_if(("part", i), on, 18.0);
            let hot = self.anim.glide_if(("parth", i), self.hot(tr), 18.0);
            self.cv.round(tr, self.d(6.0), mix(mix(th.chip, GOOD, 0.22 * lit), 0xffffff, 0.06 * hot), 1.0);
            self.cv.ring_box(tr, self.d(6.0), 1.5 * self.u, GOOD, lit);
            self.cv.text(name, rect(tr.x, tr.y + self.d(4.0), tr.w, tr.h / 2), self.d(13.0), Bold, mix(MUTED, TEXT, lit), Center);
            let (t, c) = match n {
                Some(Some(0)) => ("same".to_string(), MUTED),
                Some(Some(1)) => ("1 change".to_string(), WARN),
                Some(Some(n)) => (format!("{n} changes"), WARN),
                Some(None) => ("not saved".into(), MUTED),
                None => (String::new(), MUTED),
            };
            self.cv.text(&t, rect(tr.x, tr.y + tr.h / 2, tr.w, tr.h / 2 - self.d(3.0)), self.d(12.0), Text, c, Center);
            self.hit(tr, Act::Part(i), if on { "Click to leave this out" } else { "Click to load this too" });
        }
        let bw = (iw - self.d(10.0)) / 2;
        let y = r.bottom() - pad - bh;
        let (yes, danger) = match self.dialog.as_ref().unwrap() {
            Dialog::Confirm { act: Act::Dodge, .. } => ("Dodge (Y)", true),
            Dialog::Confirm { act: Act::Delete, .. } => ("Delete (Y)", true),
            Dialog::Confirm { act: Act::Undo, .. } => ("Undo", false),
            Dialog::Confirm { act: Act::Clear, .. } => ("Clear", false),
            Dialog::Confirm { act: Act::Open, .. } => ("Install", false),
            Dialog::Confirm { .. } => ("Yes", false),
            Dialog::Input { then: Then::Search, .. } => ("Search", false),
            Dialog::Input { .. } => ("Save", false),
            Dialog::Load { .. } => ("Load", false),
        };
        self.button(rect(x0, y, bw, bh), "", yes, if danger { ACCENT } else { GOOD }, true, Act::Yes, "");
        self.button(rect(x0 + iw - bw, y, bw, bh), "", "Cancel", 0xc3d0f2, false, Act::No, "");
        self.cv.pic(&before, bx, by, 1.0 - e);
    }

    // ---- start-up

    /// Light gathers, the ring draws itself, the four lines shoot in from the edges and lock,
    /// a shockwave goes out, and the name lands letter by letter.
    fn draw_splash(&mut self, w: i32, h: i32, t: f32) {
        let span = |a: f32, b: f32| ((t - a) / (b - a)).clamp(0.0, 1.0);
        let (wf, hf) = (w as f32, h as f32);
        let (cx, cy, rad) = splash_spot(w, h);
        let hit = 0.62;
        let page = self.theme().page;

        // light behind it swells, and jumps when the lines lock
        let flash = if t > hit { (-(t - hit) * 7.0).exp() } else { 0.0 };
        self.cv.glow(cx, cy, rad * 4.2, 0x3a5fd0, 0.42 * ease_out(span(0.0, 0.7)) + 0.4 * flash);
        self.cv.glow(cx, cy, rad * 2.0, 0x8a5cf0, 0.25 * ease_out(span(0.2, 0.8)));

        // sparks: drawn in first, thrown out by the shot
        for i in 0..42 {
            let f = |k: f32| (((i as f32 + 1.0) * k).sin() * 4375.85).rem_euclid(1.0);
            let turn = (i as f32 / 42.0 + f(12.99) * 0.06) * TAU;
            let (dist, size, a) = if t < hit {
                let p = ease_in_out(span(0.05 + f(7.7) * 0.2, hit));
                (lerp(rad * (3.0 + 2.5 * f(3.3)), rad * 0.9, p), 1.2 + f(5.1), 0.7 * p * (1.0 - span(hit - 0.08, hit)))
            } else {
                let p = ease_out(span(hit, hit + 0.55 + 0.4 * f(9.1)));
                (rad * (1.0 + (1.2 + 2.6 * f(3.3)) * p), 2.6 - 1.6 * p, 1.0 - p)
            };
            let c = if i % 3 == 0 { 0xffffff } else if i % 3 == 1 { BLUE } else { 0xb794ff };
            self.cv.disc(cx + turn.cos() * dist, cy + turn.sin() * dist, size * self.u, c, a);
        }

        // the four lines fly in from the window's edges, leaving a trail
        let fly = ease_in_out(span(0.18, hit));
        if t < hit {
            for (dx, dy, far) in [(0.0, -1.0, cy), (0.0, 1.0, hf - cy), (-1.0, 0.0, cx), (1.0, 0.0, wf - cx)] {
                let at = |f: f32| lerp(far + rad, rad * 0.85, f);
                let (head, tail) = (at(fly), at(ease_in_out(span(0.27, hit + 0.09))));
                let (wide, half) = (rad * 0.1, rad * 0.27);
                let (n, long) = ((wide * 2.0) as i32, (tail - head) as i32);
                let (x, y) = (cx + dx * head, cy + dy * head);
                // the trail fades out behind it
                if dx == 0.0 {
                    let t = rect((cx - wide) as i32, if dy < 0.0 { y as i32 - long } else { y as i32 }, n, long);
                    self.cv.fade_down(t, BLUE, if dy < 0.0 { 0.0 } else { 0.8 }, if dy < 0.0 { 0.8 } else { 0.0 });
                    self.cv.tint(rect((cx - wide) as i32, (y - half) as i32, n, (half * 2.0) as i32), TEXT, 1.0);
                } else {
                    let t = rect(if dx < 0.0 { x as i32 - long } else { x as i32 }, (cy - wide) as i32, long, n);
                    self.cv.fade(t, BLUE, if dx < 0.0 { 0.0 } else { 0.8 }, if dx < 0.0 { 0.8 } else { 0.0 });
                    self.cv.tint(rect((x - half) as i32, (cy - wide) as i32, (half * 2.0) as i32, n), TEXT, 1.0);
                }
            }
        }
        // the ring draws itself, then everything kicks
        let sweep = ease_in_out(span(0.08, 0.58));
        let kick = 1.0 + 0.16 * flash;
        let dot = ease_pop(span(hit - 0.05, hit + 0.25));
        let out = if t < hit { 60.0 } else { 0.22 * flash };
        if sweep > 0.0 {
            self.cv.logo((cx, cy), rad * kick, mix(BLUE, 0xffffff, 0.75 * flash), TEXT, 1.0, sweep, out, dot);
            if sweep < 1.0 {
                let a = sweep * TAU;
                self.cv.glow(cx + a.sin() * rad * 0.8, cy - a.cos() * rad * 0.8, rad * 0.5, 0xffffff, 0.9);
            }
        }
        if fly >= 1.0 {
            for (delay, reach, a) in [(0.0, 3.4, 0.75), (0.09, 2.3, 0.45)] {
                let p = span(hit + delay, hit + delay + 0.7);
                let q = ease_out(p);
                self.cv.circle(cx, cy, rad * (1.0 + reach * q), rad * 0.09 * (1.0 - q) + 1.0, BLUE, a * (1.0 - p));
            }
        }
        // v a l s e t
        let size = (rad * 0.72) as i32;
        let word = ["v", "a", "l", "s", "e", "t"];
        let gap = size / 9;
        let ws: Vec<i32> = word.iter().map(|c| self.cv.width(c, size, Bold)).collect();
        let total: i32 = ws.iter().sum::<i32>() + gap * 5;
        let (mut x, y) = (cx as i32 - total / 2, (cy + rad * 1.45) as i32);
        for (i, c) in word.iter().enumerate() {
            let p = span(hit + 0.1 + i as f32 * 0.045, hit + 0.45 + i as f32 * 0.045);
            if p > 0.0 {
                let e = ease_pop(p);
                let dy = ((1.0 - e) * size as f32 * 0.7) as i32;
                let col = mix(page, if i < 3 { TEXT } else { BLUE }, ease_out(p));
                self.cv.text(c, rect(x, y + dy, ws[i] + 4, size * 3 / 2), size, Bold, col, Left);
            }
            x += ws[i] + gap;
        }
        let p = ease_out(span(hit + 0.35, hit + 0.85));
        let lw = (total as f32 * p) as i32;
        self.cv.fill(rect(cx as i32 - lw / 2, y + size * 3 / 2 + self.d(4.0), lw, self.d(2.0)), mix(page, BLUE, 0.8));
        // a white flash at the moment of the shot
        self.cv.tint(rect(0, 0, w, h), 0xbfd0ff, 0.22 * flash * flash);
    }

    /// The window fades in behind the logo while it flies up to its place in the header.
    fn draw_opening(&mut self, w: i32, h: i32, p: f32) {
        let page = self.theme().page;
        let (cx, cy, rad) = splash_spot(w, h);
        self.cv.tint(rect(0, 0, w, h), page, 1.0 - ease_out(p * 1.15));
        let e = ease_in_out(p);
        let (tx, ty, tr) = self.logo_spot(w, self.d(38.0)).unwrap_or((cx, cy, rad * 1.8));
        let a = if self.logo_spot(w, self.d(38.0)).is_some() { 1.0 } else { 1.0 - e };
        // up first, then across: a small arc looks better than a straight line
        let (x, y) = (lerp(cx, tx, e), lerp(cy, ty, ease_in_out((p * 1.12).min(1.0))));
        self.cv.glow(x, y, rad * 4.2 * (1.0 - e) + 1.0, 0x3a5fd0, 0.42 * (1.0 - e));
        self.cv.logo((x, y), lerp(rad, tr, e), BLUE, TEXT, a, 1.0, 0.0, 1.0);
    }
}

fn splash_spot(w: i32, h: i32) -> (f32, f32, f32) {
    (w as f32 / 2.0, h as f32 * 0.42, (w.min(h) as f32 * 0.13).clamp(12.0, 130.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{isolate, Demo};
    use crate::live::Live;
    use std::sync::Arc;
    use std::time::Duration;

    /// Draws every screen at many sizes on the simulated match, moving the mouse over all of it.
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
        let settle = |ui: &mut Ui, w, h| {
            for _ in 0..60 {
                ui.on_wake();
                ui.anim.fake = ui.anim.fake.map(|t| t + 0.05);
                ui.draw(w, h);
                std::thread::sleep(Duration::from_millis(if shots.is_some() { 12 } else { 0 }));
            }
            ui.toast = None;
            ui.draw(w, h);
        };
        // the same without news from the match
        let step = |ui: &mut Ui, w, h| {
            for _ in 0..60 {
                ui.img.collect();
                ui.anim.fake = ui.anim.fake.map(|t| t + 0.05);
                ui.draw(w, h);
                std::thread::sleep(Duration::from_millis(if shots.is_some() { 12 } else { 0 }));
            }
        };
        let until = std::time::Instant::now() + Duration::from_secs(25);
        let full = |ui: &Ui| ui.view.board.as_ref().is_some_and(|b| b.teams.len() == 2 && b.teams.iter().flat_map(|t| &t.players).all(|p| !p.loading && !p.stats_loading));
        let mut skip = 0;
        while !full(&ui) {
            assert!(std::time::Instant::now() < until, "the simulated match never filled in");
            ui.on_wake();
            if skip % 60 == 0 && ui.view.board.as_ref().is_none_or(|b| b.phase == Phase::Select) {
                demo.skip();
            }
            skip += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
        let board = ui.view.board.clone().unwrap();
        let id = board.teams[1].players[0].puuid.clone();
        let sizes = [(1, 1), (120, 60), (244, 190), (300, 360), (340, 900), (440, 560), (860, 420), (1900, 1000)];
        for skins in [false, true] {
            ui.prefs["show_skins"] = skins.into();
            for pick in [None, Some(id.clone())] {
                ui.pick = pick.clone();
                for (w, h) in sizes {
                    ui.draw(w, h);
                    for y in (0..h).step_by(37) {
                        for x in (0..w).step_by(89) {
                            if ui.mouse_move(x, y) {
                                ui.draw(w, h);
                            }
                        }
                    }
                    ui.mouse_move(-1, -1);
                }
                settle(&mut ui, 440, 560);
                shot(&ui, &format!("board_{}{}", if skins { "skins" } else { "plain" }, if pick.is_some() { "_picked" } else { "" }));
            }
        }
        ui.pick = None;
        settle(&mut ui, 340, 900);
        shot(&ui, "board_tall");
        for (n, w, h) in [("small", 300, 360), ("wide", 860, 420), ("short", 440, 400)] {
            settle(&mut ui, w, h);
            shot(&ui, &format!("board_{n}"));
        }
        if shots.is_some() {
            for (i, p) in board.teams.iter().flat_map(|t| &t.players).enumerate() {
                ui.pick = Some(p.puuid.clone());
                step(&mut ui, 1586, 992);
                shot(&ui, &format!("who_{i}"));
            }
            // how long one frame of the biggest picture takes, with everything moving
            let n = std::time::Instant::now();
            for _ in 0..60 {
                ui.anim.fake = ui.anim.fake.map(|t| t + 0.016);
                ui.draw(1586, 992);
            }
            println!("frame: {:.2} ms", n.elapsed().as_secs_f64() * 1000.0 / 60.0);
            for p in board.teams.iter().flat_map(|t| &t.players) {
                ui.pick = Some(p.puuid.clone());
                step(&mut ui, 960, 620); // load the pictures first
            }
            let t0 = ui.anim.fake.unwrap();
            (ui.splash, ui.pick, ui.greeted) = (Some(t0), None, String::new());
            for i in 0..230 {
                ui.anim.fake = Some(t0 + i as f64 * 0.04);
                match i {
                    85 => ui.pick = Some(id.clone()),
                    115 => ui.pick = board.teams[0].players.iter().find(|p| p.name.starts_with("mochi")).map(|p| p.puuid.clone()),
                    145 => ui.go(Tab::Players),
                    170 => ui.go(Tab::Options),
                    195 => ui.go(Tab::Live),
                    _ => {}
                }
                std::thread::sleep(Duration::from_millis(10));
                ui.img.collect();
                ui.draw(960, 620);
                shot(&ui, &format!("film_{i:03}"));
            }
        }
        ui.pick = Some(id.clone());
        for (n, w, h) in [("full", 1586, 992), ("medium", 900, 640)] {
            settle(&mut ui, w, h);
            shot(&ui, &format!("board_{n}"));
        }
        ui.pick = None;
        ui.mouse_move(100, 150);
        settle(&mut ui, 440, 560);
        assert!(ui.hover.is_some());
        shot(&ui, "board_tip");
        ui.mouse_move(-1, -1);

        let parts = vec![("sens", Some(0)), ("crosshair", Some(3)), ("keybinds", Some(12)), ("audio", Some(0)), ("general", Some(1)), ("video", None)];
        let load = |diff| Dialog::Load { id: "x".into(), title: "Load \"main\"?".into(), diff, on: [false, true, true, false, true, false], touched: false };
        for t in TABS {
            ui.tab = t;
            for (w, h) in sizes {
                for d in [None, Some(load(None)), Some(load(Some(Ok(parts.clone())))), Some(load(Some(err("no"))))] {
                    ui.dialog = d;
                    ui.draw(w, h);
                }
            }
            ui.dialog = None;
        }
        ui.tab = Tab::Saves;
        ui.dialog = Some(load(Some(Ok(parts.clone()))));
        settle(&mut ui, 440, 560);
        shot(&ui, "load");
        settle(&mut ui, 300, 360);
        shot(&ui, "load_small");
        ui.dialog = None;
        let save = |label: &str, puuid: &str, account: &str, auto| crate::saves::Snap {
            path: Default::default(), id: label.into(), label: label.into(), puuid: puuid.into(), account: account.into(),
            created: "2026-12-20T18:30:00".into(), auto, video: !auto,
        };
        let saves = vec![save("main", "a", "You#one", false), save("low sens", "b", "Alt#two", false), save("Before your last load", "a", "You#one", true)];
        for (t, n) in [(Tab::Players, "players"), (Tab::Saves, "saves"), (Tab::Options, "options")] {
            ui.go(t);
            settle(&mut ui, 440, 560);
            if t == Tab::Saves {
                ui.saves = Some(crate::saves::Listing { account: Some("You#one".into()), puuid: "a".into(), saves: saves.clone(), can_undo: true });
                ui.sel[ui.ti()] = 1;
                step(&mut ui, 440, 560);
            }
            shot(&ui, n);
        }
        // the menus come round again after the match
        ui.go(Tab::Live);
        ui.view.board = None;
        step(&mut ui, 440, 560);
        shot(&ui, "menu");
        step(&mut ui, 1586, 992);
        shot(&ui, "menu_full");
        // the whole start-up, on a window that's tiny, normal and big
        for (n, w, h) in [("tiny", 60, 40), ("normal", 440, 560), ("full", 1586, 992)] {
            let t0 = ui.anim.fake.unwrap();
            ui.splash = Some(t0);
            for i in 0..=24 {
                ui.anim.fake = Some(t0 + i as f64 * 0.1);
                ui.draw(w, h);
                shot(&ui, &format!("splash_{n}_{i:02}"));
            }
            assert!(ui.splash.is_none());
        }
        ui.hotkey.stop();
    }
}
