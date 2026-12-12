//! CLI adapter for the startup entries shared with both desktop hosts.

use std::path::Path;

#[path = "../../../shared/startup.rs"]
mod desktop;

pub fn run(args: &[String]) -> i32 {
    let dirs = desktop::Dirs::from_env();
    let result = match args.split_first().map(|(c, rest)| (c.as_str(), rest)) {
        Some(("scan", [])) => {
            desktop::scan(&dirs.user, &dirs.system, |entry| {
                println!(
                    "as|{}|{}|{}|{}|{}",
                    u8::from(entry.enabled), entry.path, entry.name, entry.exec, entry.icon,
                );
            });
            Ok(())
        }
        Some(("set-enabled", [path, state])) => dirs.set_enabled(Path::new(path), state == "1"),
        Some(("remove", [path])) => dirs.remove(Path::new(path)),
        Some(("add", [name, exec])) => dirs.add(name, exec).map(|path| println!("{}", path.display())),
        _ => {
            eprintln!("usage: startup scan | set-enabled <path> <0|1> | remove <path> | add <name> <exec>");
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("caelestia-tools: cannot update startup entries: {error}");
            1
        }
    }
}
