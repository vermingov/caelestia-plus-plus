//! caelestia-tools — the small programs the shell shells out to.
//!
//! Each of these was a Python script under assets/. They are short, they run
//! at startup or on a keypress, and every one of them paid 25 to 50 ms of
//! interpreter start to do a few file reads. One of them never exited at all
//! and held an interpreter resident for the life of the session.
//!
//! Native Settings requires these helpers for compositor edits. Some
//! older clients still use the corresponding scripts under assets/.

mod cmd;
mod difflib;
mod jsonval;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (command, rest) = match argv.split_first() {
        Some((command, rest)) => (command.as_str(), rest),
        None => {
            usage();
            std::process::exit(2);
        }
    };

    let code = match command {
        // What this build can do, one line each. The shell asks before using
        // the binary, so an old one falls back per tool rather than failing.
        "list" => {
            for (name, ..) in TOOLS {
                println!("{name}");
            }
            0
        }
        "-h" | "--help" | "help" => {
            usage();
            0
        }
        other => match TOOLS.iter().find(|(name, ..)| *name == other) {
            Some((_, _, run)) => run(rest),
            None => {
                eprintln!("caelestia-tools: unknown command {other}");
                usage();
                2
            }
        },
    };
    std::process::exit(code);
}

/// Every command this build answers to, with a line about each. `list`
/// prints the names, which is how the shell decides whether this binary is
/// new enough for a given tool — a checkout can move ahead of an installed
/// binary, and a missing subcommand must fall back to its script rather than
/// fail.
type Tool = (&'static str, &'static str, fn(&[String]) -> i32);
const TOOLS: &[Tool] = &[
    ("gpus", "list render-capable GPUs as JSON", |_| cmd::gpus::run()),
    ("startup", "read and write the startup application list", cmd::startup::run),
    ("egg-watch", "watch for the easter egg's key sequence", cmd::egg::run),
    ("hyprmod", "the settings UI's bridge to the Hyprland config", cmd::hyprmod::run),
    ("config-doctor", "diagnose and repair shell.json", cmd::doctor::run),
    ("seccomp", "write the sandbox's seccomp filter", cmd::seccomp::run),
];

fn usage() {
    eprintln!("caelestia-tools <command>\n");
    for (name, what, _) in TOOLS {
        eprintln!("  {name:<14} {what}");
    }
    eprintln!("  {:<14} print the command names this build answers to", "list");
}

#[cfg(test)]
mod tests {
    use super::TOOLS;

    #[test]
    fn tool_names_are_unique_and_reachable() {
        for (i, (name, description, _)) in TOOLS.iter().enumerate() {
            assert!(!name.is_empty() && !description.is_empty());
            assert!(!["list", "help", "-h", "--help"].contains(name));
            assert!(!TOOLS[..i].iter().any(|(other, ..)| other == name));
        }
    }
}
