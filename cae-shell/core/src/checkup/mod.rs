//! The system scan: what the shell needs from the machine, and whether it is
//! there.
//!
//! Binaries, daemons, the privileged halves under `system/`, the package
//! manager's health, the audio stack, the desktop entries. Commands are
//! batched by assets/systemcheck-probe.sh. File checks use native paths
//! so neither spaces nor delimiting characters change a repair target.
//!
//! Nothing runs by itself. A finding may carry a [`Fix`], which is a
//! description first: its exact commands are shown and only [`run`] executes
//! them, after somebody has said yes. Root work goes through `pkexec`, so the
//! only thing ever typed is a password.

mod dismissed;
mod fixes;
mod probe;
mod rows;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

pub use dismissed::Dismissed;
pub use probe::Probed;
pub use fixes::{Fix, everything, install_all};

use crate::about;

/// How bad a finding is. The order is the order they are shown in: what is
/// broken first, what is merely worth knowing last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Fail,
    Warn,
    Info,
    Ok,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Fail => "FAIL",
            Status::Warn => "WARN",
            Status::Info => "INFO",
            Status::Ok => "OK",
        }
    }

    /// Whether it is something to do rather than something to know.
    pub fn is_problem(self) -> bool {
        matches!(self, Status::Fail | Status::Warn)
    }
}

/// One thing the scan looked at.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub status: Status,
    /// Worth interrupting somebody over the first time it is seen: a missing
    /// package, or a privileged half left behind by an update.
    pub prompt: bool,
    pub fix: Option<Fix>,
}

/// What one of the privileged halves under `system/` is at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version {
    /// What the checkout has.
    pub repo: i64,
    /// What is installed.
    pub installed: i64,
    /// Whether its unit is enabled, which is how "installed at all" is told.
    pub enabled: bool,
}

/// Everything one scan found.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub rows: Vec<Row>,
    /// The privileged halves by directory name, for the startup prompt.
    pub halves: HashMap<String, Version>,
}

impl Report {
    /// Scans are ordered by severity. Borrow the three display groups without
    /// allocating separate lists on every redraw.
    pub fn sections(&self) -> (&[Row], &[Row], &[Row]) {
        let (issues, rest) = self.rows.split_at(self.rows.partition_point(|row| row.status.is_problem()));
        let (notes, passed) = rest.split_at(rest.partition_point(|row| row.status == Status::Info));
        (issues, notes, passed)
    }

    pub fn problems(&self) -> usize {
        self.rows.iter().filter(|row| row.status.is_problem()).count()
    }

    /// The packages the machine is missing, in the order they were found.
    pub fn packages(&self) -> impl Iterator<Item = &String> {
        self.rows.iter().filter_map(|row| row.fix.as_ref()?.pkg.as_ref())
    }

    pub fn missing_packages(&self) -> Vec<String> {
        self.packages().cloned().collect()
    }

    /// The privileged halves that are installed but out of date.
    pub fn outdated_halves(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter(|row| row.prompt && row.id.starts_with("roothalf-"))
            .filter_map(|row| row.fix.as_ref()?.dir.clone())
            .collect()
    }

    /// Whether a fix that needs a password could even ask for one.
    pub fn polkit_missing(&self) -> bool {
        self.rows.iter().any(|row| row.id == "polkit-agent" && row.status == Status::Fail)
    }

    pub fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }
}

/// What the caller needs from a scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// An explicit request for the complete diagnostic report.
    Asked,
    /// Just the findings used by the setup prompt after startup.
    Unasked,
}

/// Runs the blocking probe off the UI thread when called by the shell.
pub fn scan(pace: Pace) -> Report {
    let checkout = about::checkout();
    let script = checkout.join("assets/systemcheck-probe.sh");
    let binaries: Vec<&str> = rows::BINARIES.iter().map(|needed| needed.binary).collect();
    let mut probe = Command::new("bash");
    // Keep the old argument positions during an in-place update.
    probe.arg(&script).arg(&checkout).arg("").arg(binaries.join(" "));
    if pace == Pace::Unasked {
        probe.arg("--startup");
        out_of_the_way(&mut probe);
    }
    checked_report(probe.output(), &checkout, pace)
}

fn checked_report(output: std::io::Result<std::process::Output>, checkout: &Path, pace: Pace) -> Report {
    let unavailable = |reason: String| Report {
        rows: vec![rows::say("probe", "System scan could not finish", reason, Status::Fail)],
        ..Report::default()
    };
    let output = match output {
        Ok(output) if output.status.success() => output,
        Ok(output) => return unavailable(format!("The system check stopped with {}. Try scanning again.", output.status)),
        Err(error) => return unavailable(format!("Could not start the system check. {error}")),
    };
    let printed = String::from_utf8_lossy(&output.stdout);
    let probed = Probed::read(&printed);
    if !rows::complete(&probed, pace) {
        return unavailable("Some checks returned no result. Check the shell installation and scan again.".to_owned());
    }
    report(probed, checkout, pace, crate::features::is_laptop())
}

fn report(probed: Probed, checkout: &Path, pace: Pace, laptop: bool) -> Report {
    let mut rows = match pace {
        Pace::Asked => rows::all(&probed, checkout, laptop),
        Pace::Unasked => rows::startup(&probed, checkout, laptop),
    };
    // Problems first, untouchable notes next, what is well last.
    rows.sort_by_key(|row| row.status);
    Report { rows, halves: probed.halves }
}

/// Has `command`, and everything it starts, run only when nothing else wants
/// the processor, and read the disk after everything else. Even the smaller
/// startup probe can compete with the first apps opened after login.
///
/// A scheduling class rather than a nice value: ananicy, which CachyOS runs,
/// re-nices every `bash` it sees, and would undo a nice the moment it was set.
fn out_of_the_way(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    // Best effort at its lowest, not idle: an idle one waits for as long as
    // anything else reads the disk, which a game loading does for minutes.
    const BEST_EFFORT_LOWEST: libc::c_int = (2 << 13) | 7;
    // SAFETY: two system calls about the child itself, between fork and exec;
    // neither allocates nor takes a lock.
    unsafe {
        command.pre_exec(|| {
            let param = libc::sched_param { sched_priority: 0 };
            libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
            libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, BEST_EFFORT_LOWEST);
            Ok(())
        });
    }
}

/// Runs a staged fix, handing each line of its output to `line` as it
/// arrives. Blocking; returns what it exited with, or -1 when it could not
/// be started at all.
pub fn run(fix: &Fix, started: impl FnOnce(u32), line: impl Fn(&str) + Sync) -> i32 {
    let Some((program, args)) = fix.exec.split_first() else { return -1 };
    let mut command = Command::new(program);
    command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(env) = &fix.env {
        command.env("CAELESTIA_FIX", env);
    }
    let Ok(mut running) = command.spawn() else {
        line("could not start the fix");
        return -1;
    };
    started(running.id());

    // Drain both pipes concurrently. The worker already owns this thread,
    // so only the second pipe needs another one. Neither needs a line queue.
    std::thread::scope(|scope| {
        if let Some(stderr) = running.stderr.take() {
            scope.spawn(|| relay(stderr, &line));
        }
        if let Some(stdout) = running.stdout.take() {
            relay(stdout, &line);
        }
    });
    running.wait().ok().and_then(|status| status.code()).unwrap_or(-1)
}

/// Stops a fix that is stuck — nearly always on a password prompt that can
/// never appear, because there is no agent to draw it.
///
/// What is killed is the plain `sh` wrapper, not `pkexec`: `pkexec` is
/// setuid, so nothing here can signal it. A script already past the password
/// finishes root-side, which is safe because they are all short and each
/// step is its own.
pub fn stop(pid: u32) {
    let _ = Command::new("kill").arg(pid.to_string()).status();
}

/// Reuse the read buffer. An invalid byte in one message must not close
/// the pipe and lose all subsequent messages.
fn relay(stream: impl std::io::Read, line: impl Fn(&str)) {
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::new();
    while let Ok(1..) = reader.read_until(b'\n', &mut bytes) {
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
        }
        line(&String::from_utf8_lossy(&bytes));
        bytes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn relay_preserves_empty_lines_and_recovers_after_invalid_text() {
        let lines = Mutex::new(Vec::new());
        relay(&b"\r\none\n\xff\ntwo\r"[..], |line| lines.lock().unwrap().push(line.to_owned()));
        assert_eq!(*lines.lock().unwrap(), ["", "one", "\u{fffd}", "two\r"]);
    }

    #[test]
    fn both_repair_streams_finish_before_the_exit_status() {
        let fix = fixes::user("Test", "", vec![
            "printf 'out\\n'; printf 'err\\n' >&2; exit 23".to_string(),
        ]);
        let lines = Mutex::new(Vec::new());
        let code = run(&fix, |pid| assert!(pid > 0), |line| lines.lock().unwrap().push(line.to_owned()));
        let mut lines = lines.into_inner().unwrap();
        lines.sort();
        assert_eq!(lines, ["err", "out"]);
        assert_eq!(code, 23);
    }

    #[test]
    fn findings_are_ordered_worst_first() {
        let mut statuses = vec![Status::Ok, Status::Info, Status::Fail, Status::Warn];
        statuses.sort();
        assert_eq!(statuses, vec![Status::Fail, Status::Warn, Status::Info, Status::Ok]);
    }

    #[test]
    fn notes_neither_require_action_nor_count_as_passed() {
        let mut report = Report::default();
        for status in [Status::Fail, Status::Warn, Status::Info, Status::Ok] {
            report.rows.push(Row {
                id: String::new(), name: String::new(), detail: String::new(), status, prompt: false, fix: None,
            });
        }
        let (issues, notes, passed) = report.sections();
        assert_eq!(issues.len(), report.problems());
        assert_eq!((issues.len(), notes.len(), passed.len()), (2, 1, 1));
        assert_eq!(notes[0].status, Status::Info);
        assert_eq!(passed[0].status, Status::Ok);
    }

    #[test]
    fn failed_or_truncated_probes_do_not_offer_repairs() {
        for pace in [Pace::Asked, Pace::Unasked] {
            for output in [
                Err(std::io::Error::other("no probe")),
                Command::new("sh").args(["-c", "printf 'bin|wl-copy|missing\\n'; exit 9"]).output(),
                Command::new("sh").args(["-c", "printf 'bin|wl-copy|missing\\n'"]).output(),
            ] {
                let report = checked_report(output, Path::new("/checkout"), pace);
                assert_eq!(report.problems(), 1);
                assert_eq!(report.rows.len(), 1);
                let row = report.row("probe").unwrap();
                assert!(row.fix.is_none() && !row.prompt);
                assert!(report.missing_packages().is_empty() && report.outdated_halves().is_empty());
            }
        }
    }

    #[test]
    fn startup_preserves_package_order_and_only_prompts_for_installed_upgrades() {
        let mut records = String::from("sandrunner|ok|ok\npkg|xdg-desktop-portal-hyprland|ok\npkg|qt6-wayland|missing\n");
        records.push_str("ver|max-perf|4|2|1\nver|anti-heat|4|4|1\nver|redwall|3|1|0\n");
        for needed in rows::BINARIES {
            let state = match needed.binary {
                "wl-copy" | "notify-send" | "brightnessctl" => "missing",
                _ => "ok",
            };
            records.push_str(&format!("bin|{}|{state}\n", needed.binary));
        }
        let startup = Probed::read(&records);
        assert!(rows::complete(&startup, Pace::Unasked));
        assert!(!rows::complete(&startup, Pace::Asked));
        let full = format!("{records}pipewire|inactive\n");
        assert!(rows::complete(&Probed::read(&full), Pace::Asked));
        assert!(!rows::complete(&Probed::read(&full.replace("bin|wl-copy|missing", "")), Pace::Asked));
        let scan = |laptop| report(Probed::read(&records), Path::new("/checkout"), Pace::Unasked, laptop);
        let desktop = scan(false);
        assert_eq!(desktop.missing_packages(), ["wl-clipboard", "qt6-wayland", "libnotify"]);
        assert_eq!(desktop.outdated_halves(), ["max-perf"]);
        assert_eq!(desktop.halves["max-perf"].repo, 4);
        assert!(desktop.row("sandrunner").is_some());
        assert!(desktop.row("shell-updates").is_none());
        assert!(desktop.row("hypr-config").is_none());
        assert_eq!(scan(true).missing_packages(), ["wl-clipboard", "qt6-wayland", "libnotify", "brightnessctl"]);
    }

    /// Not part of the run: the scan shells out to the whole machine and
    /// takes the better part of a minute. `cargo test -p cae-core
    /// the_scan_answers -- --ignored --nocapture` is the way to look at what
    /// this machine says.
    #[test]
    #[ignore = "runs the real probe on this machine"]
    fn the_scan_answers_on_this_machine() {
        let report = scan(Pace::Asked);
        for row in &report.rows {
            println!("{:>4} {:<52} {}", row.status.word(), row.name, row.fix.as_ref().map_or("", |fix| fix.label.as_str()));
        }
        println!("\n{} rows, {} problems", report.rows.len(), report.problems());
        assert!(!report.rows.is_empty());
    }
}
