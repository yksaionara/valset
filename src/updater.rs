//! Checks the GitHub releases of the valset repo and installs newer ones: downloads the new
//! valset.exe, checks its SHA-256 against the one GitHub lists, swaps it in and restarts.
use crate::util::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;

const API: &str = "https://api.github.com/repos/yksaionara/valset/releases?per_page=15";
const CHECK_EVERY: f64 = 6.0 * 3600.0;

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub exe: Option<Asset>,
}
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Asset {
    pub url: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

/// "v0.2.0-beta" -> ((0, 2, 0), final?, beta parts). A final release sorts after its betas.
fn parse(tag: &str) -> Option<((u64, u64, u64), bool, Vec<(u64, String)>)> {
    let t = tag.trim().trim_start_matches('v');
    let (nums, pre) = t.split_once('-').unwrap_or((t, ""));
    let mut n = nums.split('.').map(|x| x.parse::<u64>().ok());
    let v = (n.next()??, n.next().unwrap_or(Some(0))?, n.next().unwrap_or(Some(0))?);
    let parts = pre.split('.').filter(|p| !p.is_empty()).map(|p| (p.parse().unwrap_or(0), p.to_string()));
    let parts = parts.map(|(n, s)| if n > 0 { (n, String::new()) } else { (0, s) }).collect();
    Some((v, pre.is_empty(), parts))
}
pub fn is_newer(tag: &str, than: &str) -> bool {
    matches!((parse(tag), parse(than)), (Some(a), Some(b)) if a > b)
}

fn latest() -> R<Option<Release>> {
    let h = [("Accept".to_string(), "application/vnd.github+json".to_string())];
    let v = http("GET", API, &h, None).map_err(|e| match e.status {
        403 => Err { msg: "GitHub says too many checks from this network. Try again in an hour.".into(), ..e },
        _ => e,
    })?;
    let mut best: Option<&Value> = None;
    for r in v.as_array().into_iter().flatten().filter(|r| r["draft"] != true) {
        let tag = r["tag_name"].as_str().unwrap_or("");
        if parse(tag).is_some() && best.is_none_or(|b| is_newer(tag, b["tag_name"].as_str().unwrap_or(""))) {
            best = Some(r);
        }
    }
    Ok(best.map(|r| {
        let a = r["assets"].as_array().into_iter().flatten().find(|a| a["name"] == "valset.exe");
        Release {
            tag: r["tag_name"].as_str().unwrap_or("").into(),
            notes: r["body"].as_str().unwrap_or("").trim().into(),
            exe: a.map(|a| Asset {
                url: a["browser_download_url"].as_str().unwrap_or("").into(),
                size: a["size"].as_u64(),
                sha256: a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(|s| s.to_lowercase()),
            }),
        }
    }))
}

/// The newest release if it's newer than this copy. Without `force` the last answer is reused
/// for a few hours, so starting valset costs nothing.
pub fn check(force: bool) -> R<Option<Release>> {
    let file = cache_dir().join("update.json");
    let old: Value = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let rel = if !force && now() - old["checked"].as_f64().unwrap_or(0.0) < CHECK_EVERY {
        serde_json::from_value(old["latest"].clone()).unwrap_or(None)
    } else {
        let r = latest()?;
        let _ = write_atomic(&file, serde_json::json!({"checked": now(), "latest": r}).to_string().as_bytes());
        r
    };
    Ok(rel.filter(|r: &Release| is_newer(&r.tag, VERSION)))
}

/// Built from a git checkout: updating means `git pull`, not swapping the exe.
pub fn from_checkout() -> bool {
    exe_path().ancestors().any(|p| p.join("Cargo.toml").exists())
}
fn side_exe(kind: &str) -> PathBuf {
    exe_path().with_extension(format!("{kind}.exe"))
}

pub fn install(rel: &Release, progress: impl Fn(f64)) -> R<()> {
    if from_checkout() {
        return err("This copy was built from source. Run git pull and build it again.");
    }
    let Some(a) = &rel.exe else { return err(format!("{} has no valset.exe attached.", rel.tag)) };
    let new = side_exe("new");
    let go = || -> R<()> {
        let mut body = request("GET", &a.url, &[], None)?.into_reader();
        let mut f = std::fs::File::create(&new)?;
        let (mut h, mut got, mut buf) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
        let mut magic = [0u8; 2];
        loop {
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if got == 0 && n >= 2 {
                magic.copy_from_slice(&buf[..2]);
            }
            f.write_all(&buf[..n])?;
            h.update(&buf[..n]);
            got += n as u64;
            progress(got as f64 / a.size.unwrap_or(got).max(1) as f64);
        }
        drop(f);
        let sum: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if a.size.is_some_and(|s| s != got) {
            return err("The download was cut off. Try again.");
        }
        if a.sha256.as_ref().is_some_and(|s| *s != sum) {
            return err("The download doesn't match GitHub's checksum, so it wasn't installed.");
        }
        if &magic != b"MZ" {
            return err("The download isn't a Windows program, so it wasn't installed.");
        }
        // Windows lets a running exe be renamed but not replaced
        let (exe, old) = (exe_path(), side_exe("old"));
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old)?;
        if let Err(e) = std::fs::rename(&new, &exe) {
            let _ = std::fs::rename(&old, &exe); // put the working one back
            return Err(e.into());
        }
        Ok(())
    };
    let r = go();
    let _ = std::fs::remove_file(&new);
    r
}

/// Delete the exe left over from the last update; the old copy may take a moment to exit.
pub fn cleanup() {
    let old = side_exe("old");
    for _ in 0..10 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::is_newer;
    #[test]
    fn versions() {
        assert!(is_newer("v0.6.0-beta", "0.5.0-beta"));
        assert!(is_newer("v0.6.0", "0.6.0-beta"));
        assert!(is_newer("v0.6.0-beta.10", "0.6.0-beta.9"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(!is_newer("v0.6.0-beta", "0.6.0-beta"));
        assert!(!is_newer("nightly", "0.6.0"));
    }
}
