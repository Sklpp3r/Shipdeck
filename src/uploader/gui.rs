//! Connects the uploader screens to the shared job code.

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use super::config::{Config, Depot, Game};
use super::steamcmd::{self, Event, Level, Outcome, Prompt, Session};
use super::{desktop, job, update, vdf};
use crate::{AppWindow, DepotItem, GameItem, LogLine, Up, app, shell, t};

const MAX_LINES: usize = 5000;

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Test,
    Upload,
    Install,
}

struct Running {
    task: Task,
    app_id: String,
    events: mpsc::Receiver<Event>,
    /// Absent while SteamCMD is still being downloaded.
    session: Option<Session>,
    starting: Option<mpsc::Receiver<anyhow::Result<Session>>>,
    cancelled: bool,
    _lock: job::Lock,
}

struct State {
    ui: Weak<AppWindow>,
    config: Config,
    can_save: bool,
    dirty: bool,
    current: Option<usize>,
    running: Option<Running>,
    log: Rc<VecModel<LogLine>>,
    depots: Rc<VecModel<DepotItem>>,
    games: Rc<VecModel<GameItem>>,
    release: Option<update::Release>,
    page: Option<String>,
}

pub struct Uploader {
    state: Rc<RefCell<State>>,
    _timers: [Timer; 3],
}

fn level(level: Level) -> i32 {
    match level {
        Level::Plain => 0,
        Level::Info => 1,
        Level::Good => 2,
        Level::Warn => 3,
        Level::Bad => 4,
    }
}

impl State {
    fn ui(&self) -> AppWindow {
        self.ui.unwrap()
    }

    fn status(&self, kind: Level, text: impl Into<SharedString>) {
        let ui = self.ui();
        let up = ui.global::<Up>();
        up.set_status(text.into());
        up.set_status_level(level(kind));
    }

    fn write(&self, kind: Level, text: &str) {
        if self.log.row_count() >= MAX_LINES {
            self.log.remove(0);
        }
        self.log.push(LogLine { text: text.into(), level: level(kind) });
        #[cfg(debug_assertions)]
        if std::env::var_os("SHIPDECK_PRINT_LOG").is_some() {
            println!("{text}");
        }
    }

    fn bump_log(&self) {
        let ui = self.ui();
        let up = ui.global::<Up>();
        up.set_log_bump(up.get_log_bump().wrapping_add(1));
    }

    fn game(&mut self) -> Option<&mut Game> {
        self.current.and_then(|i| self.config.games.get_mut(i))
    }

    fn show_problems(&self, problems: Vec<String>) {
        let rows: Vec<SharedString> = problems.into_iter().map(Into::into).collect();
        self.ui().global::<Up>().set_problems(ModelRc::new(VecModel::from(rows)));
    }

    fn show_games(&self) {
        let rows: Vec<GameItem> =
            self.config.games.iter().map(|g| GameItem { name: g.title().into(), app_id: g.app_id.trim().into() }).collect();
        self.games.set_vec(rows);
    }

    fn show_current(&mut self) {
        let ui = self.ui();
        let up = ui.global::<Up>();
        up.set_current(self.current.map_or(-1, |i| i as i32));
        self.show_problems(Vec::new());
        let game = self.game().cloned().unwrap_or_default();
        up.set_name(game.name.into());
        up.set_app_id(game.app_id.into());
        up.set_note(game.description.into());
        up.set_branch(game.branch.into());
        self.show_depots();
    }

    fn show_depots(&mut self) {
        let rows: Vec<DepotItem> = self
            .game()
            .map(|g| {
                let item = |d: &Depot| DepotItem {
                    name: d.name.as_str().into(),
                    id: d.id.as_str().into(),
                    path: d.path.as_str().into(),
                    exclusions: d.exclusions.as_str().into(),
                };
                g.depots.iter().map(item).collect()
            })
            .unwrap_or_default();
        self.depots.set_vec(rows);
    }

    fn show_settings(&self) {
        let ui = self.ui();
        let up = ui.global::<Up>();
        let exe = job::steamcmd_exe(&self.config);
        up.set_username(self.config.username.as_str().into());
        up.set_check_updates(!self.config.skip_update_check);
        up.set_steamcmd_ready(exe.is_file());
        up.set_steamcmd_own(self.config.steamcmd.is_some());
        up.set_steamcmd_path(exe.display().to_string().into());
        up.set_missing_libraries(steamcmd::missing_libraries().unwrap_or_default().into());
        up.set_menu_supported(desktop::supported());
        up.set_menu_installed(desktop::installed());
        up.set_version(app::VERSION.into());
    }

    fn save(&mut self) {
        if std::mem::take(&mut self.dirty)
            && self.can_save
            && let Err(e) = self.config.save(&job::config_path())
        {
            self.status(Level::Bad, format!("{e:#}"));
        }
    }

    fn begin(&mut self, task: Task) {
        if self.running.is_some() {
            return;
        }
        let ui = self.ui();
        let up = ui.global::<Up>();
        self.show_problems(Vec::new());
        up.set_has_build_page(false);
        let game = if task == Task::Install { None } else { self.game().cloned() };
        if let Some(game) = &game {
            let problems = job::preflight(&self.config, game);
            if !problems.is_empty() {
                self.show_problems(problems);
                return;
            }
        } else if let Some(problem) = steamcmd::missing_libraries() {
            self.show_problems(vec![problem]);
            return;
        }
        let lock = match job::lock() {
            Ok(Some(lock)) => lock,
            Ok(None) => return self.status(Level::Bad, t!("SteamCMD is already running in another window.")),
            Err(e) => return self.status(Level::Bad, format!("{e:#}")),
        };
        self.log.clear();
        let (tx, events) = mpsc::channel();
        let mut running = Running {
            task,
            app_id: game.as_ref().map(|g| g.app_id.trim().to_string()).unwrap_or_default(),
            events,
            session: None,
            starting: None,
            cancelled: false,
            _lock: lock,
        };
        match &game {
            Some(game) => {
                let started = job::prepare(&self.config, game, task == Task::Test)
                    .and_then(|args| steamcmd::start(&job::steamcmd_exe(&self.config), &args, true, tx));
                match started {
                    Ok(session) => running.session = Some(session),
                    Err(e) => return self.status(Level::Bad, format!("{e:#}")),
                }
            }
            None => {
                let own = self.config.steamcmd.clone();
                let (done, starting) = mpsc::channel();
                std::thread::spawn(move || {
                    let session = match own {
                        Some(exe) => steamcmd::start(&exe, &["+quit".into()], false, tx),
                        None => steamcmd::install(job::managed_dir(), tx),
                    };
                    let _ = done.send(session);
                });
                running.starting = Some(starting);
            }
        }
        up.set_busy(true);
        up.set_log_open(true);
        self.status(
            Level::Plain,
            match task {
                Task::Test => t!("Testing the build..."),
                Task::Upload => t!("Uploading the build..."),
                Task::Install => t!("Preparing SteamCMD..."),
            },
        );
        self.running = Some(running);
    }

    fn poll(&mut self) {
        let Some(running) = &mut self.running else { return };
        if let Some(starting) = &running.starting
            && let Ok(started) = starting.try_recv()
        {
            running.starting = None;
            match started {
                Ok(session) => {
                    if running.cancelled {
                        session.cancel();
                    }
                    running.session = Some(session);
                }
                Err(e) => {
                    let text = format!("{e:#}");
                    self.write(Level::Bad, &text);
                    return self.finish(Outcome::Failed(text));
                }
            }
        }
        let Some(running) = &self.running else { return };
        let events: Vec<Event> = running.events.try_iter().take(400).collect();
        if events.is_empty() {
            return;
        }
        let ui = self.ui();
        let up = ui.global::<Up>();
        let mut outcome = None;
        for event in events {
            match event {
                Event::Line(kind, text) => self.write(kind, &text),
                Event::Ask(prompt) => {
                    up.set_answer(SharedString::new());
                    up.set_prompt(match prompt {
                        Prompt::Password => 1,
                        Prompt::EmailCode => 2,
                        Prompt::AppCode => 3,
                    });
                }
                Event::ConfirmOnPhone => self.status(Level::Warn, t!("Confirm the sign-in in the Steam app on your phone.")),
                Event::Finished(end) => outcome = Some(end),
            }
        }
        self.bump_log();
        if let Some(outcome) = outcome {
            self.finish(outcome);
        }
    }

    fn finish(&mut self, outcome: Outcome) {
        let Some(running) = self.running.take() else { return };
        let ui = self.ui();
        let up = ui.global::<Up>();
        up.set_busy(false);
        up.set_prompt(0);
        up.set_answer(SharedString::new());
        self.show_settings();
        let (kind, text) = match outcome {
            Outcome::Uploaded { build_id } if running.task == Task::Upload => {
                self.page = Some(job::builds_page(&running.app_id));
                up.set_has_build_page(true);
                (Level::Good, t!("Uploaded build {}.", build_id))
            }
            Outcome::Uploaded { .. } | Outcome::Previewed if running.task == Task::Test => {
                (Level::Good, t!("The test passed. Nothing was uploaded."))
            }
            Outcome::Uploaded { .. } | Outcome::Previewed => {
                (Level::Warn, t!("SteamCMD finished without a build number. Check the builds page."))
            }
            Outcome::Done => (Level::Good, t!("SteamCMD is ready.")),
            Outcome::Failed(reason) => (Level::Bad, reason),
            Outcome::Cancelled => (Level::Plain, t!("Cancelled.")),
        };
        self.write(kind, &text);
        self.status(kind, text);
        self.bump_log();
    }
}

impl Uploader {
    pub fn new(ui: &AppWindow) -> Self {
        let loaded = Config::load(&job::config_path());
        let can_save = loaded.is_ok();
        let up = ui.global::<Up>();
        if let Err(e) = &loaded {
            up.set_config_error(
                t!(
                    "Your saved games could not be read, so nothing will be saved until the file is fixed or deleted: {}",
                    format!("{e:#}")
                )
                .into(),
            );
        }
        let config = loaded.unwrap_or_default();
        let state = Rc::new(RefCell::new(State {
            ui: ui.as_weak(),
            current: (!config.games.is_empty()).then_some(0),
            config,
            can_save,
            dirty: false,
            running: None,
            log: Rc::default(),
            depots: Rc::default(),
            games: Rc::default(),
            release: None,
            page: None,
        }));
        {
            let mut s = state.borrow_mut();
            up.set_log(s.log.clone().into());
            up.set_depots(s.depots.clone().into());
            up.set_games(s.games.clone().into());
            s.show_games();
            s.show_current();
            s.show_settings();
        }
        connect(ui, &state);

        let poll = Timer::default();
        poll.start(TimerMode::Repeated, Duration::from_millis(60), {
            let state = state.clone();
            move || state.borrow_mut().poll()
        });
        let save = Timer::default();
        save.start(TimerMode::Repeated, Duration::from_secs(1), {
            let state = state.clone();
            move || state.borrow_mut().save()
        });
        let look = {
            let state = state.clone();
            move || {
                let s = state.borrow();
                let skip = s.config.skip_update_check || s.release.is_some();
                drop(s);
                if !skip {
                    check_for_update(&state, false);
                }
            }
        };
        look();
        // The app often stays open for days.
        let updates = Timer::default();
        updates.start(TimerMode::Repeated, Duration::from_secs(6 * 3600), look);
        std::thread::spawn(|| {
            update::clean_up();
            desktop::refresh();
        });
        Uploader { state, _timers: [poll, save, updates] }
    }

    /// Rebuild translated text after the language changed.
    pub fn relabel(&self) {
        let s = self.state.borrow();
        s.show_games();
        s.show_settings();
    }

    /// Save, and stop SteamCMD if it is still running.
    pub fn close(&self) {
        let mut s = self.state.borrow_mut();
        s.save();
        if let Some(running) = s.running.take()
            && let Some(session) = running.session
        {
            session.cancel();
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

fn connect(ui: &AppWindow, state: &Rc<RefCell<State>>) {
    let up = ui.global::<Up>();

    macro_rules! on {
        ($method:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {
            up.$method({
                let state = state.clone();
                move |$($arg),*| {
                    #[allow(unused_mut)]
                    let mut $s = state.borrow_mut();
                    $body;
                }
            });
        };
    }

    on!(on_select, |s, i| {
        s.current = Some(i as usize);
        s.show_current()
    });
    on!(on_add_game, |s| {
        s.config.games.push(Game { depots: vec![Depot::default()], ..Default::default() });
        s.current = Some(s.config.games.len() - 1);
        s.dirty = true;
        s.show_games();
        s.show_current()
    });
    on!(on_delete_game, |s| {
        if let Some(i) = s.current.filter(|i| *i < s.config.games.len()) {
            s.config.games.remove(i);
            s.current = i.checked_sub(1).or((!s.config.games.is_empty()).then_some(0));
            s.dirty = true;
            s.show_games();
            s.show_current();
        }
    });
    on!(on_edited, |s| {
        let ui = s.ui();
        let up = ui.global::<Up>();
        s.config.username = up.get_username().into();
        s.config.skip_update_check = !up.get_check_updates();
        let (name, app_id, note, branch) = (up.get_name(), up.get_app_id(), up.get_note(), up.get_branch());
        if let Some(game) = s.game() {
            game.name = name.into();
            game.app_id = app_id.into();
            game.description = note.into();
            game.branch = branch.into();
            let row = GameItem { name: game.title().into(), app_id: game.app_id.trim().into() };
            if let Some(i) = s.current.filter(|i| *i < s.games.row_count()) {
                s.games.set_row_data(i, row);
            }
        }
        s.dirty = true
    });
    on!(on_add_depot, |s| {
        if let Some(game) = s.game() {
            game.depots.push(Depot::default());
        }
        s.dirty = true;
        s.show_depots()
    });
    on!(on_remove_depot, |s, i| {
        if let Some(game) = s.game()
            && (i as usize) < game.depots.len()
        {
            game.depots.remove(i as usize);
        }
        s.dirty = true;
        s.show_depots()
    });
    on!(on_depot_edited, |s, i, field, text| {
        if let Some(depot) = s.game().and_then(|g| g.depots.get_mut(i as usize)) {
            let slot = match field.as_str() {
                "name" => &mut depot.name,
                "id" => &mut depot.id,
                "path" => &mut depot.path,
                _ => &mut depot.exclusions,
            };
            *slot = text.into();
            s.dirty = true;
        }
    });
    on!(on_install, |s| s.begin(Task::Install));
    on!(on_test, |s| s.begin(Task::Test));
    on!(on_upload, |s| s.begin(Task::Upload));
    on!(on_use_managed, |s| {
        s.config.steamcmd = None;
        s.dirty = true;
        s.show_settings()
    });
    on!(on_remove_steamcmd, |s| {
        match steamcmd::remove(&job::managed_dir()) {
            Ok(()) => s.status(Level::Plain, t!("SteamCMD was removed.")),
            Err(e) => s.status(Level::Bad, format!("{e:#}")),
        }
        s.show_settings()
    });
    on!(on_toggle_menu, |s| {
        if desktop::installed() {
            desktop::remove();
        } else if let Err(e) = desktop::add() {
            s.status(Level::Bad, format!("{e:#}"));
        }
        s.show_settings()
    });
    on!(on_cancel, |s| {
        if let Some(running) = &mut s.running {
            running.cancelled = true;
            if let Some(session) = &running.session {
                session.cancel();
            }
        }
        s.status(Level::Plain, t!("Stopping..."))
    });
    on!(on_send_answer, |s, text| {
        if text.is_empty() {
            return;
        }
        if let Some(session) = s.running.as_ref().and_then(|r| r.session.as_ref()) {
            session.answer(&text);
        }
        let ui = s.ui();
        let up = ui.global::<Up>();
        up.set_prompt(0);
        up.set_answer(SharedString::new());
        s.status(Level::Plain, t!("Signing in..."))
    });
    on!(on_fill_log_text, |s| {
        let text: String = s.log.iter().map(|line| format!("{}\n", line.text)).collect();
        s.ui().global::<Up>().set_log_text(text.into())
    });
    on!(on_open_build_page, |s| if let Some(page) = &s.page {
        let _ = open::that_detached(page);
    });

    up.on_check_now({
        let state = state.clone();
        move || check_for_update(&state, true)
    });
    up.on_get_update({
        let state = state.clone();
        move || get_update(&state)
    });
    up.on_pick_folder({
        let state = state.clone();
        move |i| {
            let dialog = shell::dialog(&state.borrow().ui());
            let state = state.clone();
            shell::spawn(async move {
                let Some(folder) = dialog.pick_folder().await else { return };
                let mut s = state.borrow_mut();
                if let Some(depot) = s.game().and_then(|g| g.depots.get_mut(i as usize)) {
                    depot.path = folder.path().display().to_string();
                    s.dirty = true;
                    s.show_depots();
                }
            });
        }
    });
    up.on_choose_steamcmd({
        let state = state.clone();
        move || {
            let dialog = shell::dialog(&state.borrow().ui()).set_title(t!("Choose {}", steamcmd::EXE_NAME));
            let state = state.clone();
            shell::spawn(async move {
                let Some(file) = dialog.pick_file().await else { return };
                let mut s = state.borrow_mut();
                let name = file.file_name().to_lowercase();
                if name != steamcmd::EXE_NAME {
                    return s.status(Level::Bad, t!("Choose the file named {}.", steamcmd::EXE_NAME));
                }
                s.config.steamcmd = Some(PathBuf::from(file.path()));
                s.dirty = true;
                s.show_settings();
            });
        }
    });
    up.on_import_script({
        let state = state.clone();
        move || {
            let dialog =
                shell::dialog(&state.borrow().ui()).add_filter("VDF", &["vdf"]).set_title(t!("Choose your app build script"));
            let state = state.clone();
            shell::spawn(async move {
                let Some(file) = dialog.pick_file().await else { return };
                import(&mut state.borrow_mut(), file.path());
            });
        }
    });
}

fn import(s: &mut State, path: &std::path::Path) {
    match vdf::import(path) {
        Ok(imported) => {
            let clean = imported.notes.is_empty();
            for note in &imported.notes {
                s.write(Level::Warn, note);
            }
            s.bump_log();
            s.config.games.push(imported.game);
            s.current = Some(s.config.games.len() - 1);
            s.dirty = true;
            s.show_games();
            s.show_current();
            if clean {
                s.status(Level::Good, t!("Imported. Give the game a name and check the folders."));
            } else {
                s.ui().global::<Up>().set_log_open(true);
                s.status(Level::Warn, t!("Imported, but some settings could not be carried over. See the log."));
            }
        }
        Err(e) => s.status(Level::Bad, format!("{e:#}")),
    }
}

fn check_for_update(state: &Rc<RefCell<State>>, asked: bool) {
    let ui = state.borrow().ui();
    if asked {
        ui.global::<Up>().set_update_text(t!("Checking...").into());
    }
    let state = state.clone();
    shell::background(update::check, move |found| {
        let mut s = state.borrow_mut();
        let ui = s.ui();
        let up = ui.global::<Up>();
        match found {
            Ok(Some(release)) => {
                up.set_update_text(t!("Version {} is available.", release.version).into());
                up.set_update_version(release.version.as_str().into());
                up.set_update_ready(true);
                s.release = Some(release);
            }
            Ok(None) if asked => up.set_update_text(t!("You have the newest version.").into()),
            Err(e) if asked => up.set_update_text(format!("{e:#}").into()),
            _ => {}
        }
    });
}

fn get_update(state: &Rc<RefCell<State>>) {
    let s = state.borrow();
    let Some(release) = s.release.clone() else { return };
    let ui = s.ui();
    let up = ui.global::<Up>();
    if update::replaceable().is_none() {
        let _ = open::that_detached(&release.page);
        return;
    }
    if s.running.is_some() {
        return shell::toast(&ui, t!("Wait for SteamCMD to finish first."), true);
    }
    up.set_update_ready(false);
    up.set_update_busy(true);
    up.set_update_text(t!("Downloading...").into());
    drop(s);
    let state = state.clone();
    shell::background(
        move || update::install(&release),
        move |done| match done {
            Ok(program) => shell::restart(program),
            Err(e) => {
                let ui = state.borrow().ui();
                let up = ui.global::<Up>();
                up.set_update_busy(false);
                up.set_update_ready(true);
                up.set_update_text(t!("The update could not be installed.").into());
                shell::toast(&ui, format!("{} {e:#}", t!("The update could not be installed.")), true);
            }
        },
    );
}
