//! config.json – user settings and remembered choices.
//!
//! Windows: %APPDATA%\episodist\config.json, Linux: ~/.config/episodist/config.json
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::naming::{DEFAULT_TEMPLATE, SubtitleLanguage, norm};
use crate::plan::OnConflict;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Language of the window: "auto" (as Windows is set: Czech or English), "cs", "en"
    pub language: String,
    /// The window offered the context menu entry and the answer was no (do not ask again)
    pub menu_offer_dismissed: bool,
    /// No warning when the router lets no peers in ("Do not show again"; Settings show the state)
    pub network_warning_off: bool,
    pub naming: Naming,
    pub folders: Folders,
    pub library: Library,
    pub timing: Timing,
    pub subtitles: SubtitleDownload,
    pub torrents: Torrents,
    /// Shows chosen by hand when the name was ambiguous, keyed by the normalized show name.
    pub shows: BTreeMap<String, ShowRef>,
    pub advanced: Advanced,
    pub remote: Remote,
    pub watch: Watch,
}

/// Watching the library: each day (at 6:00, or as soon as the agent runs after) the episodes
/// aired that its shows lack, the new ones told (the tray, the phones).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Watch {
    pub new_episodes: bool,
}

impl Default for Watch {
    fn default() -> Self {
        Watch { new_episodes: true }
    }
}

/// The phone app: the downloads controlled from the local network (never from the internet), by
/// phones paired (each with its key).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Remote {
    pub enabled: bool,
    /// The port phones reach the downloading process on
    pub port: u16,
    /// The clients allowed: IP addresses and CIDR ranges ("192.168.1.0/24"); empty: those of
    /// local networks (private, shared and link-local addresses), not the internet's
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allowed_ips: Vec<String>,
}

impl Default for Remote {
    fn default() -> Self {
        Remote { enabled: false, port: 8471, allowed_ips: Vec::new() }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            language: "auto".into(),
            menu_offer_dismissed: false,
            network_warning_off: false,
            naming: Naming::default(),
            folders: Folders::default(),
            library: Library::default(),
            timing: Timing::default(),
            subtitles: SubtitleDownload::default(),
            torrents: Torrents::default(),
            shows: BTreeMap::new(),
            advanced: Advanced::default(),
            remote: Remote::default(),
            watch: Watch::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Naming {
    /// Last used file name template
    pub template: String,
    /// Own templates offered next to the presets
    pub custom_templates: Vec<String>,
    /// Avoid characters Windows does not allow (: ? * " < > |)
    pub windows_compatible: bool,
    pub subtitle_language: SubtitleLanguage,
    /// Keep the current name when the new one differs only in letter case or punctuation
    pub ignore_minor_differences: bool,
    /// Use generic titles like "Episode 3" / "Odcinek 3" as titles (otherwise the title is left out)
    pub keep_generic_titles: bool,
    /// A different file has the new name: keep both (number the new one) or replace it
    pub on_conflict: OnConflict,
}

impl Default for Naming {
    fn default() -> Self {
        Naming {
            template: DEFAULT_TEMPLATE.to_string(),
            custom_templates: Vec::new(),
            windows_compatible: true,
            subtitle_language: SubtitleLanguage::Keep,
            ignore_minor_differences: true,
            keep_generic_titles: false,
            on_conflict: OnConflict::KeepBoth,
        }
    }
}

/// Where shows are kept, and in which folders.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// The folder with the shows, e.g. E:\TV Shows (none: files stay where they are)
    pub root: Option<PathBuf>,
    /// Folders inside it: "{show}\Season {season}"
    pub structure: String,
    /// Move files into these folders (from Downloads, or from a wrong folder)
    pub move_files: bool,
}

/// Downloading subtitles.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleDownload {
    /// Download subtitles for episodes that have none (the window's checkbox)
    pub download: bool,
    /// The languages wanted ("cs", "sk", "en"); none set yet: the language of Windows
    pub languages: Vec<String>,
    /// OpenSubtitles' key for this app, when it is not built in
    pub opensubtitles_key: String,
    /// Whether subtitles inside the video are enough (none downloaded then)
    pub inside: Inside,
    /// Subtitles in languages not wanted moved and renamed with their videos (else unchecked)
    pub move_others: bool,
    /// Subtitles in pictures (VobSub, PGS) beside the episode as any (the player shows them;
    /// no text ones downloaded for their language); else into "Subs" (for the timing only)
    pub pictures_beside: bool,
}

/// Subtitles inside a video (MKV), in a language wanted:
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Inside {
    /// are enough (text, or pictures that say their language)
    #[default]
    Enough,
    /// are enough when they are text (pictures: a TV may not show them)
    TextOnly,
    /// are not enough: subtitles are downloaded next to the video all the same
    Never,
}

/// Searching for torrents (through Prowlarr).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Torrents {
    /// Finding and downloading missing episodes and new shows shown in the window; None: when
    /// Prowlarr is found on this computer
    pub enabled: Option<bool>,
    /// Prowlarr's address ("http://nas:9696"); None: the one on this computer, found by itself
    pub prowlarr_url: Option<String>,
    /// Its API key (with the address; one on this computer is found with its key)
    pub prowlarr_key: Option<String>,
    /// Which releases to take (qualities allowed, groups, sources, codecs)
    pub prefs: crate::release::Prefs,
}

/// Subtitle timing.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Timing {
    /// Check the subtitles' timing against the video and fix it (the window's checkbox)
    pub check: bool,
    /// A line off by at most this many milliseconds counts as fitting
    pub tolerance_ms: i64,
    /// Where a show's (TVmaze id "123") or season's ("123/2") timing comes from, instead of the
    /// subtitles inside the videos: the subtitle files next to them ending so (".en.srt")
    pub sources: std::collections::BTreeMap<String, String>,
}

impl Default for Timing {
    fn default() -> Self {
        Timing { check: false, tolerance_ms: 150, sources: Default::default() }
    }
}

pub const DEFAULT_STRUCTURE: &str = "{show}\\Season {season}";

impl Default for Library {
    fn default() -> Self {
        Library { root: None, structure: DEFAULT_STRUCTURE.to_string(), move_files: true }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Folders {
    /// Extra season folder names besides the built-in ones, e.g. "Kniha {season}"
    pub season_patterns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShowRef {
    pub source: String,
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Advanced {
    /// Extra regexes for episode numbers, with groups (?P<e>…) and optionally (?P<s>…)
    pub episode_patterns: Vec<String>,
}

impl Config {
    /// Default location of config.json.
    pub fn default_path() -> Option<PathBuf> {
        let base = if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        };
        base.map(|b| b.join("episodist").join("config.json"))
    }

    /// Load the config; a missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("invalid {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(self)?;
        // Write to a temporary file first so a crash cannot leave a half-written config.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))
    }

    pub fn remembered_show(&self, name: &str) -> Option<&ShowRef> {
        self.shows.get(&norm(name))
    }

    pub fn remember_show(&mut self, name: &str, id: u64, show_name: &str) {
        self.shows.insert(
            norm(name),
            ShowRef { source: "tvmaze".into(), id, name: show_name.into() },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults_and_roundtrip() {
        let dir = std::env::temp_dir().join(format!("episodist-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let mut c = Config::load(&path).unwrap();
        assert_eq!(c.naming.template, DEFAULT_TEMPLATE);
        assert!(c.naming.windows_compatible);
        c.naming.subtitle_language = SubtitleLanguage::Remove;
        c.remember_show("Nocturne", 66811, "Nocturne (2026)");
        c.save(&path).unwrap();
        let c2 = Config::load(&path).unwrap();
        assert_eq!(c2.naming.subtitle_language, SubtitleLanguage::Remove);
        assert_eq!(c2.remembered_show("nocturne").unwrap().id, 66811);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn partial_file() {
        let c: Config = serde_json::from_str(r#"{"naming": {"subtitle_language": "remove"}}"#).unwrap();
        assert_eq!(c.naming.template, DEFAULT_TEMPLATE);
        assert_eq!(c.naming.subtitle_language, SubtitleLanguage::Remove);
    }
}
