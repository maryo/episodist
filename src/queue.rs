//! Downloads in the background: one queue for every window (and later a phone), kept by a
//! process of its own (`episodist agent`, see the program's agent), asked over HTTP on this
//! computer only. The queue is on disk, so the process goes on with it when started again
//! (after logging in, or after a crash).
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::download::{Progress, Wanted};
use crate::prowlarr::Release;
use anyhow::{Context, Result};
use std::path::PathBuf;

/// An episode: the show's TVmaze id, the season, the episode.
pub type Key = (u64, u32, u32);

/// A release to download for some episodes, with the ones to try instead when its sound is
/// not the one wanted.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Job {
    pub release: Release,
    pub alternatives: Vec<Release>,
    pub show: String,
    pub keys: Vec<Key>,
    pub targets: Vec<Wanted>,
    pub sound: Vec<String>,
    pub languages: Vec<String>,
    /// The show's IMDb id (to find subtitles by)
    #[serde(default)]
    pub imdb: String,
    /// Subtitles to fetch from the sites, per episode (season, episode, language): as soon as
    /// the episode plays, checked when it is whole
    #[serde(default)]
    pub subtitles: Vec<(u32, u32, String)>,
    /// Paused by hand (kept: it stays paused when the downloader starts again)
    #[serde(default)]
    pub paused: bool,
    /// Downloaded already (kept while others of its season go: shown done with them), and how
    /// big it was
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub size: i64,
}

/// How a job goes.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Status {
    Waiting,
    /// Failed for a while (the network, a server): tried again in so many seconds (why)
    Retrying { why: String, in_secs: u64 },
    Going(Progress),
    Done,
    Failed(String),
    Cancelled,
}

impl Status {
    pub fn is_running(&self) -> bool {
        matches!(self, Status::Waiting | Status::Retrying { .. } | Status::Going(_))
    }
}

/// A job as the process tells it: its episodes, show, the release taken now, how it goes,
/// whether it is paused.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct JobState {
    pub keys: Vec<Key>,
    pub show: String,
    pub release: String,
    pub status: Status,
    pub paused: bool,
    /// Where each episode goes (its path without the extension), as `keys`
    #[serde(default)]
    pub targets: Vec<PathBuf>,
    /// How big its files were (done: what came, for a season's progress with the others)
    #[serde(default)]
    pub size: i64,
}

/// The process's folder (its queue, port, lock): beside the downloads' work folder.
pub fn dir() -> Option<PathBuf> {
    crate::download::work_dir()
}

fn queue_file() -> Option<PathBuf> {
    dir().map(|d| d.join("queue.json"))
}

/// The jobs not finished.
pub fn load() -> Vec<Job> {
    queue_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(jobs: &[Job]) {
    let Some(f) = queue_file() else { return };
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, serde_json::to_string(jobs).unwrap_or_default());
}

/// The seasons' order as set by "go first": (show's id, season), first goes first.
pub fn load_order() -> Vec<(u64, u32)> {
    dir().map(|d| d.join("order.json")).and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_order(order: &[(u64, u32)]) {
    let Some(d) = dir() else { return };
    let _ = std::fs::create_dir_all(&d);
    let _ = std::fs::write(d.join("order.json"), serde_json::to_string(order).unwrap_or_default());
}

fn port_file() -> Option<PathBuf> {
    dir().map(|d| d.join("agent.port"))
}

/// Where the process listens (written by it when it starts).
pub fn set_port(port: u16) {
    if let Some(f) = port_file() {
        let _ = std::fs::write(f, port.to_string());
    }
}

fn base() -> Option<String> {
    let port: u16 = std::fs::read_to_string(port_file()?).ok()?.trim().parse().ok()?;
    Some(format!("http://127.0.0.1:{port}"))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(5)).build()
}

/// The process's jobs; None: it does not run (or does not answer).
pub fn state() -> Option<Vec<JobState>> {
    agent().get(&format!("{}/state", base()?)).call().ok()?.into_json().ok()
}

/// Listens to the process: `told` gets its jobs' states at once and at each change, until the
/// connection ends (the process stopped). Err: it does not run.
pub fn listen(told: &mut dyn FnMut(Vec<JobState>)) -> Result<()> {
    use std::io::BufRead as _;
    // (no time limit on reading: the answer goes on for as long as the process runs)
    let listening = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(5)).build();
    let r = listening.get(&format!("{}/events", base().context("the downloading process does not run")?)).call().context("the downloading process does not answer")?;
    for line in std::io::BufReader::new(r.into_reader()).lines() {
        let line = line?;
        if let Some(data) = line.strip_prefix("data: ")
            && let Ok(jobs) = serde_json::from_str(data)
        {
            told(jobs);
        }
    }
    Ok(())
}

/// Whether the process runs (answers).
pub fn running() -> bool {
    state().is_some()
}

fn post(path: &str, body: serde_json::Value) -> Result<()> {
    let url = format!("{}{path}", base().context("the downloading process does not run")?);
    agent().post(&url).send_json(body).context("the downloading process does not answer")?;
    Ok(())
}

/// A pairing code for a phone, valid ten minutes (from the downloading process).
pub fn pairing_code() -> Result<String> {
    let url = format!("{}/local/pairing", base().context("the downloading process does not run")?);
    let v: serde_json::Value = agent().post(&url).call().context("the downloading process does not answer")?.into_json()?;
    v["code"].as_str().map(str::to_string).context("no code")
}

/// Whether peers can reach the downloads: (Some(true) yes, Some(false) the router did not open
/// the port and nobody came in yet, None not known yet; the port; this computer's address).
pub fn network() -> Result<(Option<bool>, u16, String)> {
    let url = format!("{}/network", base().context("the downloading process does not run")?);
    let v: serde_json::Value = agent().get(&url).call().context("the downloading process does not answer")?.into_json()?;
    Ok((v["reachable"].as_bool(), v["port"].as_u64().unwrap_or(6881) as u16, v["address"].as_str().unwrap_or_default().to_string()))
}

/// The settings for the phones changed: the downloading process listens as they say now.
pub fn remote_changed() -> Result<()> {
    post("/local/remote", serde_json::json!({}))
}

/// Adds jobs to the queue.
pub fn add(jobs: &[Job]) -> Result<()> {
    post("/add", serde_json::to_value(jobs)?)
}

/// Pauses (true) or goes on with the jobs of these episodes.
pub fn pause(keys: &[Key], on: bool) -> Result<()> {
    post("/pause", serde_json::json!({ "keys": keys, "on": on }))
}

/// A download done, kept a while for the history (the downloading process's finished.json).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Finished {
    /// Its id: when it was done, Unix milliseconds
    pub id: u64,
    pub show: String,
    /// The episodes it brought
    pub keys: Vec<Key>,
    pub release: String,
    pub size: i64,
    /// The folder its episodes went to (the season's)
    pub folder: String,
    /// A season's downloads merged: the ids of them all (taken out together)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<u64>,
}

/// The downloads done of late, the newest first (from the downloading process).
pub fn history() -> Result<Vec<Finished>> {
    let url = format!("{}/history", base().context("the downloading process does not run")?);
    Ok(agent().get(&url).call().context("the downloading process does not answer")?.into_json()?)
}

/// Taken out of the history: these downloads (a season's, see `Finished::ids`; the files stay).
pub fn history_remove(ids: &[u64]) -> Result<()> {
    post("/history/remove", serde_json::json!({ "ids": ids }))
}

/// These episodes' seasons to go first.
pub fn first(keys: &[Key]) -> Result<()> {
    post("/first", serde_json::json!({ "keys": keys }))
}

/// Tries the failed jobs of these episodes again.
pub fn retry(keys: &[Key]) -> Result<()> {
    post("/retry", serde_json::json!({ "keys": keys }))
}

/// Cancels the jobs of these episodes (what came of them goes).
pub fn cancel(keys: &[Key]) -> Result<()> {
    post("/cancel", serde_json::json!({ "keys": keys }))
}
