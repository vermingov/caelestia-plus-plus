//! Paths stay local. A filename can contain every separator in the text probe.

use std::fs;
use std::path::{Path, PathBuf};

use super::{Row, Status, fixes, say};

pub(super) fn configs(dir: &Path) -> Vec<Row> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<_> = entries.flatten().map(|entry| entry.path())
        .filter(|file| file.extension().is_some_and(|ext| ext == "json")
            && !file.file_name().unwrap_or_default().as_encoded_bytes().starts_with(b".")
            && file.is_file())
        .collect();
    files.sort_unstable();
    files.iter().map(|file| config(file)).collect()
}

fn config(file: &Path) -> Row {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let id = format!("cfg-{}", file.display());
    let Ok(data) = fs::read(file) else {
        return say(&id, format!("Could not read config: {name}"), file.display().to_string(), Status::Warn);
    };
    if serde_json::from_slice::<serde_json::Value>(&data).is_ok() {
        return say(&id, format!("Config valid: {name}"), file.display().to_string(), Status::Ok);
    }
    let row = say(&id, format!("Config is not valid JSON: {name}"),
        format!("{} — the shell falls back to defaults while this file is broken", file.display()), Status::Fail);
    let Some(path) = file.to_str() else { return row };
    let path = fixes::quote(path);
    row.fixed_by(fixes::user(
        "Reset",
        "Moves the broken file to .broken.bak beside it. Older backups are numbered. The shell then regenerates defaults.",
        vec![format!("mv --backup=numbered -T -- {path} {path}.broken.bak")],
    ))
}

pub(super) fn wallpaper(dir: &Path) -> Option<Row> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return None;
    }
    let row = say("wallpaper-dir", "Wallpaper directory missing",
        format!("{} does not exist — the wallpaper picker has nothing to show", dir.display()), Status::Info);
    let Some(path) = dir.to_str() else { return Some(row) };
    Some(row.fixed_by(fixes::user("Create", "Creates the empty wallpaper directory the config points at. Nothing else changes.",
        vec![format!("mkdir -p -- {}", fixes::quote(path))])))
}

pub(super) fn paths(home: &Path) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        let missing: Vec<_> = std::env::split_paths(&path)
            .filter(|dir| !dir.as_os_str().is_empty() && !dir.is_dir())
            .map(|dir| dir.display().to_string()).collect();
        if !missing.is_empty() {
            rows.push(say("path-dirs", format!("{} $PATH entries do not exist", missing.len()),
                format!("{} — every command lookup walks these dead directories; remove them from your shell profile", missing.join(" ")),
                Status::Info));
        }
    }
    let mut user = dangling(&home.join(".local/bin"));
    user.extend(dangling(&home.join("bin")));
    rows.extend(links(user, dangling(Path::new("/usr/local/bin"))));
    rows
}

/// Cap each directory separately, as the shell probe did. An inaccessible
/// target is not evidence that a link is broken.
fn dangling(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries.flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_symlink()))
        .map(|entry| entry.path())
        .filter(|path| matches!(path.try_exists(), Ok(false)))
        .take(15).collect()
}

fn links(user: Vec<PathBuf>, system: Vec<PathBuf>) -> Option<Row> {
    let count = user.len() + system.len();
    if count == 0 {
        return None;
    }
    let names = user.iter().chain(&system).map(|p| p.display().to_string()).collect::<Vec<_>>().join(" ");
    let row = say("dangling-links", format!("{count} dangling symlinks in bin directories"),
        format!("{names} — they point at nothing and shadow command lookups"), Status::Info);
    let mut commands = Vec::new();
    for (prefix, paths) in [("", user), ("pkexec ", system)] {
        if paths.is_empty() {
            continue;
        }
        let mut command = format!("{prefix}find");
        for path in paths {
            let Some(name) = path.to_str().filter(|_| path.is_absolute()) else { return Some(row) };
            command.push(' ');
            command.push_str(&fixes::quote(name));
        }
        // Recheck the individual paths at confirmation. A link may have
        // been fixed, or replaced by an ordinary file since the scan.
        command.push_str(" -maxdepth 0 -type l -xtype l -delete");
        commands.push(command);
    }
    Some(row.fixed_by(fixes::user("Remove",
        "Removes the listed links that still point at missing targets. System links go through pkexec.", commands)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    // Parse the staged command without invoking any repair utility.
    fn arguments(row: Row) -> Vec<String> {
        let fix = row.fix.unwrap();
        assert_eq!(fix.commands.len(), 1);
        let output = std::process::Command::new("sh")
            .args(["-c", &format!("set -- {}; printf '%s\\0' \"$@\"", fix.commands[0])])
            .output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().split_terminator('\0').map(str::to_owned).collect()
    }

    #[test]
    fn configuration_and_wallpaper_names_round_trip() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("cae-config-check-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let broken = dir.join("O'Brien | 写真\n$PATH.json");
        fs::write(&broken, "{")?;
        fs::write(dir.join("valid.json"), "[]")?;
        fs::write(dir.join(".ignore.json"), "invalid")?;
        fs::create_dir(dir.join("dir.json"))?;
        let mut rows = configs(&dir);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].status, Status::Ok);
        assert!(rows[1].fix.is_none());
        let file = broken.to_str().unwrap();
        assert_eq!(arguments(rows.remove(0)), ["mv", "--backup=numbered", "-T", "--", file, &format!("{file}.broken.bak")]);
        assert!(wallpaper(&dir).is_none());
        let missing = dir.join("Summer's | Photos");
        assert_eq!(arguments(wallpaper(&missing).unwrap()), ["mkdir", "-p", "--", missing.to_str().unwrap()]);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn only_dangling_links_are_offered_for_removal() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("cae-link-check-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let broken = dir.join("Bob's photo | control\npanel");
        symlink("missing", &broken)?;
        fs::write(dir.join("program"), "")?;
        symlink("program", dir.join("valid"))?;
        let selected = dangling(&dir);
        assert_eq!(selected, std::slice::from_ref(&broken));
        assert_eq!(arguments(links(selected, vec![]).unwrap()),
            ["find", broken.to_str().unwrap(), "-maxdepth", "0", "-type", "l", "-xtype", "l", "-delete"]);
        for i in 0..20 {
            symlink("missing", dir.join(i.to_string()))?;
        }
        assert_eq!(dangling(&dir).len(), 15);
        fs::remove_dir_all(dir)
    }
}
