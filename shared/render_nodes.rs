//! Render nodes for per-application GPU assignments. The system monitor
//! separately discovers devices without render nodes and merges by slot.

use std::path::Path;

pub struct Node {
    pub basename: String,
    pub driver: String,
    pub slot: String,
}

impl Node {
    /// Only lists showing a model name need to start lspci.
    pub fn label(&self) -> String {
        if self.slot.is_empty() { self.basename.clone() } else { short_name(&self.slot) }
    }
}

pub fn list() -> impl Iterator<Item = Node> {
    in_dir(Path::new("/sys/class/drm"))
}

pub fn in_dir(drm: &Path) -> impl Iterator<Item = Node> {
    let mut paths: Vec<_> = std::fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.starts_with("renderD")))
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths.into_iter().filter_map(|path| {
        let event = std::fs::read_to_string(path.join("device/uevent")).ok()?;
        let mut slot = "";
        let mut driver = "";
        for line in event.lines() {
            match line.split_once('=') {
                Some(("PCI_SLOT_NAME", value)) => slot = value.trim(),
                Some(("DRIVER", value)) => driver = value.trim(),
                _ => {}
            }
        }
        Some(Node {
            basename: path.file_name()?.to_str()?.to_owned(),
            slot: slot.to_owned(),
            driver: driver.to_owned(),
        })
    })
}

/// lspci describes a card at length; the picker has room for a name. Prefer
/// the last bracketed part, which is the model ("Radeon 680M"), over the
/// vendor tag that comes first ("AMD/ATI").
fn short_name(slot: &str) -> String {
    let Ok(output) = std::process::Command::new("lspci").args(["-s", slot]).output() else {
        return slot.to_string();
    };
    if !output.status.success() {
        return slot.to_string();
    }
    let line = String::from_utf8_lossy(&output.stdout);
    let line = line.trim();
    if line.is_empty() {
        return slot.to_string();
    }

    let described = line.split_once(": ").map(|(_, rest)| rest).unwrap_or(line);
    let described = strip_revision(described);

    match last_bracketed(described) {
        Some(model) => model.to_string(),
        None => described.to_string(),
    }
}

/// Drop a trailing " (rev c5)".
fn strip_revision(text: &str) -> &str {
    match text.rfind(" (rev ") {
        Some(at) if text.ends_with(')') => text[..at].trim_end(),
        _ => text,
    }
}

fn last_bracketed(text: &str) -> Option<&str> {
    let close = text.rfind(']')?;
    let open = text[..close].rfind('[')?;
    Some(&text[open + 1..close])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_model_over_the_vendor_tag() {
        let line = "c1:00.0 VGA compatible controller: Advanced Micro Devices, Inc. [AMD/ATI] Rembrandt [Radeon 680M] (rev c5)";
        let described = strip_revision(line.split_once(": ").unwrap().1);
        assert_eq!(last_bracketed(described), Some("Radeon 680M"));
    }

    #[test]
    fn a_card_with_no_brackets_keeps_its_description() {
        let described = strip_revision("Intel Corporation HD Graphics 620 (rev 02)");
        assert_eq!(described, "Intel Corporation HD Graphics 620");
        assert_eq!(last_bracketed(described), None);
    }

    #[test]
    fn a_revision_only_goes_when_it_is_one() {
        assert_eq!(strip_revision("Thing (rev 01)"), "Thing");
        assert_eq!(strip_revision("Thing (not a rev)"), "Thing (not a rev)");
        assert_eq!(strip_revision("Thing"), "Thing");
    }
}
