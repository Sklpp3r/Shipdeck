//! The window around both modes: title bar, mode switch, language, file dialogs, background work.

use serde::{Deserialize, Serialize};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Timer};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::studio::gui::Studio;
use crate::uploader::gui::Uploader;
use crate::{AppWindow, Shell, Theme, app, i18n};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    mode: i32,
    turkish: Option<bool>,
}

fn settings_path() -> PathBuf {
    app::config_dir().join("app.json")
}

fn load_settings() -> Settings {
    std::fs::read(settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_settings(ui: &AppWindow) {
    let settings = Settings { mode: ui.global::<Shell>().get_mode(), turkish: Some(i18n::is_turkish()) };
    if let Ok(bytes) = serde_json::to_vec_pretty(&settings) {
        let _ = app::write_atomic(&settings_path(), &bytes);
    }
}

fn apply_language(turkish: bool) {
    i18n::set_turkish(turkish);
    let _ = slint::select_bundled_translation(if turkish { "tr" } else { "" });
}

pub fn dialog(ui: &AppWindow) -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new().set_parent(&ui.window().window_handle())
}

/// Run a future on the interface thread.
pub fn spawn(future: impl Future<Output = ()> + 'static) {
    let _ = slint::spawn_local(future);
}

type Finish = Box<dyn FnOnce(Box<dyn std::any::Any>)>;

thread_local! {
    static WAITING: RefCell<HashMap<u64, Finish>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

type Job = Box<dyn FnOnce() + Send>;

/// A few shared threads for the many small picture downloads.
fn pool() -> &'static Mutex<Sender<Job>> {
    static POOL: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..8 {
            let rx = rx.clone();
            std::thread::spawn(move || {
                loop {
                    let job = rx.lock().unwrap().recv();
                    let Ok(job) = job else { break };
                    job();
                }
            });
        }
        Mutex::new(tx)
    })
}

fn job<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, finish: impl FnOnce(T) + 'static) -> Job {
    let ticket = NEXT.replace(NEXT.get() + 1);
    WAITING.with_borrow_mut(|w| {
        w.insert(
            ticket,
            Box::new(move |value| {
                if let Ok(value) = value.downcast::<T>() {
                    finish(*value)
                }
            }),
        );
    });
    Box::new(move || {
        // A picture that breaks a decoder must not take the thread with it.
        let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok();
        let _ = slint::invoke_from_event_loop(move || {
            let finish = WAITING.with_borrow_mut(|w| w.remove(&ticket));
            if let (Some(finish), Some(value)) = (finish, value) {
                finish(Box::new(value));
            }
        });
    })
}

/// Do `work` on its own thread, then hand the result to `finish` on the interface thread.
pub fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, finish: impl FnOnce(T) + 'static) {
    std::thread::spawn(job(work, finish));
}

/// Like `background`, but shares a small pool with other small jobs.
pub fn queued<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, finish: impl FnOnce(T) + 'static) {
    let _ = pool().lock().unwrap().send(job(work, finish));
}

#[cfg(debug_assertions)]
pub fn idle() -> bool {
    WAITING.with_borrow(|w| w.is_empty())
}

thread_local!(static RESTART: RefCell<Option<PathBuf>> = const { RefCell::new(None) });

/// Close the app, save everything and then start `program`.
pub fn restart(program: PathBuf) {
    RESTART.set(Some(program));
    let _ = slint::quit_event_loop();
}

/// Show a short message at the bottom of the window.
pub fn toast(ui: &AppWindow, text: impl Into<slint::SharedString>, bad: bool) {
    thread_local!(static HIDE: Timer = Timer::default());
    let shell = ui.global::<Shell>();
    shell.set_toast(text.into());
    shell.set_toast_bad(bad);
    let weak = ui.as_weak();
    HIDE.with(|timer| {
        timer.start(slint::TimerMode::SingleShot, Duration::from_secs(if bad { 8 } else { 4 }), move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<Shell>().set_toast("".into());
            }
        })
    });
}

pub fn run(open_file: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    let settings = load_settings();
    let ui = AppWindow::new()?;
    // Matches the running window to its menu entry on Linux.
    let _ = slint::set_xdg_app_id(app::ID);
    apply_language(settings.turkish.unwrap_or_else(i18n::system_is_turkish));

    let shell = ui.global::<Shell>();
    let mode = if open_file.is_some() { 0 } else { settings.mode.clamp(0, 1) };
    shell.set_mode(mode);
    shell.set_turkish(i18n::is_turkish());
    ui.global::<Theme>().set_uploader(mode == 1);

    let uploader = Rc::new(Uploader::new(&ui));
    let studio = Studio::new(&ui);

    shell.on_set_mode({
        let ui = ui.as_weak();
        move |mode| {
            let ui = ui.unwrap();
            ui.global::<Shell>().set_mode(mode);
            ui.global::<Theme>().set_uploader(mode == 1);
            save_settings(&ui);
        }
    });
    shell.on_set_turkish({
        let (ui, uploader, studio) = (ui.as_weak(), uploader.clone(), studio.clone());
        move |on| {
            let ui = ui.unwrap();
            apply_language(on);
            ui.global::<Shell>().set_turkish(on);
            uploader.relabel();
            studio.relabel();
            save_settings(&ui);
        }
    });
    shell.on_drag_window({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            ui.window().with_winit_window(|w| w.drag_window().ok());
            // The system swallows the release while dragging; without it the next click is lost.
            Timer::single_shot(Duration::from_millis(1), move || {
                let position = slint::LogicalPosition::new(0.0, 0.0);
                let button = slint::platform::PointerEventButton::Left;
                ui.window().dispatch_event(slint::platform::WindowEvent::PointerReleased { position, button });
            });
        }
    });
    shell.on_minimize({
        let ui = ui.as_weak();
        move || ui.unwrap().window().set_minimized(true)
    });
    shell.on_toggle_maximize({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            ui.window().set_maximized(!ui.window().is_maximized());
        }
    });
    shell.on_close(|| {
        let _ = slint::quit_event_loop();
    });

    ui.window().on_winit_window_event({
        let (ui, studio) = (ui.as_weak(), studio.clone());
        let dropped: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
        move |_, event| {
            use winit::event::WindowEvent;
            let Some(ui) = ui.upgrade() else { return EventResult::Propagate };
            let shell = ui.global::<Shell>();
            match event {
                WindowEvent::Resized(_) => shell.set_maximized(ui.window().is_maximized()),
                WindowEvent::HoveredFile(_) => shell.set_dropping(shell.get_mode() == 0),
                WindowEvent::HoveredFileCancelled => shell.set_dropping(false),
                WindowEvent::DroppedFile(path) => {
                    shell.set_dropping(false);
                    // Files arrive one event at a time; collect them so aligned layers stay together.
                    let first = dropped.borrow().is_empty();
                    dropped.borrow_mut().push(path.clone());
                    if first {
                        let (dropped, studio) = (dropped.clone(), studio.clone());
                        Timer::single_shot(Duration::from_millis(60), move || {
                            let files = std::mem::take(&mut *dropped.borrow_mut());
                            if ui.global::<Shell>().get_mode() == 0 {
                                studio.dropped(files);
                            }
                        });
                    }
                }
                _ => {}
            }
            EventResult::Propagate
        }
    });

    if let Some(file) = open_file {
        studio.dropped(vec![file]);
    }
    #[cfg(debug_assertions)]
    crate::debug::start(&ui, &studio);

    ui.run()?;
    studio.close();
    uploader.close();
    save_settings(&ui);
    if let Some(program) = RESTART.take()
        && let Err(e) = crate::uploader::update::restart(&program)
    {
        eprintln!("The new version could not be started: {e}");
    }
    Ok(())
}
