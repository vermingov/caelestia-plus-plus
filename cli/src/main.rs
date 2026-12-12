//! caelestia — the command behind every keybind in this desktop.
//!
//! It exists for one reason: latency. The Python CLI it fronts spends about
//! 110 ms importing itself before it can decide what it was asked to do, and
//! that cost lands on every workspace toggle, every screenshot, every
//! clipboard pick, because those are keybinds a person is waiting on.
//! Everything here is the same work without the interpreter.
//!
//! Unknown commands and flags go to the installed Python CLI unchanged.
//! Scheme and wallpaper commands can also fall back when required data
//! is missing.

mod args;
mod clock;
mod cmd;
mod config;
mod hypr;
mod image;
mod material;
mod paths;
mod proc;
mod scheme;
#[path = "../../shared/sha256.rs"]
mod sha256;
mod theme;

use std::io::{Error, ErrorKind};
use std::os::unix::{fs::MetadataExt, process::CommandExt};
use std::path::Path;
use std::process::Command;

/// The CLI this one defers to. Overridable so the two can be compared, and
/// so a machine that installs it elsewhere still works.
fn python_cli() -> String {
    std::env::var("CAELESTIA_PYTHON_CLI").unwrap_or_else(|_| "/usr/bin/caelestia".to_string())
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();

    let code = match args::parse(&argv) {
        Some(args::Command::Shell(a)) => cmd::shell::run(&a),
        Some(args::Command::Toggle(workspace)) => {
            cmd::toggle::run(&workspace);
            0
        }
        Some(args::Command::Clipboard { delete }) => cmd::clipboard::run(delete),
        Some(args::Command::Emoji { picker }) => cmd::emoji::run(picker),
        Some(args::Command::Screenshot(a)) => cmd::screenshot::run(&a),
        Some(args::Command::Record(a)) => cmd::record::run(&a),
        Some(args::Command::SchemeGet(a)) => cmd::scheme::get(&a),
        Some(args::Command::SchemeList(a)) => cmd::scheme::list(&a),
        Some(args::Command::SchemeSet(a)) => cmd::scheme::set(&a),
        Some(args::Command::Wallpaper(a)) => cmd::wallpaper::run(&a, &argv),
        None => hand_over(&argv),
    };
    std::process::exit(code);
}

/// Replace this process with the Python CLI. An exec rather than a spawn, so
/// the caller sees its exit code and its signals directly and there is no
/// second process in the tree for the 200 µs this took.
pub fn hand_over(argv: &[String]) -> i32 {
    let target = python_cli();
    let error = try_fallback(&target, argv);
    eprintln!("caelestia: cannot run {target}: {error}");
    127
}

fn try_fallback(target: &str, argv: &[String]) -> Error {
    let running = match std::fs::metadata("/proc/self/exe") {
        Ok(file) => file,
        Err(error) => return error,
    };
    let recursive = || Error::other("this program — point CAELESTIA_PYTHON_CLI at the Python CLI");
    let replace = |path: &Path, skipped_self: bool| {
        let file = match path.metadata() {
            Ok(file) => file,
            Err(error) => return Some(error),
        };
        if file.dev() == running.dev() && file.ino() == running.ino() {
            return None;
        }
        let mut command = Command::new(path);
        if skipped_self {
            // A second installed copy must not search PATH back to this one.
            command.env("CAELESTIA_PYTHON_CLI", path);
        }
        Some(command.arg0(target).args(argv).exec())
    };
    if target.contains('/') || target.is_empty() {
        return replace(Path::new(target), false).unwrap_or_else(recursive);
    }

    // Check exactly the candidate we execute. A bare name can find us
    // through PATH even after an executable with a missing interpreter.
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
    let mut missing = Error::from(ErrorKind::NotFound);
    let mut skipped_self = false;
    for mut dir in std::env::split_paths(&path) {
        // An empty entry denotes cwd. Keep a slash so exec won't search again.
        if dir.as_os_str().is_empty() {
            dir.push(".");
        }
        dir.push(target);
        let Some(error) = replace(&dir, skipped_self) else {
            skipped_self = true;
            missing = recursive();
            continue;
        };
        match error.kind() {
            ErrorKind::PermissionDenied => missing = error,
            ErrorKind::NotFound
            | ErrorKind::NotADirectory
            | ErrorKind::StaleNetworkFileHandle
            | ErrorKind::TimedOut => {}
            _ => return error,
        }
    }
    missing
}
