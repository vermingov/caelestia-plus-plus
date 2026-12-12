//! One source for the graphics card's identity and measurements. DRM node
//! numbers can change across boots and a render node and a card can point
//! at the same device. Keep the PCI address both in settings and here.

mod nvidia;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::gpus::{self, Gpu};
use crate::{logo, paths};

use super::{LOOK_AGAIN, Snapshot, sensor};
use nvidia::Nvidia;

#[derive(Default)]
pub(super) struct Monitor {
    cards: Vec<Card>,
    labels: Arc<[Gpu]>,
    shell: SettingsFile,
    prefs: SettingsFile,
    preference: String,
    stats_hidden: bool,
    bar_gpu_hidden: bool,
    dashboard_hidden: bool,
    nvidia: Option<Nvidia>,
}

#[derive(Default)]
struct SettingsFile {
    path: Option<PathBuf>,
    revision: Option<paths::Revision>,
}

impl SettingsFile {
    /// Keep the last good settings while a file is incomplete or unreadable.
    /// Parse each revision once and restore defaults once on removal.
    fn changed(&mut self) -> Option<Value> {
        let path = self.path.as_ref()?;
        let revision = match fs::metadata(path) {
            Ok(file) => paths::revision_of(&file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return self.revision.take().map(|_| Value::Null),
            Err(_) => return None,
        };
        if self.revision == Some(revision) {
            return None;
        }
        let data = fs::read(path).ok()?;
        self.revision = Some(revision);
        let value: Value = serde_json::from_slice(&data).ok()?;
        value.is_object().then_some(value)
    }
}

#[derive(PartialEq)]
struct Card {
    gpu: Gpu,
    pci_id: String,
    device: PathBuf,
    nvidia_info: Option<PathBuf>,
    boot: bool,
    status: PathBuf,
    busy: Option<PathBuf>,
    vram: Option<[PathBuf; 2]>,
    temperature: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reading {
    busy: Option<f64>,
    celsius: Option<f64>,
    vram: Option<(u64, u64)>,
}

impl Monitor {
    pub(super) fn discover(&mut self) {
        self.shell.path = paths::shell_file();
        self.prefs.path = paths::prefs_file();
        let cards = devices(Path::new("/sys/class/drm"), Path::new("/proc/driver/nvidia/gpus"));
        // The helper uses lspci. Ask only when the set of devices changes,
        // never on the one-second sampling path.
        if cards != self.cards {
            let names = if cards.is_empty() { Vec::new() } else { gpus::list() };
            self.labels = cards.iter().map(|card| card.label(&names)).collect();
            self.cards = cards;
        }
    }

    fn preferences(&mut self) {
        if let Some(shell) = self.shell.changed() {
            self.preference = shell.pointer("/services/gpuType").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
            // Both bars inject sysStats unless the layout explicitly disables it.
            self.stats_hidden = !logo::entries_of(shell.pointer("/bar/entries"))
                .iter()
                .any(|(id, enabled)| id == "sysStats" && *enabled);
            self.dashboard_hidden = ["/dashboard/enabled", "/dashboard/showPerformance", "/dashboard/performance/showGpu"]
                .iter()
                .any(|key| shell.pointer(key).and_then(Value::as_bool) == Some(false));
        }
        if let Some(prefs) = self.prefs.changed() {
            self.bar_gpu_hidden = prefs.get("barShowGpu").and_then(Value::as_bool) == Some(false);
        }
    }

    pub(super) fn read(&mut self, snapshot: &mut Snapshot) {
        self.preferences();
        snapshot.gpus = self.labels.clone();
        snapshot.gpu_type.clone_from(&self.preference);
        // Settings still needs the catalog and selection with both readouts
        // hidden, but there is no consumer for a measurement then.
        let sampling = !self.dashboard_hidden || (!self.stats_hidden && !self.bar_gpu_hidden);
        let selected = choose(&self.cards, &self.preference, sampling);
        snapshot.gpu_index = selected.map(|(index, _)| index);
        let card = selected.and_then(|(index, awake)| awake.then_some(&self.cards[index]));
        let slot = card.filter(|card| card.gpu.driver == "nvidia").map(|card| card.gpu.slot.as_str());
        if self.nvidia.as_ref().map(|stream| stream.slot.as_str()) != slot {
            self.nvidia = None; // Reap the old process before starting the next one.
            self.nvidia = slot.map(Nvidia::start);
        }
        let reading = match &mut self.nvidia {
            Some(stream) => stream.read(),
            None => card.map(Card::read).unwrap_or_default(),
        };
        (snapshot.gpu, snapshot.gpu_celsius, snapshot.gpu_vram) = (reading.busy, reading.celsius, reading.vram);
    }
}

/// The selected index and whether we should read its counters. Explicit
/// slots stay selected through suspend, even when readings are unavailable.
fn choose(cards: &[Card], preference: &str, sampling: bool) -> Option<(usize, bool)> {
    let fits = |card: &Card| match preference {
        "" => true,
        "None" => false,
        "NVIDIA" => card.gpu.driver == "nvidia",
        "GENERIC" => card.gpu.driver != "nvidia",
        slot => card.gpu.slot.eq_ignore_ascii_case(slot),
    };
    // Prefer an awake card with a utilisation counter, then the boot display.
    // The catalog is in slot order, so the tie-break is stable.
    let candidates = cards.iter().enumerate().filter(|(_, card)| fits(card));
    let status = candidates.map(|(index, card)| (index, sampling && !card.unavailable()));
    status.min_by_key(|&(index, awake)| {
        let card = &cards[index];
        (!awake, !(card.busy.is_some() || card.gpu.driver == "nvidia"), !card.boot)
    })
}

fn devices(drm: &Path, nvidia: &Path) -> Vec<Card> {
    let mut devices = BTreeMap::new();
    for entry in fs::read_dir(drm).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(number) = name.strip_prefix("card").or_else(|| name.strip_prefix("renderD")) else { continue };
        if number.parse::<u32>().is_err() {
            continue; // card0-DP-1 and other connectors
        }
        // Resolve once, so a hotplug reusing card0 cannot inherit its name.
        let Ok(device) = entry.path().join("device").canonicalize() else { continue };
        let Ok(event) = fs::read_to_string(device.join("uevent")) else { continue };
        let field = |key| event.lines().find_map(|line| line.strip_prefix(key)).map(str::trim);
        let Some(driver) = field("DRIVER=") else { continue };
        let slot = field("PCI_SLOT_NAME=").or_else(|| {
            // A platform GPU can have a render node without being on PCI.
            if name.starts_with("renderD") {
                device.file_name()?.to_str()
            } else {
                None
            }
        });
        let Some(slot) = slot.filter(|slot| !slot.is_empty()) else { continue };
        let gpu = Gpu { slot: slot.to_string(), driver: driver.to_string(), name: String::new() };
        let pci_id = field("PCI_ID=").unwrap_or_default();
        devices.entry(gpu.slot.clone()).or_insert_with(|| Card::new(gpu, device, pci_id));
    }

    // The proprietary driver can also own a GPU without a DRM node.
    for entry in fs::read_dir(nvidia).into_iter().flatten().flatten() {
        let slot = entry.file_name().to_string_lossy().into_owned();
        let device = Path::new("/sys/bus/pci/devices").join(&slot);
        if !device.is_dir() {
            continue;
        }
        let gpu = Gpu { slot: slot.clone(), driver: "nvidia".into(), name: String::new() };
        let card = devices.entry(slot).or_insert_with(|| Card::new(gpu, device, ""));
        card.nvidia_info = Some(entry.path().join("information"));
    }
    devices.into_values().collect()
}

impl Card {
    fn new(gpu: Gpu, device: PathBuf, pci_id: &str) -> Self {
        let boot = fs::read_to_string(device.join("boot_vga")).is_ok_and(|value| value.trim() == "1");
        let status = device.join("power/runtime_status");
        let busy = device.join("gpu_busy_percent");
        let busy = busy.is_file().then_some(busy);
        let vram = [device.join("mem_info_vram_used"), device.join("mem_info_vram_total")];
        let vram = vram.iter().all(|path| path.is_file()).then_some(vram);
        let temperature = fs::read_dir(device.join("hwmon"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|sensor| sensor.path().join("temp1_input"))
            .filter(|path| path.is_file())
            .min();
        Card { gpu, pci_id: pci_id.to_owned(), device, nvidia_info: None, boot, status, busy, vram, temperature }
    }

    fn label(&self, names: &[Gpu]) -> Gpu {
        let mut gpu = self.gpu.clone();
        if let Some(info) = self.nvidia_info.as_ref().and_then(|path| fs::read_to_string(path).ok())
            && let Some(name) = info.lines().find_map(|line| line.strip_prefix("Model:")).map(str::trim)
            && !name.is_empty()
        {
            gpu.name = name.to_owned();
            return gpu;
        }
        let known = names.iter().find(|other| other.slot == gpu.slot && !other.name.is_empty() && other.name != gpu.slot);
        gpu.name = if let Some(other) = known {
            other.name.clone()
        } else if let Some(name) = local_name(&self.pci_id) {
            name
        } else {
            let maker = match gpu.driver.as_str() {
                "amdgpu" | "radeon" => "AMD",
                "nvidia" | "nouveau" => "NVIDIA",
                "i915" | "xe" => "Intel",
                driver => driver,
            };
            format!("{maker} {}", self.pci_id).trim_end().to_owned()
        };
        gpu
    }

    fn unavailable(&self) -> bool {
        match sensor::read(&self.status, |status| matches!(status, "suspended" | "suspending")) {
            Ok(suspended) => suspended,
            // Some drivers lack runtime_status. Only a missing device
            // directory means the card was unplugged since discovery.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => matches!(self.device.try_exists(), Ok(false)),
            Err(_) => false,
        }
    }

    fn read(&self) -> Reading {
        let busy = self.busy.as_ref().and_then(|path| sensor::read(path, percent).ok().flatten());
        let celsius = self.temperature.as_ref().and_then(sensor::number::<i64>).map(|value| value as f64 / 1000.);
        let vram = self.vram.as_ref().and_then(|[used, total]| memory(sensor::number(used), sensor::number(total)));
        Reading { busy, celsius, vram }
    }
}

/// A session may not have the helper or lspci on its PATH. Read the local
/// PCI database only when naming a new device, one line at a time.
fn local_name(pci_id: &str) -> Option<String> {
    let (vendor, device) = pci_id.split_once(':')?;
    ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids"]
        .iter()
        .find_map(|path| pci_name(BufReader::new(fs::File::open(path).ok()?), vendor, device))
}

fn pci_name(mut data: impl BufRead, vendor: &str, device: &str) -> Option<String> {
    let mut selected = false;
    let mut line = String::new();
    loop {
        line.clear();
        if data.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        // Vendor lines start at the margin. Devices are indented once,
        // subsystem variants twice. IDs repeat under different vendors.
        if !line.starts_with('\t') {
            if selected {
                return None;
            }
            selected = line.split_whitespace().next()?.eq_ignore_ascii_case(vendor);
        } else if selected && !line.starts_with("\t\t") {
            let Some((id, name)) = line.trim().split_once(char::is_whitespace) else { continue };
            if id.eq_ignore_ascii_case(device) {
                let name = name.trim();
                let model = name.strip_suffix(']').and_then(|name| name.rsplit_once('[')).map(|(_, model)| model);
                return Some(model.unwrap_or(name).to_owned());
            }
        }
    }
}

fn percent(value: &str) -> Option<f64> {
    value.parse().ok().filter(|busy| (0.0..=100.0).contains(busy))
}

fn memory(used: Option<u64>, total: Option<u64>) -> Option<(u64, u64)> {
    used.zip(total).filter(|(used, total)| *total > 0 && used <= total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_device_names_are_scoped_to_the_vendor() {
        let db =
            b"1002  AMD\n\t1681  Rembrandt [Radeon 680M]\n\t\t2484  0000  Subsystem\n10de  NVIDIA\n\t2484  GA104 [GeForce RTX 3070]\n";
        assert_eq!(pci_name(&db[..], "1002", "1681").as_deref(), Some("Radeon 680M"));
        assert_eq!(pci_name(&db[..], "10DE", "2484").as_deref(), Some("GeForce RTX 3070"));
        assert_eq!(pci_name(&db[..], "1002", "2484"), None);
    }

    #[test]
    fn one_pci_slot_supplies_the_name_and_all_three_readings() {
        let root = std::env::temp_dir().join(format!("cae-gpu-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let card = |node: &str, slot: &str, driver: &str| {
            let device = root.join(node).join("device");
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("uevent"), format!("DRIVER={driver}\nPCI_SLOT_NAME={slot}\n")).unwrap();
            device
        };
        let integrated = card("card2", "0000:74:00.0", "amdgpu");
        fs::write(integrated.join("boot_vga"), "1").unwrap();
        fs::write(integrated.join("gpu_busy_percent"), "9").unwrap();
        let discrete = card("card0", "0000:01:00.0", "amdgpu");
        fs::write(discrete.join("gpu_busy_percent"), "87\n").unwrap();
        fs::create_dir_all(discrete.join("hwmon/hwmon5")).unwrap();
        fs::write(discrete.join("hwmon/hwmon5/temp1_input"), "66500\n").unwrap();
        fs::write(discrete.join("mem_info_vram_used"), "2048").unwrap();
        fs::write(discrete.join("mem_info_vram_total"), "8192").unwrap();
        fs::create_dir(root.join("renderD128")).unwrap();
        std::os::unix::fs::symlink(&discrete, root.join("renderD128/device")).unwrap();
        card("card0-DP-1", "0000:02:00.0", "amdgpu");
        card("card3", "0000:03:00.0", "i915");
        card("card4", "0000:04:00.0", "nvidia");

        let cards = devices(&root, &root.join("missing"));
        assert_eq!(cards.len(), 4, "skip connectors and merge duplicate DRM nodes");
        let labels = [
            Gpu { name: "Radeon 680M".into(), driver: "amdgpu".into(), slot: "0000:74:00.0".into() },
            Gpu { name: "Radeon RX".into(), driver: "amdgpu".into(), slot: "0000:01:00.0".into() },
        ];
        assert_eq!(choose(&cards, "NVIDIA", true), Some((2, true)));
        assert_eq!(choose(&cards, "GENERIC", true), Some((3, true)));
        assert_eq!(choose(&cards, "0000:05:00.0", true), None);
        let config = root.join("shell.json");
        let mut monitor = Monitor {
            labels: cards.iter().map(|card| card.label(&labels)).collect(),
            cards,
            shell: SettingsFile { path: Some(config.clone()), ..SettingsFile::default() },
            ..Monitor::default()
        };
        let mut snapshot = Snapshot::default();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu_card(), Some(&labels[0]));
        assert_eq!((snapshot.gpu, snapshot.gpu_celsius, snapshot.gpu_vram), (Some(9.), None, None));

        // Auto follows an awake, measurable card even if the boot GPU has
        // gone to sleep. A pinned slot below must not move when it sleeps.
        fs::create_dir(integrated.join("power")).unwrap();
        fs::write(integrated.join("power/runtime_status"), "suspended").unwrap();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu_card(), Some(&labels[1]));
        assert_eq!(snapshot.gpu, Some(87.));
        fs::write(integrated.join("power/runtime_status"), "active").unwrap();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu_card(), Some(&labels[0]));

        fs::write(&config, r#"{"services":{"gpuType":"0000:01:00.0"}}"#).unwrap();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu_type, "0000:01:00.0");
        assert_eq!(snapshot.gpu_card(), Some(&labels[1]));
        assert_eq!((snapshot.gpu, snapshot.gpu_celsius, snapshot.gpu_vram), (Some(87.), Some(66.5), Some((2048, 8192))));

        fs::create_dir(discrete.join("power")).unwrap();
        fs::write(discrete.join("power/runtime_status"), "suspended").unwrap();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu_card(), Some(&labels[1]));
        assert_eq!((snapshot.gpu, snapshot.gpu_celsius, snapshot.gpu_vram), (None, None, None));

        // A selected GPU with no counters never borrows the other one's.
        monitor.preference = "0000:03:00.0".into();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu_card().unwrap().name, "Intel");
        assert_eq!((snapshot.gpu, snapshot.gpu_celsius, snapshot.gpu_vram), (None, None, None));
        monitor.preference = "None".into();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu_card(), None);
        assert_eq!(snapshot.gpu, None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn incomplete_or_unreadable_settings_keep_the_choice_until_removal() {
        let root = std::env::temp_dir().join(format!("cae-gpu-config-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("shell.json");
        let mut monitor = Monitor {
            shell: SettingsFile { path: Some(file.clone()), ..SettingsFile::default() },
            preference: "0000:01:00.0".into(),
            ..Monitor::default()
        };
        monitor.preferences();
        assert_eq!(monitor.preference, "0000:01:00.0");
        // The repaired file has the same length and keeps its mtime.
        fs::write(&file, r#"{"services":{"gpuType":"None"},"#).unwrap();
        let stamp = fs::metadata(&file).unwrap().modified().unwrap();
        monitor.preferences();
        assert_eq!(monitor.preference, "0000:01:00.0");
        assert!(monitor.shell.revision == paths::revision(&file));
        fs::write(&file, r#"{"services":{"gpuType":"None"}}"#).unwrap();
        fs::File::options().write(true).open(&file).unwrap().set_modified(stamp).unwrap();
        monitor.preferences();
        assert_eq!(monitor.preference, "None");

        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&file, &file).unwrap(); // Metadata fails with ELOOP.
        monitor.preferences();
        assert_eq!(monitor.preference, "None");
        fs::remove_file(&file).unwrap();
        monitor.preferences();
        assert_eq!(monitor.preference, "");
        assert!(monitor.shell.changed().is_none(), "apply defaults only once");
        fs::write(&file, r#"{"services":{"gpuType":"GENERIC"}}"#).unwrap();
        monitor.preferences();
        assert_eq!(monitor.preference, "GENERIC");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hiding_both_readouts_stops_nvidia_and_keeps_the_settings_catalog() {
        let root = std::env::temp_dir().join(format!("cae-gpu-hidden-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let shell = root.join("shell.json");
        let prefs = root.join("prefs.json");
        fs::write(&shell, r#"{"dashboard":{"performance":{"showGpu":false}}}"#).unwrap();
        let gpu = Gpu { name: "RTX 4070".into(), driver: "nvidia".into(), slot: "0000:01:00.0".into() };
        let mut monitor = Monitor {
            shell: SettingsFile { path: Some(shell), ..SettingsFile::default() },
            prefs: SettingsFile { path: Some(prefs.clone()), ..SettingsFile::default() },
            cards: vec![Card::new(gpu.clone(), root.clone(), "")],
            labels: vec![gpu.clone()].into(),
            // A stream in its retry interval, without starting an external process.
            nvidia: Some(Nvidia::new(&gpu.slot, None)),
            ..Monitor::default()
        };
        let mut snapshot = Snapshot::default();
        monitor.read(&mut snapshot);
        assert!(monitor.nvidia.is_some(), "the bar still needs GPU readings");
        fs::write(&prefs, r#"{"barShowGpu":false}"#).unwrap();
        snapshot.gpu = Some(25.);
        monitor.read(&mut snapshot);
        assert!(monitor.nvidia.is_none());
        assert_eq!(snapshot.gpu_card(), Some(&gpu));
        assert_eq!(snapshot.gpu, None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gpu_reads_follow_the_dashboard_tab_and_the_resolved_bar_entries() {
        let root = std::env::temp_dir().join(format!("cae-gpu-views-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let shell = root.join("shell.json");
        let prefs = root.join("prefs.json");
        fs::write(root.join("gpu_busy_percent"), "42").unwrap();
        let gpu = Gpu { name: "test".into(), driver: "amdgpu".into(), slot: "0000:01:00.0".into() };
        let mut monitor = Monitor {
            shell: SettingsFile { path: Some(shell.clone()), ..SettingsFile::default() },
            prefs: SettingsFile { path: Some(prefs.clone()), ..SettingsFile::default() },
            cards: vec![Card::new(gpu.clone(), root.clone(), "")],
            labels: vec![gpu.clone()].into(),
            ..Monitor::default()
        };
        let mut snapshot = Snapshot::default();
        let mut check = |config: &str, busy| {
            fs::write(&shell, config).unwrap();
            monitor.read(&mut snapshot);
            assert_eq!(snapshot.gpu_card(), Some(&gpu));
            assert_eq!(snapshot.gpu, busy, "{config}");
        };

        fs::write(&prefs, r#"{"barShowGpu":false}"#).unwrap();
        check("{}", Some(42.));
        check(r#"{"dashboard":{"showPerformance":false}}"#, None);
        check(r#"{"dashboard":{"enabled":false}}"#, None);
        check(r#"{"dashboard":{"showOnHover":false}}"#, Some(42.));

        fs::write(&prefs, "{}").unwrap();
        check(r#"{"dashboard":{"enabled":false},"bar":{"entries":[{"id":"sysStats","enabled":false}]}}"#, None);
        check(r#"{"dashboard":{"enabled":false},"bar":{"entries":[{"id":"clock"}]}}"#, Some(42.));
        check(r#"{"bar":{"entries":[{"id":"sysStats","enabled":false}]}}"#, Some(42.));

        fs::write(&prefs, r#"{"barShowGpu":false}"#).unwrap();
        check(r#"{"dashboard":{"enabled":false}}"#, None);
        fs::remove_file(&prefs).unwrap();
        monitor.read(&mut snapshot);
        assert_eq!(snapshot.gpu, Some(42.), "the default bar needs readings again");
        assert!(monitor.dashboard_hidden, "unrelated shell settings must survive");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unplugged_card_is_unavailable_until_rediscovery() {
        let root = std::env::temp_dir().join(format!("cae-gpu-unplug-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let gpu = Gpu { name: "test".into(), driver: "nvidia".into(), slot: "0000:01:00.0".into() };
        let cards = [Card::new(gpu, root.clone(), "")];
        assert_eq!(choose(&cards, "", true), Some((0, true)), "runtime_status is optional");
        fs::remove_dir_all(root).unwrap();
        assert_eq!(choose(&cards, "", true), Some((0, false)));
    }
}
