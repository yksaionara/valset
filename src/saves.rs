//! Saving and loading VALORANT settings. Two places hold them, and valset saves both:
//!   * Riot's cloud: sens, keybinds, crosshair, audio, general
//!   * GameUserSettings.ini on this PC: video
//! A load backs the account up first and keeps everything it doesn't recognise untouched.
use crate::riot::{account_config_dirs, client_version, config_root, get_session, Session};
use crate::util::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const SETTINGS_TYPE: &str = "Ares.PlayerSettings";
const VIDEO_FILE: &str = "GameUserSettings.ini";
pub const CATEGORIES: [&str; 6] = ["sens", "crosshair", "keybinds", "audio", "general", "video"];
const AUTO_KEEP: usize = 10;
static WRITING: Mutex<()> = Mutex::new(()); // one load at a time

// ---- Riot's cloud copy

fn decode_blob(b: &str) -> R<Value> {
    let raw = STANDARD.decode(b).or_else(|_| err("Riot sent settings valset can't read."))?;
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(&raw[..]).read_to_end(&mut out)?;
    Ok(serde_json::from_slice(&out)?)
}
fn encode_blob(v: &Value) -> R<String> {
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(v.to_string().as_bytes())?;
    Ok(STANDARD.encode(z.finish()?))
}
fn pp_call(s: &Session, method: &str, path: &str, body: Option<&Value>) -> R<Value> {
    let url = format!("https://{}/playerPref/v3/{path}", s.pp_host());
    // reading or writing the same settings twice changes nothing, so a hiccup is simply tried again
    for pause in [400, 1500] {
        match http(method, &url, &s.headers(), body) {
            Err(e) if e.status == 0 || e.status == 429 || e.status >= 500 => {
                std::thread::sleep(std::time::Duration::from_millis(pause.max(e.retry.min(5) * 1000)))
            }
            r => return r.map_err(refused),
        }
    }
    http(method, &url, &s.headers(), body).map_err(refused)
}
fn refused(e: Err) -> Err {
    match e.status {
        401 | 403 => Err { msg: format!("Riot refused the request (HTTP {}). Restart the Riot Client.", e.status), ..e },
        _ => e,
    }
}
/// The account's settings at Riot. None: it never had any, because VALORANT was never opened on it.
pub fn get_cloud(s: &Session) -> R<Option<Value>> {
    match pp_call(s, "GET", &format!("getPreference/{SETTINGS_TYPE}"), None) {
        Ok(r) => read_cloud(&r),
        Err(e) if never_stored(&e) => Ok(None),
        Err(e) => Err(e),
    }
}
/// Riot has its own name for this. The HTTP status alone won't do: a 404 is also what it says when
/// the address is gone, and taking that for an empty account could write over someone's settings.
fn never_stored(e: &Err) -> bool {
    e.code == "PLAYER_PREFERENCE_NOT_FOUND"
}
fn read_cloud(r: &Value) -> R<Option<Value>> {
    match &r["data"] {
        Value::String(d) if !d.is_empty() => {
            let v = decode_blob(d)?;
            if v.is_object() { Ok(Some(v)) } else { err("Riot sent settings valset can't read.") }
        }
        Value::String(_) => Ok(None),
        Value::Null if r.is_object() => Ok(None),
        // anything else isn't an answer: never take it for an empty account and write over it
        _ => err("Riot sent settings valset can't read."),
    }
}
fn put_cloud(s: &Session, v: &Value) -> R<()> {
    pp_call(s, "PUT", "savePreference", Some(&json!({"type": SETTINGS_TYPE, "data": encode_blob(v)?}))).map(|_| ())
}

// ---- which part of the settings something belongs to

pub fn category(setting: &str) -> &'static str {
    let name = setting.rsplit("::").next().unwrap_or(setting);
    // these belong to this PC or account, and are never loaded onto another
    let exact = ["VoiceDeviceCaptureHandle", "VoiceDeviceRenderHandle", "DefaultMonitorDeviceID",
                 "PreferredMonitorDeviceID", "PreferredGamePods"];
    if exact.contains(&name) || ["HasSeen", "HasAccepted", "HasEver", "LastSeen", "LastAccepted"].iter().any(|p| name.starts_with(p)) {
        return "machine";
    }
    let e = name.to_lowercase();
    if e.contains("crosshair") {
        "crosshair"
    } else if e.starts_with("mic") {
        "audio"
    } else if e.contains("sensitivity") || e.contains("mouseinvert") || e.contains("invertmouse") {
        "sens"
    } else if ["volume", "audio", "sound", "music", "voice", "mute", "hrtf", "speaker", "mic"].iter().any(|w| e.contains(w)) {
        "audio"
    } else {
        "general"
    }
}

fn setting(i: &Value) -> &str {
    i["settingEnum"].as_str().unwrap_or("")
}
fn is_setting_list(v: Option<&Value>) -> bool {
    v.and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty() && a.iter().all(|i| i.get("settingEnum").is_some()))
}
fn is_mapping(k: &str) -> bool {
    k.to_lowercase().ends_with("mappings")
}

/// The account's current settings with the chosen parts swapped in from the save. Keys valset
/// doesn't know are left alone, so settings Riot adds in later patches survive.
pub fn merge(current: &Value, save: &Value, cats: &[&str]) -> Value {
    let empty = Map::new();
    let (cur, sv) = (current.as_object().unwrap_or(&empty), save.as_object().unwrap_or(&empty));
    let mut out = cur.clone();
    let keys: Vec<&String> = cur.keys().chain(sv.keys().filter(|k| !cur.contains_key(*k))).collect();
    for k in keys {
        let (c, s) = (cur.get(k), sv.get(k).filter(|v| !v.is_null()));
        if is_setting_list(c) || is_setting_list(s) {
            let items = |v: Option<&Value>, want: bool| -> Vec<Value> {
                let it = v.and_then(|v| v.as_array()).into_iter().flatten();
                it.filter(|i| cats.contains(&category(setting(i))) == want).cloned().collect()
            };
            let mut list = items(c, false);
            list.extend(items(s, true));
            out.insert(k.clone(), Value::Array(list));
        } else if is_mapping(k) {
            if let (true, Some(s)) = (cats.contains(&"keybinds"), s) {
                out.insert(k.clone(), s.clone());
            }
        } else if let (None, Some(s), true) = (c, s, cats.contains(&"general") && !k.to_lowercase().contains("version")) {
            out.insert(k.clone(), s.clone());
        }
    }
    Value::Object(out)
}

/// Settings for an account that has none yet: the chosen parts of the save, plus what the game needs
/// to take them as settings that were already in use.
fn first(save: &Value, cats: &[&str]) -> Value {
    let mut out = merge(&json!({}), save, cats);
    for (k, v) in save.as_object().into_iter().flatten() {
        if k.to_lowercase().contains("version") {
            out[k] = v.clone();
        } else if is_setting_list(Some(v)) {
            let applied = v.as_array().into_iter().flatten().filter(|i| setting(i).ends_with("::HasEverAppliedRoamingSettings"));
            let list = out[k].as_array().cloned().unwrap_or_default();
            out[k] = list.into_iter().chain(applied.cloned()).collect();
        }
    }
    out
}

/// 1 and 1.0 are the same setting, whichever way Riot writes it back.
fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) => a.iter().map(norm).collect(),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        v => v.clone(),
    }
}

type Flat = BTreeMap<(String, String), Value>;

/// (part, setting) -> value, for comparing
pub fn flatten(cloud: &Value) -> Flat {
    let mut out = Flat::new();
    for (k, v) in cloud.as_object().into_iter().flatten() {
        let list = v.as_array().into_iter().flatten();
        if is_setting_list(Some(v)) {
            for i in list {
                let e = setting(i);
                out.insert((category(e).into(), e.rsplit("::").next().unwrap_or(e).into()), norm(&i["value"]));
            }
        } else if is_mapping(k) {
            for i in list.filter_map(|i| i.as_object()) {
                let g = |f: &str| i.get(f).map(|v| v.as_str().map_or(v.to_string(), String::from)).unwrap_or_default();
                let label = format!("{k} {} {} {}", g("name"), g("bindIndex"), g("characterName"));
                let rest: BTreeMap<_, _> = i.iter().map(|(k, v)| (k.clone(), norm(v))).collect();
                out.insert(("keybinds".into(), label), json!(rest));
            }
        }
    }
    out
}

// ---- video settings on this PC

fn ini_files(root: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            ini_files(&p, out);
        } else if e.file_name().to_string_lossy().eq_ignore_ascii_case(VIDEO_FILE) {
            out.push(p);
        }
    }
}
fn inis(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    ini_files(root, &mut v);
    v
}
fn read_ini_dir(root: &Path) -> BTreeMap<(String, String, String), String> {
    let mut out = BTreeMap::new();
    for f in inis(root) {
        let rel = f.strip_prefix(root).unwrap_or(&f).to_string_lossy().to_string();
        let mut section = String::new();
        for line in String::from_utf8_lossy(&std::fs::read(&f).unwrap_or_default()).lines().map(str::trim) {
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].into();
            } else if let Some((k, v)) = line.split_once('=').filter(|_| !line.starts_with(';')) {
                out.insert((rel.clone(), section.clone(), k.trim().into()), v.trim().into());
            }
        }
    }
    out
}
fn subdirs(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|d| d.path()).filter(|p| p.is_dir()).collect();
    v.sort();
    v
}
fn copy_file(from: &Path, to: &Path) -> R<()> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    if let Ok(m) = std::fs::metadata(to) {
        let mut p = m.permissions();
        if p.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false); // some people set these read-only
            std::fs::set_permissions(to, p)?;
        }
    }
    std::fs::copy(from, to)?;
    Ok(())
}
fn save_video(puuid: &str, dest: &Path) -> R<Vec<String>> {
    let mut saved = vec![];
    for d in account_config_dirs(puuid) {
        let name = d.file_name().unwrap_or_default().to_string_lossy().to_string();
        let files = inis(&d);
        for f in &files {
            copy_file(f, &dest.join(&name).join(f.strip_prefix(&d).unwrap_or(f)))?;
        }
        if !files.is_empty() {
            saved.push(name);
        }
    }
    Ok(saved)
}
/// Returns how many files were written, or why none could be.
fn load_video(from: &Path, s: &Session) -> R<Result<usize, &'static str>> {
    let mut targets = account_config_dirs(&s.puuid);
    if let (true, Some(r)) = (targets.is_empty(), &s.region) {
        // VALORANT was never opened on it here: make the folder the game would
        targets.push(config_root().join(format!("{}-{r}", s.puuid)));
    }
    copy_video(from, &s.puuid, targets)
}
fn copy_video(from: &Path, puuid: &str, targets: Vec<PathBuf>) -> R<Result<usize, &'static str>> {
    let sources = subdirs(from);
    if sources.is_empty() {
        return Ok(Err("This save has no video settings."));
    }
    if targets.is_empty() {
        return Ok(Err("Video wasn't loaded: the Riot Client didn't say which region this account plays in."));
    }
    let mut n = 0;
    for t in targets {
        let suffix = t.file_name().unwrap_or_default().to_string_lossy().get(puuid.len()..).unwrap_or("").to_string();
        let src = sources.iter().find(|s| s.to_string_lossy().ends_with(&suffix)).unwrap_or(&sources[0]);
        for f in inis(src) {
            copy_file(&f, &t.join(f.strip_prefix(src).unwrap_or(&f)))?;
            n += 1;
        }
    }
    Ok(Ok(n))
}

// ---- the saves on disk

#[derive(Clone, Debug)]
pub struct Snap {
    pub path: PathBuf,
    pub id: String,
    pub label: String,
    pub puuid: String,
    pub account: String,
    pub created: String,
    pub auto: bool,
    pub video: bool,
}

impl Snap {
    fn read(meta: &Path) -> Option<Snap> {
        let m: Value = serde_json::from_slice(&std::fs::read(meta).ok()?).ok()?;
        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let puuid = s("puuid");
        if s("id").is_empty() || puuid.is_empty() {
            return None;
        }
        Some(Snap {
            path: meta.parent()?.to_path_buf(),
            id: s("id"),
            label: s("label"),
            account: if s("account").is_empty() { puuid.chars().take(8).collect() } else { s("account") },
            created: s("created"),
            auto: m["auto"] == true,
            video: m["video_folders"].as_array().is_some_and(|a| !a.is_empty()),
            puuid,
        })
    }
    pub fn title(&self) -> &str {
        match self.label.as_str() {
            "" => &self.id,
            "before restore" if self.auto => "Before your last load",
            "before undo" if self.auto => "Before your last undo",
            "auto on login" if self.auto => "First time signed in",
            x => x,
        }
    }
    /// Same account, same name, same kind: the same save made again.
    fn key(&self) -> (String, String, bool) {
        (self.puuid.clone(), self.label.trim().to_lowercase(), self.auto)
    }
    pub fn cloud(&self) -> R<Value> {
        Ok(serde_json::from_slice(&std::fs::read(self.path.join("cloud.json"))?)?)
    }
}

/// Newest save per account and name; the signed-in account first.
pub fn all(current: Option<&str>) -> Vec<Snap> {
    let mut v: Vec<Snap> = vec![];
    for acc in subdirs(&profiles()) {
        v.extend(subdirs(&acc.join("snapshots")).iter().filter_map(|d| Snap::read(&d.join("meta.json"))));
    }
    v.sort_by(|a, b| (&b.created, &b.id).cmp(&(&a.created, &a.id)));
    let mut seen = HashSet::new();
    v.retain(|x| seen.insert(x.key()));
    v.sort_by_key(|x| (Some(x.puuid.as_str()) != current, x.account.to_lowercase()));
    v
}

pub fn find(r: &str, current: Option<&str>) -> R<Snap> {
    let v = all(current);
    if let Some(x) = r.parse::<usize>().ok().and_then(|i| v.get(i.wrapping_sub(1))) {
        return Ok(x.clone());
    }
    let hit = v.iter().find(|x| x.id == r).or_else(|| v.iter().find(|x| x.label.eq_ignore_ascii_case(r)));
    hit.cloned().map_or_else(|| err(format!("No save matches \"{r}\".")), Ok)
}

fn slug(t: &str) -> String {
    let mut out = String::new();
    for c in t.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(40).collect()
}
fn free_dir(base: &Path, name: &str) -> PathBuf {
    let mut p = base.join(name);
    let mut n = 2;
    while p.exists() {
        p = base.join(format!("{name}-{n}"));
        n += 1;
    }
    p
}

pub fn save(s: &Session, label: &str, auto: bool) -> R<Snap> {
    match get_cloud(s)? {
        Some(cloud) => save_these(s, label, auto, &cloud),
        None => err("This account has no settings yet. Load one of your saves onto it, or open VALORANT on it once."),
    }
}
fn save_these(s: &Session, label: &str, auto: bool, cloud: &Value) -> R<Snap> {
    let now = chrono::Local::now();
    let base = profiles().join(&s.puuid).join("snapshots");
    let sl = slug(label);
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    let path = free_dir(&base, &if sl.is_empty() { stamp } else { format!("{stamp}_{sl}") });
    let write = || -> R<Snap> {
        std::fs::create_dir_all(&path)?;
        std::fs::write(path.join("cloud.json"), serde_json::to_vec_pretty(cloud)?)?;
        let video = save_video(&s.puuid, &path.join("video"))?;
        let created = now.format("%Y-%m-%dT%H:%M:%S").to_string();
        let meta = json!({
            "id": path.file_name().unwrap_or_default().to_string_lossy(), "label": label, "auto": auto, "created": created,
            "puuid": s.puuid, "account": s.display(), "region": s.region,
            "client_version": client_version(), "video_folders": video,
        });
        std::fs::write(path.join("meta.json"), serde_json::to_vec_pretty(&meta)?)?;
        let acc = json!({"puuid": s.puuid, "name": s.name, "tag": s.tag, "region": s.region, "last_seen": created});
        std::fs::write(profiles().join(&s.puuid).join("account.json"), serde_json::to_vec_pretty(&acc)?)?;
        Snap::read(&path.join("meta.json")).map_or_else(|| err("The save couldn't be read back."), Ok)
    };
    let new = write().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&path); // no half-written saves
    })?;
    // only now that the new save is safely on disk does an older one with the same name go
    for d in subdirs(&base) {
        if let Some(old) = Snap::read(&d.join("meta.json")).filter(|o| o.path != new.path && o.key() == new.key()) {
            let _ = std::fs::remove_dir_all(old.path);
        }
    }
    if auto {
        for old in all(None).into_iter().filter(|x| x.auto && x.puuid == s.puuid).skip(AUTO_KEEP) {
            let _ = std::fs::remove_dir_all(old.path);
        }
    }
    Ok(new)
}

const FIRST: &str = " It's this account's first settings, so there's nothing to undo to.";

/// Write the settings and read them back. Returns what to say if they aren't the same.
fn put_checked(s: &Session, v: &Value) -> R<&'static str> {
    put_cloud(s, v)?;
    let same = get_cloud(s).is_ok_and(|c| c.is_some_and(|c| flatten(&c) == flatten(v)));
    Ok(if same { "" } else { " Riot's copy doesn't fully match, check it in game." })
}

/// Back the account up, then write the chosen parts of the save onto it. Returns a note to add
/// to the result, if something needs saying.
pub fn apply(s: &Session, snap: &Snap, cats: &[&str], backup: &str) -> R<String> {
    if game_running() {
        return err("Close VALORANT first. It overwrites your settings when it exits.");
    }
    let mut note = String::new();
    let cloud: Vec<&str> = cats.iter().copied().filter(|c| *c != "video").collect();
    if !cloud.is_empty() {
        let theirs = snap.cloud()?; // read it before anything changes
        let merged = match get_cloud(s)? {
            Some(now) => {
                save_these(s, backup, true, &now)?;
                merge(&now, &theirs, &cloud)
            }
            None => {
                note = FIRST.into();
                first(&theirs, &cloud)
            }
        };
        note += put_checked(s, &merged)?;
    }
    if cats.contains(&"video") {
        if let Err(why) = load_video(&snap.path.join("video"), s)? {
            note += &format!(" {why}");
        }
    }
    Ok(note)
}

/// The save that loads by itself on accounts VALORANT was never opened on. It's remembered by account
/// and name, so saving again under that name keeps it the default.
pub fn is_default(x: &Snap, default: &Value) -> bool {
    !x.auto && default["puuid"] == x.puuid.as_str() && default["label"].as_str().is_some_and(|l| l.trim().eq_ignore_ascii_case(x.label.trim()))
}
/// Nobody asked for this load, so it only ever writes to an account that has nothing: Riot has to say
/// so twice, and any doubt means leaving it alone.
fn only_if_new(look: impl Fn() -> R<bool>, write: impl FnOnce() -> R<String>) -> R<Option<String>> {
    if !look()? {
        return Ok(None);
    }
    std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 0 } else { 1000 }));
    if look()? { write().map(Some) } else { Ok(None) }
}
/// `puuid` just signed in: give it the default save if it's new. None: there was nothing to do.
pub fn load_default(puuid: &str, default: &Value) -> R<Option<String>> {
    if is_demo() || !account_config_dirs(puuid).is_empty() {
        return Ok(None); // VALORANT was opened on it here before
    }
    let Some(snap) = all(None).into_iter().find(|x| is_default(x, default)) else { return Ok(None) };
    let _one = lock(&WRITING);
    let s = get_session()?;
    if s.puuid != puuid {
        return Ok(None); // someone else signed in meanwhile, and gets their own look
    }
    let look = || Ok(!game_running() && account_config_dirs(puuid).is_empty() && get_cloud(&s)?.is_none());
    only_if_new(look, || {
        let mut note = put_checked(&s, &first(&snap.cloud()?, &CATEGORIES))?.to_string();
        // the settings are in by now, so a problem with the video file is only something to mention
        match load_video(&snap.path.join("video"), &s) {
            Ok(Ok(_)) => {}
            Ok(Err(why)) => note += &format!(" {why}"),
            Err(e) => note += &format!(" Video wasn't loaded: {}", e.msg),
        }
        Ok(format!("New account: loaded \"{}\" onto {}.{note}", snap.title(), s.display()))
    })
}

fn undo_backup(puuid: &str) -> Option<Snap> {
    all(Some(puuid)).into_iter().find(|x| x.puuid == puuid && x.auto && x.label == "before restore")
}

// ---- what the Saves screen does

#[derive(Clone, Default)]
pub struct Listing {
    pub account: Option<String>,
    pub puuid: String,
    pub saves: Vec<Snap>,
    pub can_undo: bool,
}

fn guard() -> R<()> {
    if is_demo() { err("Saving and loading is off in the demo, so your account isn't touched.") } else { Ok(()) }
}

pub fn listing() -> Listing {
    let s = if is_demo() { None } else { get_session().ok() };
    let puuid = s.as_ref().map(|s| s.puuid.clone()).unwrap_or_default();
    Listing {
        account: s.map(|s| s.display()),
        saves: all(Some(&puuid)),
        can_undo: undo_backup(&puuid).is_some(),
        puuid,
    }
}
pub fn do_save(label: &str) -> R<String> {
    guard()?;
    let s = get_session()?;
    let label = if label.trim().is_empty() { s.display() } else { label.trim().to_string() };
    Ok(format!("Saved \"{}\".", save(&s, &label, false)?.label))
}
pub fn do_load(id: &str, cats: &[&str]) -> R<String> {
    guard()?;
    let _one = lock(&WRITING);
    let s = get_session()?; // whoever is signed in right now gets the settings
    let snap = find(id, Some(&s.puuid))?;
    let note = apply(&s, &snap, cats, "before restore")?;
    Ok(format!("Loaded \"{}\" onto {}.{note}", snap.title(), s.display()))
}
pub fn do_undo() -> R<String> {
    guard()?;
    let _one = lock(&WRITING);
    let s = get_session()?;
    let Some(b) = undo_backup(&s.puuid) else { return err("Nothing to undo on this account.") };
    let note = apply(&s, &b, &CATEGORIES, "before undo")?;
    let _ = std::fs::remove_dir_all(&b.path); // used up, so undoing twice doesn't redo the load
    Ok(format!("Put {} back to how it was.{note}", s.display()))
}
pub fn do_delete(id: &str) -> R<String> {
    guard()?;
    let x = find(id, None)?;
    std::fs::remove_dir_all(&x.path)?;
    // older copies under the same name (from before saving replaced them) would pop up in its place
    for d in x.path.parent().map(subdirs).unwrap_or_default() {
        if Snap::read(&d.join("meta.json")).is_some_and(|o| o.key() == x.key()) {
            let _ = std::fs::remove_dir_all(d);
        }
    }
    Ok(format!("Deleted \"{}\".", x.title()))
}

/// How many settings a load would change, per part. None: the save doesn't have that part.
#[derive(Clone)]
pub struct Diff {
    pub parts: Vec<(&'static str, Option<usize>)>,
    pub fresh: bool, // the account has no settings yet
}
pub fn do_diff(id: &str) -> R<Diff> {
    guard()?;
    let s = get_session()?;
    let snap = find(id, Some(&s.puuid))?;
    let now = get_cloud(&s)?;
    let fresh = now.is_none();
    let (cur, old) = (flatten(&now.unwrap_or_default()), flatten(&snap.cloud()?));
    let keys: BTreeSet<_> = cur.keys().chain(old.keys()).collect();
    let changed = |c: &str| keys.iter().filter(|k| k.0 == c && cur.get(**k) != old.get(**k)).count();
    let video = || {
        let src = subdirs(&snap.path.join("video")).into_iter().next()?;
        let dir = account_config_dirs(&s.puuid).into_iter().next();
        let (a, b) = (dir.map(|d| read_ini_dir(&d)).unwrap_or_default(), read_ini_dir(&src));
        Some(a.keys().chain(b.keys()).collect::<BTreeSet<_>>().iter().filter(|k| a.get(**k) != b.get(**k)).count())
    };
    let parts = CATEGORIES.iter().map(|c| (*c, if *c == "video" { video() } else { Some(changed(c)) })).collect();
    Ok(Diff { parts, fresh })
}

// ---- sharing a save as a .zip

pub fn export(x: &Snap, file: &Path) -> R<()> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() { walk(&p, out) } else { out.push(p) }
        }
    }
    let bad = |e: zip::result::ZipError| Err { msg: format!("Couldn't write the zip: {e}"), status: 0, retry: 0, code: String::new() };
    let mut z = zip::ZipWriter::new(std::fs::File::create(file)?);
    let mut files = vec![];
    walk(&x.path, &mut files);
    for f in files {
        let name = f.strip_prefix(&x.path).unwrap_or(&f).to_string_lossy().replace('\\', "/");
        z.start_file(name, zip::write::SimpleFileOptions::default()).map_err(bad)?;
        z.write_all(&std::fs::read(&f)?)?;
    }
    z.finish().map_err(bad)?;
    Ok(())
}

pub fn import(file: &Path) -> R<String> {
    let bad = "That zip isn't a valset export.";
    let mut z = zip::ZipArchive::new(std::fs::File::open(file)?).or_else(|_| err(bad))?;
    let mut read = |name: &str| -> R<Vec<u8>> {
        let mut b = vec![];
        z.by_name(name).or_else(|_| err(bad))?.read_to_end(&mut b)?;
        Ok(b)
    };
    let mut meta: Value = serde_json::from_slice(&read("meta.json")?)?;
    serde_json::from_slice::<Value>(&read("cloud.json")?)?;
    let or = |s: String, d: &str| if s.is_empty() { d.to_string() } else { s };
    let puuid = or(slug(meta["puuid"].as_str().unwrap_or("")), "imported");
    let dest = free_dir(&profiles().join(&puuid).join("snapshots"), &or(slug(meta["id"].as_str().unwrap_or("")), "import"));
    for i in 0..z.len() {
        let mut f = z.by_index(i).or_else(|_| err(bad))?;
        let Some(rel) = f.enclosed_name() else { return err("That zip has unsafe paths in it.") };
        if f.is_dir() {
            continue;
        }
        let mut b = vec![];
        f.read_to_end(&mut b)?;
        write_atomic(&dest.join(rel), &b)?;
    }
    meta["id"] = json!(dest.file_name().unwrap_or_default().to_string_lossy());
    meta["puuid"] = json!(puuid);
    std::fs::write(dest.join("meta.json"), serde_json::to_vec_pretty(&meta)?)?;
    Ok(format!("Imported {}.", meta["id"].as_str().unwrap_or("")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloud(sens: f64, cross: &str, mon: &str, key: &str) -> Value {
        json!({
            "floatSettings": [{"settingEnum": "E::MouseSensitivity", "value": sens}, {"settingEnum": "E::NewThing", "value": 1}],
            "stringSettings": [{"settingEnum": "E::CrosshairProfileName", "value": cross},
                               {"settingEnum": "E::DefaultMonitorDeviceID", "value": mon}],
            "actionMappings": [{"name": "Jump", "bindIndex": 0, "key": key}],
            "roamingSetttingsVersion": 7
        })
    }

    #[test]
    fn merge_only_touches_the_chosen_parts() {
        let (a, b) = (cloud(0.35, "mine", "mon-a", "Space"), cloud(0.42, "theirs", "mon-b", "V"));
        let m = flatten(&merge(&a, &b, &["sens"]));
        let get = |c: &str, k: &str| m[&(c.to_string(), k.to_string())].clone();
        assert_eq!(get("sens", "MouseSensitivity"), json!(0.42));
        assert_eq!(get("crosshair", "CrosshairProfileName"), json!("mine"));
        let all = merge(&a, &b, &CATEGORIES);
        assert_eq!(all["actionMappings"][0]["key"], "V");
        assert_eq!(flatten(&all)[&("machine".into(), "DefaultMonitorDeviceID".into())], json!("mon-a")); // stays this PC's
    }

    #[test]
    fn an_account_without_settings_gets_the_whole_save() {
        let mut a = cloud(0.42, "mine", "mon-a", "V");
        a["boolSettings"] = json!([{"settingEnum": "E::HasEverAppliedRoamingSettings", "value": true},
            {"settingEnum": "E::HasAcceptedCodeOfConduct", "value": true}, {"settingEnum": "E::LastAcceptedCodeOfConductVersion", "value": true}]);
        let f = first(&a, &CATEGORIES);
        assert_eq!((&f["roamingSetttingsVersion"], &f["actionMappings"][0]["key"]), (&json!(7), &json!("V")));
        // this PC's monitor and what someone else agreed to stay behind
        assert_eq!(f["boolSettings"], json!([a["boolSettings"][0]]));
        assert_eq!(f["stringSettings"], json!([a["stringSettings"][0]]));
        let sens = first(&a, &["sens"]);
        assert_eq!((sens["floatSettings"].as_array().unwrap().len(), sens.get("actionMappings")), (1, None));
    }

    #[test]
    fn only_a_clear_answer_means_no_settings() {
        assert!(read_cloud(&json!({"type": "x", "data": ""})).unwrap().is_none());
        assert!(read_cloud(&json!({"type": "x"})).unwrap().is_none());
        assert!(read_cloud(&json!({"data": encode_blob(&json!({"a": 1})).unwrap()})).unwrap().is_some());
        let said = |status, code: &str| never_stored(&Err { msg: String::new(), status, retry: 0, code: code.into() });
        assert!(said(404, "PLAYER_PREFERENCE_NOT_FOUND") && said(400, "PLAYER_PREFERENCE_NOT_FOUND"));
        assert!(!said(404, "SERVER_ENDPOINT_NOT_FOUND") && !said(400, "INVALID_PLAYER_PREFERENCES_TYPE") && !said(404, ""));
        // an empty or broken reply must never lead to a write
        assert!(read_cloud(&Value::Null).is_err() && read_cloud(&json!({"data": 5})).is_err() && read_cloud(&json!({"data": "!"})).is_err());
    }

    #[test]
    fn the_default_save_only_goes_onto_a_new_account() {
        use std::cell::Cell;
        let run = |answers: Vec<R<bool>>| {
            let (left, wrote) = (std::cell::RefCell::new(answers.into_iter()), Cell::new(false));
            let r = only_if_new(|| left.borrow_mut().next().unwrap(), || {
                wrote.set(true);
                Ok("done".into())
            });
            (r.map_err(|e| e.msg), wrote.get())
        };
        assert_eq!(run(vec![Ok(true), Ok(true)]), (Ok(Some("done".into())), true));
        assert_eq!(run(vec![Ok(false)]), (Ok(None), false)); // it has settings
        assert_eq!(run(vec![Ok(true), Ok(false)]), (Ok(None), false)); // it does after all
        assert!(matches!(run(vec![err("no answer")]), (Err(_), false)));
        assert!(matches!(run(vec![Ok(true), err("no answer")]), (Err(_), false)));
    }

    #[test]
    fn the_default_is_found_by_account_and_name() {
        let x = |id: &str, puuid: &str, label: &str, auto| Snap {
            path: PathBuf::new(), id: id.into(), label: label.into(), puuid: puuid.into(), account: String::new(), created: String::new(), auto, video: true,
        };
        let d = json!({"puuid": "a", "label": "Main"});
        assert!(is_default(&x("1", "a", "Main", false), &d) && is_default(&x("2", "a", "main ", false), &d)); // saved again
        assert!(!is_default(&x("1", "b", "Main", false), &d) && !is_default(&x("1", "a", "other", false), &d) && !is_default(&x("1", "a", "Main", true), &d));
        assert!(!is_default(&x("1", "", "", false), &Value::Null));
    }

    /// Only reads. The signed-in account has settings, so neither look may call it new.
    #[test]
    #[ignore = "needs a signed-in Riot Client"]
    fn live_account_with_settings_isnt_new() {
        let s = get_session().unwrap();
        assert!(get_cloud(&s).unwrap().is_some());
        assert!(!account_config_dirs(&s.puuid).is_empty());
        // Riot names what went wrong, and a wrong address isn't an empty account
        let e = pp_call(&s, "GET", &format!("getNothing/{SETTINGS_TYPE}"), None).unwrap_err();
        assert_eq!((e.status, e.code.as_str(), never_stored(&e)), (404, "SERVER_ENDPOINT_NOT_FOUND", false));
    }

    #[test]
    fn video_goes_into_a_folder_that_isnt_there_yet() {
        let d = std::env::temp_dir().join(format!("valset-video-{}", std::process::id()));
        let from = d.join("save/old-id-eu/WindowsClient");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join(VIDEO_FILE), "[a]\nb=1").unwrap();
        let to = d.join("Config/new-id-eu");
        assert_eq!(copy_video(&d.join("save"), "new-id", vec![to.clone()]).unwrap(), Ok(1));
        assert_eq!(std::fs::read_to_string(to.join("WindowsClient").join(VIDEO_FILE)).unwrap(), "[a]\nb=1");
        assert!(copy_video(&d.join("save"), "new-id", vec![]).unwrap().is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn blob_round_trips() {
        let a = cloud(0.352_941_18, "ünï", "x", "Space");
        assert_eq!(decode_blob(&encode_blob(&a).unwrap()).unwrap().to_string(), a.to_string());
    }

    /// Set VALSET_PARITY to a folder of cloud.json files (a.json, b.json, cats.txt) to write the
    /// merge result for comparison with another implementation.
    #[test]
    fn parity_dump() {
        let Ok(dir) = std::env::var("VALSET_PARITY") else { return };
        let d = Path::new(&dir);
        let read = |n: &str| -> Value { serde_json::from_slice(&std::fs::read(d.join(n)).unwrap()).unwrap() };
        let (a, b) = (read("a.json"), read("b.json"));
        for c in std::fs::read_to_string(d.join("cats.txt")).unwrap().lines() {
            let cats: Vec<&str> = c.split(',').collect();
            std::fs::write(d.join(format!("rust-{c}.json")), merge(&a, &b, &cats).to_string()).unwrap();
        }
    }
}
