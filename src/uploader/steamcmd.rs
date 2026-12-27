//! Installs SteamCMD and drives it through a pseudo-terminal.

use anyhow::{Context, Result, bail};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use crate::{net, t};

pub const EXE_NAME: &str = if cfg!(windows) { "steamcmd.exe" } else { "steamcmd.sh" };

const DOWNLOAD_URL: &str = if cfg!(windows) {
    "https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip"
} else if cfg!(target_os = "macos") {
    "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_osx.tar.gz"
} else {
    "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz"
};

const MASK: &str = "********";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Plain,
    Info,
    Good,
    Warn,
    Bad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    Password,
    EmailCode,
    AppCode,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done,
    Uploaded { build_id: String },
    Previewed,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Line(Level, String),
    Ask(Prompt),
    ConfirmOnPhone,
    Finished(Outcome),
}

/// SteamCMD is a 32-bit program; without the 32-bit loader Linux only says "file not found".
pub fn missing_libraries() -> Option<String> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) || Path::new("/lib/ld-linux.so.2").exists() {
        return None;
    }
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default().to_lowercase();
    let command = if os.contains("arch") {
        "sudo pacman -S lib32-gcc-libs"
    } else if os.contains("fedora") || os.contains("rhel") {
        "sudo dnf install glibc.i686 libstdc++.i686"
    } else {
        "sudo apt install lib32gcc-s1"
    };
    Some(t!("SteamCMD needs 32-bit libraries. Install them with: {}", command))
}

pub fn download(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let archive = net::get(DOWNLOAD_URL, 300, 100 << 20)?;
    if DOWNLOAD_URL.ends_with(".zip") {
        zip::ZipArchive::new(std::io::Cursor::new(archive))?.extract(dir)?;
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(archive.as_slice())).unpack(dir)?;
    }
    if !dir.join(EXE_NAME).is_file() {
        bail!("the download does not contain {EXE_NAME}");
    }
    Ok(())
}

/// Delete the managed copy, and only if the folder really is one.
pub fn remove(dir: &Path) -> Result<()> {
    if !dir.join(EXE_NAME).is_file() {
        bail!(t!("There is no managed SteamCMD to remove."));
    }
    std::fs::remove_dir_all(dir).with_context(|| format!("cannot remove {}", dir.display()))
}

#[derive(Debug, PartialEq)]
enum Seen {
    Line(String),
    Prompt(Prompt),
    ConfirmOnPhone,
    Reply(&'static [u8]),
}

#[derive(Default)]
enum Escape {
    #[default]
    None,
    Start,
    Csi(String),
    Osc,
    OscEnd,
}

/// Turns raw terminal bytes into lines, and notices prompts before their line ends.
#[derive(Default)]
struct Screen {
    line: Vec<u8>,
    escape: Escape,
    carriage: bool,
    announced: bool,
}

impl Screen {
    fn feed(&mut self, bytes: &[u8]) -> Vec<Seen> {
        let mut seen = Vec::new();
        for &byte in bytes {
            match std::mem::take(&mut self.escape) {
                Escape::None => self.plain(byte, &mut seen),
                Escape::Start => match byte {
                    b'[' => self.escape = Escape::Csi(String::new()),
                    b']' => self.escape = Escape::Osc,
                    _ => {}
                },
                Escape::Csi(mut params) => match byte {
                    0x40..=0x7e => self.csi(byte, &params, &mut seen),
                    _ => {
                        params.push(byte as char);
                        self.escape = Escape::Csi(params);
                    }
                },
                Escape::Osc => {
                    self.escape = match byte {
                        0x07 => Escape::None,
                        0x1b => Escape::OscEnd,
                        _ => Escape::Osc,
                    }
                }
                Escape::OscEnd => self.escape = if byte == b'\\' { Escape::None } else { Escape::Osc },
            }
        }
        self.check_tail(&mut seen);
        seen
    }

    fn plain(&mut self, byte: u8, seen: &mut Vec<Seen>) {
        if std::mem::take(&mut self.carriage) && byte != b'\n' && byte != b'\r' {
            self.flush(seen);
        }
        match byte {
            0x1b => self.escape = Escape::Start,
            b'\n' => self.flush(seen),
            b'\r' => self.carriage = true,
            0x08 => {
                self.line.pop();
            }
            b'\t' => self.line.push(b' '),
            0..=0x1f | 0x7f => {}
            _ => self.line.push(byte),
        }
    }

    fn csi(&mut self, kind: u8, params: &str, seen: &mut Vec<Seen>) {
        match kind {
            // The Windows console moves the cursor instead of sending a newline.
            b'H' | b'f' => self.flush(seen),
            // It also skips over runs of spaces.
            b'C' => {
                let count = params.parse::<usize>().unwrap_or(1).clamp(1, 200);
                self.line.extend(std::iter::repeat_n(b' ', count));
            }
            b'n' if params == "6" => seen.push(Seen::Reply(b"\x1b[1;1R")),
            _ => {}
        }
    }

    fn flush(&mut self, seen: &mut Vec<Seen>) {
        self.check_tail(seen);
        let text = String::from_utf8_lossy(&self.line).trim_end().to_string();
        self.line.clear();
        self.announced = false;
        if !text.trim().is_empty() {
            seen.push(Seen::Line(text));
        }
    }

    fn check_tail(&mut self, seen: &mut Vec<Seen>) {
        if self.announced || self.line.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.line).trim().to_lowercase();
        let found = if text.ends_with("two-factor code:") {
            Seen::Prompt(Prompt::AppCode)
        } else if text.ends_with("steam guard code:") {
            Seen::Prompt(Prompt::EmailCode)
        } else if text.ends_with("password:") {
            Seen::Prompt(Prompt::Password)
        } else if (text.contains("confirm the login") || text.contains("waiting for confirmation")) && !text.ends_with("ok") {
            Seen::ConfirmOnPhone
        } else {
            return;
        };
        self.announced = true;
        seen.push(found);
    }
}

fn explain(line: &str) -> Option<String> {
    let lower = line.to_lowercase();
    Some(if lower.contains("invalid password") {
        t!("Steam rejected the username or password.")
    } else if lower.contains("rate limit") {
        t!("Too many sign-in attempts. Wait about half an hour and try again.")
    } else if lower.contains("code mismatch") {
        t!("The Steam Guard code was wrong or has expired.")
    } else if lower.contains("failed to commit build") {
        t!("Steam did not accept the build. Check that the beta branch exists in Steamworks.")
    } else {
        return None;
    })
}

/// Collects what the log says, because SteamCMD's exit code alone is not enough.
#[derive(Default)]
struct Verdict {
    is_build: bool,
    success: Option<Outcome>,
    explained: Option<String>,
    last_error: Option<String>,
}

impl Verdict {
    fn note(&mut self, line: &str) -> Level {
        let lower = line.to_lowercase();
        if lower.contains("successfully finished appid") {
            let id: String = lower
                .split_once("buildid")
                .map(|(_, rest)| rest.trim_start().chars().take_while(char::is_ascii_digit).collect())
                .unwrap_or_default();
            self.success = Some(if id.is_empty() { Outcome::Previewed } else { Outcome::Uploaded { build_id: id } });
            return Level::Good;
        }
        if line.contains("ERROR") || line.contains("FAILED") || lower.contains("code mismatch") {
            if let Some(text) = explain(line) {
                self.explained = Some(text);
            }
            self.last_error = Some(line.trim().to_string());
            return Level::Bad;
        }
        if lower.contains("warning") { Level::Warn } else { Level::Plain }
    }

    fn finish(self, code: u32) -> Outcome {
        if let (true, Some(success)) = (self.is_build, self.success) {
            return success;
        }
        // On Windows SteamCMD leaves with 7 right after updating itself.
        if !self.is_build && matches!(code, 0 | 7) {
            return Outcome::Done;
        }
        Outcome::Failed(
            self.explained.or(self.last_error).unwrap_or_else(|| t!("SteamCMD stopped before it finished (exit code {}).", code)),
        )
    }
}

fn redact(line: &str, secrets: &[String]) -> String {
    secrets.iter().fold(line.to_string(), |line, secret| line.replace(secret.as_str(), MASK))
}

pub struct Session {
    writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    secrets: Arc<Mutex<Vec<String>>>,
    cancelled: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    pid: Option<u32>,
}

impl Session {
    /// Type an answer. It is hidden from every later log line.
    pub fn answer(&self, text: &str) {
        let text = text.trim_end_matches(['\r', '\n']);
        if !text.is_empty() {
            self.secrets.lock().unwrap().push(text.to_string());
        }
        if let Some(writer) = self.writer.lock().unwrap().as_mut() {
            let _ = writer.write_all(format!("{text}\r").as_bytes());
            let _ = writer.flush();
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let Some(pid) = self.pid else { return };
        if self.finished.load(Ordering::SeqCst) {
            return;
        }
        #[cfg(unix)]
        {
            // The child leads its own session, so its group holds everything it started.
            let group = -(pid as i32);
            unsafe { libc::kill(group, libc::SIGTERM) };
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                unsafe { libc::kill(group, libc::SIGKILL) };
            });
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    }
}

/// Start SteamCMD. The password is never part of `args`; it is typed when asked for.
pub fn start(exe: &Path, args: &[String], is_build: bool, events: mpsc::Sender<Event>) -> Result<Session> {
    // Very wide, because the Windows console wraps long paths at the edge.
    let size = PtySize { rows: 50, cols: 1000, pixel_width: 0, pixel_height: 0 };
    let pair = native_pty_system().openpty(size).context("could not open a terminal")?;
    let mut command = CommandBuilder::new(exe);
    command.args(args);
    if let Some(dir) = exe.parent().filter(|d| !d.as_os_str().is_empty()) {
        command.cwd(dir);
    }
    let mut child = pair.slave.spawn_command(command).with_context(|| format!("could not start {}", exe.display()))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let writer = Arc::new(Mutex::new(Some(pair.master.take_writer()?)));
    let master = pair.master;

    let secrets: Arc<Mutex<Vec<String>>> = Arc::default();
    let cancelled = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let verdict = Arc::new(Mutex::new(Verdict { is_build, ..Default::default() }));
    let session = Session {
        writer: writer.clone(),
        secrets: secrets.clone(),
        cancelled: cancelled.clone(),
        finished: finished.clone(),
        pid: child.process_id(),
    };

    let (eof_tx, eof_rx) = mpsc::channel::<()>();
    std::thread::spawn({
        let (events, writer, verdict) = (events.clone(), writer.clone(), verdict.clone());
        move || {
            let mut screen = Screen::default();
            let mut buffer = [0u8; 8192];
            loop {
                let count = reader.read(&mut buffer).unwrap_or(0);
                // At the end, push the unfinished last line through.
                let seen = if count == 0 { screen.feed(b"\n") } else { screen.feed(&buffer[..count]) };
                for item in seen {
                    let event = match item {
                        Seen::Line(line) => {
                            let line = redact(&line, &secrets.lock().unwrap());
                            Event::Line(verdict.lock().unwrap().note(&line), line)
                        }
                        Seen::Prompt(prompt) => Event::Ask(prompt),
                        Seen::ConfirmOnPhone => Event::ConfirmOnPhone,
                        Seen::Reply(bytes) => {
                            if let Some(writer) = writer.lock().unwrap().as_mut() {
                                let _ = writer.write_all(bytes);
                                let _ = writer.flush();
                            }
                            continue;
                        }
                    };
                    let _ = events.send(event);
                }
                if count == 0 {
                    break;
                }
            }
            let _ = eof_tx.send(());
        }
    });

    std::thread::spawn(move || {
        let code = child.wait().map(|status| status.exit_code()).unwrap_or(1);
        finished.store(true, Ordering::SeqCst);
        // Closing our side is what wakes the reader up on Windows.
        writer.lock().unwrap().take();
        if cfg!(windows) {
            drop(master);
            let _ = eof_rx.recv_timeout(Duration::from_secs(3));
        } else {
            let _ = eof_rx.recv_timeout(Duration::from_secs(3));
            drop(master);
        }
        let outcome = if cancelled.load(Ordering::SeqCst) {
            Outcome::Cancelled
        } else {
            std::mem::take(&mut *verdict.lock().unwrap()).finish(code)
        };
        let _ = events.send(Event::Finished(outcome));
    });
    Ok(session)
}

/// Download if needed, then let SteamCMD update itself.
pub fn install(dir: PathBuf, events: mpsc::Sender<Event>) -> Result<Session> {
    if !dir.join(EXE_NAME).is_file() {
        let _ = events.send(Event::Line(Level::Info, t!("Downloading SteamCMD from Valve...")));
        download(&dir)?;
    }
    let _ = events.send(Event::Line(Level::Info, t!("SteamCMD is updating itself. The first time takes a minute.")));
    start(&dir.join(EXE_NAME), &["+quit".into()], false, events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(seen: Vec<Seen>) -> Vec<String> {
        seen.into_iter().filter_map(|s| if let Seen::Line(l) = s { Some(l) } else { None }).collect()
    }

    #[test]
    fn escapes_split_across_reads() {
        let mut screen = Screen::default();
        let mut seen = screen.feed(b"\x1b]0;title\x07he\x1b[3");
        seen.extend(screen.feed(b"1mllo\x1b[2Cx\r"));
        seen.extend(screen.feed("\nğü".as_bytes()));
        seen.extend(screen.feed(b"\x1b[5;1Hnext\r\n"));
        assert_eq!(lines(seen), ["hello  x", "ğü", "next"]);
        assert_eq!(screen.feed(b"\x1b[6n"), [Seen::Reply(b"\x1b[1;1R")]);
    }

    #[test]
    fn prompts_before_the_line_ends() {
        let mut screen = Screen::default();
        assert_eq!(screen.feed(b"pass"), []);
        assert_eq!(screen.feed(b"word: "), [Seen::Prompt(Prompt::Password)]);
        assert_eq!(screen.feed(b" "), [], "asked once");
        screen.feed(b"\r\n");
        assert_eq!(screen.feed(b"Steam Guard code:"), [Seen::Prompt(Prompt::EmailCode)]);
        screen.feed(b"\r\n");
        assert_eq!(screen.feed(b"Two-factor code:"), [Seen::Prompt(Prompt::AppCode)]);
        screen.feed(b"\r\n");
        assert_eq!(screen.feed(b"Waiting for confirmation..."), [Seen::ConfirmOnPhone]);
        screen.feed(b"OK\r\n");
        assert_eq!(lines(screen.feed(b"Waiting for confirmation...OK\r\n")).len(), 1);
    }

    #[test]
    fn verdicts() {
        let run = |is_build, line: &str, code| {
            let mut verdict = Verdict { is_build, ..Default::default() };
            let level = verdict.note(line);
            (level, verdict.finish(code))
        };
        let uploaded = Outcome::Uploaded { build_id: "123456".into() };
        assert_eq!(run(true, "Successfully finished AppID 480 build (BuildID 123456).", 0), (Level::Good, uploaded));
        assert_eq!(run(true, "Successfully finished AppID 480 build.", 0).1, Outcome::Previewed);
        assert!(matches!(run(true, "bye", 0).1, Outcome::Failed(_)), "exit 0 alone is not success");
        assert_eq!(run(false, "bye", 7).1, Outcome::Done);
        assert!(matches!(run(false, "bye", 1).1, Outcome::Failed(_)));
        let (level, outcome) = run(true, "Logging in... ERROR (Invalid Password)", 5);
        assert_eq!(level, Level::Bad);
        assert!(matches!(outcome, Outcome::Failed(text) if text.contains("rejected")));
    }

    #[test]
    fn remove_only_touches_a_managed_copy() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("documents");
        std::fs::create_dir(&folder).unwrap();
        assert!(remove(&folder).is_err());
        assert!(folder.exists());
        std::fs::write(folder.join(EXE_NAME), "").unwrap();
        remove(&folder).unwrap();
        assert!(!folder.exists());
    }

    #[cfg(unix)]
    fn fake(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(EXE_NAME);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn signs_in_and_hides_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let exe = fake(
            dir.path(),
            "printf 'password: '; read p; echo \"got $p\"; echo 'Successfully finished AppID 480 build (BuildID 77).'",
        );
        let (tx, rx) = mpsc::channel();
        let session = start(&exe, &[], true, tx).unwrap();
        let mut log = String::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Ask(Prompt::Password) => session.answer("hunter2"),
                Event::Line(_, line) => log.push_str(&line),
                Event::Finished(outcome) => {
                    assert_eq!(outcome, Outcome::Uploaded { build_id: "77".into() });
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(log.contains(&format!("got {MASK}")) && !log.contains("hunter2"), "{log}");
    }

    #[cfg(unix)]
    #[test]
    fn cancel_reaches_grandchildren() {
        let dir = tempfile::tempdir().unwrap();
        let exe = fake(dir.path(), "sh -c 'echo pid $$; sleep 60' & wait");
        let (tx, rx) = mpsc::channel();
        let session = start(&exe, &[], true, tx).unwrap();
        let Event::Line(_, line) = rx.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!() };
        let pid: i32 = line.trim_start_matches("pid ").parse().unwrap();
        session.cancel();
        let end = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(10)).ok())
            .find_map(|e| if let Event::Finished(o) = e { Some(o) } else { None });
        assert_eq!(end, Some(Outcome::Cancelled));
        std::thread::sleep(Duration::from_millis(300));
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        assert!(state.is_empty() || state.contains(") Z"), "still running: {state}");
    }
}
