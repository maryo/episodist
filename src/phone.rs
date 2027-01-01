//! What the phone app asks the downloading process (besides the downloads' state, which the
//! windows ask too): a show found on TVmaze, its seasons with the episodes had and missing, the
//! releases offered for a season, downloading the chosen ones; the library's shows that miss
//! aired episodes.
// SPDX-License-Identifier: GPL-3.0-or-later

use episodist::config::Config;
use episodist::missing::{SeasonOption, SeasonSearch, option_releases, search_seasons, season_option, season_options};
use episodist::queue::Job;
use episodist::tvmaze::Show;
use std::collections::HashMap;
use std::sync::Mutex;

/// The searches done for a season (show id, season): the phone chose from them, its download
/// takes from them.
static SEARCHES: Mutex<Option<HashMap<(u64, u32), SeasonSearch>>> = Mutex::new(None);

/// The library's shows missing aired episodes, as last looked (and whether it is looked at now).
static LIBRARY: Mutex<(Option<Vec<serde_json::Value>>, bool)> = Mutex::new((None, false));

/// The shows known (the library's, found as it is looked at; those opened): told at once as a
/// name is typed, by its start (TVmaze matches whole words only: "unforgot" finds nothing), kept
/// in shows.json in the work folder (as `show_json` tells them), by their TVmaze id.
static KNOWN_SHOWS: Mutex<Option<Vec<serde_json::Value>>> = Mutex::new(None);

fn known_shows_file() -> Option<std::path::PathBuf> {
    episodist::download::work_dir().map(|d| d.join("shows.json"))
}

fn with_known_shows<T>(f: impl FnOnce(&mut Vec<serde_json::Value>) -> T) -> T {
    let mut k = KNOWN_SHOWS.lock().unwrap();
    let list = k.get_or_insert_with(|| known_shows_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
    f(list)
}

/// A show known from now on (its name, year…: as it is now).
fn remember_show(show: &Show) {
    let json = show_json(show);
    with_known_shows(|list| {
        if let Some(i) = list.iter().position(|s| s["id"] == json["id"]) {
            if list[i] == json {
                return;
            }
            list[i] = json;
        } else {
            list.push(json);
        }
        let Some(f) = known_shows_file() else { return };
        let aside = f.with_extension("json.new");
        if std::fs::write(&aside, serde_json::to_string(&list).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&aside, &f);
        }
    });
}

/// The shows known whose name (one of its words) starts as typed ("unforgot": Unforgotten;
/// "king tul": none; "tulsa k": Tulsa King), those whose name starts so first.
fn known_as_typed(typed: &str) -> Vec<serde_json::Value> {
    let t = episodist::naming::norm(typed);
    if t.is_empty() {
        return Vec::new();
    }
    with_known_shows(|list| {
        let mut found: Vec<(bool, serde_json::Value)> = list
            .iter()
            .filter_map(|s| {
                let n = episodist::naming::norm(s["name"].as_str().unwrap_or(""));
                if n.starts_with(&t) {
                    Some((true, s.clone()))
                } else {
                    format!(" {n}").contains(&format!(" {t}")).then(|| (false, s.clone()))
                }
            })
            .collect();
        found.sort_by_key(|(first, s)| (!*first, s["name"].as_str().unwrap_or("").to_string()));
        found.into_iter().map(|(_, s)| s).take(8).collect()
    })
}

pub(crate) fn config() -> Config {
    Config::default_path().and_then(|p| Config::load(&p).ok()).unwrap_or_default()
}

fn rules(c: &Config) -> Result<episodist::parse::Rules, String> {
    episodist::parse::Rules::new(&c.advanced.episode_patterns, &c.folders.season_patterns).map_err(|e| format!("{e:#}"))
}

fn query(path_and_query: &str, name: &str) -> Option<String> {
    let q = path_and_query.split_once('?')?.1;
    q.split('&').find_map(|p| p.strip_prefix(&format!("{name}="))).map(|v| episodist::download::percent_decode(&v.replace('+', " ")))
}

fn show_json(s: &Show) -> serde_json::Value {
    serde_json::json!({ "id": s.id, "name": s.name, "label": s.label(), "year": s.year(), "imdb": s.externals.imdb })
}

/// The sound's languages a show's video may have (as the window has them).
fn sound_for(c: &Config, show: &Show) -> Vec<String> {
    let original = show.language.as_deref().and_then(episodist::sync::language_code).map(str::to_string);
    let sounds = &c.torrents.prefs.sounds;
    if sounds.iter().any(|x| x.eq_ignore_ascii_case("any")) {
        return Vec::new();
    }
    sounds.iter().filter_map(|x| if x.eq_ignore_ascii_case("original") { original.clone() } else { episodist::sync::language_code(x).map(str::to_string) }).chain(original.clone()).collect()
}

fn library(c: &Config) -> Option<episodist::plan::Library> {
    c.library.root.clone().map(|root| episodist::plan::Library { root, structure: c.library.structure.clone(), move_files: true })
}

/// The episodes had of a show's seasons: in the library, and those on the downloads' queue.
fn had(c: &Config, show: &Show, seasons: &[u32], queued: &[(u64, u32, u32)]) -> HashMap<u32, Vec<u32>> {
    let mut out: HashMap<u32, Vec<u32>> = HashMap::new();
    let (Some(lib), Ok(rules)) = (library(c), rules(c)) else { return out };
    for &s in seasons {
        let mut v = episodist::missing::library_had(&lib, show, s, &rules, c.naming.windows_compatible);
        v.extend(queued.iter().filter(|k| k.0 == show.id && k.1 == s).map(|k| k.2));
        v.sort_unstable();
        v.dedup();
        out.insert(s, v);
    }
    out
}

/// A phone's question: Some(answer, or why not) when it is one of these.
/// The seasons searched lately whose releases are still being asked who shares them.
pub fn seasons_asking() -> Vec<(u64, u32)> {
    let searches = SEARCHES.lock().unwrap();
    let Some(m) = searches.as_ref() else { return Vec::new() };
    m.iter().filter(|(_, s)| matches!(s, SeasonSearch::Done { found, .. } if episodist::swarm::asking(found))).map(|(k, _)| *k).collect()
}

pub fn answer(method: &str, path: &str, body: &[u8], queued: &[(u64, u32, u32)]) -> Option<Result<serde_json::Value, String>> {
    let route = path.split('?').next().unwrap_or("");
    let c = config();
    let client = || episodist::tvmaze::new_client(false);
    Some(match (method, route) {
        // what the phone needs to know of the settings
        ("GET", "/api/settings") => Ok(serde_json::json!({
            "library": c.library.root.is_some(),
            "prowlarr": episodist::prowlarr::find(c.torrents.prowlarr_url.as_deref(), c.torrents.prowlarr_key.as_deref()).is_some(),
            "subtitles": c.subtitles.download,
            "languages": if c.subtitles.languages.is_empty() { vec!["cs".to_string()] } else { c.subtitles.languages.clone() },
        })),
        // shows by name
        ("GET", "/api/shows") => {
            let q = query(path, "q").unwrap_or_default();
            if q.trim().chars().count() < 2 {
                return Some(Ok(serde_json::json!([])));
            }
            // (the shows known first, as typed; then TVmaze's, those not among them)
            let known = known_as_typed(q.trim());
            let found = client().search_typed(q.trim()).map_err(|e| format!("{e:#}"));
            match found {
                Ok(found) => {
                    let mut all = known;
                    all.extend(found.iter().map(show_json).filter(|s| !all.iter().any(|k| k["id"] == s["id"])).collect::<Vec<_>>());
                    Ok(serde_json::Value::Array(all))
                }
                // (TVmaze not answering: the known ones still)
                Err(_) if !known.is_empty() => Ok(serde_json::Value::Array(known)),
                Err(e) => Err(e),
            }
        }
        // a show's seasons: their episodes (aired or not), those had, those missing
        ("GET", "/api/show") => (|| {
            let id: u64 = query(path, "id").and_then(|v| v.parse().ok()).ok_or("no show id")?;
            let client = client();
            let show = client.show(id).map_err(|e| format!("{e:#}"))?;
            remember_show(&show);
            let episodes = client.episodes(id).map_err(|e| format!("{e:#}"))?;
            let mut seasons: Vec<u32> = episodes.iter().filter(|e| e.season > 0 && e.number.is_some()).map(|e| e.season).collect();
            seasons.sort_unstable();
            seasons.dedup();
            let had = had(&c, &show, &seasons, queued);
            let list: Vec<serde_json::Value> = seasons
                .iter()
                .map(|&s| {
                    let eps: Vec<serde_json::Value> = episodes
                        .iter()
                        .filter(|e| e.season == s)
                        .filter_map(|e| {
                            let n = e.number?;
                            let aired = e.aired();
                            // (not aired yet: when, to the second, for "airs tomorrow at 3:00")
                            Some(serde_json::json!({ "episode": n, "title": e.name, "aired": aired, "airs_at": e.airs_at(), "had": had.get(&s).is_some_and(|h| h.contains(&n)) }))
                        })
                        .collect();
                    serde_json::json!({ "season": s, "episodes": eps })
                })
                .collect();
            Ok(serde_json::json!({ "show": show_json(&show), "seasons": list }))
        })(),
        // a season's releases (searched through Prowlarr now): the options, the one chosen
        ("GET", "/api/options") => (|| {
            let id: u64 = query(path, "id").and_then(|v| v.parse().ok()).ok_or("no show id")?;
            let season: u32 = query(path, "season").and_then(|v| v.parse().ok()).ok_or("no season")?;
            let client = client();
            let show = client.show(id).map_err(|e| format!("{e:#}"))?;
            let present = had(&c, &show, &[season], queued);
            let prowlarr = episodist::prowlarr::find(c.torrents.prowlarr_url.as_deref(), c.torrents.prowlarr_key.as_deref());
            // (asked again for seeders learned since: the search kept, not searched anew)
            let kept = (query(path, "again").as_deref() == Some("1")).then(|| SEARCHES.lock().unwrap().as_ref().and_then(|m| m.get(&(id, season)).cloned())).flatten();
            // the group the season's episodes came from: taken for the others too, when it has them
            let group = match (library(&c), rules(&c)) {
                (Some(lib), Ok(r)) => episodist::missing::library_group(&lib, &show, season, &r, c.naming.windows_compatible),
                _ => None,
            };
            let search = match kept {
                Some(s) => s,
                None => {
                    let found: Mutex<Option<SeasonSearch>> = Mutex::new(None);
                    let groups: HashMap<u32, String> = group.iter().map(|g| (season, g.clone())).collect();
                    search_seasons(&client, &show, &[season], &present, &groups, prowlarr.as_ref(), &c.torrents.prefs, &|_, s| *found.lock().unwrap() = Some(s));
                    found.into_inner().unwrap().ok_or("nothing searched")?
                }
            };
            let reply = match &search {
                SeasonSearch::Done { missing, .. } => {
                    let (options, ranked) = season_options(&search, season, &c.torrents.prefs);
                    let chosen = season_option(&search, &options, None);
                    serde_json::json!({
                        "state": "done",
                        "missing": missing.iter().map(|m| serde_json::json!({ "episode": m.episode, "title": m.title })).collect::<Vec<_>>(),
                        "options": options.iter().map(|o| {
                            let mut j = option_json(o, chosen.as_ref() == Some(o));
                            // its releases' pages at their source (one each, by name): the episodes each
                            // brings, its source and size, for the phone's menu of them
                            let mut pages: Vec<(String, String, Vec<u32>, String, i64)> = Vec::new();
                            for (e, c) in episodist::missing::option_releases(&search, &ranked, o) {
                                let Some(u) = c.release.info_url.clone().filter(|u| u.starts_with("http")) else { continue };
                                match pages.iter_mut().find(|p| p.0 == c.release.title) {
                                    Some(p) => p.2.push(e),
                                    None => pages.push((c.release.title.clone(), u, vec![e], c.release.indexer.clone(), c.release.size)),
                                }
                            }
                            j["pages"] = serde_json::json!(pages.iter().map(|(t, u, e, i, z)| serde_json::json!({ "title": t, "url": u, "episodes": e, "source": i, "size": z })).collect::<Vec<_>>());
                            // (the group the season's episodes had: the same release)
                            j["same"] = serde_json::json!(group.as_deref().is_some_and(|g| episodist::missing::same_as_library(o, g)));
                            j
                        }).collect::<Vec<_>>(),
                    })
                }
                SeasonSearch::Complete => serde_json::json!({ "state": "complete" }),
                SeasonSearch::Failed(why) => {
                    // (Prowlarr not running: said by the phone in its language, with the address)
                    let down = why.strip_prefix("Prowlarr does not answer at ").and_then(|r| r.split("://").nth(1)).map(|r| r.split(['/', ' ']).next().unwrap_or(r).trim_end_matches(':').to_string());
                    match down {
                        Some(address) => serde_json::json!({ "state": "failed", "why": why, "why_code": "prowlarr_down", "address": address }),
                        None => serde_json::json!({ "state": "failed", "why": why }),
                    }
                }
                SeasonSearch::Searching => serde_json::json!({ "state": "searching" }),
            };
            SEARCHES.lock().unwrap().get_or_insert_with(HashMap::new).insert((id, season), search);
            Ok(reply)
        })(),
        // the chosen seasons' episodes downloaded (each its option: group and quality)
        ("POST", "/api/download") => return Some(download(&c, body)),
        // an option chosen by hand: all its releases asked who shares them (in the list only
        // its weakest was); what is learned told as the season's options anew
        ("POST", "/api/picked") => (|| {
            #[derive(serde::Deserialize)]
            struct Picked {
                id: u64,
                season: u32,
                group: String,
                quality: String,
            }
            let p: Picked = serde_json::from_slice(body).map_err(|e| e.to_string())?;
            let searches = SEARCHES.lock().unwrap().clone().unwrap_or_default();
            let search = searches.get(&(p.id, p.season)).ok_or("not searched")?;
            let (options, ranked) = season_options(search, p.season, &c.torrents.prefs);
            let option = season_option(search, &options, Some(&(p.group, p.quality))).ok_or("no such option")?;
            episodist::swarm::ask_whole(option_releases(search, &ranked, &option).into_iter().map(|(_, c)| c.release).collect());
            Ok(serde_json::json!({}))
        })(),
        // the library's episodes told new since (Unix seconds; see news.rs)
        // the PC's addresses (IPv4; the home network's, a VPN's as Tailscale's 100.x): a phone
        // tries them when the one it has does not answer (away from home)
        ("GET", "/api/addresses") => {
            let all: Vec<String> = if_addrs::get_if_addrs()
                .unwrap_or_default()
                .into_iter()
                .filter(|i| !i.is_loopback())
                .filter_map(|i| match i.ip() {
                    std::net::IpAddr::V4(a) if !a.is_link_local() => Some(a.to_string()),
                    _ => None,
                })
                .collect();
            Ok(serde_json::json!({ "addresses": all }))
        }
        ("GET", "/api/news") => {
            let since: u64 = query(path, "since").and_then(|v| v.parse().ok()).unwrap_or(0);
            Ok(crate::news::since(since))
        }
        // the library's shows missing aired episodes (looked at in the background; `refresh`
        // looks again)
        ("GET", "/api/missing") => {
            let refresh = query(path, "refresh").is_some();
            let mut l = LIBRARY.lock().unwrap();
            if (l.0.is_none() || refresh) && !l.1 {
                l.1 = true;
                let queued = queued.to_vec();
                std::thread::spawn(move || {
                    let found = library_missing(&config(), &queued);
                    *LIBRARY.lock().unwrap() = (Some(found), false);
                });
            }
            Ok(serde_json::json!({ "looking": l.1, "shows": l.0.clone().unwrap_or_default() }))
        }
        _ => return None,
    })
}

fn option_json(o: &SeasonOption, chosen: bool) -> serde_json::Value {
    // (no group: what its name says besides, to tell it apart)
    let rest = episodist::missing::option_rest(o);
    serde_json::json!({ "rest": rest, "group": o.group, "community": o.community, "quality": o.quality, "desc": o.desc, "count": o.count, "has": o.has, "torrents": o.torrents, "per_episode": o.per_episode, "picture": o.picture, "half_stars": o.half_stars, "seeders": o.seeders, "seeders_by": o.seeders_by, "known_of": [o.known_of.0, o.known_of.1], "said": o.said, "short": o.short.map(|(f, e)| [f, e]), "several": o.several, "chosen": chosen })
}

/// Downloads what the phone chose: for each season its option's releases, each episode to its
/// place in the library by the format (as the window would name it).
fn download(c: &Config, body: &[u8]) -> Result<serde_json::Value, String> {
    #[derive(serde::Deserialize)]
    struct Season {
        season: u32,
        group: String,
        quality: String,
    }
    #[derive(serde::Deserialize)]
    struct Ask {
        id: u64,
        seasons: Vec<Season>,
        #[serde(default)]
        subtitles: Vec<String>,
    }
    let ask: Ask = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let lib = library(c).ok_or("no library set (Settings → Library)")?;
    let rules = rules(c)?;
    let client = episodist::tvmaze::new_client(false);
    let show = client.show(ask.id).map_err(|e| format!("{e:#}"))?;
    let searches = SEARCHES.lock().unwrap().clone().unwrap_or_default();
    let languages = if c.subtitles.languages.is_empty() { vec!["cs".to_string()] } else { c.subtitles.languages.clone() };
    let mut jobs: Vec<Job> = Vec::new();
    for s in &ask.seasons {
        let Some(search @ SeasonSearch::Done { missing, .. }) = searches.get(&(ask.id, s.season)) else { continue };
        let (options, ranked) = season_options(search, s.season, &c.torrents.prefs);
        let Some(option) = season_option(search, &options, Some(&(s.group.clone(), s.quality.clone()))) else { continue };
        let Some(dir) = episodist::plan::library_dir(&lib, &show, s.season, &rules, c.naming.windows_compatible) else { continue };
        for (episode, cand) in option_releases(search, &ranked, &option) {
            let title = missing.iter().find(|m| m.episode == episode).map(|m| m.title.clone()).unwrap_or_default();
            let part = episodist::naming::release_part(&cand.release.title, "").to_string();
            let t = if episodist::naming::is_placeholder(&title) { "" } else { title.as_str() };
            let vars = episodist::naming::Vars { show: &show.name, year: show.year(), season: s.season, episodes: &[episode], title: t, airdate: None, release: &part };
            let Ok(stem) = episodist::naming::render(&c.naming.template, &vars, c.naming.windows_compatible) else { continue };
            let k = (show.id, s.season, episode);
            let target = episodist::download::Wanted { season: s.season, episode, stem: dir.join(stem) };
            let subtitles: Vec<(u32, u32, String)> = ask.subtitles.iter().filter(|l| languages.contains(l)).map(|l| (s.season, episode, l.clone())).collect();
            match jobs.iter_mut().find(|j| j.release.title == cand.release.title) {
                Some(j) => {
                    j.keys.push(k);
                    j.targets.push(target);
                    j.subtitles.extend(subtitles);
                }
                None => jobs.push(Job {
                    release: cand.release.clone(),
                    alternatives: Vec::new(),
                    show: show.name.clone(),
                    keys: vec![k],
                    targets: vec![target],
                    sound: sound_for(c, &show),
                    languages: languages.clone(),
                    imdb: show.externals.imdb.clone().unwrap_or_default(),
                    subtitles,
                    paused: false,
                    done: false,
                    size: 0,
                }),
            }
        }
    }
    if jobs.is_empty() {
        return Err("nothing to download (search the seasons first)".into());
    }
    let n: usize = jobs.iter().map(|j| j.keys.len()).sum();
    Ok(serde_json::json!({ "jobs": jobs, "episodes": n }))
}

/// The library's shows (its show folders, told as the window tells them: a show remembered, else
/// TVmaze by the folder's name) with the aired episodes their seasons lack, and the aired
/// seasons after the last one there.
pub(crate) fn library_missing(c: &Config, queued: &[(u64, u32, u32)]) -> Vec<serde_json::Value> {
    let (Some(lib), Ok(_)) = (library(c), rules(c)) else { return Vec::new() };
    let client = episodist::tvmaze::new_client(false);
    let mut out = Vec::new();
    let mut folders: Vec<std::path::PathBuf> = std::fs::read_dir(&lib.root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    folders.sort();
    for folder in folders {
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let hint = episodist::parse::parse_show_dir(&name);
        let remembered = c.shows.get(&episodist::naming::norm(&hint.name)).map(|s| s.id);
        let show = match remembered {
            Some(id) => client.show(id).ok(),
            None => client.search(&hint.name).ok().and_then(|f| f.into_iter().find(|s| episodist::naming::norm(&s.name) == episodist::naming::norm(&hint.name) && hint.year.is_none_or(|y| s.year() == Some(y)))),
        };
        let Some(show) = show else { continue };
        remember_show(&show);
        let Ok(episodes) = client.episodes(show.id) else { continue };
        let aired: Vec<(u32, u32)> = episodes.iter().filter(|e| e.season > 0 && e.aired()).filter_map(|e| Some((e.season, e.number?))).collect();
        let mut seasons: Vec<u32> = aired.iter().map(|(s, _)| *s).collect();
        seasons.sort_unstable();
        seasons.dedup();
        let had = had(c, &show, &seasons, queued);
        let there: Vec<u32> = seasons.iter().copied().filter(|s| had.get(s).is_some_and(|h| !h.is_empty())).collect();
        let Some(&last) = there.iter().max() else { continue };
        let mut missing = Vec::new();
        for &s in &seasons {
            let lacks: Vec<u32> = aired.iter().filter(|(x, _)| *x == s).map(|(_, n)| *n).filter(|n| !had.get(&s).is_some_and(|h| h.contains(n))).collect();
            // (a season before the last one there, missing whole: left out on purpose, likely)
            if lacks.is_empty() || (!there.contains(&s) && s < last) {
                continue;
            }
            missing.push(serde_json::json!({ "season": s, "episodes": lacks, "new": !there.contains(&s) }));
        }
        if !missing.is_empty() {
            // ("latest": its newest season aired, for the news: new episodes are of it)
            out.push(serde_json::json!({ "show": show_json(&show), "missing": missing, "latest": seasons.iter().max() }));
        }
    }
    out
}

/// A job chosen on the phone planned as the window plans a torrent: its files read (two minutes
/// at most), each episode named by its own file as a folder's would be; those that need a
/// decision (had already, another file where it goes) left out. Its files not read in time: as
/// it is (named by TVmaze's episodes).
pub fn plan_from_files(job: Job) -> Job {
    let c = config();
    let Ok(rules) = rules(&c) else { return job };
    let Some(source) = episodist::download::Source::of(&job.release) else { return job };
    let Ok((files, hash)) = episodist::download::files_and_hash_of(&source, std::time::Duration::from_secs(120), &|| false) else {
        episodist::log(&format!("phones: {}: its files not read in time, named by TVmaze", job.release.title));
        return job;
    };
    let id = hash.unwrap_or_else(|| format!("{:016x}", job.release.title.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))));
    let root = episodist::plan::torrent_root(&format!("phone-{id}"));
    let names: Vec<String> = files.into_iter().map(|(p, _)| p).collect();
    episodist::plan::set_virtual(&root, &names);
    let show_id = job.keys.first().map(|k| k.0);
    let client = episodist::tvmaze::new_client(false);
    let remembered = |_: &str| None;
    let mut choose = |_: &std::path::Path, _: &episodist::parse::ShowHint, _: &[Show]| None;
    let identify = |_: &std::path::Path| None;
    let mut planned = Vec::new();
    if let Ok((groups, _)) = episodist::plan::collect(std::slice::from_ref(&root), &rules) {
        let mut opts = episodist::plan::Options {
            rules: &rules,
            keep_names: false,
            template: c.naming.template.clone(),
            windows_compatible: c.naming.windows_compatible,
            subtitle_language: c.naming.subtitle_language,
            languages: job.languages.clone(),
            allow_placeholder: false,
            keep_generic_titles: c.naming.keep_generic_titles,
            ignore_minor_differences: c.naming.ignore_minor_differences,
            show_name: None,
            show_id,
            library: library(&c),
            on_conflict: c.naming.on_conflict,
            taken: Default::default(),
            remembered: &remembered,
            choose: &mut choose,
            identify: &identify,
        };
        for g in &groups {
            if let Ok(plan) = episodist::plan::plan_group(&client, g, &mut opts) {
                planned.push(plan);
            }
        }
    }
    episodist::plan::forget_virtual(&root);
    // the chosen episodes the torrent has, without a decision to make: their own names
    let mut keys = Vec::new();
    let mut targets = Vec::new();
    for item in planned.iter().flat_map(|p| &p.items) {
        let (episodist::plan::Action::Rename(dst), Some(e)) = (&item.action, &item.episode) else { continue };
        let video = matches!(dst.extension().map(|x| x.to_string_lossy().to_lowercase()).as_deref(), Some("mkv" | "mp4" | "avi" | "m4v" | "ts" | "mov" | "wmv" | "webm"));
        let Some(&n) = e.episodes.first() else { continue };
        let Some(k) = job.keys.iter().find(|k| k.1 == e.season && k.2 == n).copied() else { continue };
        if !video || !matches!(item.clash, episodist::plan::Clash::None) || keys.contains(&k) {
            continue;
        }
        keys.push(k);
        targets.push(episodist::download::Wanted { season: e.season, episode: n, stem: dst.with_extension("") });
    }
    if keys.is_empty() {
        episodist::log(&format!("phones: {}: none of the chosen episodes planned from its files, named by TVmaze", job.release.title));
        return job;
    }
    let left = job.keys.len() - keys.len();
    if left > 0 {
        episodist::log(&format!("phones: {}: {left} of the chosen episodes left out (not in it, or a decision to make)", job.release.title));
    }
    let subtitles = job.subtitles.iter().filter(|(s, e, _)| keys.iter().any(|k| k.1 == *s && k.2 == *e)).cloned().collect();
    Job { keys, targets, subtitles, ..job }
}
