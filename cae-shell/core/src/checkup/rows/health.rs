//! Machine health checks. Append in display order so equally severe
//! findings keep their order through the report's stable sort.

use std::path::Path;

use crate::services::ModeFlag;
use super::{Probed, Row, Status, fixes, from_checkout, say};

pub(super) fn append(rows: &mut Vec<Row>, probed: &Probed, checkout: &Path, laptop: bool) {
    rows.push(failed_units(probed));
    rows.push(disk(probed));
    audio(rows, probed, checkout);
    diagnostics(rows, probed);
    maintenance(rows, probed, checkout, laptop);
    rows.push(match probed.first("face") {
        "ok" => say("face", "Avatar set", "The dashboard's user card has a picture", Status::Ok),
        _ => say("face", "No avatar (~/.face)", "Cosmetic: click the avatar in the dashboard to set one", Status::Info),
    });
}

fn failed_units(probed: &Probed) -> Row {
    let (system, user) = (probed.count("failed", 0), probed.count("userfailed", 0));
    if system + user > 0 {
        let names = format!("{} {}", probed.at("failed", 1), probed.at("userfailed", 1)).trim().to_string();
        let mut commands = Vec::new();
        if user > 0 {
            commands.push("systemctl --user reset-failed".to_string());
        }
        if system > 0 {
            commands.push("pkexec systemctl reset-failed".to_string());
        }
        say(
            "failed-units",
            format!("{} systemd units failed", system + user),
            format!("{names} — check them with `systemctl status <unit>`; the quick fix only clears the failed markers, it does not repair the services"),
            Status::Warn,
        )
        .fixed_by(fixes::user(
            "Clear",
            "Clears systemd's failed-unit markers (user units directly, system units through pkexec). Purely cosmetic: the services themselves are not repaired and will show up again if they fail again.",
            commands,
        ))
    } else {
        say("failed-units", "No failed systemd units", "System and user managers are clean", Status::Ok)
    }
}

fn disk(probed: &Probed) -> Row {
    let full = probed.count("disk", 0);
    say(
        "disk-root",
        if full >= 90 { format!("Root filesystem {full}% full") } else { format!("Root filesystem at {full}%") },
        if full >= 90 { "Things start failing in odd ways when / fills up — free some space" } else { "Plenty of room" },
        if full >= 95 {
            Status::Fail
        } else if full >= 90 {
            Status::Warn
        } else {
            Status::Ok
        },
    )
}

fn audio(rows: &mut Vec<Row>, probed: &Probed, checkout: &Path) {
    let audio = probed.first("pipewire") == "active";
    rows.push(if audio {
        say("pipewire", "PipeWire running", "Audio stack is up", Status::Ok)
    } else {
        say("pipewire", "PipeWire not running", "No audio and no visualiser without it", Status::Fail).fixed_by(fixes::user(
            "Start",
            "Staged: checks each audio unit exists, unmasks if needed, then enables and starts pipewire, pipewire-pulse and wireplumber.",
            vec![format!("{} --user pipewire.service pipewire-pulse.service wireplumber.service", from_checkout(checkout, "system/repair/service.sh"))],
        ))
    });

    let duplicates = probed.first("dupsinks").trim();
    rows.push(if duplicates.is_empty() {
        say("dup-sinks", "No duplicate audio sinks", "Each output device appears once", Status::Ok)
    } else {
        say(
            "dup-sinks",
            "Duplicate audio sinks",
            format!("{duplicates} — the same device shows up twice (usually a stale ALSA/PipeWire profile); restarting the audio stack rebuilds the device list"),
            Status::Warn,
        )
        .fixed_by(fixes::user(
            "Restart audio",
            "Restarts pipewire, pipewire-pulse and wireplumber, one at a time with a check after each. Audio cuts out for a second or two; apps reconnect by themselves.",
            vec![format!("{} --user --restart pipewire.service pipewire-pulse.service wireplumber.service", from_checkout(checkout, "system/repair/service.sh"))],
        ))
    });
}

fn diagnostics(rows: &mut Vec<Row>, probed: &Probed) {
    let broken_locale = probed.first("locale") == "bad";
    rows.push(say(
        "locale",
        if broken_locale { "Broken locale configuration" } else { "Locale configuration valid" },
        if broken_locale {
            "`locale` prints errors — apps misbehave with unset locales. Uncomment your locale in /etc/locale.gen, run locale-gen, and set LANG in /etc/locale.conf — machine-specific, so no automatic fix"
        } else {
            "locale reports no errors"
        },
        if broken_locale { Status::Warn } else { Status::Ok },
    ));

    let synced = probed.first("ntp") != "no";
    rows.push(if synced {
        say("ntp", "Clock synchronisation on", "systemd-timesyncd keeps the clock right", Status::Ok)
    } else {
        say("ntp", "Clock synchronisation off", "A drifting clock breaks TLS and package signatures eventually", Status::Info).fixed_by(fixes::root(
            "Enable",
            "Runs timedatectl set-ntp true, turning on systemd's time synchronisation.",
            vec!["timedatectl set-ntp true".to_string()],
        ))
    });

    let errors = probed.count("journal", 0);
    rows.push(if errors > 0 {
        say(
            "journal-errors",
            format!("{errors} error-level journal entries this boot"),
            "Not all are serious — read them with `journalctl -b -p err`",
            Status::Info,
        )
    } else {
        say("journal-errors", "No error-level journal entries this boot", "journalctl -b -p err is empty", Status::Ok)
    });

    let dumps = probed.count("coredumps", 0);
    if dumps > 0 {
        rows.push(say(
            "coredumps",
            format!("{dumps} application crashes in the last 24h"),
            "Something is segfaulting — `coredumpctl list --since -24h` names it",
            Status::Info,
        ));
    }
}

fn maintenance(rows: &mut Vec<Row>, probed: &Probed, checkout: &Path, laptop: bool) {
    if probed.count("swap", 0) == 0 {
        rows.push(say(
            "swap",
            "No swap or zram configured",
            "Under memory pressure the kernel kills apps instead of paging — install zram-generator for compressed in-RAM swap (the CachyOS default)",
            Status::Warn,
        ));
    }

    if probed.at("fstrim", 1) == "1" && probed.at("fstrim", 0) != "1" {
        rows.push(
            say("fstrim", "SSD TRIM timer disabled", "Without weekly TRIM the SSD slows down as it fills and wears faster", Status::Warn).fixed_by(fixes::root(
                "Enable",
                "Staged: verifies the fstrim.timer unit exists (reinstalls util-linux if not), then enables the weekly TRIM timer. No data is touched.",
                vec![format!("{} --pkg util-linux fstrim.timer", from_checkout(checkout, "system/repair/service.sh"))],
            )),
        );
    }

    if probed.first("rtkit") == "inactive" {
        rows.push(
            say("rtkit", "rtkit daemon not running", "PipeWire cannot get realtime priority without it — audio crackles under load", Status::Info).fixed_by(fixes::root(
                "Enable",
                "Staged: installs the rtkit package if it is missing, then enables and starts rtkit-daemon, which grants PipeWire realtime scheduling priority.",
                vec![format!("{} --pkg rtkit rtkit-daemon.service", from_checkout(checkout, "system/repair/service.sh"))],
            )),
        );
    }

    if laptop && probed.first("governor") == "performance" && !ModeFlag::MaxPerf.enabled() {
        rows.push(
            say(
                "governor",
                "CPU governor pinned to performance",
                "Max-perf is off but the governor is still \"performance\" — clocks stay high and the battery drains for nothing",
                Status::Info,
            )
            .fixed_by(fixes::user(
                "Rebalance",
                "Sets the power profile back to balanced, which restores the normal governor.",
                vec!["powerprofilesctl set balanced".to_string()],
            )),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_unit_repairs_only_address_managers_with_failures() {
        let user = "systemctl --user reset-failed";
        let system = "pkexec systemctl reset-failed";
        for (fields, commands) in [
            ("userfailed|2|a b", vec![user]),
            ("failed|1|c", vec![system]),
            ("userfailed|2|a b\nfailed|1|c", vec![user, system]),
        ] {
            let row = failed_units(&Probed::read(fields));
            assert_eq!(row.status, Status::Warn);
            assert_eq!(row.fix.unwrap().commands, commands);
        }
        assert!(failed_units(&Probed::default()).fix.is_none());
    }

    #[test]
    fn disk_thresholds_match_the_message() {
        for (full, status) in [(89, Status::Ok), (90, Status::Warn), (94, Status::Warn), (95, Status::Fail)] {
            let row = disk(&Probed::read(&format!("disk|{full}")));
            assert_eq!(row.status, status);
            assert_eq!(row.name.ends_with("full"), status.is_problem());
        }
    }
}
