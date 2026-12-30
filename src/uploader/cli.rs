//! Headless commands. Never writes config.json and never asks for a password.

use serde_json::{Value, json};
use std::path::Path;
use std::sync::mpsc;

use super::config::{Config, Game};
use super::steamcmd::{self, Event, Outcome};
use super::{job, steamcmd::Session};
use crate::app;

const HELP: &str = "\
Upload Steam builds without opening the app.

USAGE
  shipdeck <command> [options]        (Windows: shipdeck-cli <command> [options])

COMMANDS
  list                  Show saved games and depots
  check <game>          Check settings and build folders
  test <game>           Run the whole build without uploading anything
  upload <game> --yes   Upload the build to Steam
  install               Install or update SteamCMD

<game> is an App ID or a saved name.

OPTIONS
  --yes                 Confirm the upload; without it only a summary is shown
  --note <text>         Build note for this upload
  --branch <name>       Set the build live on this beta branch. A branch saved
                        in the app is ignored here unless you pass it.
  --json                Print one JSON object; SteamCMD's log goes to stderr
  -h, --help            Show this help
  -V, --version         Show the version

EXIT CODES
  0  success
  1  the job failed, or SteamCMD is busy in another window
  2  wrong usage, unknown game, or --yes is missing
  3  something in the settings or folders must be fixed first
  4  Steam wants a sign-in: open the app and run a test once
";

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    List,
    Check(String),
    Test(String),
    Upload { game: String, yes: bool, note: Option<String>, branch: Option<String> },
    Install,
}

#[derive(Debug, PartialEq)]
struct Request {
    command: Command,
    json: bool,
}

fn parse(args: &[String]) -> Result<Request, String> {
    let mut words = Vec::new();
    let (mut yes, mut json, mut note, mut branch) = (false, false, None, None);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        match name {
            "-h" | "--help" => return Ok(Request { command: Command::Help, json: false }),
            "-V" | "--version" => return Ok(Request { command: Command::Version, json: false }),
            "--yes" | "--json" if inline.is_some() => return Err(format!("{name} takes no value")),
            "--yes" => yes = true,
            "--json" => json = true,
            "--note" | "--branch" => {
                let value = match inline {
                    Some(value) => value,
                    None => iter.next().filter(|v| !v.starts_with("--")).ok_or(format!("{name} needs a value"))?.clone(),
                };
                if name == "--note" { note = Some(value) } else { branch = Some(value) }
            }
            _ if name.starts_with('-') => return Err(format!("unknown option {name}")),
            _ => words.push(arg.clone()),
        }
    }
    let mut words = words.into_iter();
    let name = words.next().ok_or("no command given")?;
    let mut game = || words.next().ok_or(format!("{name} needs a game: an App ID or a saved name"));
    let command = match name.as_str() {
        "list" => Command::List,
        "install" => Command::Install,
        "check" => Command::Check(game()?),
        "test" => Command::Test(game()?),
        "upload" => Command::Upload { game: game()?, yes, note: note.clone(), branch: branch.clone() },
        other => return Err(format!("unknown command {other}")),
    };
    if let Some(extra) = words.next() {
        return Err(format!("unexpected \"{extra}\"; put names with spaces in quotes"));
    }
    if !matches!(command, Command::Upload { .. }) && (yes || note.is_some() || branch.is_some()) {
        return Err("--yes, --note and --branch only work with upload".into());
    }
    Ok(Request { command, json })
}

fn find<'a>(games: &'a [Game], wanted: &str) -> Result<&'a Game, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Err("the game name is empty".into());
    }
    let by_id: Vec<_> = games.iter().filter(|g| g.app_id.trim() == wanted).collect();
    let matches = if by_id.is_empty() {
        let lower = wanted.to_lowercase();
        games.iter().filter(|g| g.name.trim().to_lowercase() == lower).collect()
    } else {
        by_id
    };
    match matches.as_slice() {
        [game] => Ok(game),
        [] => Err(format!("no saved game matches \"{wanted}\"; run list to see them")),
        _ => Err(format!("more than one saved game matches \"{wanted}\"")),
    }
}

struct Report {
    code: i32,
    result: &'static str,
    message: String,
    extra: Value,
}

impl Report {
    fn new(code: i32, result: &'static str, message: impl Into<String>) -> Self {
        Report { code, result, message: message.into(), extra: json!({}) }
    }

    fn with(mut self, extra: Value) -> Self {
        self.extra = extra;
        self
    }

    fn problems(problems: Vec<String>) -> Self {
        let text = problems.iter().map(|p| format!("\n  - {p}")).collect::<String>();
        Report::new(3, "problems", format!("Fix this first:{text}")).with(json!({ "problems": problems }))
    }
}

pub fn run(args: &[String]) -> i32 {
    // The Windows wrapper keeps our stdin open; when it dies, so must SteamCMD.
    if std::env::var_os(app::ENV_CLI).is_some() {
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            if let Some(session) = CURRENT.lock().unwrap().take() {
                session.cancel();
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            std::process::exit(1);
        });
    }
    let json = args.iter().any(|a| a == "--json");
    let report = match parse(args) {
        Ok(Request { command: Command::Help, .. }) => {
            print!("{HELP}");
            return 0;
        }
        Ok(Request { command: Command::Version, .. }) => {
            println!("{} {}", app::ID, app::VERSION);
            return 0;
        }
        Ok(request) => execute(request),
        Err(message) => Report::new(2, "usage", format!("{message}. Run --help for usage")),
    };
    if json {
        let mut object = json!({ "ok": report.code == 0, "result": report.result, "message": report.message });
        if let (Some(object), Value::Object(extra)) = (object.as_object_mut(), report.extra) {
            object.extend(extra);
        }
        println!("{object}");
    } else if report.code == 0 {
        println!("{}", report.message);
    } else {
        eprintln!("{}", report.message);
    }
    report.code
}

fn execute(request: Request) -> Report {
    let config = match Config::load(&job::config_path()) {
        Ok(config) => config,
        Err(e) => return Report::problems(vec![format!("{e:#}")]),
    };
    match request.command {
        Command::Help | Command::Version => unreachable!("handled by run"),
        Command::List => list(&config),
        Command::Install => install(&config, request.json),
        Command::Check(name) => match find(&config.games, &name) {
            Err(message) => Report::new(2, "usage", message),
            Ok(game) => match job::preflight(&config, game) {
                problems if problems.is_empty() => Report::new(0, "ok", format!("{} is ready to upload.", game.title())),
                problems => Report::problems(problems),
            },
        },
        Command::Test(name) => match find(&config.games, &name) {
            Err(message) => Report::new(2, "usage", message),
            Ok(game) => build(&config, game, true, request.json),
        },
        Command::Upload { game, yes, note, branch } => {
            let mut game = match find(&config.games, &game) {
                Err(message) => return Report::new(2, "usage", message),
                Ok(game) => game.clone(),
            };
            if let Some(note) = note {
                game.description = note;
            }
            game.branch = branch.unwrap_or_default();
            if !yes {
                let problems = job::preflight(&config, &game);
                if !problems.is_empty() {
                    return Report::problems(problems);
                }
                return Report::new(2, "needs_yes", summary(&game));
            }
            build(&config, &game, false, request.json)
        }
    }
}

fn summary(game: &Game) -> String {
    let mut text = format!("Would upload {} (App ID {})\n", game.title(), game.app_id.trim());
    if !game.description.trim().is_empty() {
        text += &format!("  Note:   {}\n", game.description.trim());
    }
    let branch = game.branch.trim();
    text += &format!("  Branch: {}\n", if branch.is_empty() { "none, the build is not set live" } else { branch });
    for depot in &game.depots {
        text += &format!("  Depot {}: {}\n", depot.id.trim(), depot.path.trim());
    }
    text + "Nothing was uploaded. Add --yes to upload."
}

fn list(config: &Config) -> Report {
    let games: Vec<Value> = config
        .games
        .iter()
        .map(|game| {
            json!({
                "name": game.name, "app_id": game.app_id.trim(), "note": game.description, "saved_branch": game.branch.trim(),
                "depots": game.depots.iter().map(|d| json!({
                    "id": d.id.trim(), "name": d.name, "folder": d.path.trim(), "skip": d.patterns(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut text = String::new();
    for game in &config.games {
        text += &format!("{}  {}\n", game.app_id.trim(), game.title());
        for depot in &game.depots {
            text += &format!("    {}  {}  {}\n", depot.id.trim(), depot.label(), depot.path.trim());
        }
    }
    if text.is_empty() {
        text = "No games are saved yet. Add one in the app.".into();
    }
    Report::new(0, "ok", text.trim_end()).with(json!({ "games": games }))
}

static CURRENT: std::sync::Mutex<Option<Session>> = std::sync::Mutex::new(None);

enum End {
    Outcome(Outcome),
    LoginNeeded,
}

fn follow(session: Session, events: mpsc::Receiver<Event>, json: bool) -> End {
    *CURRENT.lock().unwrap() = Some(session);
    let mut login = false;
    let end = loop {
        match events.recv() {
            Ok(Event::Line(_, line)) if json => eprintln!("{line}"),
            Ok(Event::Line(_, line)) => println!("{line}"),
            Ok(Event::Ask(_) | Event::ConfirmOnPhone) => {
                if !std::mem::replace(&mut login, true)
                    && let Some(session) = CURRENT.lock().unwrap().as_ref()
                {
                    session.cancel();
                }
            }
            Ok(Event::Finished(outcome)) => break outcome,
            Err(_) => break Outcome::Failed("SteamCMD stopped unexpectedly.".into()),
        }
    };
    CURRENT.lock().unwrap().take();
    if login { End::LoginNeeded } else { End::Outcome(end) }
}

fn busy() -> Report {
    Report::new(1, "failed", "SteamCMD is already running in another window.")
}

fn build(config: &Config, game: &Game, preview: bool, json: bool) -> Report {
    let problems = job::preflight(config, game);
    if !problems.is_empty() {
        return Report::problems(problems);
    }
    let _lock = match job::lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => return busy(),
        Err(e) => return Report::new(1, "failed", format!("{e:#}")),
    };
    let (tx, rx) = mpsc::channel();
    let started =
        job::prepare(config, game, preview).and_then(|args| steamcmd::start(&job::steamcmd_exe(config), &args, true, tx));
    let session = match started {
        Ok(session) => session,
        Err(e) => return Report::new(1, "failed", format!("{e:#}")),
    };
    match follow(session, rx, json) {
        End::LoginNeeded => {
            Report::new(4, "login_needed", "Steam wants you to sign in. Open the app and run a test once, then try again.")
        }
        End::Outcome(Outcome::Uploaded { build_id }) if !preview => {
            let page = job::builds_page(&game.app_id);
            Report::new(0, "uploaded", format!("Uploaded build {build_id}.\n{page}"))
                .with(json!({ "build_id": build_id, "builds_page": page, "branch": game.branch.trim() }))
        }
        End::Outcome(Outcome::Uploaded { .. } | Outcome::Previewed) if preview => {
            Report::new(0, "tested", "The test passed. Nothing was uploaded.")
        }
        End::Outcome(Outcome::Previewed) => {
            Report::new(1, "failed", "SteamCMD finished without reporting a build number. Check the builds page.")
        }
        End::Outcome(Outcome::Failed(reason)) => Report::new(1, "failed", reason),
        End::Outcome(_) => Report::new(1, "failed", "The job was cancelled."),
    }
}

fn install(config: &Config, json: bool) -> Report {
    if let Some(problem) = steamcmd::missing_libraries() {
        return Report::problems(vec![problem]);
    }
    let _lock = match job::lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => return busy(),
        Err(e) => return Report::new(1, "failed", format!("{e:#}")),
    };
    let exe = job::steamcmd_exe(config);
    let (tx, rx) = mpsc::channel();
    let started = match &config.steamcmd {
        Some(own) if Path::new(own).is_file() => steamcmd::start(own, &["+quit".into()], false, tx),
        Some(own) => return Report::problems(vec![format!("The chosen SteamCMD is missing: {}", own.display())]),
        None => steamcmd::install(job::managed_dir(), tx),
    };
    match started.map(|session| follow(session, rx, json)) {
        Ok(End::Outcome(Outcome::Done)) => {
            Report::new(0, "ok", format!("SteamCMD is ready: {}", exe.display())).with(json!({ "steamcmd": exe }))
        }
        Ok(End::Outcome(Outcome::Failed(reason))) => Report::new(1, "failed", reason),
        Ok(_) => Report::new(1, "failed", "SteamCMD could not be updated."),
        Err(e) => Report::new(1, "failed", format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Result<Request, String> {
        parse(&text.split('|').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn options() {
        let expected =
            Command::Upload { game: "My Game".into(), yes: true, note: Some("v=1".into()), branch: Some("beta".into()) };
        assert_eq!(args("upload|My Game|--yes|--note=v=1|--branch|beta").unwrap().command, expected);
        assert!(args("list|--json").unwrap().json);
        assert_eq!(args("upload|--help").unwrap().command, Command::Help);
    }

    #[test]
    fn wrong_usage() {
        for bad in [
            "fly",
            "check",
            "list|extra",
            "test|1|--yes",
            "upload|1|--note",
            "upload|1|--note|--yes",
            "list|--nope",
            "list|--json=1",
        ] {
            assert!(args(bad).is_err(), "{bad}");
        }
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn finds_games() {
        let game = |name: &str, id: &str| Game { name: name.into(), app_id: id.into(), ..Default::default() };
        let games = [game("ÇÖL Şövalyesi", "10"), game("10", "20"), game("Twin", "30"), game("twin", "40")];
        assert_eq!(find(&games, "çöl şövalyesi").unwrap().app_id, "10");
        assert_eq!(find(&games, "10").unwrap().app_id, "10", "an App ID wins over a name");
        assert!(find(&games, "TWIN").is_err());
        assert!(find(&games, " ").is_err());
        assert!(find(&games, "nothing").is_err());
    }
}
