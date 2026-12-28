//! Talking to Riot: the login the Riot Client already holds, and the match, rank and history
//! endpoints the game client itself uses.
use crate::tables::tables;
use crate::util::*;
use base64::{engine::general_purpose as b64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// base64 of {"platformType":"PC","platformOS":"Windows",...} exactly as the game sends it
const PLATFORM: &str = "ew0KCSJwbGF0Zm9ybVR5cGUiOiAiUEMiLA0KCSJwbGF0Zm9ybU9TIjogIldpbmRvd3MiLA0KCSJwbGF0Zm9ybU9TVmVyc2lvbiI6ICIxMC4wLjE5MDQyLjEuMjU2LjY0Yml0IiwNCgkicGxhdGZvcm1DaGlwc2V0IjogIlVua25vd24iDQp9";
pub const SKIN_SOCKET: &str = "bcef87d6-209b-46c6-8b19-fbe40bd95abc";
/// The status of an error that will likely be gone in a second: no internet, or Riot is busy.
pub const BLIP: u16 = 599;
const BUDDY_TYPE: &str = "dd3bf334-87f3-40bd-b043-682a57a8dc3a";
const SPRAY_TYPE: &str = "d5f120f8-ff8c-4aac-92ea-f2b5acbe9475";
/// Keys in `Skins` that aren't weapons: "buddy:<weapon id>" -> buddy level, "spray:<n>" -> spray.
pub const BUDDY_KEY: &str = "buddy:";
pub const SPRAY_KEY: &str = "spray:";
pub const SHOWN_WEAPONS: [(&str, &str); 2] =
    [("Vandal", "9c82e19d-4575-0200-1a81-3eacf00cf872"), ("Phantom", "ee8e8d15-496b-07ac-e5f6-8fae5d4c7b1a")];
/// The only kind of match valset looks at.
pub const RANKED: &str = "competitive";
pub const MATCH_FORMAT: i64 = 2; // bump when Match keeps something new, so old cache files get refetched

#[derive(Clone, Debug, Default)]
pub struct Session {
    pub puuid: String,
    pub name: Option<String>,
    pub tag: Option<String>,
    pub region: Option<String>,
    pub token: String,
    pub entitlements: String,
}

impl Session {
    pub fn display(&self) -> String {
        match &self.name {
            Some(n) => format!("{n}#{}", self.tag.as_deref().unwrap_or("")),
            None => self.puuid.chars().take(8).collect(),
        }
    }
    /// Where this account's settings are kept.
    pub fn pp_host(&self) -> String {
        let cluster = match self.region.as_deref().unwrap_or("eu") {
            "na" | "latam" | "br" => "usw2",
            "ap" | "kr" => "apse1",
            _ => "euc1",
        };
        format!("{cluster}.pp.sgp.pvp.net")
    }
    pub fn headers(&self) -> Headers {
        vec![
            ("Authorization".into(), format!("Bearer {}", self.token)),
            ("X-Riot-Entitlements-JWT".into(), self.entitlements.clone()),
            ("X-Riot-ClientPlatform".into(), PLATFORM.into()),
            ("X-Riot-ClientVersion".into(), client_version()),
        ]
    }
}

// ---- the Riot Client on this PC

const CLOSED: &str = "The Riot Client isn't open.";
/// It leaves its process running after its window and the game close, but signs itself out of
/// everything until it's opened again.
const ASLEEP: &str = "The Riot Client is asleep in the background. Open it to wake it up.";
const STARTING: &str = "The Riot Client is still starting...";

fn local_client() -> R<(String, Headers)> {
    let path = local_appdata().join("Riot Games/Riot Client/Config/lockfile");
    let raw = match std::fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return err(CLOSED),
        Err(_) => return err(STARTING), // it's being written right now
    };
    let p: Vec<&str> = raw.trim().split(':').collect(); // name:pid:port:password:protocol
    if p.len() < 5 {
        return err(STARTING);
    }
    // a crash leaves the file behind, and Windows takes seconds to say nobody's listening
    if p[p.len() - 4].parse().is_ok_and(|pid| !pid_alive(pid)) {
        return err(CLOSED);
    }
    let auth = b64::STANDARD.encode(format!("riot:{}", p[p.len() - 2]));
    Ok((format!("https://127.0.0.1:{}", p[p.len() - 3]), vec![("Authorization".into(), format!("Basic {auth}"))]))
}

fn text(v: &Value, k: &str) -> Option<String> {
    v[k].as_str().filter(|s| !s.is_empty()).map(String::from)
}

/// Who's signed in. Only the Riot Client on this PC is asked, so it takes a few milliseconds.
pub fn get_session() -> R<Session> {
    let (base, auth) = local_client()?;
    let local = |p: &str| http("GET", &format!("{base}{p}"), &auth, None);
    let none = "The Riot Client is open but no account is signed in.";
    let ent = match local("/entitlements/v1/token") {
        Ok(v) => v,
        Err(e) if e.status == 0 => return err(STARTING),
        // asleep, even the parts that need no account are gone
        Err(e) if e.status == 404 && local("/riotclient/region-locale").is_err_and(|e| e.status == 404) => return err(ASLEEP),
        Err(_) if game_running() => {
            return err("The Riot Client lost its sign-in. Open its window and sign in again, or restart it.")
        }
        Err(_) => return err(none),
    };
    let (Some(puuid), Some(token)) = (text(&ent, "subject"), text(&ent, "accessToken")) else { return err(none) };
    let (mut name, mut tag) = (None, None);
    for p in ["/chat/v1/session", "/player-account/aliases/v1/active"] {
        if let Ok(d) = local(p) {
            name = text(&d, "game_name");
            tag = text(&d, "tag_line").or_else(|| text(&d, "game_tag"));
            if name.is_some() {
                break;
            }
        }
    }
    let folder = || account_config_dirs(&puuid).first().and_then(|d| d.file_name()?.to_string_lossy().rsplit_once('-').map(|x| x.1.to_string()));
    // The client knows where the account plays, also when it never opened VALORANT. Its own
    // region is something else: which League server the account is from.
    let region = ["/player-affinity/product/v2/cached-affinity/valorant", "/product-metadata/v2/products/valorant/player-affinity-token"]
        .into_iter()
        .find_map(|p| text(&local(p).ok()?["affinities"], "live"))
        .or_else(folder)
        .or_else(|| local("/riotclient/region-locale").ok().and_then(|v| text(&v, "region")).map(|r| plays_in(&r).into()))
        .map(|r| r.to_lowercase());
    Ok(Session { puuid, name, tag, region, token, entitlements: text(&ent, "token").unwrap_or_default() })
}

/// The VALORANT region for one of the Riot Client's own.
fn plays_in(region: &str) -> &'static str {
    match region.to_uppercase().as_str() {
        "NA" | "NA1" => "na",
        "BR" | "BR1" => "br",
        "LA1" | "LA2" | "LAN" | "LAS" => "latam",
        "KR" => "kr",
        "JP" | "JP1" | "OC1" | "OCE" | "SG2" | "PH2" | "TH2" | "TW2" | "VN2" | "SEA" | "AP" => "ap",
        _ => "eu", // EUW, EUNE, TR, RU, ME
    }
}

/// Where the game keeps a folder per account, named <account id>-<region>.
pub fn config_root() -> PathBuf {
    local_appdata().join("VALORANT/Saved/Config")
}
pub fn account_config_dirs(puuid: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(config_root())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.path().is_dir() && d.file_name().to_string_lossy().to_lowercase().starts_with(&puuid.to_lowercase()))
        .map(|d| d.path())
        .collect();
    v.sort();
    v
}

/// The client version from the game's log; a stale one makes Riot answer 404. Read again when the
/// log has changed, because the game can update while valset is open.
pub fn client_version() -> String {
    use std::io::Read;
    static CUR: Mutex<(Option<std::time::SystemTime>, Option<String>)> = Mutex::new((None, None));
    let mut cur = lock(&CUR);
    let path = local_appdata().join("VALORANT/Saved/Logs/ShooterGame.log");
    let at = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    if cur.1.is_none() || cur.0 != at {
        // it's near the top, and the whole log can be tens of megabytes
        let mut raw = vec![];
        let _ = std::fs::File::open(&path).and_then(|f| f.take(512 * 1024).read_to_end(&mut raw));
        let v = find_version(&String::from_utf8_lossy(&raw));
        if v.is_some() {
            *cur = (at, v);
        }
    }
    cur.1.clone().unwrap_or_else(|| "unknown".into())
}

fn find_version(log: &str) -> Option<String> {
    let at = log.rmatch_indices("CI server version: ").map(|(i, m)| &log[i + m.len()..]);
    at.map(|s| s.split(|c: char| c.is_whitespace()).next().unwrap_or("").to_string())
        .find(|v| v.starts_with("release-") && v.contains("-shipping-"))
}

fn presences() -> Vec<(String, Value)> {
    let Ok((base, auth)) = local_client() else { return vec![] };
    let Ok(v) = http("GET", &format!("{base}/chat/v4/presences"), &auth, None) else { return vec![] };
    let mut out = vec![];
    for p in v["presences"].as_array().into_iter().flatten() {
        if p["product"] != "valorant" {
            continue;
        }
        let private = p["private"].as_str().and_then(|s| b64::STANDARD.decode(s).ok());
        if let (Some(id), Some(body)) = (p["puuid"].as_str(), private.and_then(|b| serde_json::from_slice(&b).ok())) {
            out.push((id.to_string(), body));
        }
    }
    out
}

// ---- finished matches

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Match {
    pub v: i64,
    #[serde(rename = "matchInfo")]
    pub info: MatchInfo,
    pub players: Vec<MatchPlayer>,
    pub teams: Vec<Team>,
    pub shots: HashMap<String, [i64; 3]>, // head, body, legs
}
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MatchInfo {
    pub map_id: Option<String>,
    #[serde(rename = "queueID")]
    pub queue: Option<String>,
    pub game_start_millis: Option<i64>,
}
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MatchPlayer {
    pub subject: String,
    pub team_id: Option<String>,
    pub character_id: Option<String>,
    pub party_id: Option<String>,
    pub stats: Option<Stats>,
}
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Stats {
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub score: i64,
    pub rounds_played: i64,
}
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Team {
    pub team_id: String,
    pub won: Option<bool>,
    pub rounds_won: Option<i64>,
}

// Only the fields valset reads: Riot's full reply is 1-2 MB, and the rest is skipped while parsing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMatch {
    match_info: Option<MatchInfo>,
    players: Option<Vec<MatchPlayer>>,
    teams: Option<Vec<Team>>,
    round_results: Option<Vec<RawRound>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRound {
    player_stats: Option<Vec<RawRoundStats>>,
}
#[derive(Deserialize)]
struct RawRoundStats {
    subject: String,
    damage: Option<Vec<RawDamage>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawDamage {
    headshots: i64,
    bodyshots: i64,
    legshots: i64,
}

fn compact(raw: RawMatch) -> Match {
    let mut shots: HashMap<String, [i64; 3]> = HashMap::new();
    for ps in raw.round_results.into_iter().flatten().flat_map(|r| r.player_stats.unwrap_or_default()) {
        let s = shots.entry(ps.subject).or_default();
        for d in ps.damage.into_iter().flatten() {
            s[0] += d.headshots;
            s[1] += d.bodyshots;
            s[2] += d.legshots;
        }
    }
    Match {
        v: MATCH_FORMAT,
        info: raw.match_info.unwrap_or_default(),
        players: raw.players.unwrap_or_default(),
        teams: raw.teams.unwrap_or_default(),
        shots,
    }
}

pub fn match_cache() -> PathBuf {
    if is_demo() { app_dir().join("matches") } else { cache_dir().join("matches") }
}

pub fn cached_match(mid: &str) -> Option<Match> {
    let d: Match = serde_json::from_slice(&std::fs::read(match_cache().join(format!("{mid}.json"))).ok()?).ok()?;
    (d.v == MATCH_FORMAT).then_some(d)
}

/// Everyone's kills, deaths and headshots this act: one small file per player.
pub fn act_cache() -> PathBuf {
    if is_demo() { app_dir().join("acts") } else { cache_dir().join("acts") }
}

/// Drop cached matches and players nobody has needed for a while.
pub fn prune_match_cache() {
    let limit = Duration::from_secs(21 * 86400);
    for f in [match_cache(), act_cache()].iter().flat_map(std::fs::read_dir).flatten().flatten() {
        let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > limit);
        if old && f.path().extension().is_some_and(|e| e == "json") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

// ---- the API, real or simulated

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Select,
    Game,
}
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub puuid: String,
    pub team: String,
    pub agent: String,
    pub incognito: bool,
    pub level: Option<i64>,
    pub card: Option<String>, // their player card's id
    pub mastery: Option<i64>, // their mastery level on the agent they're on, if Riot says
}
#[derive(Clone)]
pub struct Current {
    pub phase: Phase,
    pub mid: String,
    pub map_id: String,
    pub queue: String,
    pub players: Vec<Row>,
}
#[derive(Clone, Debug, Default)]
pub struct Mmr {
    pub tier: i64,
    pub rr: i64,
    pub peak: i64,
    pub wins: i64,
    pub games: i64,
    /// ranked games in every act they've played, this one too
    pub career: i64,
    /// losses at 0 RR that still won't drop them a rank
    pub shields: i64,
}
/// What a ranked match did to your RR and rank.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RrMove {
    pub rr: i64,
    pub before: i64,
    pub after: i64,
}
impl RrMove {
    /// Getting a first rank out of placements isn't ranking up.
    pub fn ranked_up(&self) -> bool {
        self.before > 2 && self.after > self.before
    }
}
#[derive(Clone, Debug)]
pub struct Hist {
    pub mid: String,
    pub start: i64,
}
/// weapon id -> skin id
pub type Skins = HashMap<String, String>;

pub trait Api: Send + Sync {
    fn session(&self) -> &Session;
    fn current(&self) -> R<Option<Current>>;
    fn my_party(&self) -> R<HashMap<String, String>>;
    fn in_agent_select(&self) -> bool;
    fn dodge(&self) -> R<()>;
    fn loadouts(&self, cur: &Current) -> R<HashMap<String, Skins>>;
    fn names(&self, ids: &[String]) -> R<HashMap<String, String>>;
    fn mmr(&self, id: &str) -> R<Option<Mmr>>;
    /// ranked games, newest first
    fn history(&self, id: &str, from: usize, n: usize) -> R<Vec<Hist>>;
    /// games of any mode, newest first
    fn played(&self, id: &str, n: usize) -> R<Vec<Hist>>;
    /// when this act began
    fn act_start(&self) -> R<i64>;
    fn rr_updates(&self) -> R<HashMap<String, RrMove>>;
    fn details(&self, mid: &str) -> R<Option<Arc<Match>>>;
    /// The same two for background work: they give up at once when Riot says to wait.
    fn more(&self, id: &str, from: usize, n: usize) -> R<Vec<Hist>> {
        self.history(id, from, n)
    }
    /// `keep`: also save it on disk.
    fn glance(&self, mid: &str, _keep: bool) -> R<Option<Arc<Match>>> {
        self.details(mid)
    }
    /// Is this match here already?
    fn has(&self, _mid: &str) -> bool {
        true
    }
    /// Did Riot say to stop asking for lists for a while?
    fn blocked(&self) -> bool {
        false
    }
    /// Can a list, or else a match, that isn't urgent be asked for now?
    fn room(&self, _list: bool) -> bool {
        true
    }
}

/// Riot limits history lists (30 a minute) and match downloads (about 70, then a pause) separately.
struct Budget {
    window: f64,
    spare: usize, // what background work may use in that time; the rest is for what's needed now
    sent: VecDeque<f64>,
    until: f64, // Riot said to wait until then
}
static LISTS: Mutex<Budget> = Mutex::new(Budget::new(65.0, 20));
static MATCHES: Mutex<Budget> = Mutex::new(Budget::new(125.0, 55));

impl Budget {
    const fn new(window: f64, spare: usize) -> Budget {
        Budget { window, spare, sent: VecDeque::new(), until: 0.0 }
    }
    fn room(&mut self, now: f64) -> bool {
        while self.sent.front().is_some_and(|t| now - t > self.window) {
            self.sent.pop_front();
        }
        now >= self.until && self.sent.len() < self.spare
    }
    fn limited(&mut self, now: f64, wait: u64) {
        self.until = self.until.max(now + wait.clamp(2, 125) as f64);
    }
}

/// What the Riot Client on this PC says you're doing.
#[derive(Clone, PartialEq, Debug)]
pub struct Client {
    pub state: String, // "MENUS", "PREGAME" or "INGAME"
    pub score: Option<(i64, i64)>, // rounds in this match, your team's first, if it says
}
fn read_client(p: &Value) -> Option<Client> {
    // newer clients moved these into groups of their own
    let state = text(p, "sessionLoopState").or_else(|| text(&p["matchPresenceData"], "sessionLoopState"))?;
    let rounds = |k: &str| [p, &p["partyPresenceData"], &p["matchPresenceData"]].into_iter().find_map(|v| v[k].as_i64());
    let score = rounds("partyOwnerMatchScoreAllyTeam").zip(rounds("partyOwnerMatchScoreEnemyTeam"));
    Some(Client { score: score.filter(|_| state == "INGAME"), state })
}

pub trait Backend: Send + Sync {
    fn connect(&self) -> R<Arc<dyn Api>>;
    fn game_running(&self) -> bool;
    /// From the Riot Client on this PC, without using the internet
    fn client(&self, puuid: &str) -> Option<Client>;
    /// puuid -> party id for friends
    fn party_ids(&self) -> HashMap<String, String>;
}

pub struct RealBackend;
impl Backend for RealBackend {
    fn connect(&self) -> R<Arc<dyn Api>> {
        Ok(Arc::new(RealApi::new(get_session()?)))
    }
    fn game_running(&self) -> bool {
        game_running()
    }
    fn client(&self, puuid: &str) -> Option<Client> {
        // appearing offline, the client's own list may not have you in it
        let me = crate::deceive::mine().or_else(|| Some(presences().into_iter().find(|(id, _)| id == puuid)?.1));
        read_client(&me?)
    }
    fn party_ids(&self) -> HashMap<String, String> {
        let id = |p: &Value| text(p, "partyId").or_else(|| text(&p["partyPresenceData"], "partyId"));
        presences().into_iter().filter_map(|(k, p)| Some((k, id(&p)?))).collect()
    }
}

pub struct RealApi {
    s: Session,
    h: Headers,
    glz: String,
    pd: String,
    shared: String,
    details: Mutex<Vec<(String, Arc<Match>)>>,
}

impl RealApi {
    pub fn new(s: Session) -> Self {
        let region = s.region.clone().unwrap_or_else(|| "na".into()).to_lowercase();
        let shard = if region == "latam" || region == "br" { "na".to_string() } else { region.clone() };
        RealApi {
            h: s.headers(),
            glz: format!("https://glz-{region}-1.{shard}.a.pvp.net"),
            pd: format!("https://pd.{shard}.a.pvp.net"),
            shared: format!("https://shared.{shard}.a.pvp.net"),
            details: Mutex::new(vec![]),
            s,
        }
    }

    /// None on 404 and on network trouble; an error when the login is refused. Riot
    /// rate-limits bursts (HTTP 429), so those are retried with a growing pause.
    fn bytes(&self, method: &str, url: &str, body: Option<&Value>) -> R<Option<Vec<u8>>> {
        for pause in [2, 4, 6, 0] {
            match http_bytes(method, url, &self.h, body) {
                Ok(v) => return Ok(Some(v)),
                Err(e) if e.status == 429 && pause > 0 => std::thread::sleep(Duration::from_secs(pause)),
                Err(e) if matches!(e.status, 400 | 401 | 403) => {
                    return err(format!("Riot refused the request (HTTP {}). Restart the Riot Client.", e.status))
                }
                Err(_) => return Ok(None),
            }
        }
        Ok(None)
    }
    /// For history and match details. When Riot says to wait, `patient` waits that long and tries
    /// again.
    fn paced(&self, budget: &Mutex<Budget>, url: &str, patient: bool) -> R<Option<Vec<u8>>> {
        for _ in 0..if patient { 3 } else { 1 } {
            while patient {
                let left = lock(budget).until - now();
                if left <= 0.0 {
                    break;
                }
                std::thread::sleep(Duration::from_secs_f64(left.min(1.0)));
            }
            lock(budget).sent.push_back(now());
            match http_bytes("GET", url, &self.h, None) {
                Ok(v) => return Ok(Some(v)),
                Err(e) if e.status == 429 => lock(budget).limited(now(), e.retry),
                Err(e) if matches!(e.status, 400 | 401 | 403) => {
                    return err(format!("Riot refused the request (HTTP {}). Restart the Riot Client.", e.status))
                }
                Err(_) => return Ok(None),
            }
        }
        Ok(None)
    }
    fn list(&self, id: &str, from: usize, n: usize, more: &str, patient: bool) -> R<Vec<Hist>> {
        let url = format!("{}/match-history/v1/history/{id}?startIndex={from}&endIndex={}{more}", self.pd, from + n);
        let v = self.paced(&LISTS, &url, patient)?.and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or(Value::Null);
        let Some(h) = v["History"].as_array() else { return err("Couldn't read the match history.") };
        let one = |h: &Value| Some(Hist { mid: text(h, "MatchID")?, start: h["GameStartTime"].as_i64().unwrap_or(0) });
        Ok(h.iter().filter_map(one).collect())
    }
    fn fetch(&self, mid: &str, keep: bool, patient: bool) -> R<Option<Arc<Match>>> {
        if let Some((_, d)) = lock(&self.details).iter().find(|(k, _)| k == mid) {
            return Ok(Some(d.clone()));
        }
        let d = match cached_match(mid) {
            Some(d) => d,
            None => {
                let Some(b) = self.paced(&MATCHES, &format!("{}/match-details/v1/matches/{mid}", self.pd), patient)? else {
                    return Ok(None);
                };
                let Ok(raw) = serde_json::from_slice::<RawMatch>(&b) else { return Ok(None) };
                let d = compact(raw);
                if !keep {
                    return Ok(Some(Arc::new(d)));
                }
                if let Ok(j) = serde_json::to_vec(&d) {
                    let _ = write_atomic(&match_cache().join(format!("{mid}.json")), &j);
                }
                d
            }
        };
        let d = Arc::new(d);
        let mut c = lock(&self.details);
        if c.len() >= 40 {
            c.remove(0); // keep memory flat; the disk has the rest
        }
        c.push((mid.to_string(), d.clone()));
        Ok(Some(d))
    }
    fn get(&self, url: String) -> R<Value> {
        Ok(self.bytes("GET", &url, None)?.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null))
    }
    /// Like `get`, but no answer is a BLIP rather than nothing: only Riot can say there's no match.
    fn ask(&self, url: String) -> R<Value> {
        match http("GET", &url, &self.h, None) {
            Err(e) if e.status == 404 => Ok(Value::Null),
            Err(e) if e.status == 0 || e.status == 429 || e.status >= 500 => Err(Err { status: BLIP, ..e }),
            Err(e) if matches!(e.status, 400 | 401 | 403) => err(format!("Riot refused the request (HTTP {}). Restart the Riot Client.", e.status)),
            Err(_) => Ok(Value::Null),
            v => v,
        }
    }
    fn pregame_id(&self) -> R<Option<String>> {
        Ok(text(&self.ask(format!("{}/pregame/v1/players/{}", self.glz, self.s.puuid))?, "MatchID"))
    }
    /// The act being played. Kept for an hour for the whole program: the list is a big download,
    /// and every rank needs it. Whoever asks first fetches it, the others wait for that.
    fn acts(&self) -> R<Arc<Acts>> {
        static CUR: Mutex<Option<(f64, Arc<Acts>)>> = Mutex::new(None);
        let mut cur = lock(&CUR);
        if let Some((_, a)) = cur.as_ref().filter(|(at, _)| now() - at < 3600.0) {
            return Ok(a.clone());
        }
        let got = self.get(format!("{}/content-service/v3/content", self.shared)).ok().and_then(|c| find_acts(&c));
        if let Some(a) = got {
            *cur = Some((now(), Arc::new(a)));
        }
        match cur.as_ref() {
            Some((_, a)) => Ok(a.clone()),
            // without it everyone would look unranked
            None => err("Couldn't find out which act it is."),
        }
    }
}

pub struct Acts {
    now: String,
    start: i64,
    old: HashSet<String>, // from before Ascendant existed
}

fn find_acts(content: &Value) -> Option<Acts> {
    let all = || content["Seasons"].as_array().into_iter().flatten();
    let act = all().find(|x| x["IsActive"] == true && x["Type"] == "act")?;
    let now = text(act, "ID")?;
    let start = chrono::DateTime::parse_from_rfc3339(act["StartTime"].as_str()?).ok()?.timestamp_millis();
    // Ascendant arrived in June 2022
    let old = all().filter(|x| x["StartTime"].as_str().is_some_and(|s| s < "2022-06-15")).filter_map(|x| text(x, "ID")).collect();
    Some(Acts { now, start, old })
}

/// Every gun's skin and buddy, and their sprays, from one player's loadout.
fn read_loadout(lo: &Value) -> Skins {
    let mut s = Skins::new();
    for (weapon, item) in lo["Items"].as_object().into_iter().flatten() {
        let weapon = weapon.to_lowercase();
        if let Some(k) = text(&item["Sockets"][SKIN_SOCKET]["Item"], "ID") {
            s.insert(weapon.clone(), k.to_lowercase());
        }
        let buddy = item["Sockets"].as_object().into_iter().flatten().map(|(_, x)| &x["Item"]).find(|x| x["TypeID"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(BUDDY_TYPE)));
        if let Some(b) = buddy.and_then(|b| text(b, "ID")) {
            s.insert(format!("{BUDDY_KEY}{weapon}"), b.to_lowercase());
        }
    }
    // older replies list sprays by themselves, newer ones with the other expressions
    let old = lo["Sprays"]["SpraySelections"].as_array().into_iter().flatten().filter_map(|x| text(x, "SprayID"));
    let new = lo["Expressions"]["AESSelections"].as_array().into_iter().flatten()
        .filter(|x| x["TypeID"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(SPRAY_TYPE)))
        .filter_map(|x| text(x, "AssetID"));
    let mut sprays: Vec<String> = old.chain(new).map(|x| x.to_lowercase()).collect();
    sprays.dedup();
    for (i, x) in sprays.into_iter().enumerate() {
        s.insert(format!("{SPRAY_KEY}{i}"), x);
    }
    s
}

/// match id -> what it did to your rank, from Riot's list of your last ranked matches.
fn read_moves(v: &Value) -> HashMap<String, RrMove> {
    let one = |m: &Value| {
        let n = |k: &str| m[k].as_i64().unwrap_or(0);
        Some((text(m, "MatchID")?, RrMove { rr: m["RankedRatingEarned"].as_i64()?, before: n("TierBeforeUpdate"), after: n("TierAfterUpdate") }))
    };
    v["Matches"].as_array().into_iter().flatten().filter_map(one).collect()
}

/// Rank, peak and wins from Riot's reply about one player.
fn read_mmr(v: &Value, acts: &Acts) -> Mmr {
    let seasons = &v["QueueSkills"]["competitive"]["SeasonalInfoBySeasonID"];
    let (mut peak, mut career) = (0, 0);
    for (id, s) in seasons.as_object().into_iter().flatten() {
        career += s["NumberOfGames"].as_i64().unwrap_or(0);
        let wins = s["WinsByTier"].as_object().into_iter().flat_map(|m| m.keys()).filter_map(|t| t.parse::<i64>().ok());
        let best = wins.chain(s["CompetitiveTier"].as_i64()).max().unwrap_or(0);
        // Immortal and Radiant moved up three places to make room for Ascendant
        peak = peak.max(if best > 20 && acts.old.contains(id) { best + 3 } else { best });
    }
    let cur = &seasons[acts.now.as_str()];
    let n = |k: &str| cur[k].as_i64().unwrap_or(0);
    let (mut tier, mut rr) = (n("CompetitiveTier"), n("RankedRating"));
    // the result of their last ranked game wins if the act's summary says something else
    let last = &v["LatestCompetitiveUpdate"];
    let after = last["TierAfterUpdate"].as_i64().unwrap_or(0);
    if last["SeasonID"] == acts.now.as_str() && after > 0 && after != tier {
        (tier, rr) = (after, last["RankedRatingAfterUpdate"].as_i64().unwrap_or(0));
    }
    // only the first tier of a rank has shields; if Riot doesn't say how many are left, assume both
    let shields = if tier > 2 && tier % 3 == 0 { v["DerankProtectedGamesRemaining"].as_i64().unwrap_or(2) } else { 0 };
    Mmr { tier, rr, peak: peak.max(tier), wins: n("NumberOfWinsWithPlacements"), games: n("NumberOfGames"), career, shields }
}

/// Everyone in your party, you included, even when you're alone. An error when Riot didn't say.
fn read_party(v: &Value, pid: &str) -> R<HashMap<String, String>> {
    let Some(list) = v["Members"].as_array() else { return err("Couldn't read your party.") };
    let m: HashMap<_, _> = list.iter().filter_map(|m| Some((text(m, "Subject")?, pid.to_string()))).collect();
    if m.is_empty() { err("Couldn't read your party.") } else { Ok(m) }
}

/// Agent mastery comes with every player in agent select and in the match: the lifetime level,
/// or this act's if that's all there is.
fn mastery(p: &Value) -> Option<i64> {
    let b = if p["bonsaiBloomline"].is_object() { &p["bonsaiBloomline"] } else { &p["BonsaiBloomline"] };
    let n = |k: &str| {
        let lower = k[..1].to_lowercase() + &k[1..];
        b[k].as_i64().or_else(|| b[lower.as_str()].as_i64()).filter(|v| *v > 0)
    };
    n("BloomlineLongLevel").or_else(|| n("BloomlineShortLevel"))
}

fn rows(list: &Value, team: Option<&str>) -> Vec<Row> {
    let one = |p: &Value| {
        let id = &p["PlayerIdentity"];
        Row {
            puuid: text(p, "Subject").unwrap_or_default(),
            team: team.map(String::from).or_else(|| text(p, "TeamID")).unwrap_or_else(|| "?".into()),
            agent: text(p, "CharacterID").unwrap_or_default().to_lowercase(),
            incognito: id["Incognito"] == true,
            level: if id["HideAccountLevel"] == true { None } else { id["AccountLevel"].as_i64() },
            card: text(id, "PlayerCardID").map(|c| c.to_lowercase()),
            mastery: mastery(p),
        }
    };
    list.as_array().into_iter().flatten().map(one).collect()
}

impl Api for RealApi {
    fn session(&self) -> &Session {
        &self.s
    }

    fn current(&self) -> R<Option<Current>> {
        let me = self.ask(format!("{}/core-game/v1/players/{}", self.glz, self.s.puuid))?;
        if let Some(mid) = text(&me, "MatchID") {
            let m = self.ask(format!("{}/core-game/v1/matches/{mid}", self.glz))?;
            return Ok(Some(Current {
                phase: Phase::Game,
                map_id: text(&m, "MapID").unwrap_or_default(),
                queue: text(&m["MatchmakingData"], "QueueID").unwrap_or_default(),
                players: rows(&m["Players"], None),
                mid,
            }));
        }
        let Some(mid) = self.pregame_id()? else { return Ok(None) };
        let m = self.ask(format!("{}/pregame/v1/matches/{mid}", self.glz))?;
        let (ally, enemy) = (&m["AllyTeam"], &m["EnemyTeam"]);
        let mut players = rows(&ally["Players"], Some(ally["TeamID"].as_str().unwrap_or("?")));
        // Riot keeps the enemy team empty until the match starts; if it ever fills it in, they show
        players.extend(rows(&enemy["Players"], Some(enemy["TeamID"].as_str().unwrap_or("enemy"))));
        Ok(Some(Current {
            phase: Phase::Select,
            map_id: text(&m, "MapID").unwrap_or_default(),
            queue: text(&m, "QueueID").unwrap_or_default(),
            players,
            mid,
        }))
    }

    /// Everyone in your party, friends or not. It stays together through the match.
    fn my_party(&self) -> R<HashMap<String, String>> {
        let me = self.get(format!("{}/parties/v1/players/{}", self.glz, self.s.puuid))?;
        // everyone signed in to the game has a party, even alone: no answer means the request failed
        let Some(pid) = text(&me, "CurrentPartyID") else { return err("Couldn't read your party.") };
        let p = self.get(format!("{}/parties/v1/parties/{pid}", self.glz))?;
        read_party(&p, &pid)
    }

    fn in_agent_select(&self) -> bool {
        matches!(self.pregame_id(), Ok(Some(_)))
    }

    /// Leave agent select. Riot applies the normal dodge penalty.
    fn dodge(&self) -> R<()> {
        let Some(mid) = self.pregame_id()? else { return err("You can only dodge during agent select.") };
        match http_bytes("POST", &format!("{}/pregame/v1/matches/{mid}/quit", self.glz), &self.h, None) {
            Ok(_) => Ok(()),
            Err(e) if e.status > 0 => err(format!("Riot didn't accept the dodge (HTTP {}).", e.status)),
            Err(e) => Err(e),
        }
    }

    fn loadouts(&self, cur: &Current) -> R<HashMap<String, Skins>> {
        let kind = if cur.phase == Phase::Game { "core-game" } else { "pregame" };
        let v = self.get(format!("{}/{kind}/v1/matches/{}/loadouts", self.glz, cur.mid))?;
        let mut out = HashMap::new();
        // core-game entries name the player; pregame ones follow player order
        for (i, e) in v["Loadouts"].as_array().into_iter().flatten().enumerate() {
            let lo = if e["Loadout"].is_object() { &e["Loadout"] } else { e };
            let Some(sub) = text(lo, "Subject").or_else(|| cur.players.get(i).map(|p| p.puuid.clone())) else { continue };
            out.insert(sub, read_loadout(lo));
        }
        Ok(out)
    }

    fn names(&self, ids: &[String]) -> R<HashMap<String, String>> {
        let b = self.bytes("PUT", &format!("{}/name-service/v2/players", self.pd), Some(&json!(ids)))?;
        let v: Value = b.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let one = |r: &Value| Some((text(r, "Subject")?, format!("{}#{}", text(r, "GameName")?, r["TagLine"].as_str()?)));
        Ok(v.as_array().into_iter().flatten().filter_map(one).collect())
    }

    fn mmr(&self, id: &str) -> R<Option<Mmr>> {
        let v = self.get(format!("{}/mmr/v1/players/{id}", self.pd))?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(read_mmr(&v, &*self.acts()?)))
    }

    /// Ranked games only, newest first.
    fn history(&self, id: &str, from: usize, n: usize) -> R<Vec<Hist>> {
        self.list(id, from, n, &format!("&queue={RANKED}"), true)
    }
    fn more(&self, id: &str, from: usize, n: usize) -> R<Vec<Hist>> {
        self.list(id, from, n, &format!("&queue={RANKED}"), false)
    }
    fn played(&self, id: &str, n: usize) -> R<Vec<Hist>> {
        self.list(id, 0, n, "", true)
    }
    fn act_start(&self) -> R<i64> {
        Ok(self.acts()?.start)
    }

    fn rr_updates(&self) -> R<HashMap<String, RrMove>> {
        let v = self.get(format!(
            "{}/mmr/v1/players/{}/competitiveupdates?startIndex=0&endIndex=15&queue=competitive",
            self.pd, self.s.puuid
        ))?;
        Ok(read_moves(&v))
    }

    /// Finished matches never change, so they're kept on disk: players you've already seen
    /// load instantly.
    fn details(&self, mid: &str) -> R<Option<Arc<Match>>> {
        self.fetch(mid, true, true)
    }
    fn glance(&self, mid: &str, keep: bool) -> R<Option<Arc<Match>>> {
        self.fetch(mid, keep, false)
    }
    fn has(&self, mid: &str) -> bool {
        lock(&self.details).iter().any(|(k, _)| k == mid) || match_cache().join(format!("{mid}.json")).exists()
    }
    fn blocked(&self) -> bool {
        lock(&LISTS).until > now()
    }
    fn room(&self, list: bool) -> bool {
        lock(if list { &LISTS } else { &MATCHES }).room(now())
    }
}

/// Load the name tables early, so the first board already has pictures. Can be a big download.
pub fn warm_up() {
    tables();
    prune_match_cache();
}

/// Riot, for tests: finished matches, and one answer after another about your party.
#[cfg(test)]
pub mod fake {
    use super::*;

    #[derive(Default)]
    pub struct Fake {
        pub s: Session,
        pub matches: HashMap<String, Match>,
        pub parties: Mutex<Vec<R<HashMap<String, String>>>>, // the last one is next
        pub ranked: HashMap<String, Vec<Hist>>,
        pub any: HashMap<String, Vec<Hist>>,
        pub act: i64,
        pub asked: Mutex<Vec<String>>,
        pub full: std::sync::atomic::AtomicBool,
    }
    impl Api for Fake {
        fn session(&self) -> &Session { &self.s }
        fn current(&self) -> R<Option<Current>> { Ok(None) }
        fn my_party(&self) -> R<HashMap<String, String>> { lock(&self.parties).pop().expect("asked once too often") }
        fn in_agent_select(&self) -> bool { false }
        fn dodge(&self) -> R<()> { Ok(()) }
        fn loadouts(&self, _: &Current) -> R<HashMap<String, Skins>> { Ok(HashMap::new()) }
        fn names(&self, _: &[String]) -> R<HashMap<String, String>> { Ok(HashMap::new()) }
        fn mmr(&self, _: &str) -> R<Option<Mmr>> { Ok(None) }
        fn history(&self, id: &str, from: usize, n: usize) -> R<Vec<Hist>> {
            Ok(self.ranked.get(id).into_iter().flatten().skip(from).take(n).cloned().collect())
        }
        fn played(&self, id: &str, n: usize) -> R<Vec<Hist>> { Ok(self.any.get(id).into_iter().flatten().take(n).cloned().collect()) }
        fn act_start(&self) -> R<i64> { Ok(self.act) }
        fn has(&self, _: &str) -> bool { false }
        fn room(&self, _: bool) -> bool { !self.full.load(std::sync::atomic::Ordering::Relaxed) }
        fn rr_updates(&self) -> R<HashMap<String, RrMove>> { Ok(HashMap::new()) }
        fn details(&self, mid: &str) -> R<Option<Arc<Match>>> {
            lock(&self.asked).push(mid.into());
            Ok(self.matches.get(mid).cloned().map(Arc::new))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acts() -> Acts {
        find_acts(&json!({"Seasons": [
            {"ID": "old", "Type": "act", "IsActive": false, "StartTime": "2021-03-02T00:00:00Z"},
            {"ID": "ep", "Type": "episode", "IsActive": true, "StartTime": "2026-01-01T00:00:00Z"},
            {"ID": "now", "Type": "act", "IsActive": true, "StartTime": "2026-11-01T00:00:00Z"},
        ]})).unwrap()
    }
    fn reply(tier: i64, after: i64, season: &str) -> Value {
        json!({
            "QueueSkills": {"competitive": {"SeasonalInfoBySeasonID": {
                "now": {"CompetitiveTier": tier, "RankedRating": 10, "NumberOfGames": 9, "NumberOfWinsWithPlacements": 4},
            }}},
            "LatestCompetitiveUpdate": {"SeasonID": season, "TierAfterUpdate": after, "RankedRatingAfterUpdate": 70},
        })
    }

    #[test]
    fn every_account_gets_a_real_region() {
        assert_eq!((plays_in("ME1"), plays_in("EUW"), plays_in("LA2"), plays_in("oc1"), plays_in("KR")), ("eu", "eu", "latam", "ap", "kr"));
        let host = |r: &str| Session { region: Some(r.into()), ..Default::default() }.pp_host();
        assert_eq!((host("eu"), host("br"), host("kr")), ("euc1.pp.sgp.pvp.net".into(), "usw2.pp.sgp.pvp.net".into(), "apse1.pp.sgp.pvp.net".into()));
    }
    #[test]
    fn background_work_leaves_room() {
        let mut b = Budget::new(125.0, 50);
        b.sent.extend((0..50).map(|i| i as f64));
        assert!(!b.room(100.0));
        assert!(b.room(126.5)); // the oldest no longer count
        b.limited(200.0, 39);
        assert!(!b.room(238.0) && b.room(365.0));
    }
    #[test]
    fn reads_the_live_score() {
        let old = json!({"sessionLoopState": "INGAME", "partyOwnerMatchScoreAllyTeam": 7, "partyOwnerMatchScoreEnemyTeam": 5});
        assert_eq!(read_client(&old).unwrap().score, Some((7, 5)));
        let new = json!({"matchPresenceData": {"sessionLoopState": "INGAME"},
            "partyPresenceData": {"partyOwnerMatchScoreAllyTeam": 0, "partyOwnerMatchScoreEnemyTeam": 3}});
        assert_eq!(read_client(&new).unwrap().score, Some((0, 3)));
        // not said, or left over from the last match: no score rather than a wrong one
        assert_eq!(read_client(&json!({"sessionLoopState": "INGAME"})).unwrap().score, None);
        let menus = json!({"sessionLoopState": "MENUS", "partyOwnerMatchScoreAllyTeam": 13, "partyOwnerMatchScoreEnemyTeam": 9});
        assert_eq!(read_client(&menus), Some(Client { state: "MENUS".into(), score: None }));
        assert_eq!(read_client(&json!({})), None);
    }
    #[test]
    fn being_alone_is_not_a_failure() {
        let duo = read_party(&json!({"Members": [{"Subject": "a"}, {"Subject": "b"}]}), "p").unwrap();
        assert_eq!((duo.len(), duo["b"].as_str()), (2, "p"));
        assert_eq!(read_party(&json!({"Members": [{"Subject": "a"}]}), "p").unwrap().len(), 1);
        assert!(read_party(&json!({"Members": []}), "p").is_err());
        assert!(read_party(&Value::Null, "p").is_err());
    }
    #[test]
    fn spots_a_rank_up() {
        let m = read_moves(&json!({"Matches": [
            {"MatchID": "up", "RankedRatingEarned": 21, "TierBeforeUpdate": 13, "TierAfterUpdate": 14},
            {"MatchID": "same", "RankedRatingEarned": 18, "TierBeforeUpdate": 13, "TierAfterUpdate": 13},
            {"MatchID": "down", "RankedRatingEarned": -17, "TierBeforeUpdate": 14, "TierAfterUpdate": 13},
            {"MatchID": "placed", "RankedRatingEarned": 0, "TierBeforeUpdate": 0, "TierAfterUpdate": 13},
            {"MatchID": "bare", "RankedRatingEarned": 5},
            {"MatchID": "pending"},
        ]}));
        assert_eq!(m["up"], RrMove { rr: 21, before: 13, after: 14 });
        assert!(m["up"].ranked_up());
        assert!(!["same", "down", "placed", "bare"].iter().any(|k| m[*k].ranked_up()));
        assert!(!m.contains_key("pending")); // no RR yet
    }
    #[test]
    fn last_game_decides_the_rank() {
        let m = read_mmr(&reply(24, 23, "now"), &acts());
        assert_eq!((m.tier, m.rr, m.peak), (23, 70, 24)); // dropped from Immortal 1 to Ascendant 3
        let m = read_mmr(&reply(24, 23, "old"), &acts());
        assert_eq!((m.tier, m.rr), (24, 10)); // a game from another act says nothing about now
        let m = read_mmr(&reply(0, 0, "now"), &acts());
        assert_eq!((m.tier, m.peak), (0, 0));
    }

    #[test]
    fn shields_only_count_in_the_first_tier() {
        let left = |tier: i64, n: Option<i64>| {
            let mut v = reply(tier, tier, "now");
            if let Some(n) = n {
                v["DerankProtectedGamesRemaining"] = n.into();
            }
            read_mmr(&v, &acts()).shields
        };
        assert_eq!([left(12, Some(2)), left(12, Some(0)), left(12, None), left(13, Some(2)), left(13, None)], [2, 0, 2, 0, 0]);
    }

    #[test]
    fn peaks_from_before_ascendant_move_up() {
        let v = json!({"QueueSkills": {"competitive": {"SeasonalInfoBySeasonID": {
            "old": {"CompetitiveTier": 20, "WinsByTier": {"19": 3, "21": 1}},
        }}}});
        assert_eq!(read_mmr(&v, &acts()).peak, 24);
        assert!(find_acts(&Value::Null).is_none());
    }

    #[test]
    fn newest_version_in_log_wins() {
        let log = "x CI server version: release-11.01-shipping-1-2\r\ny CI server version: release-11.02-shipping-3-4\r\nz";
        assert_eq!(super::find_version(log).as_deref(), Some("release-11.02-shipping-3-4"));
        assert_eq!(super::find_version("nothing"), None);
    }
}
