use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[test]
fn bare_fallback_finds_the_package_behind_the_installed_cli() {
    let cli = Path::new(env!("CARGO_BIN_EXE_caelestia"));
    let bin = cli.parent().unwrap();
    let package = env::temp_dir().join(format!("cae fallback {}", std::process::id()));
    fs::create_dir(&package).unwrap();
    let mock = package.join("caelestia");
    fs::write(
        &mock,
        r#"#!/bin/sh
[ "$CAELESTIA_PYTHON_CLI" = "$0" ] && [ "$2" = "two words" ] && exit 39
exit 1
"#,
    )
    .unwrap();
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o700)).unwrap();

    let mut command = Command::new(cli);
    command
        .env_clear()
        .env("CAELESTIA_PYTHON_CLI", "caelestia")
        .args(["__fallback_test__", "two words"]);
    let path = env::join_paths([bin, &package]).unwrap();
    let forwarded = command.env("PATH", path).output().unwrap();
    let self_only = command.env("PATH", bin).output().unwrap();
    fs::remove_dir_all(package).unwrap();

    assert_eq!(forwarded.status.code(), Some(39));
    assert_eq!(self_only.status.code(), Some(127));
}
