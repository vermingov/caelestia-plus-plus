//! One managed producer for the selected NVIDIA device.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::children;

use super::{LOOK_AGAIN, Reading, memory, percent};

/// Poll with zero timeout so volume and battery updates can continue
/// when the driver stalls.
pub(super) struct Nvidia {
    pub(super) slot: String,
    child: Option<Child>,
    pending: Vec<u8>,
    last: Reading,
    updated: Instant,
}

impl Nvidia {
    pub(super) fn start(slot: &str) -> Self {
        let mut command = Command::new("nvidia-smi");
        children::bind_to_parent(&mut command);
        let child = command
            .args([
                "-i",
                slot,
                "--query-gpu=pci.bus_id,utilization.gpu,temperature.gpu,memory.used,memory.total",
                "--format=csv,noheader,nounits",
                "--loop=1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        Self::new(slot, child)
    }

    pub(super) fn new(slot: &str, child: Option<Child>) -> Self {
        Self { slot: slot.to_owned(), child, pending: Vec::new(), last: Reading::default(), updated: Instant::now() }
    }

    pub(super) fn read(&mut self) -> Reading {
        if self.child.is_none() && self.updated.elapsed() >= LOOK_AGAIN {
            *self = Self::start(&self.slot);
        }
        let Some(pipe) = self.child.as_mut().and_then(|child| child.stdout.as_mut()) else { return Reading::default() };
        // Catch up after a pause without letting a noisy driver monopolise
        // the sampler. A normal tick needs one poll and at most one read.
        for _ in 0..8 {
            if !children::readable(pipe, Some(Duration::ZERO)) {
                break;
            }
            let mut buf = [0; 1024];
            let count = pipe.read(&mut buf).unwrap_or_default();
            if count == 0 {
                self.stop();
                return Reading::default();
            }
            self.pending.extend_from_slice(&buf[..count]);
            if let Some(end) = self.pending.iter().rposition(|&b| b == b'\n') {
                let lines = String::from_utf8_lossy(&self.pending[..end]);
                if let Some(reading) = lines.lines().rev().find_map(|line| nvidia_line(line, &self.slot)) {
                    self.last = reading;
                    self.updated = Instant::now();
                }
                self.pending.drain(..=end);
            }
            if self.pending.len() >= buf.len() {
                self.pending.clear();
            }
            if count < buf.len() {
                break;
            }
        }
        if self.updated.elapsed() > Duration::from_secs(5) {
            self.stop();
            return Reading::default();
        }
        self.last
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            self.updated = Instant::now();
        }
    }
}

impl Drop for Nvidia {
    fn drop(&mut self) {
        self.stop();
    }
}

fn nvidia_line(line: &str, slot: &str) -> Option<Reading> {
    let mut fields = line.split(',').map(str::trim);
    // NVIDIA prints eight hex digits for the PCI domain, sysfs uses four.
    if !fields.next()?.trim_start_matches('0').eq_ignore_ascii_case(slot.trim_start_matches('0')) {
        return None;
    }
    let busy = percent(fields.next()?);
    let celsius = fields.next()?.parse::<f64>().ok().filter(|value| value.is_finite());
    let bytes = |field: &str| field.parse::<u64>().ok()?.checked_mul(1 << 20);
    let vram = memory(bytes(fields.next()?), bytes(fields.next()?));
    Some(Reading { busy, celsius, vram })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_uses_the_newest_complete_sample_after_a_pause() {
        // A single pipe write, followed by a handshake so all rows are
        // available at the same tick. The child waits for us to close stdin.
        let rows: String = (0..100).map(|p| format!("test, {p}, 53, 200, 4096\n")).collect();
        let mut child = Command::new("sh")
            .args(["-c", r#"printf '%s' "$1"; printf x >&2; read -r hold"#, "fixture", &rows])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stderr.take().unwrap().read_exact(&mut [0]).unwrap();
        let mut stream = Nvidia::new("test", Some(child));
        assert_eq!(stream.read().busy, Some(99.));
    }

    #[test]
    fn nvidia_checks_the_bus_id_and_keeps_unavailable_values_missing() {
        let slot = "0000:0a:00.0";
        let line = "00000000:0A:00.0, 0, 53, 100, 8192";
        assert_eq!(nvidia_line(line, slot), Some(Reading { busy: Some(0.), celsius: Some(53.), vram: Some((100 << 20, 8192 << 20)) }));
        assert_eq!(nvidia_line(line, "0000:0b:00.0"), None);
        assert_eq!(nvidia_line("NVRM: Xid", slot), None);
        assert_eq!(nvidia_line("0000:0a:00.0, N/A, [N/A], 40, N/A", slot), Some(Reading::default()));
        assert_eq!(nvidia_line("0000:0a:00.0, 101, NaN, 16, 8", slot), Some(Reading::default()));
    }
}
