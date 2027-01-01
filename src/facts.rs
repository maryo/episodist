//! What was found out of torrents, kept on the disk (its info hash its key when known, its
//! release's title too: Prowlarr gives the hash of some sources only): the episodes its
//! files hold, the languages of its videos' sound (their headers read as it came). Its releases
//! looked for again (another day, another device), known at once: a pack's episodes not read
//! again, one whose sound proved not the one wanted not taken again. Kept 90 days since last
//! learned, the older ones dropped as it is written.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

/// How long what was learned of a torrent is kept (days since it was last learned)
const KEPT_DAYS: u64 = 90;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Facts {
    /// When last learned (Unix seconds)
    pub seen: u64,
    /// Its size (bytes; 0: not known): by its title alone, the same one only as big (5 %)
    #[serde(default)]
    pub size: i64,
    /// The episodes its files hold (season, episode); None: not read
    #[serde(default)]
    pub holds: Option<Vec<(u32, u32)>>,
    /// The languages its sound tracks say ("en", "cs"; a track saying none: left out); None:
    /// not read
    #[serde(default)]
    pub sound: Option<Vec<String>>,
}

static ALL: LazyLock<Mutex<Option<HashMap<String, Facts>>>> = LazyLock::new(|| Mutex::new(None));

fn file() -> Option<PathBuf> {
    crate::download::work_dir().map(|d| d.join("torrents.json"))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn with<T>(f: impl FnOnce(&mut HashMap<String, Facts>) -> T) -> T {
    let mut all = ALL.lock().unwrap();
    let map = all.get_or_insert_with(|| file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
    f(map)
}

fn save(map: &mut HashMap<String, Facts>) {
    let oldest = now().saturating_sub(KEPT_DAYS * 86_400);
    map.retain(|_, f| f.seen >= oldest);
    let Some(f) = file() else { return };
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // (whole or not at all: written aside, then put in place)
    let aside = f.with_extension("json.new");
    if std::fs::write(&aside, serde_json::to_string(map).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&aside, &f);
    }
}

/// A torrent's info hash, as a source gives it or its magnet link has it (40 hex, lowercase).
pub fn hash_of(r: &crate::prowlarr::Release) -> Option<String> {
    let given = r.info_hash.as_deref().map(str::trim).filter(|h| h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()));
    let in_magnet = || {
        let m = r.magnet_url.as_deref()?;
        let at = m.to_lowercase().find("xt=urn:btih:")? + "xt=urn:btih:".len();
        m.get(at..at + 40).filter(|h| h.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_string)
    };
    given.map(str::to_string).or_else(in_magnet).map(|h| h.to_lowercase())
}

fn keys(title: &str, hash: Option<&str>) -> Vec<String> {
    hash.filter(|h| !h.is_empty()).map(|h| format!("h:{}", h.to_lowercase())).into_iter().chain(std::iter::once(format!("t:{title}"))).collect()
}

/// Whether two sizes are of one torrent: 5 % apart at most (sources round them, each its own
/// way: Knaben and EXT apart by a few per cent); one not known: yes.
fn same_size(a: i64, b: i64) -> bool {
    a <= 0 || b <= 0 || (a - b).abs() * 20 <= a.max(b)
}

/// What is known of a release's torrent (None: nothing, or long ago): by its hash first; else
/// its title, as big as it (5 %: another torrent of the same name is not it).
pub fn of(title: &str, hash: Option<&str>, size: i64) -> Option<Facts> {
    let oldest = now().saturating_sub(KEPT_DAYS * 86_400);
    with(|m| {
        let by_hash = hash.filter(|h| !h.is_empty()).and_then(|h| m.get(&format!("h:{}", h.to_lowercase()))).filter(|f| f.seen >= oldest).cloned();
        by_hash.or_else(|| m.get(&format!("t:{title}")).filter(|f| f.seen >= oldest && same_size(f.size, size)).cloned())
    })
}

/// Something learned, kept under its hash and its title both.
fn learn(title: &str, hash: Option<&str>, size: i64, change: impl Fn(&mut Facts)) {
    with(|m| {
        // (what one of its keys knew of it, the others know too: by its title, of its size only)
        let before = keys(title, hash).iter().find_map(|k| m.get(k).filter(|f| k.starts_with("h:") || same_size(f.size, size)).cloned()).unwrap_or_default();
        let mut f = before;
        change(&mut f);
        f.seen = now();
        if size > 0 {
            f.size = size;
        }
        for k in keys(title, hash) {
            m.insert(k, f.clone());
        }
        save(m);
    });
}

/// The episodes its files hold, read.
pub fn remember_holds(title: &str, hash: Option<&str>, size: i64, holds: &[(u32, u32)]) {
    learn(title, hash, size, |f| f.holds = Some(holds.to_vec()));
}

/// The languages its sound tracks say, read from a video's header.
pub fn remember_sound(title: &str, hash: Option<&str>, size: i64, sound: &[String]) {
    let mut s = sound.to_vec();
    s.sort();
    s.dedup();
    learn(title, hash, size, |f| f.sound = Some(s.clone()));
}

#[cfg(test)]
mod tests {
    use super::hash_of;
    use crate::prowlarr::Release;

    #[test]
    fn sizes() {
        assert!(super::same_size(4_200_000_000, 4_400_000_000));
        assert!(!super::same_size(4_000_000_000, 4_400_000_000));
        assert!(super::same_size(0, 4_400_000_000));
    }

    #[test]
    fn hashes() {
        let h = "0123456789ABCDEF0123456789abcdef01234567";
        let r = Release { info_hash: Some(h.into()), ..Default::default() };
        assert_eq!(hash_of(&r).as_deref(), Some("0123456789abcdef0123456789abcdef01234567"));
        let r = Release { info_hash: Some(String::new()), magnet_url: Some(format!("magnet:?xt=urn:btih:{h}&dn=x")), ..Default::default() };
        assert_eq!(hash_of(&r).as_deref(), Some("0123456789abcdef0123456789abcdef01234567"));
        let r = Release { info_hash: Some(String::new()), ..Default::default() };
        assert_eq!(hash_of(&r), None);
    }
}
