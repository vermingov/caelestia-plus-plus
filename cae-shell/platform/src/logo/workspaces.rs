use serde::Serialize;

/// The bar's own options from shell.json, as the shell reads them.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BarConfig {
    /// How many workspace pips are shown at once.
    pub shown: i64,
    /// A filled track behind the occupied ones.
    pub occupied_bg: bool,
    /// The marker leaves a trail as it travels.
    pub active_trail: bool,
    /// Window icons on the pips.
    pub show_windows: bool,
    /// Each bar shows only its own screen's workspaces.
    pub per_monitor: bool,
    /// Text drawn instead of the number: for every pip, the occupied ones and
    /// the focused one respectively. Empty means the number.
    pub label: String,
    pub occupied_label: String,
    pub active_label: String,
}

impl BarConfig {
    /// Both bars build one element per slot, including empty workspaces.
    pub const MAX_SHOWN: i64 = 20;
}

impl Default for BarConfig {
    fn default() -> BarConfig {
        BarConfig {
            shown: 5,
            occupied_bg: true,
            active_trail: true,
            show_windows: false,
            per_monitor: false,
            label: String::new(),
            occupied_label: String::new(),
            active_label: String::new(),
        }
    }
}

pub fn bar_config_from(config: &serde_json::Value) -> BarConfig {
    let Some(workspaces) = config.get("bar").and_then(|bar| bar.get("workspaces")) else {
        return BarConfig::default();
    };
    let fallback = BarConfig::default();

    let text = |key: &str| -> String {
        workspaces.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_string()
    };
    let flag = |key: &str, default: bool| -> bool {
        workspaces.get(key).and_then(serde_json::Value::as_bool).unwrap_or(default)
    };

    BarConfig {
        shown: workspaces.get("shown").and_then(serde_json::Value::as_i64).unwrap_or(fallback.shown).clamp(1, BarConfig::MAX_SHOWN),
        occupied_bg: flag("occupiedBg", fallback.occupied_bg),
        active_trail: flag("activeTrail", fallback.active_trail),
        show_windows: flag("showWindows", fallback.show_windows),
        per_monitor: flag("perMonitorWorkspaces", fallback.per_monitor),
        label: text("label"),
        occupied_label: text("occupiedLabel"),
        active_label: text("activeLabel"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_options_fall_back_to_the_shell_defaults() {
        // A config that says nothing about the bar must still produce the
        // five-pip row the shell draws by default, not a row of none.
        let options = bar_config_from(&serde_json::Value::Null);
        assert_eq!(options, BarConfig::default());
    }

    #[test]
    fn both_bars_stay_within_the_settings_range() {
        for (requested, shown) in [(i64::MIN, 1), (0, 1), (7, 7), (20, 20), (20_000, 20), (i64::MAX, 20)] {
            let config = serde_json::json!({"bar": {"workspaces": {"shown": requested}}});
            assert_eq!(bar_config_from(&config).shown, shown);
        }
    }
}
