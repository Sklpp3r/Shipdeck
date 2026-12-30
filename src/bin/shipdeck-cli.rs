//! Console front for Windows, where terminals neither wait for a GUI program nor
//! show its output. Runs the app next to it as a CLI and passes everything through.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

fn relay(from: impl Read + Send + 'static, mut to: impl Write + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        // Whole lines only: Windows terminals reject half a UTF-8 character.
        while from.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let _ = to.write_all(&line);
            let _ = to.flush();
            line.clear();
        }
    })
}

fn main() {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        args.push("--help".into());
    }
    let folder = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|p| p.to_path_buf())).unwrap_or_default();
    let suffix = std::env::consts::EXE_SUFFIX;
    let app = ["Shipdeck", "shipdeck"].map(|name| folder.join(format!("{name}{suffix}"))).into_iter().find(|p| p.is_file());
    let Some(app) = app else {
        eprintln!("Shipdeck{suffix} must be in the same folder as this program.");
        std::process::exit(1);
    };
    let spawned = Command::new(&app)
        .args(args)
        .env("SHIPDECK_CLI", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            eprintln!("Could not start {}: {e}", app.display());
            std::process::exit(1);
        }
    };
    // Kept open on purpose: if this program is killed the pipe closes and the app stops too.
    let _stdin = child.stdin.take();
    let relays = [
        child.stdout.take().map(|out| relay(out, std::io::stdout())),
        child.stderr.take().map(|err| relay(err, std::io::stderr())),
    ];
    let code = child.wait().ok().and_then(|status| status.code()).unwrap_or(1);
    for handle in relays.into_iter().flatten() {
        let _ = handle.join();
    }
    std::process::exit(code);
}
