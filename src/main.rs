// episodist – rename TV episodes using TVmaze
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use episodist::config::Config;
use episodist::naming::{PRESETS, SubtitleLanguage, Vars, render, validate};
use episodist::parse::{Rules, ShowHint};
use episodist::plan::{Action, Clash, GroupPlan, Item, OnConflict, Options, apply, collect, plan_group};
use episodist::tvmaze::Show;

#[derive(Parser)]
#[command(name = "episodist", version, about = "Rename TV episodes using TVmaze")]
struct Cli {
    /// config.json to use instead of the default one
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum ConflictArg {
    /// The new file gets a number: "06 - Title (2).mkv"
    KeepBoth,
    /// The file there goes to the Recycle Bin
    Replace,
}

#[derive(Clone, Copy, ValueEnum)]
enum LangArg {
    Keep,
    Remove,
}

#[derive(Clone, Copy, ValueEnum)]
enum SubLangArg {
    Cs,
    Sk,
    En,
}

#[derive(Subcommand)]
enum TorrentsAction {
    /// Which Prowlarr is used (found on this computer, or set in config.json)
    Prowlarr,
    /// A season's options as the phone gets them (searched, their seeders asked)
    Options {
        /// The show's name
        #[arg(required = true)]
        show: Vec<String>,
        #[arg(short, long)]
        season: u32,
    },
    /// Who shares a torrent now (its trackers asked, else the peers DHT finds), and its files
    Swarm {
        /// A magnet link, or a link to its .torrent
        link: String,
    },
    /// Look for an episode (or a whole season) of a show, by its name and IDs (from TVmaze)
    Search {
        /// The show's name
        #[arg(required = true)]
        show: Vec<String>,
        #[arg(short, long)]
        season: u32,
        /// Left out: the whole season
        #[arg(short, long)]
        episode: Option<u32>,
        /// Search Prowlarr with this text instead (no TVmaze, no IDs)
        #[arg(long)]
        text: bool,
    },
    /// Download an episode (or the missing ones of a season) to the library, named by the format
    Download {
        #[arg(required = true)]
        show: Vec<String>,
        #[arg(short, long)]
        season: u32,
        #[arg(short, long)]
        episode: Option<u32>,
        /// Where to, when there is no library (default: here)
        #[arg(long)]
        to: Option<PathBuf>,
        /// Take the n-th release found (1 = the first) instead of choosing by the preferences
        #[arg(long)]
        take: Option<usize>,
        /// (trying) This magnet link or .torrent URL, named so, instead of searching: "<link> <release name>"
        #[arg(long, hide = true, num_args = 2, value_names = ["LINK", "NAME"])]
        source: Option<Vec<String>>,
    },
}

#[derive(Subcommand)]
enum TitulkyAction {
    /// Keep the login to a VIP account (asks for it; kept in the Credential Manager)
    Login,
    /// Forget the login
    Logout,
}

#[derive(Clone, Copy, ValueEnum)]
enum GenericArg {
    Omit,
    Keep,
}

#[derive(Subcommand)]
enum Command {
    /// Rename episode files (and their subtitles)
    Rename {
        /// Episode files, subtitle files or folders
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Rename without asking
        #[arg(short = 'y', long)]
        yes: bool,
        /// Only show what would be renamed
        #[arg(short = 'n', long, conflicts_with = "yes")]
        dry_run: bool,
        /// Show name to use instead of the detected one, e.g. "Nocturne (2026)"
        #[arg(long)]
        show: Option<String>,
        /// TVmaze show id (the number in the show's tvmaze.com address)
        #[arg(long)]
        show_id: Option<u64>,
        /// File name template or preset number (see `episodist formats`); default: last used
        #[arg(short, long)]
        format: Option<String>,
        /// Language code in subtitle names (remembered)
        #[arg(long, value_enum)]
        subtitle_language: Option<LangArg>,
        /// Generic titles like "Episode 3" / "Odcinek 3": leave out or keep (remembered)
        #[arg(long, value_enum)]
        generic_titles: Option<GenericArg>,
        /// Also rename episodes whose title is not known yet ("Episode 10", "TBA")
        #[arg(long)]
        allow_placeholder: bool,
        /// Rename even when the name differs only in letter case or punctuation
        #[arg(long)]
        exact: bool,
        /// Ask TVmaze again instead of using the answers kept from earlier runs
        #[arg(long)]
        refresh: bool,
        /// Move the files into the library's folders (default: as in config.json, when a library is set)
        #[arg(long, overrides_with = "no_move")]
        r#move: bool,
        /// Leave the files in their folders
        #[arg(long)]
        no_move: bool,
        /// A different file has the new name already: keep both or replace it (remembered)
        #[arg(long, value_enum)]
        on_conflict: Option<ConflictArg>,
        /// The library folder, e.g. "E:\\TV Shows" (remembered)
        #[arg(long)]
        library: Option<PathBuf>,
    },
    /// List the name formats (presets and your own)
    Formats,
    /// Give the files of the last renaming their names back
    Undo,
    /// Download subtitles (titulky.com, OpenSubtitles) for episodes that have none; with the
    /// video's own subtitles to compare with, the ones that fit best
    Subtitles {
        /// Episode files or folders
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Only show what would be downloaded (the site is still asked, and candidates downloaded)
        #[arg(short = 'n', long)]
        dry_run: bool,
        #[arg(long, value_enum, default_value = "cs")]
        language: SubLangArg,
    },
    /// Torrents: searching through Prowlarr
    Torrents {
        #[command(subcommand)]
        action: TorrentsAction,
    },
    /// The downloading process (the queue of every window): started by the window or after
    /// logging in, it stays in the background
    #[command(hide = true)]
    Agent,
    /// The titulky.com login
    Titulky {
        #[command(subcommand)]
        action: TitulkyAction,
    },
    /// How long reading a video's subtitles takes: its header, a few lines, all of them
    #[command(hide = true)]
    Probe {
        video: PathBuf,
    },
    /// Check the timing of subtitles against the video's own subtitles (MKV) and fix it
    Sync {
        /// Subtitle files (the video is the one they are named after)
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// A line moved by at most this many milliseconds counts as fitting
        #[arg(long, default_value_t = 150)]
        tolerance: i64,
        /// Write the fixed subtitles (the old ones go to the Recycle Bin)
        #[arg(short = 'y', long)]
        yes: bool,
        /// The video to compare with (default: the one the subtitles are named after)
        #[arg(long)]
        video: Option<PathBuf>,
        /// Compare with these subtitles instead of the video's (ones known to fit)
        #[arg(long, conflicts_with = "video")]
        reference: Option<PathBuf>,
    },
    /// Add "Episodist" to the Explorer context menu (Windows 11; asks for admin once)
    Install,
    /// Take it out of the context menu again
    Uninstall,
}

mod agent;
mod finished;
mod news;
mod phone;
#[cfg(windows)]
mod agent_tray;
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod gui;
mod install;

/// A line in %LOCALAPPDATA%\episodist\episodist.log (what happened when there is no console).
#[cfg(windows)]
fn log(line: &str) {
    episodist::log(line);
}

/// Whether the program runs with a package's identity (started from the context menu's process).
#[cfg(windows)]
fn has_package_identity() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentPackageFullName(length: *mut u32, name: *mut u16) -> i32;
    }
    let mut length = 0u32;
    // APPMODEL_ERROR_NO_PACKAGE (15700): none; ERROR_INSUFFICIENT_BUFFER (122): there is one
    unsafe { GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) != 15700 }
}

/// Has Explorer start this program again with the same arguments: started by Explorer it has
/// no package identity (as when double-clicked). True when it has been asked to.
///
/// Explorer's desktop window is asked for its "Shell.Application" and that runs the program
/// (IShellWindows → the desktop's view → IShellDispatch2::ShellExecute).
#[cfg(windows)]
fn start_from_explorer() -> bool {
    use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IDispatch, IServiceProvider};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellView, IShellWindows, SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP,
        SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows_core::{BSTR, Interface};
    let Ok(exe) = std::env::current_exe() else { return false };
    // the arguments as Windows gave them (the program's name cut off), and the marker
    let line = unsafe { windows::Win32::System::Environment::GetCommandLineW().to_string() }.unwrap_or_default();
    let rest = match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').map_or("", |(_, r)| r),
        None => line.split_once(' ').map_or("", |(_, r)| r),
    };
    let args = format!("{} {FROM_EXPLORER}", rest.trim());
    let started = (|| -> windows_core::Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let desktop = VARIANT::from(0i32); // CSIDL_DESKTOP
            let mut hwnd = 0i32;
            let dispatch: IDispatch = windows.FindWindowSW(&desktop, &VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
            let provider: IServiceProvider = dispatch.cast()?;
            let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
            let view: IShellView = browser.QueryActiveShellView()?;
            let background: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
            let folder_view: IShellFolderViewDual = background.cast()?;
            let shell: IShellDispatch2 = folder_view.Application()?.cast()?;
            shell.ShellExecute(
                &BSTR::from(exe.display().to_string()),
                &VARIANT::from(BSTR::from(args)),
                &VARIANT::default(),
                &VARIANT::from(BSTR::from("open")),
                &VARIANT::from(1i32), // SW_SHOWNORMAL
            )
        }
    })();
    match started {
        Ok(()) => true,
        Err(e) => {
            log(&format!("cannot have Explorer start it: {e}"));
            false
        }
    }
}

/// The last argument of a program Explorer started again (so it does not do it once more).
#[cfg(windows)]
const FROM_EXPLORER: &str = "--started-by-explorer";

/// A message box (the window could not be opened).
#[cfg(windows)]
fn message_box(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    // MB_ICONERROR
    unsafe { MessageBoxW(0, wide(text).as_ptr(), wide("Episodist").as_ptr(), 0x10) };
}

/// Windows gives a program started from Explorer a console of its own; one started from a
/// terminal shares the terminal's.
#[cfg(windows)]
fn started_outside_terminal() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut pids = [0u32; 4];
    // 1: a console of its own (made for it); 0: none at all (its manifest asks for none when it
    // is not started from one)
    unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) <= 1 }
}


/// Whether to open the window, and with what: no arguments from Explorer, or only files and
/// folders (optionally after `--config <file>`). Anything else is the command line.
#[cfg(windows)]
fn window_args(args: &[std::ffi::OsString]) -> Option<(Option<PathBuf>, Vec<PathBuf>)> {
    let mut rest = &args[1.min(args.len())..];
    let mut config = None;
    if rest.first().is_some_and(|a| a == "--config") && rest.len() >= 2 {
        config = Some(PathBuf::from(&rest[1]));
        rest = &rest[2..];
    }
    if rest.is_empty() {
        return (args.len() == 1 && started_outside_terminal()).then_some((config, Vec::new()));
    }
    // (a magnet link too: Windows hands it over as it is, when it is associated with Episodist)
    rest.iter()
        .all(|a| Path::new(a).exists() || a.to_string_lossy().starts_with("magnet:"))
        .then(|| (config, rest.iter().map(PathBuf::from).collect()))
}

fn main() -> ExitCode {
    // Behave like other command line tools when the output is cut off (`episodist … | head`).
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    // Started without anything from Explorer (a double click, a shortcut): the window.
    // From a terminal it stays a command line tool and shows its help.
    // Files or folders without a command (the context menu, a folder dropped on the program's
    // icon): the window with them.
    install::remove_replaced();
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // From the context menu it comes with the menu package's identity, and with it the window
    // cannot open (Windows looks for WinUI in the package): Explorer starts it again, without.
    #[cfg(windows)]
    {
        let again = args.last().is_some_and(|a| a == FROM_EXPLORER);
        if again {
            args.pop();
        }
        if has_package_identity() && !again {
            log("package identity: Explorer starts it again");
            // the click on the menu let this process come to the front: the new one may too
            #[link(name = "user32")]
            unsafe extern "system" {
                fn AllowSetForegroundWindow(process: u32) -> i32;
            }
            unsafe { AllowSetForegroundWindow(u32::MAX) }; // ASFW_ANY
            if start_from_explorer() {
                return ExitCode::SUCCESS;
            }
        }
    }
    #[cfg(windows)]
    if let Some((config, paths)) = window_args(&args) {
        let Some(config_path) = config.or_else(Config::default_path) else {
            eprintln!("error: cannot find the config folder; use --config");
            return ExitCode::FAILURE;
        };
        log(&format!("window: {} path(s), package identity: {}", paths.len(), has_package_identity()));
        let result = gui::run(paths, config_path);
        log(&format!("window: closed ({})", if result.is_ok() { "ok" } else { "error" }));
        // the window is gone: the process ends; should something hold it (a thread at the end,
        // seen once: the process stayed without a window), it is ended anyway after 5 seconds
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(5));
            log("window: the process did not end, ended now");
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetCurrentProcess() -> isize;
                fn TerminateProcess(process: isize, code: u32) -> i32;
            }
            unsafe { TerminateProcess(GetCurrentProcess(), 0) };
        });
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                // started from Explorer there is no console to say it in: a message box, and the log
                eprintln!("error: {e:#}");
                log(&format!("error: {e:#}"));
                message_box(&format!("Episodist se nepodařilo spustit / could not start:\n\n{e:#}"));
                ExitCode::FAILURE
            }
        };
    }
    match run(Cli::parse_from(args)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let config_path = match cli.config.or_else(Config::default_path) {
        Some(p) => p,
        None => bail!("cannot find the config folder; use --config"),
    };
    let mut config = Config::load(&config_path)?;

    match cli.command {
        Command::Formats => {
            print_formats(&config);
            Ok(ExitCode::SUCCESS)
        }
        Command::Probe { video } => {
            let size = std::fs::metadata(&video).map(|m| m.len()).unwrap_or(0);
            println!("{} ({:.1} GB)", video.display(), size as f64 / 1e9);
            let t = std::time::Instant::now();
            let header = episodist::sync::header_tracks(&video);
            println!("header:      {:>7.2} s  {} subtitle tracks: {:?}", t.elapsed().as_secs_f64(), header.len(), header.iter().map(|t| t.language.clone().unwrap_or("?".into())).collect::<Vec<_>>());
            let t = std::time::Instant::now();
            let quick = episodist::sync::quick_tracks(&video);
            println!("a few lines: {:>7.2} s  {:?}", t.elapsed().as_secs_f64(), quick.iter().map(|t| t.language.clone().unwrap_or("?".into())).collect::<Vec<_>>());
            println!("length:      {:?} min", episodist::sync::video_minutes(&video));
            let t = std::time::Instant::now();
            let cues = episodist::sync::cue_times(&video);
            match &cues {
                None => println!("index:       {:>7.2} s  none", t.elapsed().as_secs_f64()),
                Some(c) => {
                    let mut tracks: Vec<_> = c.iter().collect();
                    tracks.sort_by_key(|(k, _)| **k);
                    let list: Vec<String> = tracks.iter().map(|(k, v)| format!("#{k}: {} ({} with duration)", v.len(), v.iter().filter(|(_, d)| d.is_some()).count())).collect();
                    println!("index:       {:>7.2} s  {}", t.elapsed().as_secs_f64(), list.join(", "));
                }
            }
            let t = std::time::Instant::now();
            let full = episodist::sync::embedded_from_mkv(&video)?;
            println!("all of them: {:>7.2} s  {}", t.elapsed().as_secs_f64(), full.reference.as_ref().map_or("no whole subtitles to compare with".to_string(), |r| r.summary()));
            Ok(ExitCode::SUCCESS)
        }
        Command::Sync { paths, tolerance, yes, video, reference } => sync(&paths, tolerance, yes, video.as_deref(), reference.as_deref()),
        Command::Install => install::install().map(|()| ExitCode::SUCCESS),
        Command::Uninstall => install::uninstall().map(|()| ExitCode::SUCCESS),
        Command::Torrents { action } => {
            use episodist::prowlarr;
            let found = prowlarr::find(config.torrents.prowlarr_url.as_deref(), config.torrents.prowlarr_key.as_deref());
            let need = || found.clone().ok_or_else(|| anyhow::anyhow!("no Prowlarr found on this computer, nor set in config.json (torrents.prowlarr_url, prowlarr_key)"));
            match action {
                TorrentsAction::Options { show, season } => {
                    let name = show.join(" ");
                    let client = episodist::tvmaze::new_client(false);
                    let s = client.search(&name)?.into_iter().next().ok_or_else(|| anyhow::anyhow!("no show {name}"))?;
                    println!("{} (TVmaze {})", s.label(), s.id);
                    let print = |v: &serde_json::Value| {
                        for o in v["options"].as_array().into_iter().flatten() {
                            println!(
                                "  {} {:<12} {:<26} {:>2} eps  seeders {:>4} {:<8} said {:>4}  {:>6} MB/ep  {}{}{}",
                                if o["chosen"].as_bool() == Some(true) { "*" } else { " " },
                                o["group"].as_str().unwrap_or("").chars().take(12).collect::<String>(),
                                o["desc"].as_str().unwrap_or(""),
                                o["count"],
                                o["seeders"].as_i64().map_or("-".into(), |n| n.to_string()),
                                o["seeders_by"].as_str().unwrap_or(""),
                                o["said"].as_i64().map_or("-".into(), |n| n.to_string()),
                                o["per_episode"].as_i64().map_or(0, |b| b / 1_000_000),
                                o["picture"].as_str().unwrap_or("-"),
                                if o["same"].as_bool() == Some(true) { "  (library's)" } else { "" },
                                o["short"].as_array().map_or(String::new(), |f| format!("  (only {} files for {} episodes)", f[0], f[1])),
                            );
                        }
                    };
                    let ask = |again: bool| crate::phone::answer("GET", &format!("/api/options?id={}&season={season}{}", s.id, if again { "&again=1" } else { "" }), &[], &[]);
                    match ask(false) {
                        Some(Ok(v)) => {
                            println!("as shown (after ten seconds at most): {} {}", v["state"], v["why"]);
                            print(&v);
                        }
                        Some(Err(e)) => anyhow::bail!(e),
                        None => anyhow::bail!("no answer"),
                    }

                }
                TorrentsAction::Swarm { link } => {
                    let source = if link.starts_with("magnet:") { episodist::download::Source::Magnet(link) } else { episodist::download::Source::Url(link) };
                    let start = std::time::Instant::now();
                    episodist::download::swarm_now(&source, std::time::Duration::from_secs(30), &|seeds, peers, tracker, done| {
                        println!("{:5.1} s: {seeds} seeds, {peers} peers{}{}", start.elapsed().as_secs_f64(), if tracker { " (tracker)" } else { " (met)" }, if done { ", done" } else { "" });
                    }, Some(&|files| {
                        println!("{:5.1} s: {} files", start.elapsed().as_secs_f64(), files.len());
                        for (path, size) in files {
                            println!("        {path} ({} MB)", size / 1_000_000);
                        }
                    }))?;
                }
                TorrentsAction::Prowlarr => {
                    println!("libtorrent {}", rlibtorrent::libtorrent_version());
                    let p = need()?;
                    p.check()?;
                    println!("{} ({})", p.url, if p.found { "found on this computer" } else { "set in config.json" });
                }
                TorrentsAction::Download { show, season, episode, to, take, source } => {
                    download_episodes(&config, found.as_ref(), &show.join(" "), season, episode, to, take, source)?;
                }
                TorrentsAction::Search { show, season, episode, text } => {
                    let p = need()?;
                    let name = show.join(" ");
                    let found = if text {
                        let q = match episode {
                            Some(e) => format!("{name} S{season:02}E{e:02}"),
                            None => format!("{name} S{season:02}"),
                        };
                        p.search(&q, "search")?
                    } else {
                        // the show on TVmaze: its exact name and IDs
                        let client = episodist::tvmaze::new_client(false);
                        let shows = client.search(&name)?;
                        let s = shows
                            .iter()
                            .find(|s| episodist::naming::norm(&s.name) == episodist::naming::norm(&name))
                            .or(shows.first())
                            .ok_or_else(|| anyhow::anyhow!("TVmaze does not know {name}"))?;
                        println!("{} (TVmaze {}, IMDb {}, TVDB {})", s.label(), s.id, s.externals.imdb.as_deref().unwrap_or("-"), s.externals.thetvdb.map_or("-".into(), |t| t.to_string()));
                        let w = prowlarr::Wanted { show: &s.name, imdb: s.externals.imdb.as_deref(), tvdb: s.externals.thetvdb, tvmaze: Some(s.id), season, episode };
                        println!("queries: {:?}", prowlarr::queries(&w, &p.indexers()?));
                        let found = p.find_episode(&w)?;
                        // which of them to take: the episode, or all of the season's (from TVmaze)
                        let wanted: Vec<u32> = match episode {
                            Some(e) => vec![e],
                            None => client.episodes(s.id)?.iter().filter(|e| e.season == season).filter_map(|e| e.number).collect(),
                        };
                        match episodist::release::choose(&found, &s.name, s.language.as_deref(), season, &wanted, &config.torrents.prefs, None) {
                            episodist::release::Choice::Picked { quality, pack, episodes, doubts } => {
                                if !doubts.is_empty() {
                                    println!("not sure: {doubts:?}");
                                }
                                println!("take ({quality}):");
                                if let Some(c) = pack {
                                    println!("  season {season}: {}", c.release.title);
                                }
                                for (e, c) in episodes {
                                    println!("  episode {e}: {}", c.release.title);
                                }
                            }
                            episodist::release::Choice::Incomplete { have } => {
                                println!("no allowed quality has all of episodes {wanted:?}:");
                                for (q, eps) in have {
                                    println!("  {q}: {eps:?}");
                                }
                            }
                        }
                        found
                    };
                    println!("found:");
                    for r in &found {
                        println!("{:>5} seeds  {:>9.1} MB  {}  [{}]", r.seeders.unwrap_or(-1), r.size as f64 / 1e6, r.title, r.indexer);
                    }
                    if found.is_empty() {
                        println!("nothing found");
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Agent => {
            agent::run()?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Titulky { action: TitulkyAction::Login } => {
            print!("titulky.com user: ");
            std::io::stdout().flush()?;
            let user = read_line()?;
            let password = rpassword::prompt_password("password: ")?;
            // tried before kept
            episodist::titulky::Titulky::new().login(&user, &password)?;
            episodist::secrets::save("titulky.com", &user, &password)?;
            println!("Logged in; the login is kept in the Credential Manager.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Titulky { action: TitulkyAction::Logout } => {
            episodist::secrets::delete("titulky.com")?;
            println!("The titulky.com login is forgotten.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Subtitles { paths, dry_run, language } => {
            let rules = Rules::new(&config.advanced.episode_patterns, &config.folders.season_patterns).map_err(anyhow::Error::msg)?;
            let language = match language {
                SubLangArg::Cs => "cs",
                SubLangArg::Sk => "sk",
                SubLangArg::En => "en",
            };
            download_subtitles(&paths, dry_run, language, &rules, &config)
        }
        Command::Undo => {
            let Some(history) = episodist::history::default_path() else {
                anyhow::bail!("no place for the history (LOCALAPPDATA / HOME not set)");
            };
            let Some(batch) = episodist::history::last(&history) else {
                println!("Nothing to undo.");
                return Ok(ExitCode::SUCCESS);
            };
            for (from, to) in &batch.renames {
                println!("  {}\n    → {}", file_name(to), file_name(from));
            }
            if std::io::stdin().is_terminal() && !confirm(&format!("Undo renaming {} file(s)? [y/N] ", batch.renames.len()))? {
                println!("Nothing changed.");
                return Ok(ExitCode::SUCCESS);
            }
            let (done, errors) = episodist::history::undo_last(&history, 0, config.naming.on_conflict)?;
            for e in &errors {
                eprintln!("skipped: {e}");
            }
            println!("Gave {done} file(s) their names back.");
            Ok(if errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Command::Rename {
            paths,
            yes,
            dry_run,
            show,
            show_id,
            format,
            subtitle_language,
            generic_titles,
            allow_placeholder,
            exact,
            refresh,
            r#move,
            no_move,
            on_conflict,
            library,
        } => {
            if let Some(root) = library {
                config.library.root = Some(std::path::absolute(&root).unwrap_or(root));
            }
            let move_files = if no_move { false } else { r#move || config.library.move_files };
            let template = resolve_format(format.as_deref(), &config)?;
            let rules = Rules::new(&config.advanced.episode_patterns, &config.folders.season_patterns)
                .map_err(anyhow::Error::msg)?;
            let keep_generic_titles = match generic_titles {
                Some(GenericArg::Keep) => true,
                Some(GenericArg::Omit) => false,
                None => config.naming.keep_generic_titles,
            };
            let subtitle_language = match subtitle_language {
                Some(LangArg::Keep) => SubtitleLanguage::Keep,
                Some(LangArg::Remove) => SubtitleLanguage::Remove,
                None => config.naming.subtitle_language,
            };
            let ignore_minor_differences = config.naming.ignore_minor_differences && !exact;
            let on_conflict = match on_conflict {
                Some(ConflictArg::KeepBoth) => OnConflict::KeepBoth,
                Some(ConflictArg::Replace) => OnConflict::Replace,
                None => config.naming.on_conflict,
            };
            let req = Request {
                paths,
                yes,
                dry_run,
                show,
                show_id,
                template,
                subtitle_language,
                keep_generic_titles,
                allow_placeholder,
                ignore_minor_differences,
                refresh,
                move_files,
                on_conflict,
            };
            rename(req, &rules, &mut config, &config_path)
        }
    }
}

struct Request {
    paths: Vec<PathBuf>,
    yes: bool,
    dry_run: bool,
    show: Option<String>,
    show_id: Option<u64>,
    template: String,
    subtitle_language: SubtitleLanguage,
    keep_generic_titles: bool,
    allow_placeholder: bool,
    ignore_minor_differences: bool,
    refresh: bool,
    move_files: bool,
    on_conflict: OnConflict,
}

/// `--format 2` = second preset, `--format "{show} …"` = own template, nothing = last used.
fn resolve_format(arg: Option<&str>, config: &Config) -> Result<String> {
    let t = match arg {
        None => return Ok(config.naming.template.clone()),
        Some(a) => match a.parse::<usize>() {
            Ok(n) => {
                let all = all_formats(config);
                match n.checked_sub(1).and_then(|i| all.get(i)) {
                    Some(t) => t.clone(),
                    None => bail!("there is no format number {n} (see `episodist formats`)"),
                }
            }
            Err(_) => a.to_string(),
        },
    };
    validate(&t).map_err(|e| anyhow::anyhow!("invalid format \"{t}\": {e}"))?;
    Ok(t)
}

fn all_formats(config: &Config) -> Vec<String> {
    PRESETS
        .iter()
        .map(|(_, t)| t.to_string())
        .chain(config.naming.custom_templates.iter().cloned())
        .collect()
}

fn print_formats(config: &Config) {
    let example = Vars {
        show: "Nocturne",
        year: Some(2026),
        season: 1,
        episodes: &[5],
        title: "Solitude",
        airdate: Some("2026-11-20"),
        release: "1080p.WEB.H264-CAKES",
    };
    let labels = PRESETS.iter().map(|(l, _)| *l).chain(config.naming.custom_templates.iter().map(|_| "Own"));
    for (i, (label, t)) in labels.zip(all_formats(config)).enumerate() {
        let sample = render(&t, &example, config.naming.windows_compatible).unwrap_or_else(|e| format!("({e})"));
        let last = if t == config.naming.template { "  ← last used" } else { "" };
        println!("{:>2}) {sample}{last}\n    {label}: {t}", i + 1);
    }
    println!("\nPlaceholders: {{show}} {{year}} {{season}} {{episode}} {{episode_last}} {{title}} {{airdate}} {{release}}");
    println!("Numbers can be padded ({{episode:2}} = 05), text can use dots ({{title:dots}}).");
    println!("An empty value takes the separator in front of it along: \"{{episode:2}} - {{title}}\" → \"10\".");
    println!("A file with two episodes gets a range: \"S{{season:2}}E{{episode:2}}\" → \"S01E05-E06\".");
    println!("Advanced: [ … ] is left out when something inside is empty; [[ and ]] are literal brackets.");
}

fn rename(req: Request, rules: &Rules, config: &mut Config, config_path: &Path) -> Result<ExitCode> {
    let interactive = std::io::stdin().is_terminal();
    let (groups, warnings) = collect(&req.paths, rules)?;
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    if groups.is_empty() {
        eprintln!("No episode or subtitle files found.");
        return Ok(ExitCode::FAILURE);
    }

    let client = episodist::tvmaze::new_client(req.refresh);
    let shows = config.shows.clone();
    let remembered = |name: &str| shows.get(&episodist::naming::norm(name)).map(|s| s.id);
    let dry_run = req.dry_run;
    let mut choose = |dir: &Path, hint: &ShowHint, candidates: &[Show]| {
        if interactive && !dry_run { ask_show(dir, hint, candidates) } else { None }
    };
    // which show a file is, by its content (OpenSubtitles), when its name leaves several
    let opensubtitles = episodist::opensubtitles::app_key(&config.subtitles.opensubtitles_key).map(|k| episodist::opensubtitles::OpenSubtitles::new(&k));
    let identify = |p: &Path| opensubtitles.as_ref().and_then(|o| o.show_of_file(p).ok().flatten());
    let mut opts = Options {
        rules,
        keep_names: false,
        template: req.template.clone(),
        windows_compatible: config.naming.windows_compatible,
        subtitle_language: req.subtitle_language,
        languages: config.subtitles.languages.clone(),
        allow_placeholder: req.allow_placeholder,
        keep_generic_titles: req.keep_generic_titles,
        ignore_minor_differences: req.ignore_minor_differences,
        show_name: req.show.clone(),
        show_id: req.show_id,
        library: config.library.root.clone().map(|root| episodist::plan::Library {
            root,
            structure: config.library.structure.clone(),
            move_files: req.move_files,
        }),
        on_conflict: req.on_conflict,
        taken: Default::default(),
        remembered: &remembered,
        choose: &mut choose,
        identify: &identify,
    };

    let mut plans = Vec::new();
    for g in &groups {
        let plan = plan_group(&client, g, &mut opts)?;
        print_plan(&plan, g.hint_source);
        plans.push(plan);
    }

    let count = |f: &dyn Fn(&Item) -> bool| plans.iter().flat_map(|p| &p.items).filter(|i| f(i)).count();
    let to_rename = count(&|i| i.checked && matches!(i.action, Action::Rename(_)));
    let copies = count(&|i| matches!(i.clash, Clash::Same(_)));
    let waiting = count(&|i| !i.checked && matches!(i.action, Action::Rename(_))) - copies;
    let unchanged = count(&|i| matches!(i.action, Action::Unchanged));
    let skipped = count(&|i| matches!(i.action, Action::Skip(_)));
    let failed_groups = plans.iter().filter(|p| p.error.is_some()).count();
    let mut summary = format!("\n{to_rename} to rename, {unchanged} already named correctly, {skipped} skipped");
    if waiting > 0 {
        summary += &format!(", {waiting} waiting for a title (rename anyway with --allow-placeholder)");
    }
    if copies > 0 {
        summary += &format!(", {copies} already there (the same file; left as it is)");
    }
    println!("{summary}");

    if to_rename == 0 {
        return Ok(if failed_groups > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS });
    }
    if req.dry_run {
        return Ok(ExitCode::SUCCESS);
    }
    if !req.yes {
        if !interactive {
            println!("Nothing renamed. Run with --yes to rename.");
            return Ok(ExitCode::SUCCESS);
        }
        if !confirm(&format!("Rename {to_rename} file(s)? [y/N] "))? {
            println!("Nothing renamed.");
            return Ok(ExitCode::SUCCESS);
        }
    }

    let out = apply(&plans, rules);
    let errors = out.errors;
    for e in &errors {
        eprintln!("error: {e}");
    }
    println!("Renamed {} file(s). To undo: episodist undo", out.moved.len());
    if out.trashed > 0 {
        println!("Copies of files already there put in the Recycle Bin: {}", out.trashed);
    }
    if let Some(history) = episodist::history::default_path()
        && let Err(e) = episodist::history::record(&history, out.moved, out.in_bin, vec![], vec![])
    {
        eprintln!("warning: cannot keep the names for undo: {e:#}");
    }

    // Remember the format and shows picked by hand.
    config.naming.template = req.template;
    config.naming.subtitle_language = req.subtitle_language;
    config.naming.keep_generic_titles = req.keep_generic_titles;
    config.library.move_files = req.move_files;
    config.naming.on_conflict = req.on_conflict;
    for p in plans.iter().filter(|p| p.chosen_by_user) {
        if let Some(show) = &p.show {
            config.remember_show(&p.hint.name, show.id, &show.label());
        }
    }
    if let Err(e) = config.save(config_path) {
        eprintln!("warning: {e:#}");
    }
    Ok(if errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The new name; with the folder when the file moves.
fn shown(from: &Path, to: &Path) -> String {
    if from.parent() == to.parent() { file_name(to) } else { to.display().to_string() }
}

fn print_plan(plan: &GroupPlan, hint_source: &str) {
    println!("\n{}", plan.dir.display());
    if let Some(err) = &plan.error {
        println!("  ! {err}");
        return;
    }
    if let Some(show) = &plan.show {
        println!(
            "  {} – tvmaze {} [name from {hint_source}: \"{}\"; {}]",
            show.label(),
            show.id,
            plan.hint.name,
            plan.reason
        );
    }
    for item in &plan.items {
        let old = file_name(&item.src);
        match &item.action {
            Action::Rename(dst) => {
                let mark = if item.checked { " " } else { "?" };
                if *dst == item.src {
                    println!("  = {old}");
                } else {
                    println!(" {mark}{old}\n    → {}", shown(&item.src, dst));
                }
                if let Some(note) = &item.note {
                    println!("    ({note})");
                }
                print_clash(&item.clash);
                for c in item.companions.iter().filter(|c| c.from != c.to) {
                    let (from, to) = (&c.from, &c.to);
                    println!("    {}\n      → {}", file_name(from), shown(from, to));
                    print_clash(&c.clash);
                }
            }
            Action::Unchanged => println!("  = {old}"),
            Action::Skip(why) => println!("  ! {old}: {why}"),
        }
    }
}

/// `episodist sync`: how each subtitle file fits its video, fixed with --yes.
fn sync(paths: &[PathBuf], tolerance: i64, yes: bool, video: Option<&Path>, reference: Option<&Path>) -> Result<ExitCode> {
    use episodist::sync::{Fit, Subtitles, align, reference_cached};
    let mut failed = false;
    let mut retimed = Vec::new();
    // a video is read once for all its subtitles
    let mut read_videos: std::collections::HashMap<PathBuf, episodist::sync::Reference> = Default::default();
    for sub in paths {
        println!("{}", file_name(sub));
        let video = match reference {
            Some(r) => Some(r.to_path_buf()),
            None => video.map(Path::to_path_buf).or_else(|| episodist::plan::video_for_subtitle(sub)),
        };
        let Some(video) = video else {
            println!("  ! no video named like it next to it");
            failed = true;
            continue;
        };
        let started = std::time::Instant::now();
        let subs = match Subtitles::read_for(sub, Some(&video)) {
            Ok(s) => s,
            Err(e) => {
                println!("  ! {e:#}");
                failed = true;
                continue;
            }
        };
        let read = |v: &Path| if reference.is_some() { episodist::sync::Reference::from_subtitles(v).map(Some) } else { reference_cached(v) };
        let reference = match read_videos.remove(&video).map(|r| Ok(Some(r))).unwrap_or_else(|| read(&video)) {
            Ok(Some(r)) => r,
            Ok(None) => {
                println!("  ! the video has no subtitles of its own to compare with");
                failed = true;
                continue;
            }
            Err(e) => {
                println!("  ! {}: {e:#}", file_name(&video));
                failed = true;
                continue;
            }
        };
        let read = started.elapsed();
        let result = align(&subs, &reference, tolerance);
        let label = reference.label.clone();
        read_videos.insert(video.clone(), reference);
        let took = format!("read {:.1} s, aligned {:.1} s", read.as_secs_f64(), (started.elapsed() - read).as_secs_f64());
        let overlap = format!("overlap {:.0} % → {:.0} %", result.before * 100.0, result.after * 100.0);
        match &result.fit {
            Fit::Fine => println!("  ✓ fits ({label}; {overlap}; {took})"),
            Fit::Unsure => println!("  ? not sure ({label}; {overlap}; {took})"),
            Fit::Off { shift, parts, speed } => {
                let speed = speed.map(|s| format!(", frame rate × {s:.4}")).unwrap_or_default();
                println!("  ⏱ off by {:+.2} s, {parts} part(s){speed} ({label}; {overlap}; {took})", *shift as f64 / 1000.0);
                if yes {
                    match episodist::sync::replace_with(sub, &result.fixed(&subs), 0) {
                        Ok(bin) => {
                            println!("    fixed (the old file is in the Recycle Bin)");
                            retimed.push((std::path::absolute(sub).unwrap_or(sub.clone()), bin));
                        }
                        Err(e) => {
                            println!("    ! {e}");
                            failed = true;
                        }
                    }
                }
            }
        }
    }
    if !retimed.is_empty() {
        println!("To undo: episodist undo");
        if let Some(history) = episodist::history::default_path()
            && let Err(e) = episodist::history::record(&history, vec![], vec![], retimed, vec![])
        {
            eprintln!("warning: cannot keep the old timing for undo: {e:#}");
        }
    }
    Ok(if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

/// `episodist subtitles`: for each episode without subtitles in `language`, the best ones from
/// titulky.com, saved next to it ("05 - Title.cs.srt").
fn download_subtitles(paths: &[PathBuf], dry_run: bool, language: &str, rules: &Rules, config: &Config) -> Result<ExitCode> {
    use episodist::subtitles::{Memo, has_subtitles, save, set_up};
    let sites = set_up(&config.subtitles.opensubtitles_key);
    if sites.titulky.is_none() && sites.opensubtitles.is_none() {
        bail!("no subtitles site set up: `episodist titulky login`, or OpenSubtitles' key in config.json");
    }
    if sites.titulky.is_none() && language != "en" {
        eprintln!("note: titulky.com is not set up (`episodist titulky login`), only OpenSubtitles is asked");
    }
    let (groups, _) = collect(paths, rules)?;
    let client = episodist::tvmaze::new_client(false);
    let shows = config.shows.clone();
    let remembered = |name: &str| shows.get(&episodist::naming::norm(name)).map(|s| s.id);
    let mut choose = |_: &Path, _: &ShowHint, _: &[Show]| None;
    // which show a file is, by its content (OpenSubtitles), when its name leaves several
    let opensubtitles = episodist::opensubtitles::app_key(&config.subtitles.opensubtitles_key).map(|k| episodist::opensubtitles::OpenSubtitles::new(&k));
    let identify = |p: &Path| opensubtitles.as_ref().and_then(|o| o.show_of_file(p).ok().flatten());
    let mut opts = Options {
        rules,
        keep_names: false,
        template: config.naming.template.clone(),
        windows_compatible: config.naming.windows_compatible,
        subtitle_language: config.naming.subtitle_language,
        languages: config.subtitles.languages.clone(),
        allow_placeholder: true,
        keep_generic_titles: config.naming.keep_generic_titles,
        ignore_minor_differences: true,
        show_name: None,
        show_id: None,
        library: None,
        on_conflict: config.naming.on_conflict,
        taken: Default::default(),
        remembered: &remembered,
        choose: &mut choose,
        identify: &identify,
    };
    let mut memo = Memo::default();
    let mut failed = false;
    for g in &groups {
        let plan = plan_group(&client, g, &mut opts)?;
        let Some(show) = &plan.show else {
            println!("{}: {}", g.dir.display(), plan.error.as_deref().unwrap_or("show not found"));
            failed = true;
            continue;
        };
        let Some(imdb) = show.externals.imdb.clone() else {
            println!("{}: TVmaze has no IMDb id for it", show.label());
            failed = true;
            continue;
        };
        for item in &plan.items {
            let video = &item.src;
            if episodist::plan::media_kind(video) != Some(episodist::plan::MediaKind::Video) {
                continue;
            }
            let Some(ep) = &item.episode else { continue };
            let name = file_name(video);
            if has_subtitles(video, language) {
                println!("= {name}: has subtitles");
                continue;
            }
            if let Ok(e) = episodist::sync::embedded(video)
                && episodist::subtitles::inside_has(&e, language, config.subtitles.inside)
            {
                println!("= {name}: has subtitles inside the video");
                continue;
            }
            let reference = episodist::sync::reference_cached(video).ok().flatten();
            let kept = episodist::subtitles::lists_kept(ep.airdate.as_deref());
            let found = sites.find(&mut memo, video, &imdb, ep.season, ep.episodes[0], language, &[language], reference.as_ref(), config.timing.tolerance_ms, (kept, kept));
            match found.best {
                Some(t) => {
                    let shift = format!("{:+.1} s", t.shift as f64 / 1000.0);
                    let how = match &t.fit {
                        Some(episodist::sync::Fit::Fine) => format!("fit (shift {shift})"),
                        Some(episodist::sync::Fit::Off { .. }) => format!("timing to fix (shift {shift})"),
                        _ => "not checked (nothing to compare with)".to_string(),
                    };
                    let release = if t.entry.release.is_empty() { "?".to_string() } else { t.entry.release.clone() };
                    let from = format!("{}{}", t.entry.source.site(), if t.entry.hash_match { ", made for this file" } else { "" });
                    if dry_run {
                        println!("  {name}: would take \"{release}\" from {from} – {how} ({} offered)", found.offered);
                    } else {
                        let at = save(video, language, &t)?;
                        println!("+ {name}: \"{release}\" from {from} – {how} → {}", file_name(&at));
                    }
                }
                None => {
                    match (&found.problem, found.offered) {
                        (Some(p), _) => println!("  {name}: {p}"),
                        (None, 0) => println!("  {name}: none found"),
                        (None, n) => println!("  {name}: {n} offered, none fits the video"),
                    }
                    failed = true;
                }
            }
        }
    }
    Ok(if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

fn print_clash(clash: &Clash) {
    match clash {
        Clash::None => {}
        Clash::KeptBoth(p) => println!("      (\"{}\" is there already: both kept)", file_name(p)),
        Clash::Replaces(p) => println!("      (replaces \"{}\", which goes to the Recycle Bin)", file_name(p)),
        Clash::Same(_) => println!("      (the same file is there already: this copy goes to the Recycle Bin)"),
    }
}

/// `episodist torrents download`: the show on TVmaze, its releases through Prowlarr, the one
/// to take (by the preferences, or `take`), each episode to its place in the library.
#[allow(clippy::too_many_arguments)]
fn download_episodes(config: &Config, p: Option<&episodist::prowlarr::Prowlarr>, name: &str, season: u32, episode: Option<u32>, to: Option<PathBuf>, take: Option<usize>, source: Option<Vec<String>>) -> Result<()> {
    use episodist::{download, prowlarr, release};
    let client = episodist::tvmaze::new_client(false);
    let shows = client.search(name)?;
    let s = shows
        .iter()
        .find(|s| episodist::naming::norm(&s.name) == episodist::naming::norm(name))
        .or(shows.first())
        .ok_or_else(|| anyhow::anyhow!("TVmaze does not know {name}"))?;
    let episodes = client.episodes(s.id)?;
    let wanted: Vec<u32> = match episode {
        Some(e) => vec![e],
        None => episodes.iter().filter(|e| e.season == season).filter_map(|e| e.number).collect(),
    };
    let w = prowlarr::Wanted { show: &s.name, imdb: s.externals.imdb.as_deref(), tvdb: s.externals.thetvdb, tvmaze: Some(s.id), season, episode };
    let found = match (&source, p) {
        (Some(_), _) => Vec::new(),
        (None, Some(p)) => p.find_episode(&w)?,
        (None, None) => bail!("no Prowlarr found on this computer, nor set in config.json (torrents.prowlarr_url, prowlarr_key)"),
    };
    // (release, its episodes)
    let source_given = source.clone();
    let picks: Vec<(prowlarr::Release, Vec<u32>)> = if let Some(src) = &source {
        let (link, title) = (src[0].clone(), src[1].clone());
        let magnet = link.starts_with("magnet:").then(|| link.clone());
        let url = (!link.starts_with("magnet:")).then_some(link);
        let r = prowlarr::Release { title, size: 0, seeders: None, leechers: None, magnet_url: magnet, download_url: url, info_hash: None, indexer: String::new(), publish_date: None, protocol: "torrent".into(), info_url: None, ..Default::default() };
        vec![(r, wanted.clone())]
    } else {
        match take {
        Some(n) => vec![(found.get(n.saturating_sub(1)).cloned().ok_or_else(|| anyhow::anyhow!("only {} found", found.len()))?, wanted.clone())],
        None => match release::choose(&found, &s.name, s.language.as_deref(), season, &wanted, &config.torrents.prefs, None) {
            // not sure: the user chooses (here: --take)
            release::Choice::Picked { doubts, .. } if !doubts.is_empty() => {
                println!("not sure enough to download without asking: {doubts:?}");
                println!("the releases, best first (--take N to download one):");
                for c in release::ranked(&found, &s.name, s.language.as_deref(), season, &wanted, &config.torrents.prefs) {
                    let n = found.iter().position(|f| f.title == c.release.title).map_or(0, |p| p + 1);
                    println!("  {n:>3}) {:>5} seeds  {}", c.release.seeders.unwrap_or(-1), c.release.title);
                }
                return Ok(());
            }
            release::Choice::Picked { pack: Some(c), .. } => vec![(c.release, wanted.clone())],
            release::Choice::Picked { episodes, .. } => {
                let mut by: Vec<(prowlarr::Release, Vec<u32>)> = Vec::new();
                for (e, c) in episodes {
                    match by.iter_mut().find(|(r, _)| r.title == c.release.title) {
                        Some((_, eps)) => eps.push(e),
                        None => by.push((c.release, vec![e])),
                    }
                }
                by
            }
            release::Choice::Incomplete { have } => bail!("no allowed quality has all of {wanted:?}: {have:?} (episodist torrents search to see them)"),
        },
        }
    };
    // where each goes: the library's folder of the season (or `to`), named by the format
    let rules = Rules::new(&config.advanced.episode_patterns, &config.folders.season_patterns).map_err(anyhow::Error::msg)?;
    let library = config.library.root.clone().map(|root| episodist::plan::Library { root, structure: config.library.structure.clone(), move_files: true });
    let dir = match (&to, &library) {
        (Some(t), _) => t.clone(),
        (None, Some(l)) => episodist::plan::library_dir(l, s, season, &rules, config.naming.windows_compatible).ok_or_else(|| anyhow::anyhow!("no library folder for the show"))?,
        (None, None) => std::env::current_dir()?,
    };
    let languages = config.subtitles.languages.clone();
    // the sound's languages a video may have (checked by its header): the ones wanted, and
    // the original always (the last resort); "any": not checked
    let original_code = s.language.as_deref().and_then(episodist::sync::language_code).map(str::to_string);
    let sound: Vec<String> = if config.torrents.prefs.sounds.iter().any(|x| x.eq_ignore_ascii_case("any")) {
        Vec::new()
    } else {
        config
            .torrents
            .prefs
            .sounds
            .iter()
            .filter_map(|x| if x.eq_ignore_ascii_case("original") { original_code.clone() } else { episodist::sync::language_code(x).map(str::to_string) })
            .chain(original_code.clone())
            .collect()
    };
    let mut queue = picks;
    let mut rejected: Vec<String> = Vec::new();
    // what releases with the wrong sound left, set aside (removed once another proves right)
    let mut aside: Vec<PathBuf> = Vec::new();
    while !queue.is_empty() {
        let (r, eps) = queue.remove(0);
        let source = download::Source::of(&r).ok_or_else(|| anyhow::anyhow!("no link for {}", r.title))?;
        let release = episodist::naming::release_part(&r.title, "").to_string();
        let targets: Vec<download::Wanted> = eps
            .iter()
            .filter_map(|&e| {
                let ep = episodes.iter().find(|x| x.season == season && x.number == Some(e))?;
                let title = if episodist::naming::is_placeholder(&ep.name) { "" } else { ep.name.as_str() };
                let vars = episodist::naming::Vars { show: &s.name, year: s.year(), season, episodes: &[e], title, airdate: ep.airdate.as_deref(), release: &release };
                let stem = episodist::naming::render(&config.naming.template, &vars, config.naming.windows_compatible).ok()?;
                Some(download::Wanted { season, episode: e, stem: dir.join(stem) })
            })
            .collect();
        println!("{} → {}", r.title, dir.display());
        let control = download::Control::default();
        let got = download::download(&source, &r.title, &s.name, &targets, &languages, &sound, &|g| {
            if g.metadata {
                eprint!("\rmetadata…            ");
            } else if g.total > 0 {
                eprint!("\r{:5.1} %  {:7.1} / {:.1} MB  {:.1} MB/s  {} seeds, {} peers   ", g.done as f64 * 100.0 / g.total as f64, g.done as f64 / 1e6, g.total as f64 / 1e6, g.rate as f64 / 1e6, g.seeds, g.peers);
            }
        }, &control);
        eprintln!();
        let out = match got {
            Ok(out) => {
                // another release proved right: what the wrong ones left goes
                download::discard(&aside);
                aside.clear();
                out
            }
            // not the sound wanted: the next release for these episodes (chosen again without it)
            Err(e) if e.downcast_ref::<download::NoSound>().is_some() && source_given.is_none() && take.is_none() => {
                println!("  {e:#}: trying another release");
                if let Some(n) = e.downcast_ref::<download::NoSound>() {
                    aside.extend(n.kept.iter().cloned());
                }
                rejected.push(r.title.clone());
                let left: Vec<prowlarr::Release> = found.iter().filter(|x| !rejected.contains(&x.title)).cloned().collect();
                match release::choose(&left, &s.name, s.language.as_deref(), season, &eps, &config.torrents.prefs, None) {
                    release::Choice::Picked { pack: Some(c), .. } => queue.insert(0, (c.release, eps)),
                    release::Choice::Picked { episodes, .. } => {
                        for (e, c) in episodes.into_iter().rev() {
                            queue.insert(0, (c.release, vec![e]));
                        }
                    }
                    release::Choice::Incomplete { .. } => {
                        println!("  no other release for episodes {eps:?}; what came is set aside:");
                        for p in &aside {
                            println!("    {}", p.display());
                        }
                    }
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        for f in out.files {
            println!("  {}", f.display());
        }
    }
    Ok(())
}

fn read_line() -> Result<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question}");
    std::io::stdout().flush()?;
    Ok(matches!(read_line()?.to_lowercase().as_str(), "y" | "yes" | "a" | "ano"))
}

fn ask_show(dir: &Path, hint: &ShowHint, candidates: &[Show]) -> Option<Show> {
    println!("\n{}\n  Which show is \"{}\"?", dir.display(), hint.name);
    for (i, s) in candidates.iter().enumerate() {
        println!("    {}) {}  – tvmaze {}", i + 1, s.label(), s.id);
    }
    print!("  Number (empty = skip): ");
    std::io::stdout().flush().ok()?;
    let n: usize = read_line().ok()?.parse().ok()?;
    candidates.get(n.checked_sub(1)?).cloned()
}
