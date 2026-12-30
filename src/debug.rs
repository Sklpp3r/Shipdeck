//! Drives the interface from the environment and saves pictures of it. Debug builds only.
//!
//! SHIPDECK_STEPS="add:/a.png,/b.png; idle; slot:main; snap:/tmp/main.png; quit"

use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::studio::gui::Studio;
use crate::{AppWindow, Shell, St, Up, shell};

fn snapshot(ui: &AppWindow, path: &str) {
    match ui.window().take_snapshot() {
        Ok(shot) if path.ends_with(".ppm") => {
            let mut out = format!("P6\n{} {}\n255\n", shot.width(), shot.height()).into_bytes();
            out.extend(shot.as_bytes().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            let _ = std::fs::write(path, out);
        }
        Ok(shot) => {
            let _ = image::save_buffer(path, shot.as_bytes(), shot.width(), shot.height(), image::ExtendedColorType::Rgba8);
        }
        Err(e) => eprintln!("no snapshot: {e}"),
    }
}

/// Real pointer events, at "x,y" in window coordinates.
fn mouse(ui: &AppWindow, command: &str, argument: &str) {
    use slint::platform::{Key, PointerEventButton::Left, WindowEvent};
    let n: Vec<f32> = argument.split(',').filter_map(|v| v.parse().ok()).collect();
    let position = slint::LogicalPosition::new(n[0], n[1]);
    let send = |event| ui.window().dispatch_event(event);
    send(WindowEvent::PointerMoved { position });
    let (down, up) =
        (WindowEvent::PointerPressed { position, button: Left }, WindowEvent::PointerReleased { position, button: Left });
    match command {
        "down" => send(down),
        "up" => send(up),
        "click" => [down, up].into_iter().for_each(send),
        "double" => [down.clone(), up.clone(), down, up].into_iter().for_each(send),
        "scroll" => send(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: n[2] }),
        "shift-scroll" => {
            send(WindowEvent::KeyPressed { text: Key::Shift.into() });
            send(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: n[2] });
            send(WindowEvent::KeyReleased { text: Key::Shift.into() });
        }
        _ => {}
    }
}

fn keyboard(ui: &AppWindow, command: &str, argument: &str) {
    use slint::platform::{Key, WindowEvent};
    let send = |event| ui.window().dispatch_event(event);
    let press = |text: slint::SharedString| {
        send(WindowEvent::KeyPressed { text: text.clone() });
        send(WindowEvent::KeyReleased { text });
    };
    if command == "type" {
        return argument.chars().for_each(|c| press(c.into()));
    }
    let (ctrl, name) = argument.strip_prefix("ctrl+").map_or((false, argument), |n| (true, n));
    if ctrl {
        send(WindowEvent::KeyPressed { text: Key::Control.into() });
    }
    match name {
        "right" => press(Key::RightArrow.into()),
        "down" => press(Key::DownArrow.into()),
        "esc" => press(Key::Escape.into()),
        "enter" => press(Key::Return.into()),
        "delete" => press(Key::Delete.into()),
        other => other.chars().for_each(|c| press(c.into())),
    }
    if ctrl {
        send(WindowEvent::KeyReleased { text: Key::Control.into() });
    }
}

pub fn start(ui: &AppWindow, studio: &Studio) {
    let steps = std::env::var("SHIPDECK_STEPS").ok();
    let picture = std::env::var("SHIPDECK_SNAPSHOT").ok();
    if steps.is_none() && picture.is_none() {
        return;
    }
    let mut list: Vec<String> =
        steps.unwrap_or_default().split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if let Some(path) = picture {
        list.extend([format!("snap:{path}"), "quit".into()]);
    }
    let pace = std::env::var("SHIPDECK_STEP_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(250);
    list.reverse();
    let list = Rc::new(RefCell::new(list));
    let (ui, studio) = (ui.as_weak(), studio.clone());
    let timer = Box::leak(Box::new(Timer::default()));
    let mut until: Option<Instant> = None;
    timer.start(TimerMode::Repeated, Duration::from_millis(pace), move || {
        if until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        until = None;
        let Some(step) = list.borrow_mut().pop() else { return };
        let (command, argument) = step.split_once(':').unwrap_or((&step, ""));
        let ui = ui.unwrap();
        let (st, up, sh) = (ui.global::<St>(), ui.global::<Up>(), ui.global::<Shell>());
        let number = argument.parse::<i32>().unwrap_or(0);
        match command {
            "wait" => until = Some(Instant::now() + Duration::from_millis(number as u64)),
            "idle" if !shell::idle() => list.borrow_mut().push(step.clone()),
            "idle" => {}
            "snap" => snapshot(&ui, argument),
            "quit" => {
                let _ = slint::quit_event_loop();
            }
            "down" | "up" | "move" | "click" | "double" | "scroll" | "shift-scroll" => mouse(&ui, command, argument),
            "key" | "type" => keyboard(&ui, command, argument),
            "size" => {
                if let Some((w, h)) = argument.split_once('x') {
                    ui.window().set_size(slint::LogicalSize::new(w.parse().unwrap_or(1280.0), h.parse().unwrap_or(800.0)));
                }
            }
            "mode" => sh.invoke_set_mode(number),
            "turkish" => sh.invoke_set_turkish(number == 1),
            "go" => st.invoke_go(number),
            "tab" => st.invoke_set_tab(argument.into()),
            "pool" => st.invoke_set_pool(number),
            "games" => st.invoke_set_games(number),
            "panel" => {
                if let Some((i, link)) = argument.split_once(',') {
                    st.invoke_fill_panel_link(i.parse().unwrap_or(0), link.into());
                }
            }
            "dialog" => st.set_dialog(number),
            "tags" => st.invoke_open_tags(number),
            "zones" => st.set_show_zones(number == 1),
            "position" => {
                st.set_position(number as f32);
                st.invoke_position_changed();
            }
            "filter" => st.invoke_set_filter(number, true),
            "undo" => st.invoke_undo(),
            "replace" => st.invoke_replace_all_live(),
            "wheel" => st.invoke_wheel(number as f32, false),
            "turn" => st.invoke_wheel(number as f32, true),
            "up-tab" => up.set_tab(number),
            "up-add" => up.invoke_add_game(),
            "up-field" => {
                if let Some((name, value)) = argument.split_once('=') {
                    match name {
                        "name" => up.set_name(value.into()),
                        "app" => up.set_app_id(value.into()),
                        "user" => up.set_username(value.into()),
                        "note" => up.set_note(value.into()),
                        field => up.invoke_depot_edited(0, field.into(), value.into()),
                    }
                    up.invoke_edited();
                }
            }
            "up-install" => up.invoke_install(),
            "up-test" => up.invoke_test(),
            "up-answer" => up.invoke_send_answer(argument.into()),
            other => {
                if !studio.debug(other, argument) {
                    eprintln!("unknown step {other}");
                }
            }
        }
    });
}
