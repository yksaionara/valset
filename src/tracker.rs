//! Turns Riot's data into what the window shows: the match board and your session.
use crate::people::Memo;
use crate::riot::*;
use crate::tables::Tables;
use crate::util::*;
use std::collections::{BTreeMap, HashMap, HashSet};

pub const FORM: usize = 3; // the newest games: shown as W and L
pub const RECENT: usize = 15; // ranked games K/D and HS% come from: about what Riot lets us download in agent select
// possible win trader: died TRADE_DIFF or more times over their kills in this many losses, out of
// their last FORM games or out of all RECENT
const TRADE_DIFF: i64 = 10;
const TRADE_FORM: usize = 2;
const TRADE_RECENT: usize = 4;
const SESSION_GAP_H: f64 = 2.5; // games further apart than this start a new session

pub fn queue_name(q: &str) -> &str {
    match q {
        "competitive" => "Competitive",
        "unrated" => "Unrated",
        "swiftplay" => "Swift",
        "spikerush" => "Spike",
        "deathmatch" => "DM",
        "hurm" => "TDM",
        "ggteam" => "Escalate",
        "premier" => "Premier",
        "" => "Custom",
        x => x,
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Game {
    pub mid: String,
    pub k: i64,
    pub d: i64,
    pub a: i64,
    pub acs: i64,
    pub hs: Option<i64>,
    pub won: bool,
    pub score: String,
    pub agent: String,
    pub agent_icon: Option<String>,
    pub map: String,
    pub map_icon: Option<String>,
    pub queue: String,
    pub start: i64,
    pub rr: Option<i64>,
    /// this match ranked you up: your old rank and the new one
    pub up: Option<(Rank, Rank)>,
}
impl Game {
    fn moved(&mut self, m: Option<&RrMove>, t: &Tables) {
        self.rr = m.map(|m| m.rr);
        self.up = m.filter(|m| m.ranked_up()).map(|m| (rank(t, m.before, 0), rank(t, m.after, 0)));
    }
    pub fn kda(&self) -> String {
        format!("{}/{}/{}", self.k, self.d, self.a)
    }
    /// Deathmatch has no team win or loss.
    pub fn counts(&self) -> bool {
        self.queue != "deathmatch"
    }
}

pub fn pct(a: i64, b: i64) -> Option<i64> {
    (b > 0).then(|| (100.0 * a as f64 / b as f64).round() as i64)
}

pub fn player_game(d: &Match, mid: &str, id: &str, t: &Tables) -> Option<Game> {
    let p = d.players.iter().find(|p| p.subject == id)?;
    let st = p.stats.clone().unwrap_or_default();
    let [h, b, l] = d.shots.get(id).copied().unwrap_or_default();
    let mine = d.teams.iter().find(|x| Some(&x.team_id) == p.team_id.as_ref());
    let other = d.teams.iter().find(|x| Some(&x.team_id) != p.team_id.as_ref());
    let rounds = |x: Option<&Team>| x.and_then(|x| x.rounds_won).map_or("?".into(), |n| n.to_string());
    let agent = p.character_id.as_deref().and_then(|a| t.agent(a));
    let map = d.info.map_id.as_ref().and_then(|m| t.maps.get(m));
    Some(Game {
        mid: mid.into(),
        k: st.kills,
        d: st.deaths,
        a: st.assists,
        acs: if st.rounds_played > 0 { (st.score as f64 / st.rounds_played as f64).round() as i64 } else { 0 },
        hs: pct(h, h + b + l),
        won: mine.and_then(|x| x.won).unwrap_or(false),
        score: format!("{}-{}", rounds(mine), rounds(other)),
        agent: agent.map_or("?".into(), |a| a.name.clone()),
        agent_icon: agent.and_then(|a| a.icon.clone()),
        map: map.map_or("?".into(), |m| m.name.clone()),
        map_icon: map.and_then(|m| m.icon.clone()),
        queue: d.info.queue.clone().unwrap_or_default(),
        start: d.info.game_start_millis.unwrap_or(0),
        rr: None,
        up: None,
    })
}

#[derive(Clone, Default, Debug)]
pub struct Recent {
    pub kd: Option<f64>,
    pub hs: Option<i64>,
    pub games: Vec<Game>,
    pub mates: HashSet<String>,
    pub main: Option<String>,
    pub full: bool, // all RECENT are in (or all they have): K/D and HS% don't change any more
}

/// Everything they did in their ranked games this act, as far as it's been loaded.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Tally {
    pub games: usize,
    pub total: usize,
    pub done: bool,
    pub k: i64,
    pub d: i64,
    pub head: i64,
    pub hits: i64,
}
impl Tally {
    pub fn add(&mut self, [k, d, head, hits]: [i64; 4]) {
        self.games += 1;
        (self.k, self.d, self.head, self.hits) = (self.k + k, self.d + d, self.head + head, self.hits + hits);
    }
}

/// K/D, HS%, results and who they queued with, from these competitive games (newest first).
pub fn recent_stats(api: &dyn Api, id: &str, hist: &[Hist], t: &Tables) -> R<Recent> {
    let (mut games, mut mates) = (vec![], HashSet::new());
    for h in hist {
        let Some(d) = api.details(&h.mid)? else { continue };
        let Some(g) = player_game(&d, &h.mid, id, t) else { continue };
        games.push(g);
        // match details list every player's party, so this is who they actually queued with
        mates.extend(party(&d, id));
    }
    Ok(recent(games, mates))
}

pub fn recent(games: Vec<Game>, mates: HashSet<String>) -> Recent {
    let mut out = Recent { games, mates, ..Default::default() };
    let (k, dd): (i64, i64) = out.games.iter().fold((0, 0), |s, g| (s.0 + g.k, s.1 + g.d));
    if k + dd > 0 {
        out.kd = Some(k as f64 / dd.max(1) as f64);
    }
    let hs: Vec<i64> = out.games.iter().filter_map(|g| g.hs).collect();
    if !hs.is_empty() {
        out.hs = Some((hs.iter().sum::<i64>() as f64 / hs.len() as f64).round() as i64);
    }
    // the agent they play more than half the time
    let count = |a: &str| out.games.iter().filter(|g| g.agent == a).count();
    out.main = out.games.iter().map(|g| g.agent.clone()).find(|a| a != "?" && count(a) >= 2 && count(a) * 2 > out.games.len());
    out
}

/// Everyone who queued together with this player in a finished match.
pub fn party(d: &Match, id: &str) -> Vec<String> {
    let pid = d.players.iter().find(|p| p.subject == id).and_then(|p| p.party_id.as_ref()).filter(|p| !p.is_empty());
    let with = |p: &&MatchPlayer| pid.is_some() && p.party_id.as_ref() == pid && p.subject != id;
    d.players.iter().filter(with).map(|p| p.subject.clone()).collect()
}

/// What's known about a player so far. Ranks arrive first, the slower stats after.
#[derive(Clone, Default)]
pub struct Prof {
    pub mmr: Option<Option<Mmr>>,
    pub stats: Option<Recent>,
    pub mates: HashSet<String>, // queued with them lately, in any mode
    pub act: Option<Tally>,
}
impl Prof {
    pub fn take(&mut self, n: crate::fill::News) {
        use crate::fill::News::*;
        match n {
            Mates(m) => self.mates.extend(m),
            // a download that failed never leaves fewer games than before, but the full set always counts
            Stats(s) if self.stats.as_ref().is_none_or(|old| s.games.len() >= old.games.len() || s.full && !old.full) => self.stats = Some(s),
            Stats(_) => {}
            Act(a) => self.act = Some(a),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Rank {
    pub tier: i64,
    pub name: String,
    pub rr: i64,
    pub icon: Option<String>,
}
pub fn rank(t: &Tables, tier: i64, rr: i64) -> Rank {
    Rank { tier, name: t.tier_name(tier), rr, icon: t.tier_icon(tier) }
}

/// Their rank could change in this very match.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Brink {
    /// a win could rank them up
    Up,
    /// a loss drops them a rank
    Down,
}
/// A win gives around 20 RR, and 100 is the next rank. A loss never takes you below 0 RR, so only
/// someone already at 0, with no shield left, can drop. Iron 1 can't, and from Immortal up a rank
/// isn't 100 RR any more.
const WIN_RR: i64 = 20;
pub fn brink(m: &Mmr) -> Option<Brink> {
    match m.tier {
        3..=23 if m.rr >= 100 - WIN_RR => Some(Brink::Up),
        4..=24 if m.rr == 0 && m.shields == 0 => Some(Brink::Down),
        _ => None,
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Flag {
    Hot(usize),
    Cold(usize),
    /// why, for the hover
    Smurf(String),
    Trader { worst: i64, games: usize },
    Main { agent: String, icon: Option<String> },
}

#[derive(Clone, PartialEq, Debug)]
pub struct Skin {
    pub weapon: &'static str,
    pub name: String,
    pub icon: Option<String>,
    pub plain: bool, // the gun everyone starts with
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Player {
    pub puuid: String,
    pub me: bool,
    pub name: String,
    pub hidden: bool,
    pub agent: Option<String>,
    pub agent_icon: Option<String>,
    pub level: Option<i64>,
    pub loading: bool,
    pub stats_loading: bool,
    pub early: bool, // K/D and HS% are from fewer games than they will be
    pub rank: Option<Rank>,
    pub brink: Option<Brink>,
    pub shields: i64,
    pub peak: Option<Rank>,
    pub wr: Option<i64>,
    pub games: i64,
    pub career: i64, // ranked games ever; 0: not known
    pub kd: Option<f64>,
    pub hs: Option<i64>,
    pub act: Option<Tally>, // their whole act so far, shown on hover; K/D and HS% are the games in `recent`
    pub recent: Vec<Game>,
    pub main: Option<String>,
    pub party: Option<(usize, usize)>, // number on this board, size
    pub skins: Vec<Skin>,
    pub gear: Gear,
    pub mastery: Option<i64>,
    pub memo: Memo,
    pub flags: Vec<Flag>,
}
/// A player's whole loadout, for the loadout view: names and pictures, ready to draw.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Gear {
    pub guns: Vec<Gun>, // sidearms first, the way the buy menu goes
    pub sprays: Vec<(String, Option<String>)>,
    pub card: Option<(String, Option<String>)>,
}
#[derive(Clone, PartialEq, Debug)]
pub struct Gun {
    pub weapon: String,
    pub skin: String,
    pub icon: Option<String>,
    pub plain: bool,
    pub buddy: Option<(String, Option<String>)>,
}

/// The buy menu's order; anything new goes at the end.
const GUN_ORDER: [&str; 20] = [
    "Classic", "Shorty", "Frenzy", "Ghost", "Bandit", "Sheriff", "Stinger", "Spectre", "Bucky", "Judge",
    "Bulldog", "Guardian", "Phantom", "Vandal", "Marshal", "Outlaw", "Operator", "Ares", "Odin", "Melee",
];

fn gear(s: Option<&Skins>, card: Option<&String>, t: &Tables) -> Gear {
    let item = |m: &HashMap<String, crate::tables::Item>, id: &String| m.get(id).map(|i| (i.name.clone(), i.icon.clone()));
    let mut out = Gear { card: card.and_then(|c| item(&t.cards, c)), ..Default::default() };
    let Some(s) = s else { return out };
    for (weapon, skin) in s.iter().filter(|(k, _)| !k.contains(':')) {
        let Some(w) = t.weapons.get(weapon) else { continue };
        let k = t.skins.get(skin);
        let plain = k.is_none_or(|k| k.name.starts_with("Standard") || k.name == "Random Favorite Skin" || k.icon.is_none());
        out.guns.push(Gun {
            weapon: w.name.clone(),
            skin: match k {
                Some(k) if k.name == "Random Favorite Skin" => format!("{}: a random favorite", w.name),
                Some(k) if !plain => k.name.clone(),
                _ => format!("Default {}", w.name),
            },
            icon: if plain { w.icon.clone() } else { k.and_then(|k| k.icon.clone()) },
            plain,
            buddy: s.get(&format!("{BUDDY_KEY}{weapon}")).and_then(|b| item(&t.buddies, b)),
        });
    }
    let at = |g: &Gun| GUN_ORDER.iter().position(|n| *n == g.weapon).unwrap_or(GUN_ORDER.len());
    out.guns.sort_by(|a, b| at(a).cmp(&at(b)).then(a.weapon.cmp(&b.weapon)));
    let mut sprays: Vec<(&String, &String)> = s.iter().filter(|(k, _)| k.starts_with(SPRAY_KEY)).collect();
    sprays.sort();
    out.sprays = sprays.into_iter().filter_map(|(_, x)| item(&t.sprays, x)).collect();
    out
}

#[derive(Clone, PartialEq, Debug)]
pub struct Side {
    pub mine: bool,
    pub avg: Option<Rank>,
    pub players: Vec<Player>,
}
#[derive(Clone, PartialEq, Debug)]
pub struct Board {
    pub phase: Phase,
    pub mid: String,
    pub map: String,
    pub map_icon: Option<String>,
    pub queue: String,
    pub teams: Vec<Side>,
    pub edge: Option<i64>,
    pub attack: Option<bool>, // your team starts on attack: Red does
}

/// puuid -> (group, size). Teammates are linked when the Riot Client reports them in the same
/// party now, or when they were in the same party in one of their last 25 games. `mine` is
/// your party's id once Riot has listed everyone in it: nobody else can be linked to it.
pub fn find_groups(ps: &[Row], parties: &HashMap<String, String>, mine: Option<&str>, cache: &HashMap<String, Prof>) -> HashMap<String, (usize, usize)> {
    let mut root: Vec<usize> = (0..ps.len()).collect();
    let queued = |a: &str, b: &str| cache.get(a).is_some_and(|p| p.mates.contains(b) || p.stats.as_ref().is_some_and(|s| s.mates.contains(b)));
    for i in 0..ps.len() {
        for j in i + 1..ps.len() {
            let (a, b) = (&ps[i], &ps[j]);
            if a.team != b.team {
                continue;
            }
            let linked = match (parties.get(&a.puuid), parties.get(&b.puuid)) {
                (Some(x), Some(y)) => x == y, // the client knows both: trust it over old games
                (Some(x), None) | (None, Some(x)) if Some(x.as_str()) == mine => false,
                _ => queued(&a.puuid, &b.puuid) || queued(&b.puuid, &a.puuid),
            };
            if linked {
                let (from, to) = (root[i], root[j]);
                root.iter_mut().filter(|r| **r == from).for_each(|r| *r = to);
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    root.iter().enumerate().for_each(|(i, r)| groups.entry(*r).or_default().push(i));
    let mut out = HashMap::new();
    for (n, g) in groups.values().filter(|g| g.len() > 1).enumerate() {
        g.iter().for_each(|i| {
            out.insert(ps[*i].puuid.clone(), (n, g.len()));
        });
    }
    out
}

/// The picture of a gun without a skin.
pub fn plain_gun(weapon: &str) -> Option<String> {
    let id = SHOWN_WEAPONS.iter().find(|w| w.0 == weapon)?.1;
    Some(format!("https://media.valorant-api.com/weapons/{id}/displayicon.png"))
}

/// Both guns, always: someone without a skin, or whose loadout Riot hasn't sent, gets the plain gun.
fn skin_list(s: &Skins, t: &Tables) -> Vec<Skin> {
    let one = |(weapon, id): &(&'static str, &str)| {
        let item = s.get(*id).and_then(|k| t.skins.get(k));
        let plain = |name: String| Skin {
            weapon,
            name,
            icon: plain_gun(weapon),
            plain: true,
        };
        match item {
            Some(i) if i.name == "Random Favorite Skin" => plain(format!("{weapon}: a random favorite")),
            Some(i) if i.name.starts_with("Standard") => plain(format!("Default {weapon}")),
            Some(i) if i.icon.is_some() => Skin { weapon, name: i.name.clone(), icon: i.icon.clone(), plain: false },
            Some(i) => plain(i.name.clone()),
            None if s.contains_key(*id) => plain(format!("{weapon}: a skin valset doesn't know yet")),
            None if s.is_empty() => plain(format!("{weapon}: skin not known yet")),
            None => plain(format!("Default {weapon}")),
        }
    };
    SHOWN_WEAPONS.iter().map(one).collect()
}

fn flags(p: &Player, t: &Tables) -> Vec<Flag> {
    let mut out = vec![];
    let form = &p.recent[..p.recent.len().min(FORM)];
    let wins = form.iter().filter(|g| g.won).count();
    if form.len() == FORM && wins == FORM {
        out.push(Flag::Hot(FORM));
    } else if form.len() == FORM && wins == 0 {
        out.push(Flag::Cold(FORM));
    }
    if let Some(why) = smurf(p, t) {
        out.push(Flag::Smurf(why));
    }
    let bad = |v: &[Game]| v.iter().filter(|g| !g.won && g.d - g.k >= TRADE_DIFF).map(|g| g.d - g.k).collect::<Vec<i64>>();
    let thrown = bad(&p.recent);
    if thrown.len() >= TRADE_RECENT || bad(form).len() >= TRADE_FORM {
        out.push(Flag::Trader { worst: *thrown.iter().max().unwrap(), games: thrown.len() });
    }
    if let (Some(m), Some(a)) = (&p.main, &p.agent) {
        if m != a {
            out.push(Flag::Main { agent: m.clone(), icon: t.agent_named(m).and_then(|x| x.icon.clone()) });
        }
    }
    out
}

/// A new account that plays too well for one. It takes a sign the account is new (low level, or
/// few ranked games ever) and enough signs they're too good for it: a high rank, winning a lot
/// this act, or strong recent games. Fewer are needed the newer the account. Some(why) if so.
fn smurf(p: &Player, t: &Tables) -> Option<String> {
    let level = p.level.filter(|l| *l > 0); // 0: hidden
    // a high level account that skipped ranked isn't new; only trust the count below that
    let career = (p.career > 0 && level.is_none_or(|l| l <= 100)).then_some(p.career);
    let very = level.is_some_and(|l| l <= 30) || career.is_some_and(|c| c < 40);
    if !very && !level.is_some_and(|l| l <= 60) && !career.is_some_and(|c| c < 100) {
        return None;
    }
    let mut why = vec![];
    if let Some(l) = level.filter(|l| *l <= 60) {
        why.push(format!("level {l}"));
    }
    if let Some(c) = career.filter(|c| *c < 100) {
        why.push(format!("{c} ranked games ever"));
    }
    let mut points = 0;
    let tier = p.rank.as_ref().map_or(0, |r| r.tier);
    // Diamond is 18, Ascendant 21
    let high = (tier >= 18) as i32 + (tier >= 21) as i32 + (very && tier >= 15) as i32;
    if high > 0 {
        points += high;
        why.push(t.tier_name(tier));
    }
    if let Some(wr) = p.wr.filter(|_| p.games >= 8) {
        let w = (wr >= 65) as i32 + (wr >= 75) as i32;
        if w > 0 {
            points += w;
            why.push(format!("won {wr}% of {} this act", p.games));
        }
    }
    // fifteen games is enough to tell, three isn't
    if p.recent.len() >= 5 && !p.early {
        let n = p.recent.len();
        let kd = p.kd.unwrap_or(0.0);
        let acs = p.recent.iter().map(|g| g.acs).sum::<i64>() / n as i64;
        let mut good = vec![];
        let k = (kd >= 1.4) as i32 + (kd >= 1.8) as i32;
        if k > 0 {
            points += k;
            good.push(format!("{kd:.2} k/d"));
        }
        if let Some(hs) = p.hs.filter(|h| *h >= 28) {
            points += 1;
            good.push(format!("{hs}% hs"));
        }
        if acs >= 250 {
            points += 1;
            good.push(format!("{acs} acs"));
        }
        if !good.is_empty() {
            why.push(format!("{} in their last {n}", good.join(", ")));
        }
    }
    (points >= if very { 2 } else { 3 }).then(|| why.join(", "))
}

/// Rough strength of one player for the team edge: rank first, then K/D and win rate.
fn score(p: &Player) -> Option<f64> {
    let mut tier = p.rank.as_ref().map_or(0, |r| r.tier);
    if tier <= 2 {
        tier = p.peak.as_ref().map_or(0, |r| r.tier) - 2; // unranked this act: a bit under their peak
    }
    if tier <= 0 {
        return None;
    }
    let mut s = tier as f64;
    if let Some(kd) = p.kd.filter(|_| !p.early) {
        s += ((kd - 1.0) * 3.0).clamp(-2.0, 2.0);
    }
    if let Some(wr) = p.wr.filter(|_| p.games >= 5) {
        s += ((wr - 50) as f64 / 10.0).clamp(-1.5, 1.5);
    }
    Some(s)
}

/// Your team's rough chance in percent, once enough players have loaded.
fn team_edge(teams: &[Side]) -> Option<i64> {
    if teams.len() != 2 {
        return None;
    }
    let avg = |s: &Side| {
        let v: Vec<f64> = s.players.iter().filter_map(score).collect();
        (v.len() >= 3).then(|| v.iter().sum::<f64>() / v.len() as f64)
    };
    let diff = avg(&teams[0])? - avg(&teams[1])?;
    Some((100.0 / (1.0 + (-0.45 * diff).exp())).round() as i64)
}

pub struct Snap<'a> {
    pub me: &'a str,
    pub cur: &'a Current,
    pub names: &'a HashMap<String, String>,
    pub parties: &'a HashMap<String, String>,
    pub mine: Option<&'a str>, // your party's id, once Riot has said who's in it
    pub loadouts: &'a HashMap<String, Skins>,
    pub cache: &'a HashMap<String, Prof>,
}

pub fn board(s: &Snap, t: &Tables, memo: impl Fn(&str) -> Memo) -> Board {
    let groups = find_groups(&s.cur.players, s.parties, s.mine, s.cache);
    let my_team = s.cur.players.iter().find(|p| p.puuid == s.me).map(|p| p.team.clone());
    let mut names: Vec<&String> = s.cur.players.iter().map(|p| &p.team).collect();
    names.sort_by_key(|n| (Some(*n) != my_team.as_ref(), *n));
    names.dedup();
    let mut order: Vec<usize> = vec![];
    let mut teams = vec![];
    for team in names {
        let mut rows: Vec<Player> = vec![];
        for p in s.cur.players.iter().filter(|p| &p.team == team) {
            let me = p.puuid == s.me;
            let prof = s.cache.get(&p.puuid).cloned().unwrap_or_default();
            let m = prof.mmr.clone().flatten();
            let agent = t.agent(&p.agent);
            let hidden = p.incognito && !me;
            // K/D and HS% are their last RECENT games. Riot takes minutes to hand all of those out for
            // ten players, so they show from the first few on and settle as the rest come in
            let st = prof.stats.clone().unwrap_or_default();
            let early = !st.full && !st.games.is_empty();
            let mut row = Player {
                puuid: p.puuid.clone(),
                me,
                name: if hidden {
                    agent.map_or("Hidden".into(), |a| a.name.clone())
                } else {
                    s.names.get(&p.puuid).cloned().unwrap_or_else(|| "Unknown".into())
                },
                hidden,
                agent: agent.map(|a| a.name.clone()),
                agent_icon: agent.and_then(|a| a.icon.clone()),
                level: p.level,
                loading: prof.mmr.is_none(),
                stats_loading: !st.full && !early,
                early,
                rank: m.as_ref().map(|m| rank(t, m.tier, m.rr)),
                brink: m.as_ref().and_then(brink),
                shields: m.as_ref().map_or(0, |m| m.shields),
                peak: m.as_ref().map(|m| rank(t, m.peak, 0)),
                wr: m.as_ref().and_then(|m| pct(m.wins, m.games)),
                games: m.as_ref().map_or(0, |m| m.games),
                career: m.as_ref().map_or(0, |m| m.career),
                kd: st.kd,
                hs: st.hs,
                act: prof.act.filter(|a| a.k + a.d > 0),
                recent: st.games,
                main: st.main,
                party: groups.get(&p.puuid).copied(),
                skins: s.loadouts.get(&p.puuid).map_or_else(|| skin_list(&Skins::new(), t), |x| skin_list(x, t)),
                gear: gear(s.loadouts.get(&p.puuid), p.card.as_ref(), t),
                mastery: p.mastery,
                memo: if me { Memo::default() } else { memo(&p.puuid) },
                flags: vec![],
            };
            if !me {
                row.flags = flags(&row, t);
            }
            rows.push(row);
        }
        rows.sort_by_key(|r| (r.party.is_none(), r.party.map(|p| p.0), -r.rank.as_ref().map_or(0, |x| x.tier)));
        for r in &mut rows {
            if let Some((n, _)) = &mut r.party {
                // number parties in the order they appear, your team first
                let i = order.iter().position(|x| x == n).unwrap_or_else(|| {
                    order.push(*n);
                    order.len() - 1
                });
                *n = i;
            }
        }
        let known: Vec<i64> = rows.iter().filter_map(|r| r.rank.as_ref()).map(|r| r.tier).filter(|t| *t > 2).collect();
        let avg = (!known.is_empty())
            .then(|| rank(t, (known.iter().sum::<i64>() as f64 / known.len() as f64).round() as i64, 0));
        teams.push(Side { mine: Some(team) == my_team.as_ref(), avg, players: rows });
    }
    Board {
        phase: s.cur.phase,
        mid: s.cur.mid.clone(),
        map: t.map_name(&s.cur.map_id),
        map_icon: t.maps.get(&s.cur.map_id).and_then(|m| m.icon.clone()),
        queue: s.cur.queue.clone(),
        edge: team_edge(&teams),
        attack: my_team.as_deref().map(|t| t.eq_ignore_ascii_case("red")),
        teams,
    }
}

// ---- your session

#[derive(Clone, PartialEq, Debug)]
pub struct Top {
    pub game: Game,
    pub you: bool,
    pub name: Option<String>,
}
#[derive(Clone, PartialEq, Debug)]
pub struct Recap {
    pub game: Game,
    pub place: usize,
    pub of: usize,
    pub best_mate: Option<Top>,
    pub best_enemy: Option<Top>,
}
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Tonight {
    pub games: Vec<Game>,
    pub w: usize,
    pub l: usize,
    pub rr: Option<i64>,
    pub rank: Option<Rank>,
    pub next_rank: Option<Rank>,
    pub newest: Option<String>,
    pub last: Option<Recap>,
}
impl Tonight {
    /// The rank up your newest match tonight gave you: its id, your old rank and the new one.
    pub fn rank_up(&self) -> Option<(&str, &Rank, &Rank)> {
        let g = self.games.first()?;
        let (old, new) = g.up.as_ref()?;
        (self.rank.as_ref()?.tier == new.tier).then_some((g.mid.as_str(), old, new))
    }
}

/// Your ranked games back to back with no long break, the RR they gave, and a recap of the newest one.
/// `names` holds the players whose names you were allowed to see.
pub fn session(api: &dyn Api, names: &HashMap<String, String>, t: &Tables) -> R<Tonight> {
    let me = &api.session().puuid;
    let hist = api.history(me, 0, 15)?;
    let rr = if hist.is_empty() { HashMap::new() } else { api.rr_updates()? };
    let mut out = Tonight { newest: hist.first().map(|h| h.mid.clone()), ..Default::default() };
    let mut prev = now_ms() as f64;
    for h in &hist {
        // the newest game also gets an hour for its own length
        let gap = SESSION_GAP_H + if out.games.is_empty() { 1.0 } else { 0.0 };
        if prev - h.start as f64 > gap * 3_600_000.0 {
            break;
        }
        prev = h.start as f64;
        if let Some(mut g) = api.details(&h.mid)?.and_then(|d| player_game(&d, &h.mid, me, t)) {
            g.moved(rr.get(&h.mid), t);
            out.games.push(g);
        }
    }
    out.w = out.games.iter().filter(|g| g.counts() && g.won).count();
    out.l = out.games.iter().filter(|g| g.counts() && !g.won).count();
    let rrs: Vec<i64> = out.games.iter().filter_map(|g| g.rr).collect();
    out.rr = (!rrs.is_empty()).then(|| rrs.iter().sum());
    if let Some(m) = api.mmr(me).unwrap_or(None) {
        out.rank = Some(rank(t, m.tier, m.rr));
        out.next_rank = (m.tier > 2 && m.tier < 24).then(|| rank(t, m.tier + 1, 0));
    }
    if let Some(h) = hist.first() {
        out.last = recap(api, &h.mid, rr.get(&h.mid), names, t)?;
    }
    Ok(out)
}

fn recap(api: &dyn Api, mid: &str, rr: Option<&RrMove>, names: &HashMap<String, String>, t: &Tables) -> R<Option<Recap>> {
    let me = &api.session().puuid;
    let Some(d) = api.details(mid)? else { return Ok(None) };
    let Some(mut game) = player_game(&d, mid, me, t) else { return Ok(None) };
    game.moved(rr, t);
    let mine = d.players.iter().find(|p| &p.subject == me).and_then(|p| p.team_id.clone());
    let (mut mate, mut enemy): (Option<Top>, Option<Top>) = (None, None);
    let mut better = 0;
    for p in &d.players {
        let Some(g) = player_game(&d, mid, &p.subject, t) else { continue };
        better += (g.acs > game.acs) as usize;
        let slot = if p.team_id == mine { &mut mate } else { &mut enemy };
        if slot.as_ref().is_none_or(|s| g.acs > s.game.acs) {
            *slot = Some(Top { you: &p.subject == me, name: names.get(&p.subject).cloned(), game: g });
        }
    }
    Ok(Some(Recap { game, place: better + 1, of: d.players.len(), best_mate: mate, best_enemy: enemy }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, team: &str) -> Row {
        Row { puuid: id.into(), team: team.into(), ..Default::default() }
    }
    fn mates(ids: &[&str]) -> Prof {
        let stats = Recent { mates: ids.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        Prof { stats: Some(stats), ..Default::default() }
    }
    fn player(games: Vec<Game>, level: i64, tier: i64, kd: f64, hs: i64) -> Player {
        let cur = Current { phase: Phase::Game, mid: "m".into(), map_id: "".into(), queue: "".into(), players: vec![row("a", "x")] };
        let e = HashMap::new();
        let s = Snap { me: "me", cur: &cur, names: &HashMap::new(), parties: &e, mine: None, loadouts: &HashMap::new(), cache: &HashMap::new() };
        let t = Tables::default();
        let mut p = board(&s, &t, |_| Memo::default()).teams[0].players[0].clone();
        (p.recent, p.level, p.kd, p.hs, p.rank) = (games, Some(level), Some(kd), Some(hs), Some(rank(&t, tier, 0)));
        p
    }
    fn game(won: bool, k: i64, d: i64) -> Game {
        Game { won, k, d, ..Default::default() }
    }

    #[test]
    fn groups_link_old_parties_but_trust_live_ones() {
        let ps = [row("a", "1"), row("b", "1"), row("c", "1"), row("d", "2")];
        let cache = HashMap::from([("a".to_string(), mates(&["b", "d"]))]);
        let g = find_groups(&ps, &HashMap::new(), None, &cache);
        assert_eq!(g["a"], g["b"]);
        assert_eq!(g["a"].1, 2);
        assert!(!g.contains_key("c") && !g.contains_key("d")); // never across teams
        let live = HashMap::from([("a".to_string(), "p1".to_string()), ("b".to_string(), "p2".to_string())]);
        assert!(find_groups(&ps, &live, None, &cache).is_empty());
    }

    #[test]
    fn an_old_duo_never_joins_your_real_party() {
        // "old" used to queue with both of you, and with "x"
        let ps = [row("me", "1"), row("duo", "1"), row("old", "1"), row("x", "1")];
        let cache = HashMap::from([("old".to_string(), mates(&["me", "duo", "x"]))]);
        let party = |ids: &[&str]| ids.iter().map(|i| (i.to_string(), "p".to_string())).collect::<HashMap<_, _>>();
        let g = find_groups(&ps, &party(&["me", "duo"]), Some("p"), &cache);
        assert_eq!((g["me"], g["me"].1), (g["duo"], 2));
        assert_eq!((g["old"], g["old"].1), (g["x"], 2));
        // alone tonight
        let g = find_groups(&ps, &party(&["me"]), Some("p"), &cache);
        assert!(!g.contains_key("me") && g["old"].1 == 3);
        // Riot hasn't answered: old games are all there is
        assert_eq!(find_groups(&ps, &party(&["me"]), None, &cache)["me"].1, 4);
    }

    #[test]
    fn a_duo_from_ten_games_ago_still_counts() {
        let seat = |id: &str, party: &str| MatchPlayer { subject: id.into(), party_id: Some(party.into()), ..Default::default() };
        // "a" queued with "b" only in the oldest game, and just met "c" in every one
        let games = (0..RECENT).map(|i| {
            let players = vec![seat("a", "p"), seat("b", if i == RECENT - 1 { "p" } else { "q" }), seat("c", "r")];
            (i.to_string(), Match { players, ..Default::default() })
        });
        let api = fake::Fake { matches: games.collect(), ..Default::default() };
        let hist: Vec<Hist> = (0..RECENT).map(|i| Hist { mid: i.to_string(), start: 0 }).collect();
        let s = recent_stats(&api, "a", &hist, &Tables::default()).unwrap();
        assert_eq!(s.mates, HashSet::from(["b".to_string()]));
        let cache = HashMap::from([("a".to_string(), Prof { stats: Some(s), ..Default::default() })]);
        let g = find_groups(&[row("a", "1"), row("b", "1"), row("c", "1")], &HashMap::new(), None, &cache);
        assert_eq!((g["a"], g.len()), (g["b"], 2));
    }

    #[test]
    fn hints() {
        let t = Tables::default();
        let win = player(vec![game(true, 20, 10); 3], 200, 14, 1.1, 20);
        assert_eq!(flags(&win, &t), [Flag::Hot(3)]);
        let throw = player(vec![game(false, 4, 17), game(true, 9, 9), game(false, 5, 18)], 200, 14, 0.4, 20);
        assert_eq!(flags(&throw, &t), [Flag::Trader { worst: 13, games: 2 }]);
        // two bad losses a while ago are just bad games; four in ten aren't
        let spread = |bad: usize| (0..10).map(|i| if i % 2 == 1 && i / 2 < bad { game(false, 4, 16) } else { game(true, 15, 14) }).collect();
        assert!(flags(&player(spread(2), 200, 14, 0.8, 20), &t).is_empty());
        assert_eq!(flags(&player(spread(4), 200, 14, 0.6, 20), &t), [Flag::Trader { worst: 12, games: 4 }]);
        // a streak is about the last three, however many games are known
        let mut long = vec![game(true, 20, 10); 3];
        long.extend(vec![game(false, 14, 15); 7]);
        assert_eq!(flags(&player(long, 200, 14, 1.0, 20), &t), [Flag::Hot(3)]);
    }

    #[test]
    fn smurfs() {
        let t = Tables::default();
        let is = |p: &Player| flags(p, &t).iter().any(|f| matches!(f, Flag::Smurf(_)));
        // won some, lost some, so no streak; 300 acs
        let ten = |k, d| (0..10).map(|i| Game { won: i % 2 == 0, k, d, acs: 300, ..Default::default() }).collect::<Vec<_>>();
        // level 23 and Diamond already
        assert!(is(&player(vec![], 23, 19, 1.0, 20)));
        // level 23 in Gold with ordinary games is just a new player
        assert!(!is(&player(ten(15, 15), 23, 12, 1.0, 20)));
        // level 58 in Gold, but far too good lately
        assert!(is(&player(ten(19, 10), 58, 12, 1.9, 31)));
        // level 58 in Diamond, playing like Diamond
        assert!(!is(&player(vec![], 58, 19, 1.0, 20)));
        // level 200 isn't new, however well they play
        assert!(!is(&player(ten(20, 10), 200, 21, 2.0, 35)));
        // hidden level, but 30 ranked games ever and Ascendant
        let mut p = player(vec![], 0, 21, 1.0, 20);
        p.career = 30;
        assert!(is(&p));
        // the hover says why
        let p = player(ten(19, 10), 58, 12, 1.9, 31);
        let why = flags(&p, &t).into_iter().find_map(|f| if let Flag::Smurf(w) = f { Some(w) } else { None }).unwrap();
        assert!(why.starts_with("level 58") && why.contains("1.90 k/d, 31% hs, 300 acs in their last 10"), "{why}");
    }

    #[test]
    fn everyone_shows_both_guns() {
        let item = |n: &str| crate::tables::Item { name: n.into(), icon: Some("pic".into()) };
        let t = Tables { skins: HashMap::from([("r".into(), item("Ruin Vandal")), ("s".into(), item("Standard Phantom"))]), ..Default::default() };
        let [(_, v), (_, p)] = SHOWN_WEAPONS;
        let show = |s: &[(&str, &str)]| {
            let s: Skins = s.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            skin_list(&s, &t).into_iter().map(|x| (x.name, x.plain, x.icon.is_some())).collect::<Vec<_>>()
        };
        assert_eq!(show(&[(v, "r"), (p, "s")]), [("Ruin Vandal".into(), false, true), ("Default Phantom".into(), true, true)]);
        assert_eq!(show(&[(v, "brand new")]).len(), 2);
        assert!(show(&[]).iter().all(|x| x.1 && x.2) && show(&[]).len() == 2); // nothing from Riot yet
    }

    #[test]
    fn who_could_change_rank_this_match() {
        let b = |tier, rr, shields| brink(&Mmr { tier, rr, shields, ..Default::default() });
        assert_eq!([b(12, 80, 0), b(23, 99, 0)], [Some(Brink::Up); 2]);
        assert_eq!([b(13, 0, 0), b(12, 0, 0), b(24, 0, 0)], [Some(Brink::Down); 3]);
        // too far off, at 0 RR with a shield left, Iron 1, Immortal and up, unranked
        assert_eq!([b(12, 79, 0), b(13, 1, 0), b(12, 0, 1), b(3, 0, 0), b(25, 90, 0), b(27, 400, 0), b(0, 0, 0)], [None; 7]);
    }

    #[test]
    fn rank_up_shows_until_the_next_match() {
        let t = Tables::default();
        let up = Game { mid: "a".into(), up: Some((rank(&t, 13, 0), rank(&t, 14, 0))), ..Default::default() };
        let mut s = Tonight { games: vec![up.clone()], rank: Some(rank(&t, 14, 11)), ..Default::default() };
        assert_eq!(s.rank_up().map(|u| (u.0, u.1.tier, u.2.tier)), Some(("a", 13, 14)));
        s.rank = Some(rank(&t, 13, 90)); // Riot hasn't caught up
        assert!(s.rank_up().is_none());
        (s.rank, s.games) = (Some(rank(&t, 14, 30)), vec![Game::default(), up]);
        assert!(s.rank_up().is_none());
    }
    #[test]
    fn even_teams_are_fifty_fifty() {
        let side = |tier| Side { mine: true, avg: None, players: vec![player(vec![], 100, tier, 1.0, 20); 5] };
        assert_eq!(team_edge(&[side(14), side(14)]), Some(50));
        assert!(team_edge(&[side(16), side(14)]).unwrap() > 65);
        assert_eq!(team_edge(&[side(14)]), None);
    }
}
