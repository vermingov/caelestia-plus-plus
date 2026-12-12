//! Stage configuration changes while preserving existing dotfile links.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub(super) struct Pending {
    target: PathBuf,
    temp: PathBuf,
    linked: Option<(u64, u64)>,
}

impl Pending {
    pub(super) fn prepare(path: &Path, contents: &[u8]) -> io::Result<Self> {
        // Follow existing dotfile links without replacing the links themselves.
        let (target, meta) = match path.canonicalize() {
            Ok(target) => {
                let meta = fs::metadata(&target)?;
                if !meta.is_file() {
                    return Err(io::Error::other(format!(
                        "{} is not a file",
                        path.display()
                    )));
                }
                // Renaming in a writable directory would bypass a read-only file.
                fs::OpenOptions::new().write(true).open(&target)?;
                (target, Some(meta))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
                (path.to_owned(), None)
            }
            Err(e) => return Err(e),
        };
        let mut name = target.file_name().unwrap().to_owned();
        name.push(format!(".{}.tmp", std::process::id()));
        let temp = target.with_file_name(name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        let pending = Self {
            target,
            temp,
            linked: meta
                .as_ref()
                .filter(|m| m.nlink() > 1)
                .map(|m| (m.dev(), m.ino())),
        };
        file.write_all(contents)?;
        if let Some(meta) = meta {
            file.set_permissions(meta.permissions())?;
        }
        Ok(pending)
    }

    pub(super) fn publish(mut self) -> io::Result<()> {
        if let Some(id) = self.linked {
            // Renaming would disconnect the other links. Keep the old tail
            // until the new bytes are in place, including during recovery.
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.target)?;
            let meta = file.metadata()?;
            if (meta.dev(), meta.ino()) != id {
                return Err(io::Error::other("linked file changed during save"));
            }
            let mut old = Vec::new();
            file.read_to_end(&mut old)?;
            let write = |data: &[u8]| {
                file.write_all_at(data, 0)?;
                file.set_len(data.len() as u64)
            };
            if let Err(error) = write(&fs::read(&self.temp)?) {
                write(&old)?;
                return Err(error);
            }
            return Ok(());
        }
        fs::rename(&self.temp, &self.target)?;
        self.temp.clear();
        Ok(())
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.temp.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// Prepare both overrides before publishing either.
pub(super) fn save_overrides(json: &Path, data: &str, lua: &Path, code: &str) -> io::Result<()> {
    let state = Pending::prepare(json, data.as_bytes())?;
    let generated = Pending::prepare(lua, code.as_bytes())?;
    if state.linked.is_some() && state.linked == generated.linked {
        return Err(io::Error::other("JSON and Lua refer to the same file"));
    }
    let previous = match fs::read(&generated.target) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    generated.publish()?;
    if let Err(error) = state.publish() {
        // Two separate renames cannot be atomic as a pair.
        match previous {
            Some(bytes) => Pending::prepare(lua, &bytes)?.publish()?,
            None => fs::remove_file(lua)?,
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_repair_keeps_the_symlink_and_target_permissions() -> io::Result<()> {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = std::env::temp_dir().join(format!("cae-repair-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let file = dir.join("config");
        let link = dir.join("shell.json");
        fs::write(&file, "old")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640))?;
        symlink("config", &link)?;
        let pending = Pending::prepare(&link, b"{}")?;
        assert_eq!(fs::read(&link)?, b"old");
        pending.publish()?;
        assert!(link.is_symlink());
        assert_eq!(fs::read(&file)?, b"{}");
        assert_eq!(fs::metadata(&file)?.mode() & 0o777, 0o640);
        fs::remove_file(link)?;
        fs::remove_file(file)?;
        fs::remove_dir(dir)
    }

    #[test]
    fn linked_updates_keep_aliases_and_reject_swapped_targets() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("cae-links-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let file = dir.join("overrides.json");
        let alias = dir.join("alias");
        fs::write(&file, "longer original")?;
        fs::hard_link(&file, &alias)?;
        Pending::prepare(&file, b"{}")?.publish()?;
        assert_eq!(fs::read(&alias)?, b"{}");

        let pending = Pending::prepare(&file, b"new data")?;
        fs::remove_file(&file)?;
        fs::write(&file, "other file")?;
        assert!(pending.publish().is_err());
        assert_eq!(fs::read(&file)?, b"other file");
        assert_eq!(fs::read(&alias)?, b"{}");
        fs::remove_file(file)?;
        fs::remove_file(alias)?;
        fs::remove_dir(dir)
    }

    #[test]
    fn a_bad_lua_target_never_changes_the_saved_overrides() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("cae-overrides-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let state = dir.join("overrides.json");
        let lua = dir.join("overrides.lua");
        fs::write(&state, "{}")?;
        fs::create_dir(&lua)?;
        assert!(save_overrides(&state, "new", &lua, "code").is_err());
        assert_eq!(fs::read(&state)?, b"{}");
        fs::remove_dir(&lua)?;
        fs::hard_link(&state, &lua)?;
        assert!(save_overrides(&state, "new", &lua, "code").is_err());
        assert_eq!(fs::read(&state)?, b"{}");
        fs::remove_file(&lua)?;
        save_overrides(&state, "new", &lua, "code")?;
        assert_eq!(fs::read(&state)?, b"new");
        assert_eq!(fs::read(&lua)?, b"code");
        fs::remove_file(state)?;
        fs::remove_file(lua)?;
        fs::remove_dir(dir)
    }
}
