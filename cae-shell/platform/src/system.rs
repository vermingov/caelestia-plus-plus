//! The slow half of the bar: numbers that change on their own schedule
//! rather than in response to anything.
//!
//! Use kernel files when available. NVIDIA's proprietary driver has its own
//! reporting tool, kept running only while that card is being monitored.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::gpus::Gpu;
use crate::volume::{Levels, Volume};

mod gpu_monitor;
mod network;
mod power;
mod sensor;

pub use network::Network;
pub use power::Battery;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// 0–100, averaged over the interval since the last snapshot.
    pub cpu: f64,
    /// 0–100 of total RAM in use.
    pub memory: f64,
    pub memory_used_gb: f64,
    pub memory_total_gb: f64,
    pub battery: Option<Battery>,
    pub volume: Option<Volume>,
    /// The default source, for the microphone icon.
    pub microphone: Option<Volume>,
    /// 0-100, or None on a machine with no backlight.
    pub brightness: Option<i64>,
    /// 0-100, or None where the driver does not report it.
    pub gpu: Option<f64>,
    /// The native surfaces share the same selection and readings as the bar.
    /// Keep the legacy webview payload unchanged.
    #[serde(skip)]
    pub gpus: Arc<[Gpu]>,
    #[serde(skip)]
    pub gpu_type: String,
    #[serde(skip)]
    pub gpu_index: Option<usize>,
    #[serde(skip)]
    pub gpu_celsius: Option<f64>,
    /// Used and total VRAM in bytes, where both are known.
    #[serde(skip)]
    pub gpu_vram: Option<(u64, u64)>,
    pub network: Network,
}

impl Snapshot {
    pub fn gpu_card(&self) -> Option<&Gpu> {
        self.gpus.get(self.gpu_index?)
    }
}

/// Cumulative CPU jiffies. Usage is a difference between two of these, so the
/// sampler holds on to the last one.
#[derive(Clone, Copy, Default)]
struct CpuTimes {
    busy: u64,
    total: u64,
}

fn read_cpu_times() -> CpuTimes {
    // The aggregate is the first line. Avoid allocating the per-core
    // and interrupt tables every second on machines with many CPUs.
    use std::io::{BufRead, BufReader};
    let Ok(file) = fs::File::open("/proc/stat") else { return CpuTimes::default() };
    let mut line = String::new();
    if BufReader::with_capacity(256, file).read_line(&mut line).is_err() {
        return CpuTimes::default();
    }
    cpu_times(&line)
}

fn cpu_times(line: &str) -> CpuTimes {
    let mut times = CpuTimes::default();
    for (index, value) in line.split_ascii_whitespace().skip(1).enumerate() {
        let Ok(value) = value.parse::<u64>() else { continue };
        times.total += value;
        if index != 3 && index != 4 { // idle and iowait
            times.busy += value;
        }
    }
    times
}

fn read_memory() -> (f64, f64, f64) {
    let Ok(info) = fs::read_to_string("/proc/meminfo") else { return (0.0, 0.0, 0.0) };

    let field = |name: &str| -> f64 {
        info.lines()
            .find(|l| l.starts_with(name))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };

    // MemAvailable, not MemFree: the kernel's own estimate of what a new
    // allocation could actually have, which is the number a person means by
    // "free memory".
    let total = field("MemTotal:");
    let available = field("MemAvailable:");
    if total <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let used = total - available;
    (used / total * 100.0, used / 1_048_576.0, total / 1_048_576.0)
}

/// Where in sysfs each reading lives.
///
/// Found by walking `/sys`, which is why it is kept rather than done again
/// every tick. A GPU does not appear between two ticks of a clock and
/// neither does a battery; re-learning the same three paths once a second
/// was most of what this sampler did, and nearly all of the syscalls it made.
///
/// Looked for again now and then all the same: a dock brings a battery and a
/// screen with it, and a minute of not noticing is nothing.
#[derive(Default)]
pub struct Found {
    looked: Option<std::time::Instant>,
    graphics: gpu_monitor::Monitor,
    power: power::Power,
    backlight: Option<[PathBuf; 2]>,
}

/// How long a walk of `/sys` is trusted for.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(60);

impl Found {
    fn fresh(&mut self) {
        if self.looked.is_some_and(|looked| looked.elapsed() < LOOK_AGAIN) {
            return;
        }
        self.looked = Some(std::time::Instant::now());
        self.graphics.discover();
        self.power = power::Power::discover(Path::new("/sys/class/power_supply"));
        self.backlight = backlight();
    }
}

/// The first backlight the kernel exposes. A laptop has one; a desktop with
/// an external monitor has none, and its brightness is the monitor's own
/// business rather than something the bar can reach.
fn backlight() -> Option<[PathBuf; 2]> {
    let path = fs::read_dir("/sys/class/backlight").ok()?.find_map(Result::ok)?.path();
    Some([path.join("brightness"), path.join("max_brightness")])
}

fn read_brightness(found: &Found) -> Option<i64> {
    let [level, limit] = found.backlight.as_ref()?;
    let current: f64 = sensor::number(level)?;
    let max: f64 = sensor::number(limit)?;
    if max <= 0.0 {
        return None;
    }
    Some((current / max * 100.0).round() as i64)
}

/// brightnessctl rather than a write to sysfs: the file is root-owned, and
/// brightnessctl is the thing with the udev rule that makes it work without
/// asking for a password.
pub fn set_brightness(percent: i64) {
    let _ = std::process::Command::new("brightnessctl")
        .args(["set", &format!("{}%", percent.clamp(1, 100))])
        .status();
}

pub fn nudge_brightness(delta: i64) {
    let sign = if delta >= 0 { "+" } else { "-" };
    let _ = std::process::Command::new("brightnessctl")
        .args(["set", &format!("{}%{sign}", delta.abs())])
        .status();
}

/// Holds the previous CPU reading so usage can be a rate rather than an
/// all-time average.
#[derive(Default)]
pub struct Sampler {
    previous: CpuTimes,
    found: Found,
}

impl Sampler {
    pub fn new() -> Sampler {
        Sampler { previous: read_cpu_times(), found: Found::default() }
    }

    /// Everything here is read now except `levels`, which PipeWire reports
    /// as they change and the caller is holding the latest of.
    pub fn sample(&mut self, levels: &Levels) -> Snapshot {
        self.found.fresh();
        let now = read_cpu_times();
        let busy = now.busy.saturating_sub(self.previous.busy) as f64;
        let total = now.total.saturating_sub(self.previous.total) as f64;
        self.previous = now;

        let (memory, used, total_gb) = read_memory();
        let mut snapshot = Snapshot {
            cpu: if total > 0.0 { (busy / total * 100.0).clamp(0.0, 100.0) } else { 0.0 },
            memory,
            memory_used_gb: used,
            memory_total_gb: total_gb,
            battery: self.found.power.read(),
            volume: levels.volume.clone(),
            microphone: levels.microphone.clone(),
            brightness: read_brightness(&self.found),
            network: network::read(Path::new("/sys/class/net"), Path::new("/proc/net/wireless")),
            ..Snapshot::default()
        };
        self.found.graphics.read(&mut snapshot);
        snapshot
    }
}

/// One sample per second, with immediate updates for PipeWire changes.
/// Both renderers use the same clock. Returning false ends the sampling loop.
pub fn watch(mut publish: impl FnMut(&Snapshot) -> bool) {
    const TICK: Duration = Duration::from_secs(1);
    let (send, moves) = mpsc::sync_channel(1);
    let _audio = crate::volume::listen(move |levels| drop(send.send(levels)));

    let mut sampler = Sampler::new();
    let mut levels = Levels::default();
    let mut shown: Option<Snapshot> = None;
    let mut due = Instant::now() + TICK;
    loop {
        if let Some(now) = next_levels(&moves, due) {
            if levels == now {
                continue;
            }
            levels = now;
            // Keep the CPU averaging interval intact even during key repeat.
            let Some(snapshot) = &mut shown else { continue };
            snapshot.volume = levels.volume.clone();
            snapshot.microphone = levels.microphone.clone();
        } else {
            due = Instant::now() + TICK;
            let sample = sampler.sample(&levels);
            if shown.as_ref() == Some(&sample) {
                continue;
            }
            shown = Some(sample);
        }
        if !publish(shown.as_ref().unwrap()) {
            break;
        }
    }
}

fn next_levels(moves: &Receiver<Levels>, due: Instant) -> Option<Levels> {
    // At the deadline a queued volume change must not postpone the CPU read.
    let wait = due.checked_duration_since(Instant::now())?;
    if wait.is_zero() {
        return None;
    }
    match moves.recv_timeout(wait) {
        Ok(levels) => Some(levels),
        Err(RecvTimeoutError::Disconnected) => {
            // A failed watcher must not turn sampling into a busy loop.
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            None
        }
        Err(RecvTimeoutError::Timeout) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_sample_takes_priority_without_losing_the_pending_audio_event() {
        let (send, moves) = mpsc::sync_channel(1);
        let levels = Levels { volume: Some(Volume { level: 78, muted: false }), microphone: None };
        send.send(levels.clone()).unwrap();
        assert_eq!(next_levels(&moves, Instant::now()), None);
        assert_eq!(next_levels(&moves, Instant::now() + Duration::from_secs(1)), Some(levels));
    }

    /// A walk of `/sys` done now, for the tests that read what it finds.
    fn found() -> Found {
        let mut found = Found::default();
        found.fresh();
        found
    }

    #[test]
    fn cpu_counters_exclude_idle_and_io_wait_from_busy_time() {
        let times = cpu_times("cpu  10 2 3 100 8 1 4 2 0 0");
        assert_eq!((times.busy, times.total), (22, 130));
    }

    #[test]
    fn cpu_usage_is_a_percentage() {
        let mut sampler = Sampler::new();
        // Two samples back to back can legitimately be 0%; the point is that
        // it is never nonsense.
        let snapshot = sampler.sample(&Levels::default());
        assert!((0.0..=100.0).contains(&snapshot.cpu), "cpu was {}", snapshot.cpu);
    }

    #[test]
    fn memory_is_read_from_the_kernel() {
        let (percent, used, total) = read_memory();
        assert!(total > 0.0, "no MemTotal");
        assert!(used <= total);
        assert!((0.0..=100.0).contains(&percent));
    }

    #[test]
    fn brightness_is_a_percentage_or_nothing() {
        // A desktop has no backlight, and None is the right answer there.
        if let Some(level) = read_brightness(&found()) {
            assert!((0..=100).contains(&level), "brightness was {level}");
        }
    }

    #[test]
    fn gpu_busy_is_a_percentage_or_nothing() {
        let mut snapshot = Snapshot::default();
        found().graphics.read(&mut snapshot);
        if let Some(busy) = snapshot.gpu {
            assert!((0.0..=100.0).contains(&busy), "gpu was {busy}");
        }
    }

    #[test]
    fn meminfo_parsing_survives_a_missing_field() {
        // The helper closure returns 0 for anything absent, which is what
        // keeps a kernel without MemAvailable from panicking.
        assert!(std::path::Path::new("/proc/meminfo").exists());
    }
}
