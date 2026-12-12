//! Which graphics card an application is started on.
//!
//! A machine with two cards runs everything on the frugal one unless told
//! otherwise, and what tells it is a few environment variables set for the
//! one program. Which program gets which card is kept by desktop entry id and
//! by the card's PCI slot, which stays put across restarts where the number
//! on its render node does not. The file is the one the QML shell kept, so
//! what was assigned there still is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[path = "../../../shared/render_nodes.rs"]
mod render_nodes;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub driver: String,
    /// As `lspci` writes it: `0000:74:00.0`.
    pub slot: String,
}

/// The app settings landing page only needs to know how many choices exist.
pub fn count() -> usize {
    render_nodes::list().count()
}

/// The picker and the monitor need model names as well as PCI slots.
pub fn list() -> Vec<Gpu> {
    render_nodes::list()
        .map(|node| Gpu { name: node.label(), driver: node.driver, slot: node.slot })
        .collect()
}

fn file() -> Option<PathBuf> {
    Some(crate::paths::state_dir()?.join("app-gpus.json"))
}

/// Desktop entry id to PCI slot, for every application that has been given
/// a card of its own.
pub fn assignments() -> BTreeMap<String, String> {
    file().and_then(|path| read_at(&path).ok()).unwrap_or_default()
}

fn read_at(path: &Path) -> Result<BTreeMap<String, String>, String> {
    match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|error| format!("invalid {}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

/// Gives `app` the card in `slot`, or with no slot, takes its card away and
/// leaves it to the machine's default.
pub fn assign(app: &str, slot: Option<&str>) -> Result<(), String> {
    let path = file().ok_or("no home directory to keep the assignment in")?;
    assign_at(&path, app, slot)
}

fn assign_at(path: &Path, app: &str, slot: Option<&str>) -> Result<(), String> {
    let target = path.is_symlink().then(|| path.canonicalize()).transpose()
        .map_err(|error| format!("cannot resolve {}: {error}", path.display()))?;
    let path = target.as_deref().unwrap_or(path);
    let mut assigned = read_at(path)?;
    match slot {
        Some(slot) => assigned.insert(app.to_string(), slot.to_string()),
        None => assigned.remove(app),
    };
    let mut data = serde_json::to_vec_pretty(&assigned).map_err(|error| error.to_string())?;
    data.push(b'\n');
    crate::paths::write_atomic(path, data).map_err(|error| error.to_string())
}

/// What to set for a program to run on `gpu`. Mesa's drivers are told which
/// card by its slot. NVIDIA's own driver is not told which, only that it is
/// wanted, in the three places it looks.
pub fn environment(gpu: &Gpu) -> Vec<(&'static str, String)> {
    if gpu.driver == "nvidia" {
        return vec![
            ("__NV_PRIME_RENDER_OFFLOAD", "1".to_string()),
            ("__GLX_VENDOR_LIBRARY_NAME", "nvidia".to_string()),
            ("__VK_LAYER_NV_optimus", "NVIDIA_only".to_string()),
        ];
    }
    vec![("DRI_PRIME", format!("pci-{}", gpu.slot.replace([':', '.'], "_")))]
}

/// `env A=1 B=2 ` to go in front of `app`'s command line, or nothing when it
/// has no card of its own. Always look up the slot at launch, since render
/// node numbers can change after a disconnect or reboot.
pub fn launch_prefix(app: &str) -> String {
    let Some(slot) = assignments().remove(app) else { return String::new() };
    prefix_for(&slot, render_nodes::list())
}

fn prefix_for(slot: &str, mut nodes: impl Iterator<Item = render_nodes::Node>) -> String {
    use std::fmt::Write;

    let Some(node) = nodes.find(|node| node.slot == slot) else { return String::new() };
    let gpu = Gpu { name: node.basename, driver: node.driver, slot: node.slot };
    let mut prefix = String::from("env ");
    for (name, value) in environment(&gpu) {
        let _ = write!(prefix, "{name}={value} ");
    }
    prefix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assigning_a_card_preserves_invalid_files_and_other_assignments() {
        let root = std::env::temp_dir().join(format!("cae-assign-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("app-gpus.json");
        let slot = "0000:01:00.0";
        assign_at(&file, "first", Some(slot)).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink("app-gpus.json", &link).unwrap();
        assign_at(&link, "second", Some(slot)).unwrap();
        assert!(link.is_symlink());
        assign_at(&file, "second", None).unwrap();
        assert_eq!(read_at(&file).unwrap(), BTreeMap::from([("first".into(), slot.into())]));
        for invalid in [r#"{"first":"truncated"#, r#"{"first":"kept","other":{}}"#, "[]", ""] {
            std::fs::write(&file, invalid).unwrap();
            assert!(assign_at(&file, "second", Some(slot)).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), invalid);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn each_driver_is_told_in_its_own_way() {
        let radeon = Gpu { name: "Radeon 680M".into(), driver: "amdgpu".into(), slot: "0000:74:00.0".into() };
        assert_eq!(environment(&radeon), [("DRI_PRIME", "pci-0000_74_00_0".to_string())]);

        let nvidia = Gpu { name: "RTX 4070".into(), driver: "nvidia".into(), slot: "0000:01:00.0".into() };
        let set = environment(&nvidia);
        assert!(set.contains(&("__NV_PRIME_RENDER_OFFLOAD", "1".to_string())));
        assert!(!set.iter().any(|(name, _)| *name == "DRI_PRIME"), "NVIDIA's driver does not read Mesa's variable");
    }

    #[test]
    fn assignments_follow_render_slots_across_renumbering_and_disconnects() {
        use std::fs;

        let root = std::env::temp_dir().join(format!("cae-render-nodes-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let card = |node: &str, slot: &str, driver: &str| {
            let device = root.join(node).join("device");
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("uevent"), format!("DRIVER={driver}\nPCI_SLOT_NAME={slot}\n")).unwrap();
        };
        let amd = "0000:74:00.0";
        let nvidia = "0000:01:00.0";
        card("renderD129", nvidia, "nvidia");
        card("renderD128", amd, "amdgpu");
        card("card0", amd, "amdgpu");
        fs::create_dir(root.join("renderD130")).unwrap(); // missing device
        let slots = || render_nodes::in_dir(&root).map(|node| node.slot).collect::<Vec<_>>();
        let prefix = |slot| prefix_for(slot, render_nodes::in_dir(&root));
        assert_eq!(slots(), [amd, nvidia]);
        assert_eq!(prefix(amd), "env DRI_PRIME=pci-0000_74_00_0 ");
        fs::rename(root.join("renderD128"), root.join("renderD131")).unwrap();
        assert_eq!(slots(), [nvidia, amd]);
        assert_eq!(prefix(amd), "env DRI_PRIME=pci-0000_74_00_0 ");
        fs::remove_dir_all(root.join("renderD131")).unwrap();
        assert!(prefix(amd).is_empty(), "a remaining card node cannot take the missing render slot");
        assert_eq!(prefix(nvidia), "env __NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia __VK_LAYER_NV_optimus=NVIDIA_only ");
        fs::remove_dir_all(&root).unwrap();
        assert!(slots().is_empty());
    }

    #[test]
    fn the_helpers_listing_is_read() {
        let listed: Vec<Gpu> =
            serde_json::from_str(r#"[{"driver":"amdgpu","name":"Radeon 680M","node":"/dev/dri/renderD128","slot":"0000:74:00.0"}]"#).unwrap();
        assert_eq!(listed[0].slot, "0000:74:00.0");
    }
}
