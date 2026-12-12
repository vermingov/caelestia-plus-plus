//! Package manager diagnostics and explicit repair choices.

use std::path::Path;

use super::{BINARIES, Probed, Row, Status, fixes, from_checkout, say};

pub(super) fn rows(probed: &Probed, checkout: &Path) -> Vec<Row> {
    let mut rows = Vec::new();
    let stale_lock = probed.first("paclock") == "stale";
    rows.push(if stale_lock {
        say("pacman-lock", "Stale pacman database lock", "db.lck exists but no pacman process is running — every install will fail until it is removed", Status::Fail)
            .fixed_by(fixes::root(
                "Remove",
                "Deletes /var/lib/pacman/db.lck. Safe only because the scan verified no pacman process is running right now.",
                vec!["rm /var/lib/pacman/db.lck".to_string()],
            ))
    } else {
        say("pacman-lock", "Pacman database unlocked", "No leftover db.lck", Status::Ok)
    });

    let corrupt = probed.count("corrupt", 0);
    rows.push(if corrupt > 0 {
        say(
            "corrupt-pkgs",
            format!("{corrupt} packages have missing files"),
            format!("{} — files these packages installed are gone from disk; reinstalling restores them", probed.at("corrupt", 1)),
            Status::Warn,
        )
        .fixed_by(fixes::pacman(
            "Reinstall",
            "Reinstalls the affected packages with pacman, restoring their missing files. Configs in /etc marked as backup files are preserved by pacman.",
            vec!["p=$(LC_ALL=C pacman -Qk 2>&1 >/dev/null | awk -F': ' '/No such file or directory/ {print $2}' | sort -u); [ -n \"$p\" ] && pacman -S --noconfirm $p || echo 'nothing missing anymore'".to_string()],
        ))
    } else {
        say("corrupt-pkgs", "All package files present", "pacman -Qk finds nothing missing", Status::Ok)
    });

    let orphans = probed.count("orphans", 0);
    rows.push(if orphans > 0 {
        let kept = BINARIES.iter().map(|want| want.package).collect::<Vec<_>>().join(" ");
        say(
            "orphans",
            format!("{orphans} orphaned packages"),
            format!(
                "Installed as dependencies, no longer needed by anything: {}{}",
                probed.at("orphans", 1),
                if orphans > 10 { "…" } else { "" }
            ),
            Status::Info,
        )
        .fixed_by(fixes::pacman(
            "Remove",
            "First marks everything the shell itself needs as explicitly installed (so it can never be swept), then removes the remaining orphans and their unneeded dependencies.",
            vec![
                format!("pacman -D --asexplicit {kept} qt6-wayland xdg-desktop-portal-hyprland hyprpolkitagent pacman-contrib >/dev/null 2>&1 || true"),
                "o=$(pacman -Qtdq); [ -n \"$o\" ] && pacman -Rns --noconfirm $o || echo 'nothing left to remove'".to_string(),
            ],
        ))
    } else {
        say("orphans", "No orphaned packages", "pacman -Qtdq is empty", Status::Ok)
    });

    let cache = probed.count("paccache", 0);
    if cache >= 8 {
        let cleaner = probed.at("paccache", 1) == "1";
        let row = say(
            "pac-cache",
            format!("Package cache is {cache} GiB"),
            if cleaner {
                "Old package versions pile up in /var/cache/pacman/pkg".to_string()
            } else {
                "Old package versions pile up in /var/cache/pacman/pkg — install pacman-contrib for the paccache cleaner".to_string()
            },
            Status::Info,
        );
        rows.push(if cleaner {
            row.fixed_by(fixes::pacman(
                "Clean",
                "Deletes cached package files except the two most recent versions of each package. Installed software is not affected.",
                vec!["command -v paccache >/dev/null || pacman -S --needed --noconfirm pacman-contrib".to_string(), "paccache -rk2".to_string()],
            ))
        } else {
            row
        });
    }

    let on_cachy = probed.first("osid") == "cachyos";
    let foreign = probed.count("foreignrepo", 0);
    if foreign > 0 {
        rows.push(
            say(
                "foreign-repo",
                if on_cachy {
                    format!("{foreign} AUR packages have CachyOS repo builds")
                } else {
                    format!("{foreign} foreign packages have repo builds")
                },
                format!(
                    "{}— the repo versions update with the system{}",
                    probed.at("foreignrepo", 1),
                    if on_cachy { " and CachyOS ships them compiler-optimized (v3/znver) — free speedup over the local AUR builds" } else { "" }
                ),
                Status::Info,
            )
            .fixed_by(fixes::pacman(
                "Switch",
                "Replaces each locally-built AUR package with the repo build of the same name. Versions may differ slightly; the packages themselves stay installed. caelestia++ and -debug packages are excluded.",
                vec![format!("{} --switch", from_checkout(checkout, "system/repair/foreign.sh"))],
            )),
        );
    }

    let kernel = probed.first("kernel").to_string();
    if on_cachy && !kernel.contains("cachyos") {
        rows.push(say(
            "cachy-kernel",
            "Not running a CachyOS kernel",
            format!("Running {kernel} — the linux-cachyos kernel carries the scheduler and compiler tuning this distro is about. Install it and reboot into it (boot entries update automatically)"),
            Status::Info,
        ));
    }
    if on_cachy && probed.count("cachyrepos", 0) == 0 {
        rows.push(say(
            "cachy-repos",
            "CachyOS repositories missing from pacman.conf",
            "All packages come from plain Arch repos — no optimized builds at all. Re-add them with the cachyos-repo script from the CachyOS wiki",
            Status::Warn,
        ));
    }

    if probed.first("dbage") == "stale" {
        rows.push(
            say(
                "pacman-db",
                "Package databases older than two weeks",
                "Sync databases have not been refreshed in 14+ days — installs pull outdated versions and fixes here may target stale packages",
                Status::Info,
            )
            .fixed_by(fixes::pacman(
                "Update system",
                "Runs a full system upgrade. This updates every package, can take a while, and is the only safe way to refresh the databases (a plain -Sy risks a partial upgrade). Review the system afterwards.",
                vec!["pacman -Syu --noconfirm".to_string()],
            )),
        );
    }

    let pacnew = probed.count("pacnew", 0);
    if pacnew > 0 {
        rows.push(say(
            "pacnew",
            format!("{pacnew} unmerged .pacnew/.pacsave files"),
            format!("{}— package updates shipped new default configs you have not merged; run `pacdiff` in a terminal to review them. Merging is judgment work, so no automatic fix", probed.at("pacnew", 1)),
            Status::Warn,
        ));
    }
    rows
}
