//! Diagnose launcher entries. Bash handles executable lookup and emits
//! only the paths with findings. Never rebuild a path from display text.

use std::path::Path;
use std::process::Command;

use super::{Row, Status, fixes, say};

pub(super) fn entries(checkout: &Path, home: &Path) -> Vec<Row> {
    let own = home.join(".local/share/applications");
    let output = Command::new("bash")
        .arg(checkout.join("assets/systemcheck-desktop.sh"))
        .arg("/usr/share/applications").arg(&own).output();
    output.ok().filter(|out| out.status.success())
        .and_then(|out| parse(&out.stdout, &own))
        .unwrap_or_else(|| vec![say("desktop-broken", "Could not check launcher entries",
            "The desktop entry scan did not finish correctly.", Status::Info)])
}

fn parse(output: &[u8], own: &Path) -> Option<Vec<Row>> {
    let (mut broken, mut malformed) = (Vec::new(), Vec::new());
    for record in std::str::from_utf8(output).ok()?.split_inclusive('\0') {
        let (kind, path) = record.strip_suffix('\0')?.split_once('|')?;
        let path = Path::new(path);
        if path.extension()? != "desktop" {
            return None;
        }
        match kind {
            "broken" => broken.push(path),
            "malformed" => malformed.push(path),
            _ => return None,
        }
    }
    let mut rows = vec![if broken.is_empty() {
        say("desktop-broken", "All launcher entries resolve", "Every .desktop Exec points at an existing program", Status::Ok)
    } else {
        finding("desktop-broken", "launcher entries point at missing programs", &broken, 6, own)
    }];
    if !malformed.is_empty() {
        rows.push(finding("desktop-malformed", "malformed .desktop files", &malformed, 4, own));
    }
    Some(rows)
}

fn finding(id: &str, title: &str, paths: &[&Path], limit: usize, own: &Path) -> Row {
    let samples = paths.iter().take(limit).filter_map(|path| path.file_name()?.to_str()).collect::<Vec<_>>().join(", ");
    let user: Vec<_> = paths.iter().filter(|file| file.parent() == Some(own))
        .filter_map(|file| file.to_str()).map(fixes::quote).collect();
    let detail = if user.is_empty() {
        format!("{samples} — all belong to packages. Reinstall or remove the affected packages.")
    } else {
        format!("{samples} — {} of these entries are in your applications folder.", user.len())
    };
    let row = say(id, format!("{} {title}", paths.len()), detail, Status::Info);
    if user.is_empty() {
        return row;
    }
    let backup = fixes::quote(&own.join("broken-backup").to_string_lossy());
    row.fixed_by(fixes::user(
        "Shelve",
        "Moves your affected entries into broken-backup. Older copies are numbered and package entries stay in place.",
        vec![format!("mkdir -p -- {backup}"), format!("mv --backup=numbered -t {backup} -- {}", user.join(" "))],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_user_entries_can_be_shelved() {
        let dir = Path::new("/home/O'Brien/my applications");
        let file = dir.join("a | b\n$PATH.desktop");
        let data = format!("broken|/usr/share/applications/base.desktop\0broken|{}\0malformed|/pkg/odd.desktop\0", file.display());
        let rows = parse(data.as_bytes(), dir).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].name.starts_with("2 "));
        assert!(rows[1].fix.is_none());
        let command = &rows[0].fix.as_ref().unwrap().commands[1];
        let output = Command::new("sh")
            .args(["-c", &format!("set -- {command}; printf '%s\\0' \"$@\"")])
            .output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, format!("mv\0--backup=numbered\0-t\0{}/broken-backup\0--\0{}\0", dir.display(), file.display()).as_bytes());
    }

    #[test]
    fn malformed_or_incomplete_scans_never_offer_repairs() {
        let dir = Path::new("/apps");
        for bad in [b"broken|/apps/a.desktop".as_slice(), b"broken|/apps/file\0", b"broken|/apps/\xff.desktop\0"] {
            assert!(parse(bad, dir).is_none());
        }
        let rows = parse(b"", dir).unwrap();
        assert_eq!(rows[0].status, Status::Ok);
    }
}
