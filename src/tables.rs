//! Names and pictures for agents, ranks, maps and skins, from the public valorant-api.com.
//! Boiled down to one small file on disk, so the multi-megabyte lists are fetched once a day.
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Item {
    pub name: String,
    pub icon: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Tables {
    pub at: f64,
    pub agents: HashMap<String, Item>,
    pub skins: HashMap<String, Item>,
    pub tiers: HashMap<i64, Item>,
    pub maps: HashMap<String, Item>,
}

const MAX_AGE: f64 = 24.0 * 3600.0;
static CUR: Mutex<Option<Arc<Tables>>> = Mutex::new(None);
static TRIED: Mutex<f64> = Mutex::new(0.0);

#[derive(Deserialize)]
struct Reply<T> {
    data: Vec<T>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    uuid: String,
    display_name: Option<String>,
    display_icon: Option<String>,
    list_view_icon: Option<String>,
    splash: Option<String>,
    map_url: Option<String>,
    levels: Option<Vec<Level>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Level {
    display_icon: Option<String>,
}
#[derive(Deserialize)]
struct TierSet {
    tiers: Vec<Tier>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tier {
    tier: i64,
    tier_name: String,
    small_icon: Option<String>,
    large_icon: Option<String>,
}

fn get<T: serde::de::DeserializeOwned>(path: &str) -> R<Vec<T>> {
    let raw = http_bytes("GET", &format!("https://valorant-api.com/v1/{path}"), &[], None)?;
    Ok(serde_json::from_slice::<Reply<T>>(&raw)?.data)
}

fn title(s: &str) -> String {
    let mut up = true;
    s.chars()
        .map(|c| {
            let r = if up { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
            up = !c.is_alphanumeric();
            r
        })
        .collect()
}

fn download() -> R<Tables> {
    let mut t = Tables { at: now(), ..Default::default() };
    for a in get::<Raw>("agents?isPlayableCharacter=true")? {
        t.agents.insert(a.uuid.to_lowercase(), Item { name: a.display_name.unwrap_or_default(), icon: a.display_icon });
    }
    for m in get::<Raw>("maps")? {
        if let Some(u) = m.map_url {
            t.maps.insert(u, Item { name: m.display_name.unwrap_or_default(), icon: m.list_view_icon.or(m.splash) });
        }
    }
    // newest episode's table, so very old peaks (before Ascendant) may be off by a name
    if let Some(set) = get::<TierSet>("competitivetiers")?.pop() {
        for x in set.tiers {
            t.tiers.insert(x.tier, Item { name: title(&x.tier_name), icon: x.large_icon.or(x.small_icon) });
        }
    }
    for k in get::<Raw>("weapons/skins")? {
        let icon = k.levels.and_then(|l| l.into_iter().next()).and_then(|l| l.display_icon).or(k.display_icon);
        t.skins.insert(k.uuid.to_lowercase(), Item { name: k.display_name.unwrap_or_default(), icon });
    }
    Ok(t)
}

/// The tables, fetched if needed. May block on the network: never call from the window thread.
pub fn tables() -> Arc<Tables> {
    if let Some(t) = lock(&CUR).as_ref().filter(|t| now() - t.at < MAX_AGE) {
        return t.clone();
    }
    let mut tried = lock(&TRIED); // one download at a time; the others wait for it
    if let Some(t) = lock(&CUR).as_ref().filter(|t| now() - t.at < MAX_AGE || now() - *tried < 60.0) {
        return t.clone();
    }
    let file = cache_dir().join("tables.json");
    let disk: Option<Tables> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let fresh = match disk {
        Some(t) if now() - t.at < MAX_AGE => t,
        old => {
            *tried = now();
            match download() {
                Ok(t) => {
                    let _ = serde_json::to_vec(&t).map(|b| write_atomic(&file, &b));
                    t
                }
                Err(_) => old.unwrap_or_default(), // offline: old names beat no names
            }
        }
    };
    let t = Arc::new(fresh);
    *lock(&CUR) = Some(t.clone());
    t
}

/// Whatever is loaded right now, without waiting. For the window thread.
pub fn loaded() -> Option<Arc<Tables>> {
    lock(&CUR).clone()
}

impl Tables {
    pub fn agent(&self, id: &str) -> Option<&Item> {
        self.agents.get(&id.to_lowercase())
    }
    pub fn agent_named(&self, name: &str) -> Option<&Item> {
        self.agents.values().find(|a| a.name == name)
    }
    pub fn map_name(&self, url: &str) -> String {
        self.maps.get(url).map(|m| m.name.clone()).unwrap_or_else(|| "?".into())
    }
    pub fn tier_name(&self, t: i64) -> String {
        if t <= 2 {
            return "Unranked".into();
        }
        self.tiers.get(&t).map(|x| x.name.clone()).unwrap_or_else(|| format!("tier {t}"))
    }
    pub fn tier_icon(&self, t: i64) -> Option<String> {
        self.tiers.get(&if t > 2 { t } else { 0 }).and_then(|x| x.icon.clone())
    }
}
