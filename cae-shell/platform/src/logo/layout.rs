use serde::Serialize;

use super::Visualiser;

/// Native shell material. The old transparency switch takes precedence,
/// so a user can temporarily disable glass without losing their tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glass {
    Opaque,
    Clear,
    Balanced,
    Dense,
}

fn glass(config: &serde_json::Value) -> Glass {
    let transparency = config.pointer("/appearance/transparency");
    if transparency.and_then(|t| t.get("enabled")).and_then(serde_json::Value::as_bool) == Some(false) {
        return Glass::Opaque;
    }
    match transparency.and_then(|t| t.get("tint")).and_then(serde_json::Value::as_str) {
        Some("clear") => Glass::Clear,
        Some("dense") => Glass::Dense,
        _ => Glass::Balanced,
    }
}

/// Which status glyphs the row carries, and in what order the bar's entries
/// are laid out — both of which are the user's config, not the bar's choice.
///
/// The shell's bar is built from `bar.entries`; hard-coding an order here
/// would mean a config that moves the clock moves it in one bar and not the
/// other.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    /// Entry ids in the order they are drawn.
    pub entries: Vec<String>,
    /// Native surfaces share the bar's existing configuration watch.
    #[serde(skip)]
    pub glass: Glass,
    #[serde(skip)]
    pub reduce_motion: bool,
    #[serde(skip)]
    pub visualiser: Visualiser,
    pub status: Status,
    pub stats: Stats,
}

/// Which usage dials the monitor pill carries. The fork keeps these in its
/// preferences rather than in shell.json, and a pill with no metric turned on
/// earns no space at all.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub cpu: bool,
    pub ram: bool,
    pub gpu: bool,
}

impl Default for Stats {
    fn default() -> Stats {
        Stats { cpu: true, ram: true, gpu: true }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub show_network: bool,
    pub show_bluetooth: bool,
    pub show_battery: bool,
    pub show_audio: bool,
    pub show_microphone: bool,
    pub show_kb_layout: bool,
    pub show_lock_status: bool,
}

impl Default for Status {
    fn default() -> Status {
        // What this fork's bar actually shows out of the box: the link, the
        // adapter and the charge. The rest have their own keys and their own
        // on-screen displays, and are off unless the config asks for them.
        Status {
            show_network: true,
            show_bluetooth: true,
            show_battery: true,
            show_audio: false,
            show_microphone: false,
            show_kb_layout: false,
            show_lock_status: false,
        }
    }
}

/// The entries this fork adds, which a config written by upstream caelestia
/// will not mention. Injected before the trailing readouts, exactly as
/// `Bar.qml` injects its own — a foreign config must not silently drop them.
const INJECTED: [&str; 6] = ["logo", "specials", "activeWindow", "media", "visualiser", "sysStats"];

/// Where the injected entries go, relative to the ones a stock config has.
fn inject_before(id: &str) -> Option<&'static str> {
    match id {
        // The mark caps the left end, before anything else.
        "logo" => Some("workspaces"),
        // Next to the workspaces they belong to.
        "specials" => Some("spacer"),
        "activeWindow" => Some("spacer"),
        "media" => Some("spacer"),
        "visualiser" => Some("spacer"),
        _ => None,
    }
}

/// The monitor pill goes with the other trailing readouts, wherever the
/// config happens to have put them — the same anchors `Bar.qml` looks for.
fn stats_anchor(entries: &[String]) -> usize {
    entries
        .iter()
        .position(|entry| ["tray", "clock", "statusIcons", "power"].contains(&entry.as_str()))
        .unwrap_or(entries.len())
}

/// What a bar with nothing said about it carries.
const STOCK: [&str; 9] = ["workspaces", "spacer", "firewall", "features", "sysStats", "tray", "statusIcons", "clock", "power"];

/// Every entry the bar could draw, in the order it would draw them, and
/// whether each is switched on.
///
/// What the config lists, as it lists it, with this fork's own entries put
/// in where they belong unless the config mentions them: an entry can be
/// listed and switched off, and that is a mention. This is the list a
/// settings page shows, so that switching one entry off and on again leaves
/// it where it was.
pub fn entries_of(bar_entries: Option<&serde_json::Value>) -> Vec<(String, bool)> {
    let mut entries: Vec<(String, bool)> = bar_entries
        .and_then(serde_json::Value::as_array)
        .map(|listed| {
            listed
                .iter()
                .filter_map(|entry| {
                    let id = entry.get("id").and_then(serde_json::Value::as_str)?;
                    let enabled = entry.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(true);
                    Some((id.to_string(), enabled))
                })
                .collect()
        })
        .unwrap_or_default();

    if entries.is_empty() {
        entries = STOCK.iter().map(|id| (id.to_string(), true)).collect();
    }

    for id in INJECTED {
        if entries.iter().any(|(entry, _)| entry == id) {
            continue;
        }
        let ids: Vec<String> = entries.iter().map(|(entry, _)| entry.clone()).collect();
        let at = if id == "sysStats" {
            stats_anchor(&ids)
        } else {
            inject_before(id).and_then(|anchor| ids.iter().position(|entry| entry == anchor)).unwrap_or(ids.len())
        };
        entries.insert(at, (id.to_string(), true));
    }
    entries
}

/// `bar.entries` with one entry switched on or off, as it should be written
/// back. The whole resolved list is written, this fork's entries included:
/// an entry that was only ever implied has no `enabled` to set.
pub fn entries_with(bar_entries: Option<&serde_json::Value>, id: &str, enabled: bool) -> serde_json::Value {
    let listed = bar_entries.and_then(serde_json::Value::as_array);
    let mut spent = vec![false; listed.map_or(0, Vec::len)];

    let written = entries_of(bar_entries).into_iter().map(|(entry, was_enabled)| {
        // The object the config already had for it, which may say more than
        // this shell knows to ask about. There can be several spacers, so
        // each object answers for one entry only.
        let original = listed.and_then(|listed| {
            let at = listed.iter().enumerate().position(|(at, object)| {
                !spent[at] && object.get("id").and_then(serde_json::Value::as_str) == Some(entry.as_str())
            })?;
            spent[at] = true;
            listed[at].as_object().cloned()
        });
        let mut object = original.unwrap_or_default();
        object.insert("id".to_string(), entry.clone().into());
        object.insert("enabled".to_string(), (if entry == id { enabled } else { was_enabled }).into());
        serde_json::Value::Object(object)
    });
    written.collect()
}

pub fn layout_from(config: &serde_json::Value, prefs: &serde_json::Value) -> Layout {
    let bar = config.get("bar");

    let mut entries: Vec<String> = entries_of(bar.and_then(|bar| bar.get("entries")))
        .into_iter()
        .filter_map(|(id, enabled)| enabled.then_some(id))
        .collect();

    let pref = |key: &str, default: bool| -> bool {
        prefs.get(key).and_then(serde_json::Value::as_bool).unwrap_or(default)
    };

    let stats = Stats {
        cpu: pref("barShowCpu", true),
        ram: pref("barShowRam", true),
        gpu: pref("barShowGpu", true),
    };

    // Two entries earn their place from the preferences rather than from the
    // entry list: the centre readout this fork ships without, and the monitor
    // pill with every metric switched off.
    if !pref("barShowActiveWindow", false) {
        entries.retain(|entry| entry != "activeWindow");
    }
    if !stats.cpu && !stats.ram && !stats.gpu {
        entries.retain(|entry| entry != "sysStats");
    }

    let status = bar.and_then(|bar| bar.get("status"));
    let fallback = Status::default();
    let flag = |key: &str, default: bool| -> bool {
        status
            .and_then(|status| status.get(key))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(default)
    };

    Layout {
        entries,
        glass: glass(config),
        visualiser: Visualiser::read(bar, config.pointer("/services/visualiserBars")),
        reduce_motion: config.pointer("/appearance/reduceMotion").and_then(serde_json::Value::as_bool).unwrap_or(false),
        stats,
        status: Status {
            show_network: flag("showNetwork", fallback.show_network),
            show_bluetooth: flag("showBluetooth", fallback.show_bluetooth),
            show_battery: flag("showBattery", fallback.show_battery),
            show_audio: flag("showAudio", fallback.show_audio),
            show_microphone: flag("showMicrophone", fallback.show_microphone),
            show_kb_layout: flag("showKbLayout", fallback.show_kb_layout),
            show_lock_status: flag("showLockStatus", fallback.show_lock_status),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparency_takes_precedence_and_unknown_tints_use_the_default() {
        let read = |enabled, tint: &str| glass(&serde_json::json!({
            "appearance": {"transparency": {"enabled": enabled, "tint": tint}}
        }));
        assert_eq!(glass(&serde_json::Value::Null), Glass::Balanced);
        assert_eq!(read(false, "clear"), Glass::Opaque);
        assert_eq!(read(true, "clear"), Glass::Clear);
        assert_eq!(read(true, "dense"), Glass::Dense);
        assert_eq!(read(true, "unknown"), Glass::Balanced);
    }

    #[test]
    fn the_layout_follows_the_config_and_keeps_the_forks_own_entries() {
        let layout = layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        // The entries the upstream config does not know about are
        // still there — a config written by upstream caelestia must not
        // silently drop this fork's additions.
        for id in INJECTED {
            // The centre readout is off by default in this fork, so it is the
            // one injected entry that legitimately may not be there.
            if id == "activeWindow" {
                continue;
            }
            assert!(layout.entries.iter().any(|entry| entry == id), "{id} was dropped");
        }
        // And the mark caps the left end.
        assert_eq!(layout.entries.first().map(String::as_str), Some("logo"));
    }

    /// A stock list without the extra entries from this fork.
    fn stock_config() -> serde_json::Value {
        serde_json::json!([
            {"id": "workspaces"}, {"id": "spacer"}, {"id": "spacer"}, {"id": "firewall"},
            {"id": "features"}, {"id": "tray"}, {"id": "clock"}, {"id": "statusIcons"}, {"id": "power"}
        ])
    }

    fn ids(entries: &[(String, bool)]) -> Vec<&str> {
        entries.iter().map(|(id, _)| id.as_str()).collect()
    }

    #[test]
    fn the_forks_entries_are_put_where_they_belong() {
        let entries = entries_of(Some(&stock_config()));
        assert_eq!(
            ids(&entries),
            [
                "logo", "workspaces", "specials", "activeWindow", "media", "visualiser", "spacer", "spacer", "firewall",
                "features", "sysStats", "tray", "clock", "statusIcons", "power"
            ]
        );
        assert!(entries.iter().all(|(_, enabled)| *enabled));
    }

    /// The point of writing the whole list back: an entry that was only
    /// implied has a place once it has been switched off, and switched on
    /// again it is still there rather than at the far end of the bar.
    #[test]
    fn an_entry_switched_off_and_on_again_stays_where_it_was() {
        let before = ids(&entries_of(Some(&stock_config()))).join(" ");

        let off = entries_with(Some(&stock_config()), "media", false);
        let listed = entries_of(Some(&off));
        assert_eq!(listed.iter().find(|(id, _)| id == "media"), Some(&("media".to_string(), false)));
        assert_eq!(ids(&listed).join(" "), before, "switching an entry off moved something");

        let on = entries_with(Some(&off), "media", true);
        let listed = entries_of(Some(&on));
        assert!(listed.iter().all(|(_, enabled)| *enabled));
        assert_eq!(ids(&listed).join(" "), before, "switching it back on moved something");
    }

    #[test]
    fn what_the_config_said_about_an_entry_is_kept_when_another_is_switched() {
        let config = serde_json::json!([{"id": "clock", "somethingElse": 3}, {"id": "spacer"}, {"id": "spacer"}, {"id": "power"}]);
        let written = entries_with(Some(&config), "power", false);

        let clock = written.as_array().unwrap().iter().find(|entry| entry["id"] == "clock").unwrap();
        assert_eq!(clock["somethingElse"], 3, "a key this shell does not know was dropped");
        let spacers = written.as_array().unwrap().iter().filter(|entry| entry["id"] == "spacer").count();
        assert_eq!(spacers, 2, "two spacers are two entries");
    }

    #[test]
    fn an_empty_config_still_produces_a_bar() {
        let layout = layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        assert!(layout.entries.contains(&"clock".to_string()));
        assert!(layout.status.show_battery);
    }
}
