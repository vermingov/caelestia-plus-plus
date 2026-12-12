//! What each thing the probe looked at means.
//!
//! One function per group, in the order they are read: what the shell needs
//! to run, what Caelestia++ itself is at, the compositor, then the machine.
//! The setup prompt uses only the groups it needs.

mod desktop;
mod files;
mod health;
mod packages;

use std::path::Path;

use super::fixes::{self, Fix, from_checkout};
use super::{Pace, Probed, Row, Status};
use crate::updates;

/// A program the shell shells out to, the package that brings it, and what
/// stops working without it.
pub struct Needed {
    pub binary: &'static str,
    pub package: &'static str,
    pub why: &'static str,
    pub severity: Status,
    /// Nothing a desktop has a use for.
    pub laptop_only: bool,
}

const fn needed(binary: &'static str, package: &'static str, why: &'static str, severity: Status) -> Needed {
    Needed { binary, package, why, severity, laptop_only: false }
}

pub const BINARIES: [Needed; 12] = [
    needed("wl-copy", "wl-clipboard", "Clipboard: screenshots, colour picker, console copy", Status::Fail),
    needed("nmcli", "networkmanager", "Network status and wifi connections in the bar", Status::Fail),
    needed("python3", "python", "Shell helper scripts", Status::Fail),
    needed("notify-send", "libnotify", "Desktop notifications from shell actions", Status::Warn),
    needed("powerprofilesctl", "power-profiles-daemon", "Power profile switching (battery popout, Dynamic, Maximum performance)", Status::Warn),
    needed("ddcutil", "ddcutil", "Brightness control for external monitors", Status::Warn),
    Needed { laptop_only: true, ..needed("brightnessctl", "brightnessctl", "Brightness control for the internal display", Status::Warn) },
    needed("gpu-screen-recorder", "gpu-screen-recorder", "Screen recording from the utilities drawer", Status::Warn),
    needed("swappy", "swappy", "Screenshot annotation", Status::Warn),
    needed("xmllint", "libxml2", "Weather and metadata parsing", Status::Warn),
    needed("bwrap", "bubblewrap", "sandrunner: the fake-root sandbox itself", Status::Warn),
    needed("fuse-overlayfs", "fuse-overlayfs", "sandrunner: writable throwaway system view (read-only fallback without it)", Status::Warn),
];

/// The privileged halves under `system/`, and how each is allowed to be
/// missing.
struct Half {
    dir: &'static str,
    name: &'static str,
    /// Only ever flagged for being out of date, never for being absent:
    /// something installed from its own page, or from a machine that has no
    /// use for it.
    upgrade_only: bool,
}

/// Anything that is the shell asking a question of itself, so the words stay
/// in one place.
const OURS: &str = "Caelestia++";

pub(super) fn say(id: &str, name: impl Into<String>, detail: impl Into<String>, status: Status) -> Row {
    Row { id: id.to_string(), name: name.into(), detail: detail.into(), status, prompt: false, fix: None }
}

impl Row {
    fn fixed_by(mut self, fix: Fix) -> Row {
        self.fix = Some(fix);
        self
    }

    /// Worth saying unasked the first time it is found.
    fn worth_interrupting(mut self) -> Row {
        self.prompt = true;
        self
    }
}

const PORTAL_PACKAGES: [&str; 2] = ["xdg-desktop-portal-hyprland", "qt6-wayland"];

/// An absent record is not proof of a missing dependency. Both probes
/// report every binary and portal package. Only a full scan reaches audio.
pub(super) fn complete(probed: &Probed, pace: Pace) -> bool {
    let reported = |key: &str| matches!(probed.first(key), "ok" | "missing");
    reported("sandrunner")
        && BINARIES.iter().all(|want| reported(&format!("bin.{}", want.binary)))
        && PORTAL_PACKAGES.iter().all(|pkg| reported(&format!("pkg.{pkg}")))
        && (pace == Pace::Unasked || matches!(probed.first("pipewire"), "active" | "inactive"))
}

/// Keep the same package and version rules as a full scan, including
/// restoring the user-level link after an update by git pull.
pub fn startup(probed: &Probed, checkout: &Path, laptop: bool) -> Vec<Row> {
    let mut rows = binaries(probed, laptop);
    rows.extend(privileged_halves(probed, checkout, laptop));
    rows.push(sandrunner(probed, checkout));
    rows.extend(portal_packages(probed));
    rows
}

/// Every finding, in the order the groups are written below.
pub fn all(probed: &Probed, checkout: &Path, laptop: bool) -> Vec<Row> {
    let mut rows = dependencies(probed, checkout, laptop);
    rows.extend(quickshell(probed, checkout));
    rows.extend(caelestia(probed, checkout, laptop));
    rows.extend(compositor(probed));
    rows.extend(packages::rows(probed, checkout));
    health::append(&mut rows, probed, checkout, laptop);
    if let Some(home) = std::env::var_os("HOME") {
        let home = Path::new(&home);
        rows.extend(desktop::entries(checkout, home));
        rows.extend(files::paths(home));
    }
    rows
}

// -- What the shell needs to run -------------------------------------------

fn binaries(probed: &Probed, laptop: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for want in BINARIES.iter().filter(|want| !want.laptop_only || laptop) {
        let there = probed.first(&format!("bin.{}", want.binary)) == "ok";
        let name = if there { format!("{} installed", want.package) } else { format!("{} missing", want.package) };
        let row = say(&format!("bin-{}", want.binary), name, want.why, if there { Status::Ok } else { want.severity });
        rows.push(if there { row } else { row.fixed_by(fixes::install(want.package)).worth_interrupting() });
    }
    rows
}

fn dependencies(probed: &Probed, checkout: &Path, laptop: bool) -> Vec<Row> {
    let mut rows = binaries(probed, laptop);
    let conflicts = probed.first("pmconflict").trim();
    if probed.first("bin.powerprofilesctl") == "ok" {
        rows.push(power_daemon(probed, checkout, conflicts));
    }
    if !conflicts.is_empty() {
        rows.push(say(
            "pm-conflict",
            "Conflicting power manager installed",
            format!(
                "{conflicts} fights power-profiles-daemon over the same hardware knobs — the daemon often gets masked or fails to start (dbus NoReply). Keep one: either remove {conflicts}, or remove power-profiles-daemon. Your call, so no automatic fix."
            ),
            Status::Warn,
        ));
    }
    rows
}

fn power_daemon(probed: &Probed, checkout: &Path, conflicts: &str) -> Row {
    let active = probed.first("ppd") == "active";
    if active {
        return say("ppd-service", "power-profiles-daemon running", "The daemon behind power profile switching", Status::Ok);
    }
    let enabled = probed.at("ppdunit", 0);
    let state = format!("unit state: {} / {}", if enabled.is_empty() { "?" } else { enabled }, {
        let active = probed.at("ppdunit", 1);
        if active.is_empty() { "?" } else { active }
    });
    let missing = ["not-found", "No such file", "could not be found"].iter().any(|said| enabled.contains(said));
    let cause = if missing {
        "service unit not found — the powerprofilesctl tool is present but the daemon package half is not; dbus activation times out with NoReply".to_string()
    } else if enabled.contains("masked") {
        "unit is masked, usually by another power tool — dbus activation times out with NoReply".to_string()
    } else if !conflicts.is_empty() {
        format!("likely blocked by {conflicts} (see the conflict finding)")
    } else {
        "the daemon behind power profile switching is not active".to_string()
    };
    say("ppd-service", "power-profiles-daemon not running", format!("{cause} — {state}"), Status::Warn).fixed_by(fixes::root(
        "Repair",
        "Runs a staged repair that diagnoses as it goes and only applies what the diagnosis calls for: installs or reinstalls the package if it or its unit is missing, unmasks the unit, stops and disables conflicting power daemons it finds (tlp, tuned, tuned-ppd, auto-cpufreq, laptop-mode — they cause exactly this failure), then starts the service and verifies it answers on D-Bus. On failure it prints the daemon's own journal.",
        vec![from_checkout(checkout, "system/repair/power-profiles.sh")],
    ))
}

// -- Quickshell, while there still is one ----------------------------------

fn quickshell(probed: &Probed, checkout: &Path) -> Vec<Row> {
    let mut rows = Vec::new();
    // No legacy probe is expected on a standalone installation.
    let starts = match probed.first("qsbin") {
        "ok" => true,
        "broken" => false,
        _ => return Vec::new(),
    };
    let why = probed.at("qsbin", 1);
    rows.push(if starts {
        say("qs-binary", "quickshell starts", "The installed qs binary loads against the current Qt", Status::Ok)
    } else {
        say(
            "qs-binary",
            "quickshell cannot start",
            format!(
                "The next login comes up without the QML shell: a Qt update moved private symbols the prebuilt quickshell links against ({}). Rebuilding it against the installed Qt fixes it for good.",
                if why.is_empty() { "undefined symbol" } else { why }
            ),
            Status::Fail,
        )
        .worth_interrupting()
        .fixed_by(fixes::root(
            "Rebuild",
            "Runs system/quickshell/install.sh as root: installs the build dependencies with pacman, builds quickshell from source as your user (a few minutes — output streams here), installs it pinned via IgnorePkg, and files the shell as a foreground process for ananicy.",
            vec![format!("{} --force", from_checkout(checkout, "system/quickshell/install.sh"))],
        ))
    });

    let niceness = probed.count("qsnice", 0);
    if niceness > 0 {
        let ananicy = probed.at("qsnice", 1) == "active";
        let detail = if ananicy {
            "ananicy-cpp files the shell under its Service class, so the bar and panels get starved whenever something heavy runs. A rule override puts it back at foreground priority."
        } else {
            "Something started the shell with a lowered priority, so the bar and panels get starved whenever something heavy runs."
        };
        let row = say("qs-nice", format!("Shell runs at background priority (nice {niceness})"), detail, Status::Warn);
        rows.push(if ananicy {
            row.fixed_by(fixes::root(
                "Fix",
                "Installs /etc/ananicy.d/zz-caelestia/quickshell.rules (foreground priority) and reloads ananicy-cpp. The rule applies from the shell's next start.",
                vec![from_checkout(checkout, "system/quickshell/install.sh")],
            ))
        } else {
            row
        });
    }
    rows
}

// -- Caelestia++ itself ----------------------------------------------------

fn privileged_halves(probed: &Probed, checkout: &Path, laptop: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    let halves = [
        Half { dir: "max-perf", name: "max-perf", upgrade_only: false },
        Half { dir: "anti-heat", name: "anti-heat", upgrade_only: false },
        Half { dir: "dynamic", name: "dynamic performance", upgrade_only: laptop },
        Half { dir: "bed-mode", name: "bed mode", upgrade_only: true },
        // These two install from their own pages, so a missing one is a
        // choice rather than a fault; only a version behind is worth saying.
        Half { dir: "redguard", name: "protection", upgrade_only: true },
        Half { dir: "redwall", name: "firewall", upgrade_only: true },
    ];
    for half in halves {
        let at = probed.halves.get(half.dir).copied().unwrap_or_default();
        let id = format!("roothalf-{}", half.dir);
        let install = |label: &str| {
            fixes::root(
                label,
                &format!(
                    "Runs system/{}/install.sh from the checkout as root: copies its scripts to /usr/local/bin, its units to /etc/systemd/system, and enables the watcher unit. Overwrites previous versions of the same files only.",
                    half.dir
                ),
                vec![from_checkout(checkout, &format!("system/{}/install.sh", half.dir))],
            )
            .of_half(half.dir)
        };
        if at.enabled && at.repo > at.installed {
            rows.push(
                say(
                    &id,
                    format!("{} root half outdated (v{}, current v{})", half.name, at.installed, at.repo),
                    format!("The installed privileged half is from an older {OURS} — update to get the latest behaviour"),
                    Status::Warn,
                )
                .worth_interrupting()
                .fixed_by(install("Update")),
            );
        } else if !at.enabled && !half.upgrade_only {
            rows.push(
                say(
                    &id,
                    format!("{} root half missing", half.name),
                    format!("The {} feature stays inactive until its privileged half is installed", half.name),
                    Status::Warn,
                )
                .fixed_by(install("Install")),
            );
        } else if at.enabled {
            rows.push(say(&id, format!("{} root half installed and current", half.name), "Feature fully available", Status::Ok));
        }
    }
    rows
}

fn caelestia(probed: &Probed, checkout: &Path, laptop: bool) -> Vec<Row> {
    let mut rows = vec![match updates::summary() {
        Ok(found) if found.behind > 0 => {
            say("shell-updates", format!("{} is out", found.release), format!("{OURS} is {} commits behind it", found.behind), Status::Warn)
                .fixed_by(fixes::update_the_shell())
        }
        Ok(found) if found.release.is_empty() => say("shell-updates", "No releases published yet", "No version tags found", Status::Info),
        Ok(_) => say("shell-updates", "Shell up to date", "Checked against the newest published release", Status::Ok),
        Err(why) => say("shell-updates", "Could not check for updates", why, Status::Info),
    }];

    rows.extend(privileged_halves(probed, checkout, laptop));

    rows.push(sandrunner(probed, checkout));
    if let Some(path) = crate::paths::shell_file() && let Some(dir) = path.parent() {
        rows.extend(files::configs(dir));
    }

    let dirty = probed.count("gitdirty", 0);
    rows.push(if dirty > 0 {
        say("git-dirty", format!("Shell checkout has {dirty} modified files"), "Local edits are fine, but they can conflict with updates — no automatic action", Status::Info)
    } else {
        say("git-dirty", "Shell checkout clean", "No local modifications", Status::Ok)
    });

    let pinned = probed.first("ignpkg") == "ok";
    rows.push(if pinned {
        say("ignorepkg", "Pacman IgnorePkg set", "Repo packages won't clobber the git checkout", Status::Ok)
    } else {
        say("ignorepkg", "Pacman IgnorePkg not set", "A caelestia++ repo package could overwrite this checkout on -Syu", Status::Warn).fixed_by(fixes::root(
            "Fix",
            "Appends one IgnorePkg line to /etc/pacman.conf so system updates skip the caelestia++ packages. No other line is touched.",
            vec!["grep -q 'IgnorePkg.*caelestia' /etc/pacman.conf || printf 'IgnorePkg = caelestia++-shell caelestia++-cli\\n' >> /etc/pacman.conf".to_string()],
        ))
    });

    rows.push(match probed.first("cli") {
        "broken" => say("caelestia-cli", "caelestia CLI broken", "`caelestia --version` fails — schemes, wallpapers and recording die with it; reinstall the caelestia++-cli package", Status::Fail),
        _ => say("caelestia-cli", "caelestia CLI works", "Scheme, wallpaper and recorder plumbing available", Status::Ok),
    });

    let shell = crate::config::read(crate::config::File::Shell);
    rows.extend(files::wallpaper(&crate::launcher::config::wallpaper_dir(&shell)));
    rows
}

/// sandrunner has no privileged half: being installed is a `~/.local/bin`
/// symlink into the checkout. An update delivered by `git pull` alone never
/// runs an installer, so a missing link is simply made again here rather
/// than reported — it is ours, it is idempotent, and it points at a file
/// that is already there.
fn sandrunner(probed: &Probed, checkout: &Path) -> Row {
    match (probed.at("sandrunner", 0), probed.at("sandrunner", 1)) {
        ("ok", "missing") => say(
            "sandrunner",
            "sandrunner on PATH after next login",
            "~/.local/bin was added to your login shell's profile automatically — open a new terminal (or log in again) and `sandrunner` works",
            Status::Info,
        ),
        ("ok", _) => say("sandrunner", "sandrunner installed", "Full-simulation sandbox available as `sandrunner FILE`", Status::Ok),
        ("missing", _) => {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            if home.as_ref().is_some_and(|home| restore_link(home, checkout).is_ok()) {
                say("sandrunner", "sandrunner PATH link restored", "The ~/.local/bin symlink was missing and has been recreated", Status::Info)
            } else {
                say("sandrunner", "Could not restore sandrunner", "Check the installer and ~/.local/bin/sandrunner. Existing regular files are left in place.", Status::Warn)
            }
        }
        _ => say("sandrunner", "Could not check sandrunner", "The link check returned no result", Status::Info),
    }
}

fn restore_link(home: &Path, checkout: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::symlink;
    let target = checkout.join("system/sandrunner/sandrunner");
    std::fs::metadata(&target)?;
    let link = home.join(".local/bin/sandrunner");
    if link.is_symlink() {
        crate::paths::replace_with(&link, |temp| symlink(&target, temp))
    } else {
        std::fs::create_dir_all(home.join(".local/bin"))?;
        symlink(target, link)
    }
}

// -- The compositor and what sits beside it --------------------------------

fn portal_packages(probed: &Probed) -> Vec<Row> {
    let mut rows = Vec::new();
    for package in PORTAL_PACKAGES {
        let there = probed.first(&format!("pkg.{package}")) == "ok";
        let why = if package == "qt6-wayland" {
            "Qt apps need it to run natively on Wayland"
        } else {
            "Screen sharing and file pickers break without the Hyprland portal"
        };
        let name = if there { format!("{package} installed") } else { format!("{package} missing") };
        let row = say(&format!("pkg-{package}"), name, why, if there { Status::Ok } else { Status::Fail });
        rows.push(if there { row } else { row.worth_interrupting().fixed_by(fixes::install(package)) });
    }
    rows
}

fn compositor(probed: &Probed) -> Vec<Row> {
    let mut rows = Vec::new();
    let errors = probed.count("hyprerr", 0);
    rows.push(if errors > 0 {
        say(
            "hypr-config",
            format!("Hyprland config has {errors} errors"),
            format!("First: {} — full list via `hyprctl configerrors`; needs a manual edit", probed.at("hyprerr", 1)),
            Status::Fail,
        )
    } else {
        say("hypr-config", "Hyprland config parses clean", "hyprctl configerrors reports none", Status::Ok)
    });

    rows.extend(portal_packages(probed));

    let extra = probed.first("portals").trim();
    rows.push(if extra.is_empty() {
        say("portals-extra", "No conflicting desktop portals", "Only the Hyprland (and gtk) portals are present", Status::Ok)
    } else {
        say(
            "portals-extra",
            "Extra desktop portals installed",
            format!("{extra} — apps can pick the wrong portal and hang on start; remove them manually if you see slow app launches"),
            Status::Info,
        )
    });

    let agent = probed.first("polkitagent") == "ok";
    rows.push(if agent {
        say("polkit-agent", "Polkit agent running", "Password prompts for privileged actions work", Status::Ok)
    } else {
        say(
            "polkit-agent",
            "No polkit authentication agent running",
            "Without one, no password dialog can appear — including these quick fixes. Install one and start it with the session.",
            Status::Fail,
        )
        .fixed_by(fixes::pacman(
            "Install",
            "Installs the hyprpolkitagent package. You still need to start it with your session — that part is not automated.",
            vec!["pacman -S --needed --noconfirm hyprpolkitagent".to_string()],
        ))
    });

    let portal_up = probed.first("portalsvc") == "active";
    rows.push(if portal_up {
        say("portal-service", "Desktop portal service running", "Screen sharing and file pickers are wired up", Status::Ok)
    } else {
        say("portal-service", "Desktop portal service not running", "Flatpaks, screen sharing and file pickers break without it", Status::Warn)
    });

    let slow = probed.count("refresh", 0);
    if slow > 0 {
        rows.push(say(
            "monitor-refresh",
            format!("{slow} monitors run below their best refresh rate"),
            format!("{} — set the higher rate in your Hyprland monitor config; free smoothness", probed.at("refresh", 1)),
            Status::Info,
        ));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_probe_does_not_restore_a_link() {
        let row = sandrunner(&Probed::default(), Path::new("/checkout"));
        assert_eq!(row.name, "Could not check sandrunner");
    }

    #[test]
    fn link_repair_handles_quotes_and_leaves_existing_programs_alone() -> std::io::Result<()> {
        let home = std::env::temp_dir().join(format!("cae-link-'{}'", std::process::id()));
        std::fs::create_dir(&home)?;
        std::fs::create_dir_all(home.join("system/sandrunner"))?;
        let target = home.join("system/sandrunner/sandrunner");
        let link = home.join(".local/bin/sandrunner");
        assert!(restore_link(&home, &home).is_err());
        std::fs::write(&target, "program")?;
        restore_link(&home, &home)?;
        assert_eq!(std::fs::read_link(&link)?, target);
        restore_link(&home, &home)?;
        std::fs::remove_file(&link)?;
        std::fs::write(&link, "mine")?;
        assert!(restore_link(&home, &home).is_err());
        assert_eq!(std::fs::read(&link)?, b"mine");
        std::fs::remove_dir_all(home)
    }

    #[test]
    fn quickshell_repairs_require_a_legacy_probe() {
        let rows = |data| quickshell(&Probed::read(data), Path::new("/checkout"));
        assert!(rows("").is_empty());
        assert!(rows("qsnice|10|active").is_empty());
        assert!(rows("qsbin|unknown").is_empty());

        let healthy = rows("qsbin|ok");
        assert_eq!(healthy.len(), 1);
        assert_eq!(healthy[0].status, Status::Ok);
        assert!(healthy[0].fix.is_none());

        let broken = rows("qsbin|broken|undefined symbol\nqsnice|10|active");
        assert_eq!(broken.len(), 2);
        assert_eq!(broken[0].status, Status::Fail);
        assert_eq!(broken[1].status, Status::Warn);
        assert!(broken.iter().all(|row| row.fix.as_ref().is_some_and(|fix| fix.root)));
    }
}
