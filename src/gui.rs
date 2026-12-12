//! Windows GUI (WinUI 3 through windows-reactor): the rename dialog.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use episodist::config::Config;
use episodist::naming::{PRESETS, SubtitleLanguage, Vars, has_language_code, norm, render, validate};
use episodist::parse::{Rules, ShowHint};
use episodist::plan::{Action, Group, GroupPlan, MediaKind, Options, apply, collect, plan_group};
use episodist::tvmaze::{Client, Show};
use windows_reactor::*;

// ------------------------------------------------------------------ language

/// What the extra button of the open dialog picked: the folder shown in it.
#[windows::core::implement(
    windows::Win32::UI::Shell::IFileDialogEvents,
    windows::Win32::UI::Shell::IFileDialogControlEvents
)]
struct WholeFolder {
    picked: Arc<Mutex<Option<PathBuf>>>,
}

const WHOLE_FOLDER_BUTTON: u32 = 1;

impl windows::Win32::UI::Shell::IFileDialogControlEvents_Impl for WholeFolder_Impl {
    fn OnButtonClicked(
        &self,
        pfdc: windows::core::Ref<windows::Win32::UI::Shell::IFileDialogCustomize>,
        dwidctl: u32,
    ) -> windows::core::Result<()> {
        use windows::Win32::UI::Shell::{IFileDialog, SIGDN_FILESYSPATH};
        use windows::core::Interface;
        if dwidctl != WHOLE_FOLDER_BUTTON {
            return Ok(());
        }
        let Some(customize) = pfdc.as_ref() else { return Ok(()) };
        let dialog: IFileDialog = customize.cast()?;
        unsafe {
            let folder = dialog.GetFolder()?;
            let name = folder.GetDisplayName(SIGDN_FILESYSPATH)?;
            *self.picked.lock().unwrap() = Some(PathBuf::from(name.to_string().unwrap_or_default()));
            windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const _));
            // S_FALSE: closed, nothing picked in the list
            dialog.Close(windows::Win32::Foundation::S_FALSE)?;
        }
        Ok(())
    }
    fn OnItemSelected(&self, _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialogCustomize>, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnCheckButtonToggled(
        &self,
        _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialogCustomize>,
        _: u32,
        _: windows::core::BOOL,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnControlActivating(&self, _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialogCustomize>, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
}

impl windows::Win32::UI::Shell::IFileDialogEvents_Impl for WholeFolder_Impl {
    fn OnFileOk(&self, _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialog>) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnFolderChanging(
        &self,
        _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialog>,
        _: windows::core::Ref<windows::Win32::UI::Shell::IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnFolderChange(&self, _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialog>) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSelectionChange(&self, _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialog>) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnShareViolation(
        &self,
        _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialog>,
        _: windows::core::Ref<windows::Win32::UI::Shell::IShellItem>,
    ) -> windows::core::Result<windows::Win32::UI::Shell::FDE_SHAREVIOLATION_RESPONSE> {
        Ok(windows::Win32::UI::Shell::FDESVR_DEFAULT)
    }
    fn OnTypeChange(&self, _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialog>) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnOverwrite(
        &self,
        _: windows::core::Ref<windows::Win32::UI::Shell::IFileDialog>,
        _: windows::core::Ref<windows::Win32::UI::Shell::IShellItem>,
    ) -> windows::core::Result<windows::Win32::UI::Shell::FDE_OVERWRITE_RESPONSE> {
        Ok(windows::Win32::UI::Shell::FDEOR_DEFAULT)
    }
}

/// The system's open dialog: files (several at once), or with its extra button the whole folder
/// it shows; none when cancelled.
fn pick_paths(title: &str) -> Vec<PathBuf> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_ALLOWMULTISELECT, FileOpenDialog, IFileDialogCustomize, IFileDialogEvents, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};
    use windows::core::{HSTRING, Interface, PCWSTR};
    // our window (this thread's visible one), so the dialog sits over it
    unsafe extern "system" fn first_visible(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            unsafe { *(found.0 as *mut HWND) = hwnd };
            return false.into();
        }
        true.into()
    }
    let mut owner = HWND::default();
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(first_visible), LPARAM(&mut owner as *mut HWND as isize));
    }
    let picked = Arc::new(Mutex::new(None));
    let run = || -> windows::core::Result<Vec<PathBuf>> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.SetOkButtonLabel(&HSTRING::from(tr("Přidat soubory", "Add files")))?;
            let video = HSTRING::from(tr("Videa a titulky", "Videos and subtitles"));
            let all = HSTRING::from(tr("Všechny soubory", "All files"));
            let video_spec = HSTRING::from(
                episodist::plan::VIDEO_EXT
                    .iter()
                    .chain(episodist::plan::SUBTITLE_EXT)
                    .map(|e| format!("*.{e}"))
                    .collect::<Vec<_>>()
                    .join(";"),
            );
            let any = HSTRING::from("*.*");
            dialog.SetFileTypes(&[
                COMDLG_FILTERSPEC { pszName: PCWSTR(video.as_ptr()), pszSpec: PCWSTR(video_spec.as_ptr()) },
                COMDLG_FILTERSPEC { pszName: PCWSTR(all.as_ptr()), pszSpec: PCWSTR(any.as_ptr()) },
            ])?;
            // "Add the whole folder": the folder shown, files or not
            let customize: IFileDialogCustomize = dialog.cast()?;
            customize.AddPushButton(WHOLE_FOLDER_BUTTON, &HSTRING::from(tr("Přidat celou složku", "Add the whole folder")))?;
            let events: IFileDialogEvents = WholeFolder { picked: picked.clone() }.into();
            let cookie = dialog.Advise(&events)?;
            let shown = dialog.Show(Some(owner));
            let _ = dialog.Unadvise(cookie);
            if let Some(folder) = picked.lock().unwrap().take() {
                return Ok(vec![folder]);
            }
            // cancelled (or closed by the folder button): nothing from the list
            if shown.is_err() {
                return Ok(Vec::new());
            }
            let items = dialog.GetResults()?;
            let mut out = Vec::new();
            for i in 0..items.GetCount()? {
                let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                out.push(PathBuf::from(name.to_string().unwrap_or_default()));
                CoTaskMemFree(Some(name.0 as *const _));
            }
            Ok(out)
        }
    };
    run().unwrap_or_default()
}

/// What makes folders seasons of one show: the same TVmaze show (or the same name, not found).
fn show_key(plan: &GroupPlan) -> String {
    match &plan.show {
        Some(s) => format!("tvmaze:{}", s.id),
        None => format!("name:{}", norm(&plan.hint.name)),
    }
}

/// The show of a section: name, year and channel, genres, and its folder.
fn show_tip(plan: &GroupPlan) -> String {
    let mut lines = Vec::new();
    if let Some(show) = &plan.show {
        lines.push(show.label());
        if !show.genres.is_empty() {
            lines.push(show.genres.join(", "));
        }
    }
    // the folder, a part of the path a line (a tooltip cuts long lines off)
    let path = plan.dir.display().to_string();
    let mut folder = String::new();
    for part in path.split_inclusive(['\\', '/']) {
        if !folder.is_empty() && folder.rsplit('\n').next().map_or(0, |l| l.chars().count()) + part.chars().count() > 40 {
            folder.push('\n');
        }
        folder.push_str(part);
    }
    lines.push(String::new());
    lines.push(folder);
    lines.join("\n")
}



fn czech() -> bool {
    static CZECH: OnceLock<bool> = OnceLock::new();
    *CZECH.get_or_init(|| {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // LANG_CZECH = 0x05; everything else gets English
        let lang = unsafe { GetUserDefaultUILanguage() } & 0x3ff;
        lang == 0x05
    })
}

/// Czech or English text, by the Windows display language.
fn tr(cs: &'static str, en: &'static str) -> &'static str {
    if czech() { cs } else { en }
}

/// As Windows is set; for testing the look: EPISODIST_THEME=dark|light.
fn theme() -> WindowTheme {
    match std::env::var("EPISODIST_THEME").as_deref() {
        Ok("dark") => WindowTheme::Dark,
        Ok("light") => WindowTheme::Light,
        _ => WindowTheme::System,
    }
}

// ------------------------------------------------------------------ entry point

#[derive(Clone)]
pub struct Input {
    paths: Vec<PathBuf>,
    config_path: PathBuf,
}

impl PartialEq for Input {
    fn eq(&self, other: &Self) -> bool {
        self.paths == other.paths && self.config_path == other.config_path
    }
}

pub fn run(paths: Vec<PathBuf>, config_path: PathBuf) -> anyhow::Result<()> {
    hide_console();
    let policy = WindowPolicy::new().client_size(780.0, 480.0).minimum_client_size(560.0, 380.0);
    App::run_component_with_policy::<RenameWindow>(Input { paths, config_path }, policy)
        .map_err(|e| anyhow::anyhow!("cannot open the window: {e}"))
}

/// Started from Explorer or by a double click, the console window would stay open behind ours.
fn hide_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut pids = [0u32; 4];
    // Only this process on the console = nobody started us from a terminal.
    if unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) } == 1 {
        unsafe { FreeConsole() };
    }
}

// ------------------------------------------------------------------ planning (background)

/// Everything the background planning needs; shared with the UI thread.
struct Engine {
    client: Client,
    rules: Rules,
    groups: Vec<Group>,
}

struct Settings {
    template: String,
    windows_compatible: bool,
    subtitle_language: SubtitleLanguage,
    keep_generic_titles: bool,
    ignore_minor_differences: bool,
    /// Show ids by normalized show name: chosen in this window, then remembered in config.json
    ids: HashMap<String, u64>,
}

struct Ambiguous {
    group: usize,
    hint: ShowHint,
    candidates: Vec<Show>,
}

struct Planned {
    plans: Vec<GroupPlan>,
    ambiguous: Vec<Ambiguous>,
}

/// Plans every group; `progress(done, total, name)` before each one.
fn plan_all(engine: &Engine, s: &Settings, progress: &dyn Fn(usize, usize, &str)) -> Result<Planned, String> {
    let remembered = |name: &str| s.ids.get(&norm(name)).copied();
    let found: Mutex<Vec<(PathBuf, ShowHint, Vec<Show>)>> = Mutex::new(Vec::new());
    let mut choose = |dir: &Path, hint: &ShowHint, candidates: &[Show]| {
        found.lock().unwrap().push((dir.to_path_buf(), hint.clone(), candidates.to_vec()));
        None
    };
    let mut opts = Options {
        rules: &engine.rules,
        template: s.template.clone(),
        windows_compatible: s.windows_compatible,
        subtitle_language: s.subtitle_language,
        allow_placeholder: false,
        keep_generic_titles: s.keep_generic_titles,
        ignore_minor_differences: s.ignore_minor_differences,
        show_name: None,
        show_id: None,
        remembered: &remembered,
        choose: &mut choose,
    };
    let mut plans = Vec::new();
    let total = engine.groups.len();
    for (i, g) in engine.groups.iter().enumerate() {
        progress(i, total, &g.hint.name);
        // A failure (TVmaze down, still too many requests after waiting) stays with its folder;
        // the other shows are planned all the same.
        let plan = plan_group(&engine.client, g, &mut opts).unwrap_or_else(|e| GroupPlan {
            dir: g.dir.clone(),
            hint: g.hint.clone(),
            show: None,
            reason: String::new(),
            chosen_by_user: false,
            items: Vec::new(),
            error: Some(format!("{e:#}")),
        });
        plans.push(plan);
    }
    drop(opts);
    let ambiguous = found
        .into_inner()
        .unwrap()
        .into_iter()
        .filter_map(|(dir, hint, candidates)| {
            let group = engine.groups.iter().position(|g| g.dir == dir)?;
            Some(Ambiguous { group, hint, candidates })
        })
        .collect();
    Ok(Planned { plans, ambiguous })
}

// ------------------------------------------------------------------ the window

/// Values that cross from the background thread to the UI thread.
type Slot<T> = Arc<Mutex<Option<T>>>;

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap().take()
}

enum Msg {
    Planned(Slot<Result<Planned, String>>),
    Check(usize, usize, bool),
    CheckSubtitle(usize, usize, usize, bool),
    /// everything (None) or one show's section
    CheckAll(Option<Vec<usize>>, bool),
    Format(Option<usize>),
    LanguageCode(bool),
    Rename,
    Cancel,
    // "Other show…" / "Change…": a box to pick the show instead of its name; and leaving it
    OtherOpen(usize),
    ChangeCancel,
    // own format
    CustomText(String),
    CustomDone(ContentDialogResult),
    // files or folders dropped on the window
    Dropped(DroppedData),
    // ask TVmaze again
    Refresh,
    // pick folders with the system's dialog
    Browse,
    // give the files of the last renaming their names back
    Undo,
    // planning: folders done, of all, the show now
    Progress(usize, usize, String),
    // show or hide the files of a section that are named right
    Toggle(usize),
    // fold or unfold a show with several seasons
    ToggleShow(String),
    // the mouse over a show's line (its ✎ shows)
    Hover(Option<usize>),
    // the list of shows to pick, above the table: one box each, the candidates shown on
    // entering it, typing searches TVmaze
    PickFocus(usize),
    PickText(usize, String),
    PickSearch(usize, String),
    PickResults(usize, String, Slot<Result<Vec<Show>, String>>),
    PickChosen(usize, String),
}

struct RenameWindow {
    engine: Option<Arc<Engine>>,
    /// The files and folders in the window: from the command line, then dropped on it
    paths: Vec<PathBuf>,
    /// Unchecked by hand before files were dropped, to stay unchecked after the new plan
    unchecked: Vec<PathBuf>,
    /// Files given by name that are no video or subtitles: listed, not renamed
    ignored: Vec<episodist::plan::Ignored>,
    /// Next load asks TVmaze again instead of the answers kept from earlier runs
    refresh: bool,
    /// Sections whose files already named right are shown
    open: HashMap<usize, bool>,
    /// Where the renamings are kept for undo
    history: Option<PathBuf>,
    /// Files in the last renaming (to offer undoing it), 0: nothing to undo
    last_renamed: usize,
    /// "Renamed 124 files." / "124 files have their names back."
    notice: Option<String>,
    /// The box of the list of shows to pick that has the focus, what is typed in it, and what
    /// TVmaze found for that
    pick_focus: Option<usize>,
    pick_text: String,
    pick_found: Vec<Show>,
    /// Waiting a moment after typing before asking TVmaze
    pick_timer: Option<ComponentTimer>,
    /// Planning: folders done, of all, the show now
    progress: Option<(usize, usize, String)>,
    config: Config,
    config_path: PathBuf,
    plans: Vec<GroupPlan>,
    chosen: HashMap<String, Show>,
    template: String,
    formats: Vec<String>,
    remove_language: bool,
    loading: bool,
    error: Option<String>,
    /// The show whose name is replaced by a box to pick another one ("Change…")
    changing: Option<usize>,
    /// The show's line under the mouse
    hovered: Option<usize>,
    /// Shows with several seasons folded by hand
    show_open: HashMap<String, bool>,
    pending: Vec<Ambiguous>,
    custom: Option<String>,
    task: Option<ComponentTask>,
}

impl RenameWindow {
    fn settings(&self) -> Settings {
        let mut ids: HashMap<String, u64> =
            self.config.shows.iter().map(|(k, v)| (k.clone(), v.id)).collect();
        ids.extend(self.chosen.iter().map(|(k, v)| (k.clone(), v.id)));
        Settings {
            template: self.template.clone(),
            windows_compatible: self.config.naming.windows_compatible,
            subtitle_language: if self.remove_language { SubtitleLanguage::Remove } else { SubtitleLanguage::Keep },
            keep_generic_titles: self.config.naming.keep_generic_titles,
            ignore_minor_differences: self.config.naming.ignore_minor_differences,
            ids,
        }
    }

    /// Plan again in the background (TVmaze answers are cached, so this is quick after the first time).
    /// "Loading 37 / 84: Severance" with a bar.
    fn progress_view(&self) -> Vec<View> {
        let (bar, text) = match &self.progress {
            Some((done, total, name)) if *total > 1 => (
                ProgressBar::new().maximum(*total as f64).value(*done as f64),
                format!("{} {} / {total}: {name}", tr("Načítám z TVmaze", "Loading from TVmaze"), done + 1),
            ),
            Some((_, _, name)) => {
                (ProgressBar::new().is_indeterminate(true), format!("{} {name}…", tr("Načítám z TVmaze", "Loading from TVmaze")))
            }
            None => (ProgressBar::new().is_indeterminate(true), tr("Načítám z TVmaze…", "Loading from TVmaze…").to_string()),
        };
        vec![
            bar.into(),
            TextBlock::new()
                .text(text)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .horizontal_alignment(HorizontalAlignment::Center)
                .into(),
        ]
    }

    /// The files unchecked by hand, to keep them so through a new plan.
    fn unchecked_now(&self) -> Vec<PathBuf> {
        self.plans
            .iter()
            .flat_map(|p| &p.items)
            .flat_map(|i| {
                let video = (!i.checked).then(|| i.src.clone());
                let subs = i.companions.iter().filter(|c| !c.checked).map(|c| c.from.clone());
                video.into_iter().chain(subs)
            })
            .collect()
    }

    /// Finds the episodes in `paths` (grouped by folder and show) and plans them.
    fn load(&mut self, context: &ComponentContext<Self>) {
        self.error = None;
        self.open.clear();
        let rules = Rules::new(&self.config.advanced.episode_patterns, &self.config.folders.season_patterns);
        match rules.map_err(|e| e.to_string()).and_then(|r| {
            collect(&self.paths, &r).map(|(g, ignored)| (r, g, ignored)).map_err(|e| format!("{e:#}"))
        }) {
            Ok((_, groups, ignored)) if groups.is_empty() && ignored.is_empty() => {
                self.engine = None;
                self.plans.clear();
                self.error = Some(tr("Nenašel jsem žádné epizody ani titulky.", "No episode or subtitle files found.").into());
            }
            Ok((rules, groups, ignored)) => {
                self.ignored = ignored;
                let client = episodist::tvmaze::new_client(std::mem::take(&mut self.refresh));
                self.engine = Some(Arc::new(Engine { client, rules, groups }));
                self.replan(context);
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn replan(&mut self, context: &ComponentContext<Self>) {
        let Some(engine) = self.engine.clone() else { return };
        let settings = self.settings();
        self.loading = true;
        self.progress = None;
        let report = context.completion();
        self.task = Some(context.spawn_background(move |_| {
            // tell the window how far it is, but not for every folder of a show already fetched
            let last = Mutex::new(String::new());
            let progress = |done: usize, total: usize, name: &str| {
                let mut last = last.lock().unwrap();
                if *last != name || done % 10 == 0 {
                    *last = name.to_string();
                    let _ = report.clone().complete(Msg::Progress(done, total, name.to_string()));
                }
            };
            Msg::Planned(Arc::new(Mutex::new(Some(plan_all(&engine, &settings, &progress)))))
        }));
    }

    fn all_formats(config: &Config) -> Vec<String> {
        let mut v: Vec<String> = PRESETS.iter().map(|(_, t)| t.to_string()).collect();
        for t in &config.naming.custom_templates {
            if !v.contains(t) {
                v.push(t.clone());
            }
        }
        if !v.contains(&config.naming.template) {
            v.push(config.naming.template.clone());
        }
        v
    }

    /// How a format looks on the first episode of the list.
    fn example(&self, template: &str) -> String {
        let (show, year, ep) = self
            .plans
            .iter()
            .find_map(|p| {
                let ep = p
                    .items
                    .iter()
                    .filter(|i| matches!(i.action, Action::Rename(_)))
                    .chain(&p.items)
                    .filter_map(|i| i.episode.clone())
                    // an episode with a title shows the format best
                    .min_by_key(|e| e.title.is_empty())?;
                let show = p.show.as_ref()?;
                Some((show.name.clone(), show.year(), ep))
            })
            .unwrap_or_else(|| {
                let ep = episodist::plan::EpisodeInfo {
                    season: 1,
                    episodes: vec![5],
                    title: "Solitude".into(),
                    airdate: None,
                };
                ("Nocturne".into(), Some(2026), ep)
            });
        let vars = Vars {
            show: &show,
            year,
            season: ep.season,
            episodes: &ep.episodes,
            title: &ep.title,
            airdate: ep.airdate.as_deref(),
        };
        render(template, &vars, self.config.naming.windows_compatible).unwrap_or_else(|e| e)
    }

    fn has_language_codes(&self) -> bool {
        let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let in_groups = self.engine.as_ref().is_some_and(|e| {
            e.groups
                .iter()
                .flat_map(|g| &g.files)
                .any(|(p, k)| *k == MediaKind::Subtitle && has_language_code(&stem(p)))
        });
        let companions = self
            .plans
            .iter()
            .flat_map(|p| &p.items)
            .flat_map(|i| &i.companions)
            .any(|c| has_language_code(&stem(&c.from)));
        in_groups || companions
    }

    /// State of the "all" checkbox: everything, nothing, or some (None) of the rows that rename something.
    /// Checked state of everything (`group` None) or of one show's section.
    /// Checked state of everything (None) or of some folders.
    fn all_checked(&self, groups: Option<&[usize]>) -> Option<bool> {
        let mut states = Vec::new();
        let plans = self.plans.iter().enumerate().filter(|(g, _)| groups.is_none_or(|x| x.contains(g)));
        // "all" leaves out the episodes that have no title yet: those are checked one by one
        for item in plans.flat_map(|(_, p)| &p.items).filter(|i| !i.waiting) {
            if let Action::Rename(dst) = &item.action {
                if *dst != item.src {
                    states.push(item.checked);
                }
                states.extend(item.companions.iter().filter(|c| c.from != c.to).map(|c| c.checked));
            }
        }
        if states.iter().all(|s| *s) && !states.is_empty() {
            Some(true)
        } else if states.iter().all(|s| !*s) {
            Some(false)
        } else {
            None
        }
    }

    fn counts(&self) -> (usize, usize, usize) {
        let items = || self.plans.iter().flat_map(|p| &p.items);
        let renamed = |i: &&episodist::plan::Item| matches!(&i.action, Action::Rename(d) if *d != i.src);
        let rename = items().filter(|i| i.checked && renamed(i)).count()
            + items()
                .filter(|i| matches!(i.action, Action::Rename(_)))
                .flat_map(|i| &i.companions)
                .filter(|c| c.checked && c.from != c.to)
                .count();
        let ok = items().filter(|i| matches!(i.action, Action::Unchanged)).count();
        let skipped = items().filter(|i| matches!(i.action, Action::Skip(_))).count()
            + items().filter(|i| !i.checked && matches!(i.action, Action::Rename(_))).count()
            + self.ignored.len();
        (rename, ok, skipped)
    }

    fn do_rename(&mut self, context: &ComponentContext<Self>) {
        let (done, errors) = apply(&self.plans);
        let count = done.len();
        // Files given by name are known by their new names from now on.
        for (from, to) in &done {
            for p in self.paths.iter_mut().filter(|p| *p == from) {
                *p = to.clone();
            }
        }
        let mut problems: Vec<String> = errors;
        if let Some(h) = &self.history {
            match episodist::history::record(h, done) {
                Ok(()) if count > 0 => self.last_renamed = count,
                Ok(()) => {}
                Err(e) => problems.push(format!("{}: {e:#}", tr("nejde uložit pro vrácení", "cannot keep for undo"))),
            }
        }
        // Remember the format, the checkbox and the shows picked by hand.
        self.config.naming.template = self.template.clone();
        self.config.naming.subtitle_language =
            if self.remove_language { SubtitleLanguage::Remove } else { SubtitleLanguage::Keep };
        for p in &self.plans {
            if let Some(show) = &p.show
                && self.chosen.get(&norm(&p.hint.name)).is_some_and(|s| s.id == show.id)
            {
                self.config.remember_show(&p.hint.name, show.id, &show.label());
            }
        }
        if let Err(e) = self.config.save(&self.config_path) {
            problems.push(format!("config.json: {e:#}"));
        }
        self.notice = Some(format!("{} {count}.", tr("Přejmenováno souborů:", "Files renamed:")));
        // what is left (failed, unchecked) shows in the new plan
        self.load(context);
        if !problems.is_empty() {
            self.error = Some(problems.join("\n"));
        }
    }

    fn do_undo(&mut self, context: &ComponentContext<Self>) {
        let Some(h) = self.history.clone() else { return };
        let batch = episodist::history::last(&h);
        match episodist::history::undo_last(&h) {
            Ok((done, problems)) => {
                if let Some(batch) = batch {
                    for (from, to) in &batch.renames {
                        for p in self.paths.iter_mut().filter(|p| *p == to) {
                            *p = from.clone();
                        }
                    }
                }
                self.last_renamed = episodist::history::last(&h).map_or(0, |b| b.renames.len());
                self.notice = Some(format!("{} {done}.", tr("Vráceno původních názvů:", "Names given back:")));
                self.load(context);
                if !problems.is_empty() {
                    self.error = Some(problems.join("\n"));
                }
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn is_pending(&self, g: usize) -> bool {
        self.pending.iter().any(|a| a.group == g)
    }

    /// Whether a section is open: by hand, or by default when there is something to do in it.
    /// With one show (no sections): whether the files already named right are shown.
    fn is_open(&self, g: usize) -> bool {
        self.open.get(&g).copied().unwrap_or_else(|| {
            let Some(plan) = self.plans.get(g) else { return false };
            self.plans.len() > 1
                && (plan.error.is_some()
                    || plan.items.iter().any(|i| match &i.action {
                        Action::Rename(dst) => *dst != i.src || i.companions.iter().any(|c| c.from != c.to),
                        Action::Skip(_) => true,
                        Action::Unchanged => false,
                    }))
        })
    }

    /// A show with several seasons is open when there is something to do in it (or by hand).
    fn is_show_open(&self, key: &str) -> bool {
        self.show_open.get(key).copied().unwrap_or_else(|| {
            self.plans.iter().enumerate().any(|(g, p)| {
                show_key(p) == key && !self.is_pending(g) && (p.error.is_some() || self.group_counts(g).0 > 0)
            })
        })
    }

    /// Files to rename in one show's section (videos and subtitles), and files already fine.
    fn group_counts(&self, g: usize) -> (usize, usize) {
        let Some(plan) = self.plans.get(g) else { return (0, 0) };
        let mut renames = 0;
        let mut fine = 0;
        for i in &plan.items {
            match &i.action {
                Action::Rename(dst) => {
                    if *dst == i.src { fine += 1 } else { renames += 1 }
                    for c in &i.companions {
                        if c.from == c.to { fine += 1 } else { renames += 1 }
                    }
                }
                Action::Unchanged => fine += 1 + i.companions.len(),
                Action::Skip(_) => {}
            }
        }
        (renames, fine)
    }

    /// A box to pick a show: like a drop-down with the `candidates` (or what TVmaze found for
    /// the name, after "Change…"), and typing in it searches TVmaze.
    fn show_box(&self, g: usize, candidates: &[Show], context: &ViewContext<Self>) -> View {
        let suggestions: Vec<String> = if self.pick_focus != Some(g) {
            Vec::new()
        } else if !self.pick_found.is_empty() {
            self.pick_found.iter().map(|s| s.label()).collect()
        } else {
            candidates.iter().map(|s| s.label()).collect()
        };
        let placeholder = if candidates.is_empty() {
            tr("Napiš název seriálu", "Type the show's name").to_string()
        } else {
            format!("{} ({})", tr("Vyber nebo napiš název", "Pick or type a name"), candidates.len())
        };
        Border::new()
            .on_got_focus(context.callback(move |_| Msg::PickFocus(g)))
            .content(
                AutoSuggestBox::new()
                    .placeholder_text(placeholder)
                    // ⌄ like a drop-down: entering the box shows the choices
                    // a font glyph comes out too big there; a small drawn chevron (10 × 6)
                    .query_icon(Icon::path("M0,0.9 L0.9,0 L5,4.1 L9.1,0 L10,0.9 L5,5.9 Z"))
                    .items_source(suggestions)
                    .is_enabled(!self.loading)
                    .on_text_changed(context.callback(move |t: std::rc::Rc<str>| Msg::PickText(g, t.to_string())))
                    .on_suggestion_chosen(context.callback(move |t: std::rc::Rc<str>| Msg::PickChosen(g, t.to_string()))),
            )
            .into()
    }

    /// The box to pick another show, and a way back ("Change…" / "Other show…").
    fn change_row(&self, g: usize, context: &ViewContext<Self>) -> Grid {
        Grid::new().columns([GridLength::Pixel(340.0), GridLength::Auto, GridLength::STAR]).column_spacing(8.0).children((
            self.show_box(g, &self.pick_found, context),
            Button::new()
                .grid_column(1)
                .style(ButtonStyle::Subtle)
                .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
                .content(FontIcon::new().glyph("\u{E711}").font_size(12.0))
                .on_click(context.callback(|()| Msg::ChangeCancel))
                .tooltip(tr("Nechat seriál", "Keep the show")),
        ))
    }

    fn custom_view(&self, text: &str, context: &ViewContext<Self>) -> ContentDialog {
        let preview = match validate(text) {
            Ok(()) => self.example(text),
            Err(e) => format!("⚠ {e}"),
        };
        let help = tr(
            "Proměnné: {show} {year} {season} {episode} {title} {airdate}\n\
             Čísla s nulami: {episode:2} = 05. Prázdná proměnná vezme s sebou i oddělovač před sebou.",
            "Placeholders: {show} {year} {season} {episode} {title} {airdate}\n\
             Padded numbers: {episode:2} = 05. An empty value takes the separator in front of it along.",
        );
        ContentDialog::new()
            .is_open(true)
            .title(tr("Vlastní formát", "Own format"))
            .content(
                StackPanel::new().spacing(8.0).min_width(440.0).children((
                    TextBox::new().text(text).on_text_changed(context.callback(|t: std::rc::Rc<str>| Msg::CustomText(t.to_string()))),
                    TextBlock::new().text(preview).font_weight(FontWeight::SEMI_BOLD),
                    TextBlock::new().text(help).font_size(12.0).text_wrapping(TextWrapping::Wrap),
                )),
            )
            .primary_button_text(tr("Použít", "Use"))
            .is_primary_button_enabled(validate(text).is_ok())
            .close_button_text(tr("Zrušit", "Cancel"))
            .default_button(ContentDialogButton::Primary)
            .on_closed(context.callback(Msg::CustomDone))
    }
}

fn is_video(p: &Path) -> bool {
    episodist::plan::media_kind(p) == Some(MediaKind::Video)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Component for RenameWindow {
    type Input = Input;
    type Message = Msg;

    fn create(input: &Input, context: &ComponentContext<Self>) -> Self {
        let config = Config::load(&input.config_path).unwrap_or_default();
        let mut me = Self {
            engine: None,
            paths: input.paths.clone(),
            unchecked: Vec::new(),
            ignored: Vec::new(),
            refresh: false,
            open: HashMap::new(),
            progress: None,
            history: episodist::history::default_path(),
            last_renamed: 0,
            notice: None,
            pick_focus: None,
            pick_text: String::new(),
            pick_found: Vec::new(),
            pick_timer: None,
            template: config.naming.template.clone(),
            formats: Self::all_formats(&config),
            remove_language: config.naming.subtitle_language == SubtitleLanguage::Remove,
            config_path: input.config_path.clone(),
            plans: Vec::new(),
            chosen: HashMap::new(),
            loading: false,
            error: None,
            changing: None,
            hovered: None,
            show_open: HashMap::new(),
            pending: Vec::new(),
            custom: None,
            task: None,
            config,
        };
        me.last_renamed = me.history.as_deref().and_then(episodist::history::last).map_or(0, |b| b.renames.len());
        me.load(context);
        me
    }

    fn update(&mut self, message: Msg, context: &ComponentContext<Self>) {
        match message {
            Msg::Planned(slot) => {
                self.loading = false;
                match take(&slot) {
                    Some(Ok(mut planned)) => {
                        // what was unchecked by hand before more files were dropped stays so
                        for item in planned.plans.iter_mut().flat_map(|p| &mut p.items) {
                            if self.unchecked.contains(&item.src) {
                                item.checked = false;
                            }
                            for c in &mut item.companions {
                                if self.unchecked.contains(&c.from) {
                                    c.checked = false;
                                }
                            }
                        }
                        self.unchecked.clear();
                        self.plans = planned.plans;
                        self.pending = planned.ambiguous;
                    }
                    Some(Err(e)) => self.error = Some(e),
                    None => {}
                }
            }
            Msg::Dropped(DroppedData::StorageItems(items)) => {
                let mut added = false;
                for item in items {
                    let path = PathBuf::from(item.path);
                    if !self.paths.contains(&path) {
                        self.paths.push(path);
                        added = true;
                    }
                }
                if added && !self.loading {
                    self.unchecked = self.unchecked_now();
                    self.load(context);
                }
            }
            Msg::Dropped(_) => {}
            Msg::Browse => {
                let picked = pick_paths(tr("Vyber díly nebo složku se seriálem", "Pick episodes or a show's folder"));
                let mut added = false;
                for path in picked {
                    if !self.paths.contains(&path) {
                        self.paths.push(path);
                        added = true;
                    }
                }
                if added && !self.loading {
                    self.unchecked = self.unchecked_now();
                    self.load(context);
                }
            }
            Msg::Undo => self.do_undo(context),
            Msg::Progress(done, total, name) => {
                if self.loading {
                    self.progress = Some((done, total, name));
                }
            }
            Msg::Hover(g) => self.hovered = g,
            Msg::ToggleShow(k) => {
                let open = self.is_show_open(&k);
                self.show_open.insert(k, !open);
            }
            Msg::Toggle(g) => {
                let open = self.is_open(g);
                self.open.insert(g, !open);
            }
            Msg::PickFocus(g) => {
                if self.pick_focus != Some(g) {
                    self.pick_focus = Some(g);
                    // after "Change…" the shows found for its name are kept
                    if self.changing != Some(g) {
                        self.pick_text.clear();
                        self.pick_found.clear();
                    }
                }
            }
            Msg::PickText(g, text) => {
                self.pick_focus = Some(g);
                self.pick_text = text.clone();
                if text.trim().chars().count() >= 2 {
                    // ask when the typing stops
                    self.pick_timer = Some(context.set_local_timeout(Duration::from_millis(400), move || Msg::PickSearch(g, text)));
                } else {
                    self.pick_found.clear();
                }
            }
            Msg::PickSearch(g, text) => {
                if (self.pick_focus == Some(g) || self.changing == Some(g)) && self.pick_text == text
                    && let Some(engine) = self.engine.clone()
                {
                    self.task = Some(context.spawn_background(move |_| {
                        let r = engine.client.search(&text).map_err(|e| format!("{e:#}"));
                        Msg::PickResults(g, text, Arc::new(Mutex::new(Some(r))))
                    }));
                }
            }
            Msg::PickResults(g, text, slot) => {
                if (self.pick_focus == Some(g) || self.changing == Some(g)) && self.pick_text == text
                    && let Some(Ok(shows)) = take(&slot)
                {
                    self.pick_found = shows;
                }
            }
            Msg::PickChosen(g, label) => {
                let pending = self.pending.iter().find(|a| a.group == g);
                let show = self
                    .pick_found
                    .iter()
                    .chain(pending.map(|a| a.candidates.iter()).into_iter().flatten())
                    .find(|s| s.label() == label)
                    .cloned();
                if let (Some(show), Some(engine)) = (show, &self.engine) {
                    let name = engine.groups[g].hint.name.clone();
                    self.chosen.insert(norm(&name), show);
                    self.pick_focus = None;
                    self.pick_found.clear();
                    self.changing = None;
                    self.replan(context);
                }
            }
            Msg::Refresh => {
                if !self.loading {
                    self.unchecked = self.unchecked_now();
                    self.refresh = true;
                    self.load(context);
                }
            }
            Msg::Check(g, i, on) => {
                let Some(plan) = self.plans.get_mut(g) else { return };
                let Some(item) = plan.items.get_mut(i) else { return };
                item.checked = on;
                // A video takes its subtitles along: the ones named like it and the ones of the same episode.
                if is_video(&item.src) {
                    for c in &mut item.companions {
                        c.checked = on;
                    }
                    let episode = item.episode.as_ref().map(|e| (e.season, e.episodes.clone()));
                    for other in &mut plan.items {
                        let same = other.episode.as_ref().map(|e| (e.season, e.episodes.clone())) == episode;
                        if episode.is_some() && same && !is_video(&other.src) {
                            other.checked = on;
                        }
                    }
                }
            }
            Msg::CheckAll(groups, on) => {
                // A click on a partly checked box: WinUI reports "checked" — select everything.
                let plans = self.plans.iter_mut().enumerate().filter(|(g, _)| groups.as_ref().is_none_or(|x| x.contains(g)));
                for item in plans.flat_map(|(_, p)| &mut p.items).filter(|i| !i.waiting) {
                    if matches!(item.action, Action::Rename(_)) {
                        item.checked = on;
                        for c in &mut item.companions {
                            c.checked = on;
                        }
                    }
                }
            }
            Msg::CheckSubtitle(g, i, c, on) => {
                if let Some(c) = self.plans.get_mut(g).and_then(|p| p.items.get_mut(i)).and_then(|it| it.companions.get_mut(c)) {
                    c.checked = on;
                }
            }
            Msg::Format(Some(n)) if n == self.formats.len() => {
                self.custom = Some(self.template.clone());
            }
            Msg::Format(Some(n)) => {
                if let Some(t) = self.formats.get(n)
                    && *t != self.template
                {
                    self.template = t.clone();
                    self.replan(context);
                }
            }
            Msg::Format(None) => {}
            Msg::LanguageCode(on) => {
                if on != self.remove_language {
                    self.remove_language = on;
                    self.replan(context);
                }
            }
            Msg::Rename => self.do_rename(context),
            Msg::Cancel => {
                let _ = context.close_window();
            }
            Msg::OtherOpen(g) => {
                // the box shows what TVmaze finds for the name, to pick another show (the
                // list opens when the box is entered: its choices must arrive then)
                let name = self.plans.get(g).map(|p| p.hint.name.clone()).unwrap_or_default();
                self.changing = Some(g);
                self.pick_focus = None;
                self.pick_found.clear();
                self.pick_text = name.clone();
                self.update(Msg::PickSearch(g, name), context);
            }
            Msg::ChangeCancel => self.changing = None,
            Msg::CustomText(t) => self.custom = Some(t),
            Msg::CustomDone(result) => {
                if let Some(t) = self.custom.take()
                    && result == ContentDialogResult::Primary
                    && validate(&t).is_ok()
                {
                    if !self.config.naming.custom_templates.contains(&t) && !PRESETS.iter().any(|(_, p)| *p == t) {
                        self.config.naming.custom_templates.push(t.clone());
                    }
                    self.formats = Self::all_formats(&self.config);
                    if !self.formats.contains(&t) {
                        self.formats.push(t.clone());
                    }
                    self.template = t;
                    self.replan(context);
                }
            }
        }
    }

    fn view(&self, _input: &Input, context: &mut ViewContext<Self>) -> View {
        // Header: the show and "Other show…"
        // shows, not folders: a show's seasons are counted once
        let mut shows: Vec<String> = self.plans.iter().filter_map(|p| p.show.as_ref().map(|s| s.label())).collect();
        shows.sort();
        shows.dedup();
        let heading = match shows.len() {
            0 if self.loading => tr("Hledám seriál…", "Looking up the show…").to_string(),
            0 => tr("Seriál nenalezen", "Show not found").to_string(),
            1 => shows[0].clone(),
            n => format!("{} {n}", tr("Seriálů:", "Shows:")),
        };
        // With more shows, each section of the table has its own "Change…" instead.
        let single_change = self.plans.len() <= 1 && self.changing == Some(0);
        let mut header_parts: Vec<View> = vec![if single_change {
            self.change_row(0, context).vertical_alignment(VerticalAlignment::Center).into()
        } else {
            TextBlock::new()
                .text(heading)
                .font_size(20.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        }];
        if self.plans.len() <= 1 && !single_change {
            header_parts.push(
                Button::new()
                    .grid_column(1)
                    .content(tr("Jiný seriál…", "Other show…"))
                    .is_enabled(!self.loading && self.engine.is_some())
                    .on_click(context.callback(|()| Msg::OtherOpen(0)))
                    .into(),
            );
        }
        // Undo the last renaming (kept between runs).
        if self.last_renamed > 0 {
            header_parts.push(
                Button::new()
                    .grid_column(2)
                    .content(StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children((
                        FontIcon::new().glyph("\u{E7A7}").font_size(14.0),
                        TextBlock::new().text(tr("Vrátit přejmenování", "Undo renaming")),
                    )))
                    .is_enabled(!self.loading)
                    .on_click(context.callback(|()| Msg::Undo))
                    .tooltip(format!(
                        "{} ({} {})",
                        tr("Vrátit poslední přejmenování", "Undo the last renaming"),
                        self.last_renamed,
                        tr("souborů", "files")
                    )),
            );
        }
        // Ask TVmaze again: answers are kept between runs (an hour to a week).
        header_parts.push(
            Button::new()
                .grid_column(3)
                .content(StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children((
                    FontIcon::new().glyph("\u{E72C}").font_size(14.0),
                    TextBlock::new().text(tr("Načíst znovu", "Reload")),
                )))
                .is_enabled(!self.loading && self.engine.is_some())
                .on_click(context.callback(|()| Msg::Refresh))
                .tooltip(tr(
                    "Znovu načíst seriály a díly z TVmaze (jinak se pamatují hodinu až týden)",
                    "Load the shows and episodes from TVmaze again (otherwise kept for an hour to a week)",
                )),
        );
        // Pick folders with the system's dialog (besides dropping them, or the context menu).
        header_parts.push(
            Button::new()
                .grid_column(4)
                .content(StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children((
                    FontIcon::new().glyph("\u{E838}").font_size(14.0),
                    TextBlock::new().text(tr("Procházet…", "Browse…")),
                )))
                .is_enabled(!self.loading)
                .on_click(context.callback(|()| Msg::Browse))
                .tooltip(tr("Přidat díly nebo celou složku", "Add episodes or a whole folder")),
        );
        let header = Grid::new()
            .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto, GridLength::Auto, GridLength::Auto])
            .column_spacing(8.0)
            .children(header_parts);

        // Format
        let mut format_items: Vec<String> = self.formats.iter().map(|t| self.example(t)).collect();
        format_items.push(tr("Vlastní…", "Own…").to_string());
        let format = ComboBox::new()
            .grid_row(1)
            .header(tr("Formát názvu", "Name format"))
            .items_source(format_items)
            .selected_index(self.formats.iter().position(|t| *t == self.template))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .is_enabled(!self.loading)
            .on_selection_changed(context.callback(Msg::Format));

        // [x] | current name | (i) | new name
        // How wide each name column would like to be (about 7.8 px a character of 14 px text).
        let (mut need_old, mut need_new) = (12usize, 12usize);
        for item in self.plans.iter().flat_map(|p| &p.items) {
            match &item.action {
                Action::Rename(dst) => {
                    need_old = need_old.max(file_name(&item.src).chars().count());
                    need_new = need_new.max(file_name(dst).chars().count());
                }
                Action::Skip(_) => need_old = need_old.max(file_name(&item.src).chars().count()),
                Action::Unchanged => {}
            }
            for c in &item.companions {
                need_old = need_old.max(file_name(&c.from).chars().count());
                need_new = need_new.max(file_name(&c.to).chars().count());
            }
        }
        let (need_old, need_new) = (need_old as f64 * 7.4, need_new as f64 * 7.8);
        // first column: ▾ / ▸ to fold a show's section (none with one show)
        // shows with several seasons: one line for the show, its seasons under it (one more fold)
        let mut per_show: HashMap<String, Vec<usize>> = HashMap::new();
        for (g, p) in self.plans.iter().enumerate() {
            if !self.is_pending(g) {
                per_show.entry(show_key(p)).or_default().push(g);
            }
        }
        let mut shown_key: Option<String> = None;
        let fold_width = if self.plans.len() <= 1 {
            0.0
        } else if per_show.values().any(|v| v.len() > 1) {
            32.0
        } else {
            16.0
        };
        // The two columns share the width equally, but neither takes more than it needs; what one
        // does not need goes to the other. So a short column stays whole and only the long one
        // shortens (ending with "…", the whole name in its tooltip).
        let columns = move || {
            [
                GridLength::Pixel(fold_width),
                GridLength::Pixel(20.0),
                GridLength::STAR.max(need_old),
                GridLength::Pixel(18.0),
                GridLength::STAR.max(need_new),
                // what the names do not need: the lines and tints still go to the right edge
                GridLength::Star(0.001),
            ]
        };
        // One grid for all the rows, so the columns line up in every row; the header is a grid of
        // its own with the same columns, above the scrolling part, so it stays in view.
        let mut cells: Vec<View> = Vec::new();
        let mut row: i32 = -1;
        // the shows' lines: as high as the lines of the list of shows to pick, with or without the box
        let mut section_rows: Vec<i32> = Vec::new();
        // A name; the whole of it in a tooltip, as long ones end with "…".
        // `indent`: the files of a season under its show sit a step further right
        let cell = |text: String, r: i32, column: i32, bold: bool, indent: f64| -> View {
            TextBlock::new()
                .grid_row(r)
                .grid_column(column + 1)
                .margin(Thickness::new(indent, 0.0, 0.0, 0.0))
                .text(text.clone())
                .font_weight(if bold { FontWeight::SEMI_BOLD } else { FontWeight::NORMAL })
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
                .tooltip(text)
        };
        // no new name: a light dash in the middle of the line
        let no_name = |r: i32| -> View {
            TextBlock::new()
                .grid_row(r)
                .grid_column(4)
                .text("–")
                .opacity(0.5)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        };
        // (i) before the new name, its tooltip says why. Blue: just so you know (no title yet,
        // paired by guess). Amber (!): cannot be renamed.
        let icon = |note: String, r: i32, warning: bool| -> View {
            let (glyph, color): (&str, Brush) = if warning {
                ("\u{E7BA}", Color::rgb(0xD2, 0x92, 0x00).into())
            } else {
                ("\u{E946}", ThemeBrush::AccentText.into())
            };
            FontIcon::new()
                .grid_row(r)
                .grid_column(3)
                .glyph(glyph)
                .font_size(16.0)
                .foreground(color)
                .vertical_alignment(VerticalAlignment::Center)
                .tooltip(note)
        };
        let line = |r: i32| -> View {
            Border::new()
                .grid_row(r)
                .grid_column_span(6)
                .margin(Thickness::new(-6.0, 0.0, -6.0, 0.0))
                .border_brush(ThemeBrush::CardStroke)
                .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
                .into()
        };
        // already named right
        let tick = |r: i32| {
            FontIcon::new()
                .grid_row(r)
                .grid_column(1)
                .glyph("\u{E73E}")
                .font_size(14.0)
                .foreground(Color::rgb(0x2E, 0x9E, 0x44))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
        };
        let check = |checked: bool, r: i32, indent: f64, msg: Box<dyn Fn(bool) -> Msg>| -> View {
            CheckBox::new()
                .grid_row(r)
                .grid_column(1)
                .grid_column_span(2)
                .horizontal_alignment(HorizontalAlignment::Left)
                .is_checked(checked)
                .min_width(0.0)
                .width(20.0)
                .min_height(24.0)
                .margin(Thickness::new(indent, 1.0, 0.0, 1.0))
                .vertical_alignment(VerticalAlignment::Center)
                .on_is_checked_changed(context.callback(move |v: Option<bool>| msg(v.unwrap_or(false))))
                .into()
        };
        let header_cell = |text: &'static str, column: i32| -> View {
            TextBlock::new()
                .grid_row(0)
                .grid_column(column + 1)
                .text(text)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        };
        let mut head: Vec<View> = vec![
            CheckBox::new()
                .grid_row(0)
                .grid_column(1)
                .is_checked(self.all_checked(None))
                .width(20.0)
                .min_height(24.0)
                .margin(Thickness::new(0.0, 2.0, 0.0, 2.0))
                .is_enabled(!self.loading && self.counts().0 + self.counts().2 > 0)
                .min_width(0.0)
                .vertical_alignment(VerticalAlignment::Center)
                .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::CheckAll(None, v != Some(false))))
                .into(),
        ];
        head.push(header_cell(tr("Současný název", "Current name"), 1));
        head.push(header_cell(tr("Nový název", "New name"), 3));
        // Set apart from the rows: the window's own (darker) colour and a firmer line under it.
        // the header: no colour, no line; the shows' lines below carry the colour
        let table_header = Border::new()
            .padding(Thickness::new(6.0, 2.0, 6.0, 2.0))
            .content(
                Grid::new()
                    .columns(columns())
                    .column_spacing(8.0)
                    // one show: the empty fold column still has its spacing, take it back
                    .margin(Thickness::new(if fold_width > 0.0 { 0.0 } else { -8.0 }, 0.0, 0.0, 0.0))
                    .children(head),
            );
        let sections = self.plans.len() > 1;
        for g in 0..self.plans.len() {
            let plan = &self.plans[g];
            // the files sit a step right of their show's line (the same under a season)
            let indent = if sections { 16.0 } else { 0.0 };
            // the shows still to be picked are in their own list above the table
            if self.is_pending(g) {
                continue;
            }
            let todo = plan.items.iter().any(|i| match &i.action {
                Action::Rename(dst) => *dst != i.src || i.companions.iter().any(|c| c.from != c.to),
                Action::Skip(_) => true,
                Action::Unchanged => false,
            });
            // the files already named right: at the end of the section, with a tick
            let mut fine: Vec<String> = Vec::new();
            for i in &plan.items {
                match &i.action {
                    Action::Unchanged => fine.push(file_name(&i.src)),
                    Action::Rename(dst) if *dst == i.src => fine.push(file_name(&i.src)),
                    _ => {}
                }
                fine.extend(i.companions.iter().filter(|c| c.from == c.to).map(|c| file_name(&c.from)));
            }
            fine.sort();
            // a section shows its files when there is something to do, or when opened by hand
            let expanded = self.is_open(g);
            if sections {
                // A show with several seasons: one line for the show, its seasons under it.
                let key = show_key(plan);
                let seasons: Vec<usize> = per_show.get(&key).cloned().unwrap_or_default();
                let nested = seasons.len() > 1;
                if nested && shown_key.as_deref() != Some(key.as_str()) {
                    shown_key = Some(key.clone());
                    let first = seasons[0];
                    let show_open = self.is_show_open(&key);
                    let renames: usize = seasons.iter().map(|&s| self.group_counts(s).0).sum();
                    let todo_any = renames > 0;
                    row += 1;
                    section_rows.push(row);
                    cells.push(
                        Border::new()
                            .grid_row(row)
                            .grid_column_span(6)
                            .margin(Thickness::new(-6.0, 0.0, -6.0, 0.0))
                            .background(ThemeBrush::SolidBackground)
                            .into(),
                    );
                    cells.push(line(row));
                    let k = key.clone();
                    cells.push(
                        Button::new()
                            .grid_row(row)
                            .style(ButtonStyle::Subtle)
                            .padding(Thickness::uniform(0.0))
                            .width(16.0)
                            .height(24.0)
                            .horizontal_alignment(HorizontalAlignment::Left)
                            .content(FontIcon::new().glyph(if show_open { "\u{E70D}" } else { "\u{E76C}" }).font_size(10.0))
                            .on_click(context.callback(move |()| Msg::ToggleShow(k.clone())))
                            .tooltip(if show_open { tr("Sbalit", "Fold") } else { tr("Rozbalit", "Unfold") }),
                    );
                    if todo_any {
                        let all = seasons.clone();
                        cells.push(
                            CheckBox::new()
                                .grid_row(row)
                                .grid_column(1)
                                .is_checked(self.all_checked(Some(&seasons)))
                                .width(20.0)
                                .min_width(0.0)
                                .min_height(24.0)
                                .is_enabled(!self.loading)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_is_checked_changed(
                                    context.callback(move |v: Option<bool>| Msg::CheckAll(Some(all.clone()), v != Some(false))),
                                )
                                .into(),
                        );
                    } else {
                        cells.push(tick(row).into());
                    }
                    let name = plan.show.as_ref().map_or_else(|| plan.hint.name.clone(), |s| s.label());

                    if seasons.contains(&self.changing.unwrap_or(usize::MAX)) {
                        cells.push(
                            self.change_row(first, context)
                                .grid_row(row)
                                .grid_column(2)
                                .grid_column_span(3)
                                .vertical_alignment(VerticalAlignment::Center)
                                .into(),
                        );
                    } else {
                        let hovered = self.hovered == Some(first);
                        cells.push(
                            Border::new()
                                .grid_row(row)
                                .grid_column(2)
                                .grid_column_span(3)
                                .background(Color::transparent())
                                .on_pointer_entered(context.callback(move |_| Msg::Hover(Some(first))))
                                .on_pointer_exited(context.callback(move |_| Msg::Hover(None)))
                                .content(
                                    Grid::new()
                                        .columns([GridLength::Auto, GridLength::Auto, GridLength::STAR])
                                        .column_spacing(4.0)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .children((
                                            TextBlock::new()
                                                .text(name)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .text_trimming(TextTrimming::CharacterEllipsis)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .tooltip(show_tip(plan)),
                                            Button::new()
                                                .grid_column(1)
                                                .style(ButtonStyle::Subtle)
                                                .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
                                                .content(FontIcon::new().glyph("\u{E70F}").font_size(12.0))
                                                .opacity(if hovered { 0.7 } else { 0.0 })
                                                .is_enabled(!self.loading)
                                                .on_click(context.callback(move |()| Msg::OtherOpen(first)))
                                                .tooltip(tr("Jiný seriál…", "Other show…")),
                                        )),
                                )
                                .into(),
                        );
                    }
                }
                if nested && !self.is_show_open(&key) {
                    continue;
                }
                row += 1;
                section_rows.push(row);
                // the show's line, set apart a little from its files (a season's line: not)
                if !nested {
                    cells.push(
                        Border::new()
                            .grid_row(row)
                            .grid_column_span(6)
                            .margin(Thickness::new(-6.0, 0.0, -6.0, 0.0))
                            .background(ThemeBrush::SolidBackground)
                            .into(),
                    );
                }
                cells.push(line(row));
                // ▾ / ▸ opens or closes the section, e.g. once looked through
                cells.push(
                    Button::new()
                        .grid_row(row)
                        .style(ButtonStyle::Subtle)
                        .padding(Thickness::uniform(0.0))
                        .width(16.0)
                        .height(24.0)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .margin(Thickness::new(if nested && fold_width > 16.0 { 16.0 } else { 0.0 }, 0.0, 0.0, 0.0))
                        .content(FontIcon::new().glyph(if expanded { "\u{E70D}" } else { "\u{E76C}" }).font_size(10.0))
                        .on_click(context.callback(move |()| Msg::Toggle(g)))
                        .tooltip(if expanded { tr("Sbalit", "Fold") } else { tr("Rozbalit", "Unfold") }),
                );
                if todo {
                    cells.push(
                        CheckBox::new()
                            .grid_row(row)
                            .grid_column(1)
                            .is_checked(self.all_checked(Some(&[g])))
                            .width(20.0)
                            .min_width(0.0)
                            .min_height(24.0)
                            .is_enabled(!self.loading)
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_is_checked_changed(
                                context.callback(move |v: Option<bool>| Msg::CheckAll(Some(vec![g]), v != Some(false))),
                            )
                            .into(),
                    );
                } else if plan.error.is_none() {
                    cells.push(tick(row).into());
                }
                // "Nocturne (2026, Apple TV) · Season 1", the whole folder in the tooltip
                let folder = file_name(&plan.dir);
                let name = plan.show.as_ref().map_or_else(|| plan.hint.name.clone(), |s| s.label());
                let subfolder = (norm(&folder) != norm(&plan.hint.name) && folder != name).then_some(folder.clone());

                cells.push(
                    // ✎ shows when the mouse is over the line (it keeps its place, nothing moves)
                    Border::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .background(Color::transparent())
                        .on_pointer_entered(context.callback(move |_| Msg::Hover(Some(g))))
                        .on_pointer_exited(context.callback(move |_| Msg::Hover(None)))
                        .content(Grid::new()
                        // name, ✎ right after it
                        .columns([GridLength::Auto, GridLength::Auto, GridLength::STAR])
                        .column_spacing(4.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            StackPanel::new()
                                .orientation(Orientation::Horizontal)
                                .spacing(8.0)
                                .children(
                                    std::iter::once(
                                        TextBlock::new()
                                            .text(name)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .text_trimming(TextTrimming::CharacterEllipsis)
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .into(),
                                    )
                                    .chain(subfolder.map(|f| {
                                        TextBlock::new().text(f).opacity(0.7).vertical_alignment(VerticalAlignment::Center).into()
                                    }))
                                    .collect::<Vec<View>>(),
                                )
                                .tooltip(show_tip(plan)),

                            Button::new()
                                .grid_column(1)
                                .style(ButtonStyle::Subtle)
                                .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
                                .content(FontIcon::new().glyph("\u{E70F}").font_size(12.0))
                                .opacity(if self.hovered == Some(g) { 0.7 } else { 0.0 })
                                .is_enabled(!self.loading)
                                .on_click(context.callback(move |()| Msg::OtherOpen(g)))
                                .tooltip(tr("Jiný seriál…", "Other show…")),
                        )))
                        .into(),
                );
                if nested {
                    // a season under its show: just the folder ("Season 2")
                    cells.pop();
                    cells.push(
                        TextBlock::new()
                            .grid_row(row)
                            .grid_column(2)
                            .grid_column_span(3)
                            .text(folder)
                            .vertical_alignment(VerticalAlignment::Center)
                            .tooltip(plan.dir.display().to_string())
                            .into(),
                    );
                } else if self.changing == Some(g) {
                    // "Change…": the box to pick another show in place of the title (and its counts)
                    cells.pop();
                    cells.push(
                        self.change_row(g, context)
                            .grid_row(row)
                            .grid_column(2)
                            .grid_column_span(3)
                            .vertical_alignment(VerticalAlignment::Center)
                            .into(),
                    );
                }
            }
            if sections && !expanded {
                continue;
            }
            if let Some(err) = &plan.error {
                row += 1;
                cells.push(
                    TextBlock::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .text(format!("⚠ {err}"))
                        .foreground(ThemeBrush::SystemCritical)
                        .text_wrapping(TextWrapping::Wrap)
                        .margin(Thickness::new(0.0, 6.0, 0.0, 6.0))
                        .into(),
                );
            }
            // In episode order, not in the order of the (differently named) files; a video first,
            // its subtitles right under it.
            let mut order: Vec<(usize, &episodist::plan::Item)> = plan.items.iter().enumerate().collect();
            order.sort_by_key(|(_, it)| {
                let ep = it.episode.as_ref().map(|e| (e.season, e.episodes.first().copied().unwrap_or(0)));
                (ep.is_none(), ep, !is_video(&it.src), file_name(&it.src))
            });
            // the files already named right: in their place among the others, with a tick
            // (one show: only when opened with the line at the end)
            let show_fine = if sections { true } else { self.open.get(&g).copied().unwrap_or(false) };
            let fine_row = |cells: &mut Vec<View>, row: &mut i32, name: String| {
                *row += 1;
                cells.push(line(*row));
                cells.push(
                    tick(*row)
                        .grid_column_span(2)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .margin(Thickness::new(indent + 4.0, 0.0, 0.0, 0.0))
                        .into(),
                );
                cells.push(
                    TextBlock::new()
                        .grid_row(*row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .margin(Thickness::new(indent, 0.0, 0.0, 0.0))
                        .text(name.clone())
                        .opacity(0.7)
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .vertical_alignment(VerticalAlignment::Center)
                        .tooltip(name)
                        .into(),
                );
            };
            for (i, item) in order {
                let old = file_name(&item.src);
                let (new, note, checkable) = match &item.action {
                    // the video already has its name; only its subtitles may change
                    Action::Rename(dst) if *dst == item.src => (None, None, false),
                    Action::Rename(dst) => (Some(file_name(dst)), item.note.clone(), true),
                    Action::Unchanged => (None, None, false),
                    Action::Skip(why) => (Some("—".to_string()), Some(why.clone()), false),
                };
                match new {
                    Some(new) => {
                        row += 1;
                        cells.push(line(row));
                        if checkable {
                            cells.push(check(item.checked, row, indent, Box::new(move |on| Msg::Check(g, i, on))));
                        }
                        cells.push(cell(old, row, 1, false, indent));
                        if let Some(n) = note {
                            cells.push(icon(n, row, !checkable));
                        }
                        if checkable {
                            cells.push(cell(new, row, 3, true, 0.0));
                        } else {
                            cells.push(no_name(row));
                        }
                    }
                    None if show_fine => fine_row(&mut cells, &mut row, old),
                    None => {}
                }
                for (c, sub) in item.companions.iter().enumerate() {
                    if sub.from == sub.to {
                        if show_fine {
                            fine_row(&mut cells, &mut row, file_name(&sub.from));
                        }
                        continue;
                    }
                    row += 1;
                    cells.push(line(row));
                    cells.push(check(sub.checked, row, indent, Box::new(move |on| Msg::CheckSubtitle(g, i, c, on))));
                    cells.push(cell(file_name(&sub.from), row, 1, false, indent));
                    cells.push(cell(file_name(&sub.to), row, 3, true, 0.0));
                }
            }
            // One show: the files done open with a line at the end.
            if !sections && !fine.is_empty() {
                row += 1;
                cells.push(line(row));
                cells.push(tick(row).into());
                cells.push(
                    HyperlinkButton::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .content(StackPanel::new().orientation(Orientation::Horizontal).spacing(6.0).children((
                            TextBlock::new().text(format!(
                                "{} {}",
                                fine.len(),
                                if show_fine {
                                    tr("už pojmenováno správně (skrýt)", "already named right (hide)")
                                } else {
                                    tr("už pojmenováno správně", "already named right")
                                }
                            )),
                            FontIcon::new().glyph(if show_fine { "\u{E70E}" } else { "\u{E70D}" }).font_size(10.0),
                        )))
                        .on_click(context.callback(move |()| Msg::Toggle(g)))
                        .into(),
                );
            }
        }
        // Files given by name that are no videos or subtitles: shown, so they are not silently gone.
        if !self.ignored.is_empty() {
            if sections {
                row += 1;
                cells.push(line(row));
                cells.push(
                    TextBlock::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .text(tr("Ostatní soubory", "Other files"))
                        .font_weight(FontWeight::SEMI_BOLD)
                        .margin(Thickness::new(0.0, 10.0, 0.0, 4.0))
                        .into(),
                );
            }
            for f in &self.ignored {
                row += 1;
                cells.push(line(row));
                cells.push(cell(file_name(&f.path), row, 1, false, 0.0));
                let why = if f.missing {
                    tr("soubor neexistuje", "the file does not exist")
                } else {
                    tr("není to video ani titulky", "not a video or subtitle file")
                };
                cells.push(icon(why.to_string(), row, true));
                cells.push(no_name(row));
            }
        }
        // Shows that could not be told apart: their own list above the table (they have nothing
        // to show in its columns yet), the candidates right there to pick from. Picked, a show
        // moves down into the table.
        let pick_bar: Option<View> = if self.pending.is_empty() {
            None
        } else {
            let n = self.pending.len();
            let text = if n == 1 {
                tr("Tenhle seriál potřebuje vybrat, o který jde:", "Pick which show this is:").to_string()
            } else {
                // 2 seriály potřebují, 5 seriálů potřebuje
                let word = match n {
                    2..=4 => tr("seriály potřebují vybrat, o který jde:", "shows need the right one picked:"),
                    _ => tr("seriálů potřebuje vybrat, o který jde:", "shows need the right one picked:"),
                };
                format!("{n} {word}")
            };
            let message = Border::new()
                .background(Color::argb(0x26, 0x00, 0x78, 0xD4))
                .border_brush(ThemeBrush::CardStroke)
                .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
                .corner_radius(CornerRadius::new(6.0, 6.0, 0.0, 0.0))
                .padding(Thickness::new(10.0, 8.0, 8.0, 8.0))
                .content(StackPanel::new().orientation(Orientation::Horizontal).spacing(10.0).children((
                    FontIcon::new()
                        .glyph("\u{E946}")
                        .font_size(16.0)
                        .foreground(ThemeBrush::AccentText)
                        .vertical_alignment(VerticalAlignment::Center),
                    TextBlock::new().text(text).vertical_alignment(VerticalAlignment::Center),
                )));
            // one grid for all of them, so the name column is as wide as the longest name
            let mut cells: Vec<View> = Vec::new();
            let mut pending: Vec<&Ambiguous> = self.pending.iter().collect();
            pending.sort_by_key(|a| a.hint.name.to_lowercase());
            let count = pending.len();
            for (r, a) in pending.into_iter().enumerate() {
                let g = a.group;
                let r = r as i32;
                let dir = self.plans.get(g).map(|p| p.dir.display().to_string()).unwrap_or_default();
                if r + 1 < count as i32 {
                    cells.push(
                        Border::new()
                            .grid_row(r)
                            .grid_column_span(3)
                            .margin(Thickness::new(-10.0, 0.0, -6.0, 0.0))
                            .border_brush(ThemeBrush::CardStroke)
                            .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
                            .into(),
                    );
                }
                cells.push(
                    TextBlock::new()
                        .grid_row(r)
                        .text(a.hint.name.clone())
                        .font_weight(FontWeight::SEMI_BOLD)
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .vertical_alignment(VerticalAlignment::Center)
                        .tooltip(dir)
                        .into(),
                );
                cells.push(
                    Border::new()
                        .grid_row(r)
                        .grid_column(1)
                        .margin(Thickness::new(0.0, 2.0, 0.0, 2.0))
                        .content(self.show_box(g, &a.candidates, context))
                        .into(),
                );
            }
            let list = Grid::new()
                .columns([GridLength::Auto.max(320.0), GridLength::Pixel(340.0), GridLength::STAR])
                .rows(vec![GridLength::Auto; count])
                .column_spacing(16.0)
                .margin(Thickness::new(10.0, 0.0, 6.0, 0.0))
                .children(cells);
            Some(
                StackPanel::new()
                    .children((message, ScrollViewer::new().max_height(200.0).content(list)))
                    .into(),
            )
        };
        let table = Grid::new()
            .columns(columns())
            .rows((0..=row).map(|r| GridLength::Auto.min(if section_rows.contains(&r) { 36.0 } else { 26.0 })).collect::<Vec<_>>())
            .column_spacing(8.0)
            // one show: the empty fold column still has its spacing, take it back
            .margin(Thickness::new(if fold_width > 0.0 { 6.0 } else { -2.0 }, 0.0, 6.0, 0.0))
            .children(cells);
        let body: View = if self.loading && self.plans.is_empty() {
            StackPanel::new()
                .grid_row(2)
                .spacing(12.0)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .width(360.0)
                .children(self.progress_view())
                .into()
        } else {
            let card = || {
                Border::new()
                    .background(ThemeBrush::CardBackground)
                    .border_brush(ThemeBrush::CardStroke)
                    .border_thickness(Thickness::uniform(1.0))
                    .corner_radius(CornerRadius::uniform(6.0))
            };
            // the column titles stand on the window itself, above the card with the rows
            let table_card = card().grid_row(2).content(
                ScrollViewer::new().horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled).content(table),
            );
            let mut parts: Vec<View> = Vec::new();
            if let Some(p) = pick_bar {
                parts.push(card().content(p).into());
            }
            parts.push(table_header.grid_row(1).margin(Thickness::new(1.0, 2.0, 1.0, -4.0)).into());
            parts.push(table_card.into());
            Grid::new()
                .grid_row(2)
                .rows([GridLength::Auto, GridLength::Auto, GridLength::STAR])
                .row_spacing(6.0)
                .children(parts)
                .into()
        };

        // Bottom: language codes, summary, buttons
        let (rename, _, _) = self.counts();
        let language = if self.has_language_codes() {
            Some(
                CheckBox::new()
                    .is_checked(self.remove_language)
                    .content(tr("Odstranit jazykový kód z titulků", "Remove the language code from subtitles"))
                    .is_enabled(!self.loading)
                    .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::LanguageCode(v.unwrap_or(false)))),
            )
        } else {
            None
        };
        let mut left_parts: Vec<View> = Vec::new();
        if let Some(l) = language {
            left_parts.push(l.into());
        }
        let left = StackPanel::new().vertical_alignment(VerticalAlignment::Center).children(left_parts);
        let footer = Grid::new()
            .grid_row(4)
            .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto])
            .column_spacing(8.0)
            // Windows order, as in its dialogs: the main action first, Cancel last.
            .children((
                left,
                Button::new()
                    .grid_column(1)
                    .min_width(120.0)
                    .style(ButtonStyle::Accent)
                    .content(if rename > 0 { format!("{} ({rename})", tr("Přejmenovat", "Rename")) } else { tr("Přejmenovat", "Rename").to_string() })
                    .is_enabled(!self.loading && rename > 0)
                    .on_click(context.callback(|()| Msg::Rename)),
                Button::new()
                    .grid_column(2)
                    .min_width(120.0)
                    // nothing done yet: cancel; renamed (or undone): close
                    .content(if self.notice.is_some() { tr("Zavřít", "Close") } else { tr("Zrušit", "Cancel") })
                    .on_click(context.callback(|()| Msg::Cancel)),
            ));

        let error = InfoBar::new()
            .grid_row(3)
            .severity(InfoBarSeverity::Error)
            .title(tr("Chyba", "Error"))
            .message(self.error.clone().unwrap_or_default())
            .is_open(self.error.is_some())
            .is_closable(false);

        let notice = InfoBar::new()
            .severity(InfoBarSeverity::Success)
            .message(self.notice.clone().unwrap_or_default())
            .is_open(self.notice.is_some() && self.error.is_none())
            .is_closable(false);
        let error = StackPanel::new().grid_row(3).children((error, notice));
        let parts: Vec<View> = vec![header.into(), format.into(), body, error.into(), footer.into()];
        let root = Grid::new()
            .rows([GridLength::Auto, GridLength::Auto, GridLength::STAR, GridLength::Auto, GridLength::Auto])
            .row_spacing(8.0)
            .margin(Thickness::new(12.0, 8.0, 12.0, 10.0))
            .children(parts);
        // Files and folders can be dropped anywhere on the window; they join the list.
        let root = Border::new()
            .background(Color::transparent())
            .drop_policy(
                DragDropPolicy::new()
                    .storage_items(DragDropAction::new(DragDropOperation::Link).caption(tr("Přidat", "Add"))),
            )
            .on_drop(context.callback(Msg::Dropped))
            .content(root);
        let root: View = if let Some(t) = &self.custom {
            root.content_dialog(self.custom_view(t, context))
        } else {
            root.into()
        };
        // Mica: the window takes a tint of the desktop, like Notepad or Settings.
        context.window_visuals(WindowVisuals::new().backdrop(SystemBackdrop::Mica).theme(theme()));
        context.window_frame("Episodist", root)
    }
}
