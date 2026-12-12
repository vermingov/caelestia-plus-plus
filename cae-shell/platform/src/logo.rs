//! Desktop preferences shared by the native shell and the web bar.

mod layout;
mod notifications;
mod visualiser;
mod workspaces;

use serde::Serialize;
use serde_json::Value;

use crate::paths::{prefs_file, shell_file};
pub use crate::paths::{Stamp, stamp};
pub use layout::{Glass, Layout, Stats, Status, entries_of, entries_with, layout_from};
pub use notifications::{NotifsConfig, notifs_config, notifs_config_from};
pub use visualiser::{VisualColour, VisualMode, Visualiser};
pub use workspaces::{BarConfig, bar_config_from};

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Logo {
    /// "caelestia" and "cachyos" are drawn from marks bundled with the bar, so
    /// they can take the accent colour.
    pub kind: String,
    pub show: bool,
}

fn json(path: Option<std::path::PathBuf>) -> Value {
    path.and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Both the initial response and subsequent changes use this wire format.
pub fn bar_settings() -> (Logo, BarConfig, Layout) {
    bar_from(&json(shell_file()), &json(prefs_file()))
}

pub fn bar_from(config: &Value, prefs: &Value) -> (Logo, BarConfig, Layout) {
    (read_from(config, prefs), bar_config_from(config), layout_from(config, prefs))
}

pub fn layout() -> Layout {
    layout_from(&json(shell_file()), &json(prefs_file()))
}

fn distro_mark(release: &str) -> &'static str {
    let field = |key| release.lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(name, value)| (name == key).then(|| value.trim_matches('"')));
    if field("LOGO").or_else(|| field("ID")).is_some_and(|id| id.contains("cachyos")) {
        "cachyos"
    } else {
        "caelestia"
    }
}

fn read_from(config: &Value, prefs: &Value) -> Logo {
    let kind = if config.pointer("/general/logo").and_then(Value::as_str) == Some("caelestia") {
        "caelestia"
    } else {
        distro_mark(&std::fs::read_to_string("/etc/os-release").unwrap_or_default())
    };
    Logo {
        kind: kind.into(),
        show: prefs.get("barLogoShow").and_then(Value::as_bool).unwrap_or(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn distribution_logo_precedes_id_and_handles_quotes() {
        assert_eq!(distro_mark("ID=cachyos\nLOGO=other"), "caelestia");
        assert_eq!(distro_mark("ID=other\nLOGO=\"cachyos-symbolic\""), "cachyos");
        assert_eq!(distro_mark("ID=cachyos"), "cachyos");
        assert_eq!(distro_mark(""), "caelestia");
    }

    #[test]
    fn bar_reads_all_parts_from_the_same_settings() {
        let config = json!({"general":{"logo":"caelestia"}, "bar":{"workspaces":{"shown":8}}});
        let prefs = json!({"barLogoShow":false});
        let (mark, options, layout) = bar_from(&config, &prefs);
        assert_eq!(mark, Logo { show: false, kind: "caelestia".into() });
        assert_eq!(options.shown, 8);
        assert_eq!(layout, layout_from(&config, &prefs));
    }
}
