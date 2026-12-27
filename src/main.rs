#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
#[cfg(debug_assertions)]
mod debug;
mod i18n;
mod net;
mod shell;
mod studio;
mod uploader;

slint::include_modules!();

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = match args.as_slice() {
        [one] if one.to_lowercase().ends_with(&format!(".{}", app::PROJECT_EXT)) => Some(std::path::PathBuf::from(one)),
        _ => None,
    };
    if file.is_none() && (!args.is_empty() || std::env::var_os(app::ENV_CLI).is_some()) {
        std::process::exit(uploader::cli::run(&args));
    }
    if let Err(e) = shell::run(file) {
        eprintln!("The window could not be opened: {e}");
        std::process::exit(1);
    }
}
