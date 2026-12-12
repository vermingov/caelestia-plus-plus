//! What the shell's own config says the launcher should do.
//!
//! The QML launcher reads `~/.config/caelestia/shell.json` through the config
//! plugin; this reads the same file, so one settings page drives both and a
//! prefix or a favourite set in the shell applies here too. Anything the file
//! does not mention falls back to the defaults the plugin ships.

use std::path::PathBuf;

use crate::paths::home;

use serde::Deserialize;

/// One entry of `launcher.actions`.
#[derive(Clone, Debug, Deserialize)]
pub struct Action {
    #[serde(default = "unnamed")]
    pub name: String,
    #[serde(default = "no_description")]
    pub description: String,
    #[serde(default = "help_icon")]
    pub icon: String,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub dangerous: bool,
}

fn unnamed() -> String {
    "Unnamed".to_string()
}
fn no_description() -> String {
    "No description".to_string()
}
fn help_icon() -> String {
    "help_outline".to_string()
}
fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Launcher {
    /// What turns a search into a command. Everything after it selects a mode.
    pub action_prefix: String,
    pub max_shown: usize,
    pub max_wallpapers: usize,
    pub vim_keybinds: bool,
    pub enable_dangerous_actions: bool,
    /// Regexes; an app whose id matches is pinned with a heart.
    pub favourite_apps: Vec<String>,
    /// Regexes; an app whose id matches never appears.
    pub hidden_apps: Vec<String>,
    pub actions: Vec<Action>,
}

impl Default for Launcher {
    fn default() -> Launcher {
        Launcher {
            action_prefix: ">".to_string(),
            max_shown: 8,
            max_wallpapers: 9,
            vim_keybinds: true,
            enable_dangerous_actions: false,
            favourite_apps: Vec::new(),
            hidden_apps: Vec::new(),
            actions: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub launcher: Launcher,
    /// Navigation into the other modes, always offered.
    pub builtins: Vec<Action>,
    /// The terminal the rest of the desktop uses, for `Terminal=true` entries
    /// and for opening a calculation in a real calculator.
    pub terminal: Vec<String>,
    pub wallpaper_dir: PathBuf,
}

pub fn path() -> PathBuf {
    crate::paths::shell_file_for(home())
}

/// Expand a leading home-directory shorthand.
fn absolute(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        return home().join(rest);
    }
    if path == "~" {
        return home();
    }
    PathBuf::from(path)
}

/// Shared by the picker and System Check. The environment takes precedence.
pub fn wallpaper_dir(root: &serde_json::Value) -> PathBuf {
    match std::env::var_os("CAELESTIA_WALLPAPERS_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => root
            .pointer("/paths/wallpaperDir")
            .and_then(|v| v.as_str())
            .map(absolute)
            .unwrap_or_else(|| home().join("Pictures/Wallpapers")),
    }
}

impl Config {
    pub fn load() -> Config {
        let raw = std::fs::read_to_string(path()).unwrap_or_default();
        let root: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);

        Self::from_root(&root)
    }

    fn from_root(root: &serde_json::Value) -> Config {
        let mut launcher = root
            .get("launcher")
            .and_then(|v| Launcher::deserialize(v).ok())
            .unwrap_or_default();

        // An empty prefix is not "no prefix", it is a launcher that can only
        // show commands: every query starts with the empty string, so the
        // apps are unreachable and even an empty box lists the actions. The
        // setting is a choice of prefix, not a way to turn one off, so a
        // cleared one goes back to the default rather than taking the apps
        // with it.
        if launcher.action_prefix.is_empty() {
            launcher.action_prefix = Launcher::default().action_prefix;
        }

        let terminal = root
            .pointer("/general/apps/terminal")
            .and_then(|v| Vec::<String>::deserialize(v).ok())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| vec![std::env::var("TERMINAL").unwrap_or_else(|_| "foot".to_string())]);

        let wallpaper_dir = wallpaper_dir(root);
        Config { builtins: builtins(), launcher, terminal, wallpaper_dir }
    }

    /// The actions the user may actually run: disabled ones are gone, and the
    /// dangerous ones only appear when they have been asked for.
    ///
    /// The built-in ones come first. They are not commands — they are how the
    /// other modes are discovered, which is otherwise a matter of knowing the
    /// words already. A configured action of the same name replaces its
    /// built-in rather than sitting beside it.
    pub fn usable_actions(&self) -> Vec<&Action> {
        let configured = || self.launcher.actions.iter()
            .filter(|a| a.enabled && (self.launcher.enable_dangerous_actions || !a.dangerous));
        let mut actions = Vec::with_capacity(self.builtins.len() + self.launcher.actions.len());
        actions.extend(self.builtins.iter().filter(|builtin| {
            !configured().any(|custom| custom.name == builtin.name)
        }));
        actions.extend(configured());
        actions
    }
}

/// The modes, as entries, so typing the prefix alone shows what there is.
fn builtins() -> Vec<Action> {
    let navigate = |name: &str, description: &str, icon: &str, word: &str| Action {
        name: name.to_string(),
        description: description.to_string(),
        icon: icon.to_string(),
        command: vec!["autocomplete".to_string(), word.to_string()],
        enabled: true,
        dangerous: false,
    };
    vec![
        navigate("Calculator", "Evaluate an expression, with units", "function", "calc"),
        navigate("Colour schemes", "Switch to another scheme and flavour", "palette", "scheme"),
        navigate("Variants", "Change how the palette is generated", "format_paint", "variant"),
        navigate("Wallpapers", "Browse and set a wallpaper", "wallpaper", "wallpaper"),
        Action {
            name: "Settings".to_string(),
            description: "Open the settings".to_string(),
            icon: "settings".to_string(),
            // A word to the shell that is running, which is what draws them.
            command: vec!["cae-shell".to_string(), "settings".to_string()],
            enabled: true,
            dangerous: false,
        },
        Action {
            name: "Light mode".to_string(),
            description: "Switch the scheme to its light variant".to_string(),
            icon: "light_mode".to_string(),
            command: vec!["setMode".to_string(), "light".to_string()],
            enabled: true,
            dangerous: false,
        },
        Action {
            name: "Dark mode".to_string(),
            description: "Switch the scheme to its dark variant".to_string(),
            icon: "dark_mode".to_string(),
            command: vec!["setMode".to_string(), "dark".to_string()],
            enabled: true,
            dangerous: false,
        },
    ]
}

/// Hidden and favourite entries match anywhere in a desktop id by default.
pub fn matches_any(patterns: &[String], id: &str) -> bool {
    patterns.iter().any(|pattern| simple_match(pattern, id))
}

/// The supported operators are anchors, a single-character dot and repetition.
/// Other characters (including regex punctuation) are literal.
fn simple_match(pattern: &str, text: &str) -> bool {
    let anchored_start = pattern.starts_with('^');
    let anchored_end = pattern.ends_with('$') && !pattern.ends_with("\\$");
    let body = pattern.trim_start_matches('^');
    let body = if anchored_end { &body[..body.len() - 1] } else { body };

    if body.contains('*') {
        return repetitions(body, text, anchored_start, anchored_end);
    }
    if !body.contains('.') {
        return match (anchored_start, anchored_end) {
            (true, true) => text == body,
            (true, false) => text.starts_with(body),
            (false, true) => text.ends_with(body),
            (false, false) => text.contains(body),
        };
    }

    // Dotted desktop ids are common. Without repetition each possible
    // start has exactly one end, and neither string needs a character buffer.
    for (start, _) in text.char_indices() {
        let mut tail = text[start..].chars();
        if body.chars().all(|c| tail.next().is_some_and(|t| c == '.' || c == t))
            && (!anchored_end || tail.as_str().is_empty())
        {
            return true;
        }
        if anchored_start {
            break;
        }
    }
    false
}

/// ends[i] means the pattern so far matches up to character i. Keep one
/// row of possible ends instead of backtracking through competing stars.
fn repetitions(pattern: &str, text: &str, anchored_start: bool, anchored_end: bool) -> bool {
    // At a fixed end the entire literal suffix must match. A common pattern
    // like ^org.*firefox$ usually needs no further work.
    let (pattern, text) = if anchored_end {
        let suffix = pattern.rsplit(['.', '*']).next().unwrap();
        let Some(shorter) = text.strip_suffix(suffix) else { return false };
        (&pattern[..pattern.len() - suffix.len()], shorter)
    } else {
        (pattern, text)
    };
    let mut ends = vec![!anchored_start; text.chars().count() + 1];
    ends[0] = true;
    let mut pattern = pattern.chars().peekable();
    while let Some(c) = pattern.next() {
        if pattern.next_if_eq(&'*').is_some() {
            // Zero repeats keep the current ends. Moving right lets each
            // match extend itself by another occurrence.
            for (i, t) in text.chars().enumerate() {
                if c == '.' || c == t {
                    ends[i + 1] |= ends[i];
                }
            }
        } else {
            // Move left to consume exactly one character per previous end.
            let mut found = false;
            for (i, t) in (1..ends.len()).rev().zip(text.chars().rev()) {
                ends[i] = ends[i - 1] && (c == '.' || c == t);
                found |= ends[i];
            }
            if !found {
                return false;
            }
            ends[0] = false;
        }
    }
    if anchored_end { ends[ends.len() - 1] } else { ends.contains(&true) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_plugins() {
        let launcher = Launcher::default();
        assert_eq!(launcher.action_prefix, ">");
        assert_eq!(launcher.max_shown, 8);
        assert!(!launcher.enable_dangerous_actions, "dangerous actions are opt-in");
    }

    #[test]
    fn the_modes_are_always_reachable_from_the_prefix() {
        let config = Config::from_root(&serde_json::Value::Null);
        let names: Vec<&str> = config.usable_actions().iter().map(|a| a.name.as_str()).collect();
        for mode in ["Calculator", "Colour schemes", "Variants", "Wallpapers"] {
            assert!(names.contains(&mode), "{mode} is not offered; {names:?}");
        }
    }

    #[test]
    fn a_configured_action_replaces_its_builtin_rather_than_doubling_it() {
        let mut config = Config::from_root(&serde_json::Value::Null);
        config.launcher.actions = vec![Action {
            name: "Calculator".into(),
            description: "Mine".into(),
            icon: String::new(),
            command: vec!["kcalc".into()],
            enabled: true,
            dangerous: false,
        }];
        let actions = config.usable_actions();
        let calculators: Vec<_> = actions.iter().filter(|a| a.name == "Calculator").collect();
        assert_eq!(calculators.len(), 1, "the built-in and the override both showed");
        assert_eq!(calculators[0].description, "Mine");

        config.launcher.actions[0].enabled = false;
        let fallback = config.usable_actions();
        let fallback = fallback.iter().find(|a| a.name == "Calculator").unwrap();
        assert_ne!(fallback.description, "Mine");
    }

    #[test]
    fn reads_the_shells_own_config() {
        // No assertion about contents: the point is that a real file on this
        // machine parses rather than falling back silently.
        let config = Config::load();
        assert!(!config.terminal.is_empty());
        assert!(!config.launcher.action_prefix.is_empty());
    }

    #[test]
    fn an_empty_action_prefix_does_not_swallow_the_apps() {
        // `"".strip_prefix("")` succeeds, so with an empty prefix every
        // query — the empty one included — parsed as the command list and
        // the apps could never be reached.
        let mended = Config::from_root(&serde_json::json!({
            "launcher": { "actionPrefix": "", "maxShown": 11 },
            "general": { "apps": { "terminal": ["foot", "-e"] } }
        }));
        assert_eq!(mended.launcher.action_prefix, ">");
        assert_eq!(mended.launcher.max_shown, 11);
        assert_eq!(mended.terminal, ["foot", "-e"]);
        assert!(matches!(crate::launcher::modes::parse("", &mended).0, crate::launcher::modes::Mode::Apps));
        assert!(matches!(crate::launcher::modes::parse("fire", &mended).0, crate::launcher::modes::Mode::Apps));
    }

    #[test]
    fn patterns_match_the_way_the_shell_matches_them() {
        assert!(simple_match("firefox", "org.mozilla.firefox"));
        assert!(simple_match("^firefox", "firefox"));
        assert!(!simple_match("^firefox", "org.mozilla.firefox"));
        assert!(simple_match("firefox$", "org.mozilla.firefox"));
        assert!(simple_match("^org.*firefox$", "org.mozilla.firefox"));
        assert!(!simple_match("^org.*chrome$", "org.mozilla.firefox"));
        assert!(simple_match(".*", "anything"));
    }

    #[test]
    fn short_patterns_agree_with_matching_every_substring() {
        // Small independent oracle for the old full-string matcher.
        fn exact(p: &[char], t: &[char]) -> bool {
            let Some(&c) = p.first() else { return t.is_empty() };
            let first = t.first().is_some_and(|&ch| c == '.' || c == ch);
            if p.get(1) == Some(&'*') {
                exact(&p[2..], t) || (first && exact(p, &t[1..]))
            } else {
                first && exact(&p[1..], &t[1..])
            }
        }

        for body in ["", "a", ".", "a.", ".β", "β.", "a*", ".*", "a*β", ".*a.", "β*a*", "*", "**", "***", "a**"] {
            let p: Vec<_> = body.chars().collect();
            for text in ["", "a", "β", "*", "aβ", "βa", "aab", "🙂aβ", "aa*", "***"] {
                let t: Vec<_> = text.chars().collect();
                for (left, right) in [("", ""), ("^", ""), ("", "$"), ("^", "$")] {
                    let pattern = format!("{left}{body}{right}");
                    let expected = (0..=t.len()).any(|start| {
                        (left.is_empty() || start == 0) && (start..=t.len()).any(|end| {
                            (right.is_empty() || end == t.len()) && exact(&p, &t[start..end])
                        })
                    });
                    assert_eq!(simple_match(&pattern, text), expected, "{pattern:?} on {text:?}");
                }
            }
        }
        assert!(simple_match(r"^^a\$", r"a\$tail"));
        assert!(simple_match("a[b]?+", "x a[b]?+ y"));
    }

    #[test]
    fn competing_repetitions_do_not_backtrack_on_a_late_miss() {
        let pattern = format!("^{}b.$", "a*".repeat(256));
        let input = "a".repeat(256);
        assert!(!simple_match(&pattern, &input));
        assert!(simple_match(&pattern, &format!("{input}bβ")));
    }

    #[test]
    fn a_list_matches_if_any_pattern_does() {
        let patterns = vec!["^steam$".to_string(), "firefox".to_string()];
        assert!(matches_any(&patterns, "steam"));
        assert!(matches_any(&patterns, "org.mozilla.firefox"));
        assert!(!matches_any(&patterns, "kitty"));
        assert!(!matches_any(&[], "anything"));
    }
}
