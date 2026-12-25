//! Saving and loading VALORANT settings. Two places hold them, and valset saves both:
//!   * Riot's cloud: sens, keybinds, crosshair, audio, general
//!   * GameUserSettings.ini on this PC: video
//! A load backs the account up first and keeps everything it doesn't recognise untouched.
use crate::riot::{account_config_dirs, client_version, get_session, Session};
use crate::util::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const SETTINGS_TYPE: &str = "Ares.PlayerSettings";
const VIDEO_FILE: &str = "GameUserSettings.ini";
pub const CATEGORIES: [&str; 6] = ["sens", "crosshair", "keybinds", "audio", "general", "video"];
const AUTO_KEEP: usize = 10;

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
    http(method, &format!("https://{}/playerPref/v3/{path}", s.pp_host), &s.headers(), body).map_err(|e| match e.status {
        401 | 403 => Err { msg: format!("Riot refused the request (HTTP {}). Restart the Riot Client.", e.status), ..e },
        404 => Err { msg: "Riot returned 404. Launch VALORANT once after a patch, then try again.".into(), ..e },
        _ => e,
    })
}
pub fn get_cloud(s: &Session) -> R<Value> {
    let r = pp_call(s, "GET", &format!("getPreference/{SETTINGS_TYPE}"), None)?;
    match r["data"].as_str().filter(|d| !d.is_empty()) {
        Some(d) => {
            let v = decode_blob(d)?;
            if v.is_object() { Ok(v) } else { err("Riot sent settings valset can't read.") }
        }
        None => err("Riot has no settings stored for this account yet. Launch VALORANT on it once."),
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
    if exact.contains(&name) || ["HasSeen", "HasAccepted", "HasEver", "LastSeen"].iter().any(|p| name.starts_with(p)) {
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
fn load_video(from: &Path, puuid: &str) -> R<Result<usize, &'static str>> {
    let (sources, targets) = (subdirs(from), account_config_dirs(puuid));
    if sources.is_empty() {
        return Ok(Err("This save has no video settings."));
    }
    if targets.is_empty() {
        return Ok(Err("Video needs VALORANT launched once on this account."));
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
    let cloud = get_cloud(s)?;
    let now = chrono::Local::now();
    let base = profiles().join(&s.puuid).join("snapshots");
    let sl = slug(label);
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    let path = free_dir(&base, &if sl.is_empty() { stamp } else { format!("{stamp}_{sl}") });
    let write = || -> R<Snap> {
        std::fs::create_dir_all(&path)?;
        std::fs::write(path.join("cloud.json"), serde_json::to_vec_pretty(&cloud)?)?;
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
        save(s, backup, true)?;
        let merged = merge(&get_cloud(s)?, &theirs, &cloud);
        put_cloud(s, &merged)?;
        if get_cloud(s).map(|c| flatten(&c) != flatten(&merged)).unwrap_or(true) {
            note = " Riot's copy doesn't fully match, check it in game.".into();
        }
    }
    if cats.contains(&"video") {
        if let Err(why) = load_video(&snap.path.join("video"), &s.puuid)? {
            note += &format!(" {why}");
        }
    }
    Ok(note)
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
    let s = get_session()?; // whoever is signed in right now gets the settings
    let snap = find(id, Some(&s.puuid))?;
    let note = apply(&s, &snap, cats, "before restore")?;
    Ok(format!("Loaded \"{}\" onto {}.{note}", snap.title(), s.display()))
}
pub fn do_undo() -> R<String> {
    guard()?;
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
pub fn do_diff(id: &str) -> R<Vec<(&'static str, Option<usize>)>> {
    guard()?;
    let s = get_session()?;
    let snap = find(id, Some(&s.puuid))?;
    let (cur, old) = (flatten(&get_cloud(&s)?), flatten(&snap.cloud()?));
    let keys: BTreeSet<_> = cur.keys().chain(old.keys()).collect();
    let changed = |c: &str| keys.iter().filter(|k| k.0 == c && cur.get(**k) != old.get(**k)).count();
    let video = || {
        let src = subdirs(&snap.path.join("video")).into_iter().next()?;
        let Some(dir) = account_config_dirs(&s.puuid).into_iter().next() else { return Some(1) };
        let (a, b) = (read_ini_dir(&dir), read_ini_dir(&src));
        Some(a.keys().chain(b.keys()).collect::<BTreeSet<_>>().iter().filter(|k| a.get(**k) != b.get(**k)).count())
    };
    Ok(CATEGORIES.iter().map(|c| (*c, if *c == "video" { video() } else { Some(changed(c)) })).collect())
}

// ---- sharing a save as a .zip

pub fn export(x: &Snap, file: &Path) -> R<()> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() { walk(&p, out) } else { out.push(p) }
        }
    }
    let bad = |e: zip::result::ZipError| Err { msg: format!("Couldn't write the zip: {e}"), status: 0, retry: 0 };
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
