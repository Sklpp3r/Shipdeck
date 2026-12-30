//! Runs the real programs against a stand-in for SteamCMD.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const APP: &str = env!("CARGO_BIN_EXE_shipdeck");
const WRAPPER: &str = env!("CARGO_BIN_EXE_shipdeck-cli");

struct Home(tempfile::TempDir);

impl Home {
    /// One saved game named "Çöl" with a saved branch, and a stand-in that runs `script`.
    fn new(script: &str) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("build")).unwrap();
        std::fs::write(root.join("build/game.bin"), "x").unwrap();
        let exe = root.join("steamcmd.sh");
        std::fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let config = serde_json::json!({
            "username": "dev", "steamcmd": exe,
            "games": [{ "name": "Çöl", "app_id": "480", "branch": "beta", "depots": [{ "id": "481", "path": root.join("build"), "exclusions": "*.pdb" }] }],
        });
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/config.json"), config.to_string()).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command.args(args).env("SHIPDECK_HOME", self.path()).stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> (i32, serde_json::Value, Output) {
        let output = self.command(APP, args).output().unwrap();
        let json = serde_json::from_slice(&output.stdout).unwrap_or_default();
        (output.status.code().unwrap(), json, output)
    }

    fn script(&self) -> String {
        std::fs::read_to_string(self.path().join("data/builds/480/app_build.vdf")).unwrap_or_default()
    }
}

/// The 32-bit check fails on machines that cannot run the real SteamCMD.
fn can_run() -> bool {
    cfg!(unix) && (!cfg!(target_os = "linux") || PathBuf::from("/lib/ld-linux.so.2").exists())
}

#[test]
fn help_and_version_from_both_programs() {
    let home = Home::new("");
    for program in [APP, WRAPPER] {
        let out = home.command(program, &["--version"]).output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("shipdeck 0."), "{program}");
        let out = home.command(program, &["--help"]).output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("EXIT CODES"));
    }
    let out = home.command(WRAPPER, &[]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("COMMANDS"), "no arguments means help");
}

#[test]
fn lists_games_as_json() {
    let (code, json, _) = Home::new("").run(&["list", "--json"]);
    assert_eq!((code, json["ok"].as_bool()), (0, Some(true)));
    assert_eq!(json["games"][0]["name"], "Çöl");
    assert_eq!(json["games"][0]["saved_branch"], "beta");
    assert_eq!(json["games"][0]["depots"][0]["skip"][0], "*.pdb");
}

#[test]
fn wrong_usage_is_code_2() {
    let home = Home::new("");
    for args in [&["check", "nope", "--json"][..], &["fly", "--json"], &["list", "--yes", "--json"]] {
        let (code, json, _) = home.run(args);
        assert_eq!((code, json["result"].as_str()), (2, Some("usage")), "{args:?}");
    }
}

#[test]
fn problems_are_code_3() {
    let home = Home::new("");
    std::fs::remove_file(home.path().join("build/game.bin")).unwrap();
    let (code, json, _) = home.run(&["check", "480", "--json"]);
    assert_eq!((code, json["result"].as_str()), (3, Some("problems")));
    assert!(json["problems"].as_array().unwrap().iter().any(|p| p.as_str().unwrap().contains("empty")));
}

#[test]
fn upload_needs_yes_and_ignores_the_saved_branch() {
    if !can_run() {
        return;
    }
    let home = Home::new("echo 'Successfully finished AppID 480 build (BuildID 99).'");
    let before = std::fs::read(home.path().join("config/config.json")).unwrap();
    let (code, json, _) = home.run(&["upload", "çöl", "--json"]);
    assert_eq!((code, json["result"].as_str()), (2, Some("needs_yes")));
    assert_eq!(home.script(), "", "nothing was prepared");

    let (code, json, _) = home.run(&["upload", "çöl", "--yes", "--json", "--note=v2"]);
    assert_eq!((code, json["build_id"].as_str(), json["branch"].as_str()), (0, Some("99"), Some("")));
    assert!(home.script().contains("\"Desc\" \"v2\"") && !home.script().contains("SetLive"));

    home.run(&["upload", "480", "--yes", "--branch", "beta"]);
    assert!(home.script().contains("\"SetLive\" \"beta\""));
    assert_eq!(std::fs::read(home.path().join("config/config.json")).unwrap(), before, "the config is never written");
}

#[test]
fn test_mode_and_failures() {
    if !can_run() {
        return;
    }
    let home = Home::new("echo 'Successfully finished AppID 480 build.'");
    let (code, json, out) = home.run(&["test", "480", "--json"]);
    assert_eq!((code, json["result"].as_str()), (0, Some("tested")));
    assert!(home.script().contains("\"Preview\" \"1\""));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Successfully"), "the log goes to stderr");

    let (code, json, _) = Home::new("echo 'ERROR! Failed to commit build for AppID 480'; exit 6").run(&["test", "480", "--json"]);
    assert_eq!((code, json["result"].as_str()), (1, Some("failed")));
    assert!(json["message"].as_str().unwrap().contains("branch"));
}

#[test]
fn a_sign_in_prompt_is_code_4() {
    if !can_run() {
        return;
    }
    let (code, json, _) = Home::new("printf 'password: '; read p; echo never").run(&["test", "480", "--json"]);
    assert_eq!((code, json["result"].as_str()), (4, Some("login_needed")));
}

#[cfg(unix)]
#[test]
fn busy_and_killed() {
    if !can_run() {
        return;
    }
    let home = Home::new("echo $$ > \"$(dirname \"$0\")/pid\"; sleep 60");
    let mut first = home.command(WRAPPER, &["test", "480"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let pid_file = home.path().join("pid");
    let mut pid = String::new();
    for _ in 0..100 {
        pid = std::fs::read_to_string(&pid_file).unwrap_or_default();
        if pid.ends_with('\n') {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let (code, json, _) = home.run(&["test", "480", "--json"]);
    assert_eq!(code, 1);
    assert!(json["message"].as_str().unwrap().contains("another window"));

    // Killing the wrapper must take SteamCMD down with it.
    first.kill().unwrap();
    first.wait().unwrap();
    let alive = || {
        let state = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
        !state.is_empty() && !state.contains(") Z")
    };
    for _ in 0..60 {
        if !alive() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("SteamCMD outlived the wrapper");
}
