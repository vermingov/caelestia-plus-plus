//! PipeWire sinks and sources as reported by pactl.

use serde::Serialize;

use super::output;

/// One sink or source, as the audio popout lists them.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioNode {
    /// PipeWire's name for it, which is what selecting it needs.
    pub name: String,
    /// What a person would call it.
    pub description: String,
    pub default: bool,
}

fn nodes(kind: &str) -> Vec<AudioNode> {
    let default = output("pactl", &[&format!("get-default-{kind}")]).unwrap_or_default();
    let devices = format!("{kind}s");
    let long = output("pactl", &["list", &devices]).unwrap_or_default();
    parse_nodes(&long, &default, || {
        // Localised listings may not have recognisable Name/Description fields.
        output("pactl", &["list", "short", &devices]).unwrap_or_default()
    })
}

fn parse_nodes(long: &str, default: &str, short: impl FnOnce() -> String) -> Vec<AudioNode> {
    let mut nodes = Vec::new();
    let mut named = false;
    let mut pending = None;
    for line in long.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("Name: ") {
            named = true;
            if let Some(previous) = pending.replace(name) {
                push_node(&mut nodes, previous, previous, default);
            }
        } else if let Some(description) = line.strip_prefix("Description: ")
            && let Some(name) = pending.take()
        {
            push_node(&mut nodes, name, description, default);
        }
    }
    if let Some(name) = pending {
        push_node(&mut nodes, name, name, default);
    }
    if !named {
        for name in short().lines().filter_map(|line| line.split('\t').nth(1)) {
            push_node(&mut nodes, name, name, default);
        }
    }
    nodes
}

fn push_node(nodes: &mut Vec<AudioNode>, name: &str, description: &str, default: &str) {
    // Monitor sources are speaker loopback, not microphones.
    if !name.ends_with(".monitor") {
        nodes.push(AudioNode { default: name == default, name: name.into(), description: description.into() });
    }
}

pub fn sinks() -> Vec<AudioNode> {
    nodes("sink")
}

pub fn sources() -> Vec<AudioNode> {
    nodes("source")
}

pub fn set_default_node(kind: &str, name: &str) {
    if kind != "sink" && kind != "source" {
        return;
    }
    let _ = std::process::Command::new("pactl")
        .args([&format!("set-default-{kind}"), name])
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_listing_supplies_names_descriptions_and_order() {
        let listing = "Source #1\n\tName: a\n\tDescription: Headset\nSource #2\n\tName: b\n\tName: c.monitor\n\tDescription: Loopback\n";
        let nodes = parse_nodes(listing, "b", || panic!("redundant short listing"));
        assert_eq!(nodes, [
            AudioNode { name: "a".into(), description: "Headset".into(), default: false },
            AudioNode { name: "b".into(), description: "b".into(), default: true },
        ]);
        assert!(parse_nodes("Name: c.monitor", "", || panic!("only monitors")).is_empty());
    }

    #[test]
    fn short_listing_keeps_devices_available_when_labels_are_localised() {
        let nodes = parse_nodes("Navn: mic", "mic", || "1\tmic\tdriver\n2\tmic.monitor\tdriver".into());
        assert_eq!(nodes, [AudioNode { name: "mic".into(), description: "mic".into(), default: true }]);
    }
}
