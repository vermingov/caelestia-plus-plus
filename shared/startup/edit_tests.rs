use super::*;
use super::super::is_enabled;

fn parse_entry(text: &str) -> std::collections::BTreeMap<String, String> {
    super::super::parse_entry(lines(text))
}

#[test]
fn reads_only_the_desktop_entry_section() {
    let text = "[Desktop Entry]\nName=Thing\n# a comment\nExec=thing --now\n\n[Desktop Action Open]\nName=Other\n";
    let entry = parse_entry(text);
    assert_eq!(entry.get("Name").map(String::as_str), Some("Thing"));
    assert_eq!(entry.get("Exec").map(String::as_str), Some("thing --now"));
    assert!(!entry.contains_key("# a comment"));
}

#[test]
fn either_hidden_flag_disables_an_entry() {
    assert!(is_enabled(&parse_entry("[Desktop Entry]\nName=x\n")));
    assert!(!is_enabled(&parse_entry("[Desktop Entry]\nHidden=true\n")));
    assert!(!is_enabled(&parse_entry("[Desktop Entry]\nHidden=TRUE\n")));
    assert!(!is_enabled(&parse_entry(
        "[Desktop Entry]\nX-GNOME-Autostart-enabled=false\n"
    )));
    assert!(is_enabled(&parse_entry("[Desktop Entry]\nHidden=false\n")));
}

#[test]
fn setting_a_key_leaves_the_rest_of_the_file_alone() {
    let before = "[Desktop Entry]\nName=Thing\nHidden=true\nExec=thing\n\n[Other]\nHidden=keepme\n";
    let after = apply_key(before, "Hidden", "false");
    assert!(after.contains("Hidden=false"));
    assert!(!after.contains("Hidden=true"));
    assert!(after.contains("[Other]\nHidden=keepme"), "other sections untouched:\n{after}");
    assert!(after.contains("Name=Thing") && after.contains("Exec=thing"));
    assert!(after.ends_with('\n'));
}

#[test]
fn a_missing_key_is_added_inside_the_entry() {
    let after = apply_key("[Desktop Entry]\nName=Thing\n", "Hidden", "true");
    let lines: Vec<&str> = after.lines().collect();
    assert_eq!(lines[0], "[Desktop Entry]");
    assert_eq!(lines[1], "Hidden=true");
    assert_eq!(lines[2], "Name=Thing");
}

#[test]
fn a_file_without_the_header_gains_one() {
    let after = apply_key("", "Hidden", "true");
    assert_eq!(after, "[Desktop Entry]\nHidden=true\n");
}

#[test]
fn names_become_filenames() {
    assert_eq!(slugify("Nextcloud Desktop"), "nextcloud-desktop");
    assert_eq!(slugify("  !!  "), "startup-app");
    assert_eq!(slugify("KDE Connect (indicator)"), "kde-connect--indicator");
    assert_eq!(slugify(""), "startup-app");
}

fn fixture(name: &str, check: impl FnOnce(&Dirs, &Path, &Path)) {
    let root = std::env::temp_dir().join(format!("cae-startup-{name}-{}", std::process::id()));
    let dirs = Dirs { user: root.join("user"), system: root.join("system") };
    fs::create_dir(&root).unwrap();
    fs::create_dir(&dirs.user).unwrap();
    fs::create_dir(&dirs.system).unwrap();
    let vendor = dirs.system.join("vendor.desktop");
    let user = dirs.user.join("vendor.desktop");
    fs::write(&vendor, "[Desktop Entry]\nName=First\nExec=first\nOnlyShowIn=Test;\n").unwrap();
    check(&dirs, &vendor, &user);
    fs::remove_dir_all(&root).unwrap();
}

fn entries(dirs: &Dirs) -> Vec<super::super::Entry> {
    let mut rows = Vec::new();
    super::super::scan(&dirs.user, &dirs.system, |row| rows.push(row));
    rows
}

#[test]
fn masking_keeps_the_vendor_key_and_follows_package_updates() {
    fixture("upgrade", |dirs, vendor, user| {
        dirs.set_enabled(vendor, false).unwrap();
        assert_eq!(fs::read(user).unwrap(), MASK);
        let update = "[Desktop Entry]\nName=Second\nExec=second\nTryExec=test\nOnlyShowIn=Other;\n";
        fs::write(vendor, update).unwrap();
        let rows = entries(dirs);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Second");
        assert_eq!(rows[0].exec, "second");
        assert_eq!(Path::new(&rows[0].path), vendor);
        assert!(!rows[0].enabled);
        dirs.remove(user).unwrap();
        dirs.remove(vendor).unwrap();
        assert_eq!(fs::read(user).unwrap(), MASK);
        dirs.set_enabled(user, true).unwrap();
        dirs.set_enabled(vendor, true).unwrap();
        assert!(dirs.set_enabled(user, true).is_err());
        assert!(!user.exists());
        assert!(entries(dirs)[0].enabled);
        assert_eq!(fs::read_to_string(vendor).unwrap(), update);
    });
}

#[test]
fn stale_clicks_leave_unowned_overrides_and_symlinks_alone() {
    fixture("ownership", |dirs, vendor, user| {
        let check = || {
            assert!(dirs.set_enabled(vendor, false).is_err());
            assert!(dirs.set_enabled(vendor, true).is_err());
            assert!(dirs.remove(vendor).is_err());
        };
        let edited = [MASK, b"Exec=custom\n"].concat();
        fs::write(user, &edited).unwrap();
        check();
        assert_eq!(fs::read(user).unwrap(), edited);
        assert_eq!(Path::new(&entries(dirs)[0].path), user);
        fs::remove_file(user).unwrap();
        let target = dirs.user.join("target");
        std::os::unix::fs::symlink(&target, user).unwrap();
        check();
        fs::write(&target, MASK).unwrap();
        check();
        assert!(dirs.set_enabled(user, true).is_err());
        assert!(user.is_symlink());
        assert_eq!(fs::read(&target).unwrap(), MASK);
        assert_eq!(dirs.add("Vendor", "example").unwrap(), dirs.user.join("vendor-1.desktop"));
    });
}

#[test]
fn a_removed_vendor_cannot_be_replaced_by_a_stale_command() {
    fixture("gone", |dirs, vendor, user| {
        dirs.set_enabled(vendor, false).unwrap();
        fs::remove_file(vendor).unwrap();
        assert!(entries(dirs).is_empty());
        assert!(dirs.set_enabled(vendor, true).is_err());
        assert_eq!(fs::read(user).unwrap(), MASK);
    });
}

#[test]
fn enabling_a_vendor_disabled_by_default_preserves_its_conditions_and_actions() {
    fixture("disabled", |dirs, vendor, user| {
        let text = "[Desktop Entry]\nHidden=true\nTryExec=test\nOnlyShowIn=X;\n[Desktop Action A]\nHidden=true\n";
        fs::write(vendor, text).unwrap();
        dirs.set_enabled(vendor, false).unwrap();
        dirs.set_enabled(vendor, true).unwrap();
        let copy = fs::read_to_string(user).unwrap();
        assert!(copy.contains("TryExec=test\nOnlyShowIn=X;"));
        assert!(copy.ends_with("[Desktop Action A]\nHidden=true\n"));
        assert!(entries(dirs)[0].enabled);
        assert_eq!(fs::read_to_string(vendor).unwrap(), text);
    });
}

#[test]
fn all_supported_line_endings_survive_flag_changes() {
    for sep in ["\r", "\r\n", "\n", "\u{2028}"] {
        let text = ["[Desktop Entry]", "Hidden=true", "", "[Other]", "Hidden=true", ""].join(sep);
        assert!(!is_enabled(&parse_entry(&text)));
        let enabled = with_flags(&text, true);
        assert!(is_enabled(&parse_entry(&enabled)));
        assert!(enabled.contains("\n\nHidden=false\nX-GNOME-Autostart-enabled=true\n[Other]\nHidden=true\n"));
    }
}
