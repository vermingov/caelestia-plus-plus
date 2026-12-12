//! The default sink and source: how loud, and whether muted.
//!
//! PipeWire keeps this in no file, so every answer costs a `wpctl`. It used
//! to be asked twice a second for the life of the session, whether or not
//! anything had been touched, which made it most of the processes the bar
//! ever started. Now `pactl subscribe` sleeps on PipeWire's own event stream,
//! and the question is only asked when the answer can have changed — which is
//! also the moment it changes, rather than up to a second later.

use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::Serialize;

use crate::children;

/// The least time between two readings while the levels keep moving. A held
/// volume key is twenty-five changes a second, and nobody reads the number
/// that fast.
const SETTLE: Duration = Duration::from_millis(100);

/// How often to look when there is no event stream to wait on.
const POLL: Duration = Duration::from_secs(1);

/// The two ends, by the names PipeWire has for whichever of each is in use.
const SPEAKERS: &str = "@DEFAULT_AUDIO_SINK@";
const MICROPHONE: &str = "@DEFAULT_AUDIO_SOURCE@";

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Volume {
    /// 0–100, which may exceed 100 where the sink allows it.
    pub level: i64,
    pub muted: bool,
}

/// Both ends at once, since one event can move either.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels {
    pub volume: Option<Volume>,
    /// The default source, for the microphone icon.
    pub microphone: Option<Volume>,
}

/// A single volume key should only query the end that moved. Hotplug,
/// server changes and reconnects can change both defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Changed {
    Output,
    Input,
    Both,
}

impl Changed {
    fn merge(self, other: Self) -> Self {
        if self == other { self } else { Self::Both }
    }

    fn read(self, known: Option<&Levels>, mut query: impl FnMut(&str) -> Option<Volume>) -> Levels {
        let mut levels = known.cloned().unwrap_or_default();
        if self != Self::Input || known.is_none() {
            levels.volume = query(SPEAKERS);
        }
        if self != Self::Output || known.is_none() {
            levels.microphone = query(MICROPHONE);
        }
        levels
    }
}

fn read_node(node: &str) -> Option<Volume> {
    let output = Command::new("wpctl").args(["get-volume", node]).output().ok()?;
    parse(&String::from_utf8_lossy(&output.stdout))
}

/// "Volume: 0.42" or "Volume: 0.42 [MUTED]".
fn parse(reply: &str) -> Option<Volume> {
    let level = reply.split_whitespace().nth(1)?.parse::<f64>().ok()?;
    Some(Volume { level: (level * 100.0).round() as i64, muted: reply.contains("MUTED") })
}

/// Ignore client events, including the ones created by our own wpctl.
fn affected(event: &str) -> Option<Changed> {
    let mut fields = event.split_whitespace();
    let action = fields.nth(1)?;
    match (action, fields.nth(1)?) {
        ("'change'", "sink") => Some(Changed::Output),
        ("'change'", "source") => Some(Changed::Input),
        (_, "server" | "sink" | "source") => Some(Changed::Both),
        _ => None,
    }
}

fn subscription() -> Command {
    let mut command = Command::new("pactl");
    command
        .arg("subscribe")
        // The event lines are translated, and they are parsed by position.
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    children::bind_to_parent(&mut command);
    command
}

/// What the event stream had to say.
enum Heard {
    /// Something that can have moved a level.
    Levels(Changed),
    /// Something else: a client coming or going, a stream starting.
    Noise,
    /// Nothing, in the time allowed.
    Nothing,
    /// `pactl` is gone.
    Closed,
}

struct Events {
    lines: BufReader<ChildStdout>,
    line: String,
}

impl Events {
    fn new(stdout: ChildStdout) -> Events {
        Events { lines: BufReader::new(stdout), line: String::new() }
    }

    /// The next event, waiting up to `patience` for one, or for as long as it
    /// takes when given none.
    fn next(&mut self, patience: Option<Duration>) -> Heard {
        // Lines that arrived together are already in the buffer, and the pipe
        // will never turn readable on their account.
        if self.lines.buffer().is_empty() && !children::readable(self.lines.get_ref(), patience) {
            return Heard::Nothing;
        }
        self.line.clear();
        match self.lines.read_line(&mut self.line) {
            Ok(0) | Err(_) => Heard::Closed,
            Ok(_) => affected(&self.line).map_or(Heard::Noise, Heard::Levels),
        }
    }

    /// Reads through everything already waiting, and says whether any of it
    /// can have moved a level.
    fn moved_meanwhile(&mut self) -> Option<Changed> {
        let mut moved: Option<Changed> = None;
        loop {
            match self.next(Some(Duration::ZERO)) {
                Heard::Levels(next) => moved = Some(moved.map_or(next, |earlier| earlier.merge(next))),
                Heard::Noise => {}
                // A stream that has ended says so again to whoever asks
                // next, which leaves what came before the end to be answered.
                Heard::Nothing | Heard::Closed => return moved,
            }
        }
    }
}

/// Calls `on_move` each time the event stream says a level may have moved,
/// until the stream ends.
///
/// The first event of a burst is answered at once, so one press of a volume
/// key shows without delay. After that it is once per `SETTLE` for as long as
/// the events keep coming, and whatever arrived in between is answered at
/// the end of it, so the last change of a burst is never the one dropped.
fn follow(stdout: ChildStdout, mut on_move: impl FnMut(Changed)) {
    let mut events = Events::new(stdout);
    loop {
        let mut changed = match events.next(None) {
            Heard::Levels(changed) => changed,
            Heard::Noise | Heard::Nothing => continue,
            Heard::Closed => return,
        };
        loop {
            on_move(changed);
            std::thread::sleep(SETTLE);
            let Some(next) = events.moved_meanwhile() else { break };
            changed = next;
        }
    }
}

/// The sampler owns the process. The worker borrows it only while installing
/// a pipe, never across a blocking read or a send to the sampler.
#[derive(Default)]
pub(crate) struct Subscription(Mutex<Option<Child>>);

impl Subscription {
    fn stop(&self) {
        if let Some(mut child) = self.0.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Dropping the handle closes even a silent event stream. No periodic
/// wakeup is needed to tell the worker that the sampler has gone away.
pub(crate) fn listen(on_change: impl FnMut(Levels) + Send + 'static) -> Arc<Subscription> {
    let owner = Arc::new(Subscription::default());
    let worker = Arc::downgrade(&owner);
    std::thread::spawn(move || watch_while(worker, on_change, subscription(), read_node));
    owner
}

/// Blocks on the calling thread for the lifetime of the process.
pub fn watch(on_change: impl FnMut(Levels)) {
    let owner = Arc::new(Subscription::default());
    watch_while(Arc::downgrade(&owner), on_change, subscription(), read_node);
}

fn watch_while(
    owner: Weak<Subscription>,
    mut on_change: impl FnMut(Levels),
    mut command: Command,
    mut query: impl FnMut(&str) -> Option<Volume>,
) {
    let mut known = None;
    let mut look = |changed: Changed| {
        if owner.strong_count() == 0 {
            return;
        }
        let levels = changed.read(known.as_ref(), &mut query);
        if known.as_ref() != Some(&levels) {
            known = Some(levels.clone());
            on_change(levels);
        }
    };

    loop {
        // Start listening before the first look, so little can move unseen
        // while wpctl is reading the two ends.
        let Some(active) = owner.upgrade() else { return };
        let mut child = command.spawn().ok();
        let stdout = child.as_mut().and_then(|child| child.stdout.take());
        *active.0.lock().unwrap() = child;
        drop(active);
        look(Changed::Both);
        if let Some(stdout) = stdout {
            follow(stdout, &mut look);
        }
        let Some(active) = owner.upgrade() else { return };
        active.stop();
        drop(active);
        // Keep the one-second fallback when PipeWire or pactl is absent.
        std::thread::sleep(POLL);
    }
}

/// Moves the volume by `delta` percent, and no higher than `loudest` percent.
/// What is above 100 is headroom, and how much of it there is is a setting.
pub fn nudge(delta: i64, loudest: i64) {
    nudge_node(SPEAKERS, delta, loudest);
}

pub fn nudge_microphone(delta: i64) {
    nudge_node(MICROPHONE, delta, 100);
}

fn nudge_node(node: &str, delta: i64, highest: i64) {
    let sign = if delta >= 0 { "+" } else { "-" };
    let limit = format!("{:.2}", highest.max(0) as f64 / 100.0);
    let _ = Command::new("wpctl").args(["set-volume", "-l", &limit, node, &format!("{}%{sign}", delta.abs())]).status();
}

/// Sets the volume outright, for a slider, which says how far it reaches: up
/// to 100 for one that offers no headroom, `loudest` for one that does.
pub fn set(level: i64, loudest: i64) {
    set_node(SPEAKERS, level.clamp(0, loudest.max(0)));
}

pub fn set_microphone(level: i64) {
    set_node(MICROPHONE, level.clamp(0, 100));
}

fn set_node(node: &str, level: i64) {
    let _ = Command::new("wpctl").args(["set-volume", node, &format!("{level}%")]).status();
}

pub fn toggle_mute() {
    let _ = Command::new("wpctl").args(["set-mute", SPEAKERS, "toggle"]).status();
}

pub fn toggle_microphone() {
    let _ = Command::new("wpctl").args(["set-mute", MICROPHONE, "toggle"]).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for `pactl`: a shell that says what it is told to.
    fn scripted(script: &str, on_move: impl FnMut(Changed)) {
        let mut child = Command::new("sh").args(["-c", script]).stdout(Stdio::piped()).spawn().expect("sh");
        follow(child.stdout.take().expect("a piped stdout"), on_move);
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn fallback_does_not_keep_querying_after_the_consumer_leaves() {
        let mut owner = Some(Arc::new(Subscription::default()));
        let worker = Arc::downgrade(owner.as_ref().unwrap());
        let mut queries = Vec::new();
        watch_while(worker, |_| drop(owner.take()), Command::new(""), |node| {
            assert!(queries.len() < 2, "retried without a consumer");
            queries.push(node.to_owned());
            None
        });
        assert_eq!(queries, [SPEAKERS, MICROPHONE]);
    }

    #[test]
    fn ending_the_subscription_releases_a_silent_stream() {
        let owner = Arc::new(Subscription::default());
        let worker = Arc::downgrade(&owner);
        let (ready, initial) = std::sync::mpsc::channel();
        let (done, ended) = std::sync::mpsc::channel();
        let task = std::thread::spawn(move || {
            let mut quiet = Command::new("sleep");
            quiet.arg("10").stdout(Stdio::piped());
            watch_while(worker, |levels| ready.send(levels).unwrap(), quiet, |_| None);
            done.send(()).unwrap();
        });
        assert_eq!(initial.recv_timeout(Duration::from_secs(2)).unwrap(), Levels::default());
        assert!(owner.0.lock().unwrap().is_some());
        drop(owner);
        ended.recv_timeout(Duration::from_secs(2)).expect("still blocked on a silent child");
        task.join().unwrap();
    }

    #[test]
    fn only_sinks_sources_and_the_server_concern_the_levels() {
        assert_eq!(affected("Event 'change' on sink #56\n"), Some(Changed::Output));
        assert_eq!(affected("Event 'change' on source #57\n"), Some(Changed::Input));
        assert_eq!(affected("Event 'change' on server #4294967295\n"), Some(Changed::Both));
        assert_eq!(affected("Event 'remove' on sink #56"), Some(Changed::Both));
        assert_eq!(affected("Event 'new' on source #57"), Some(Changed::Both));
        assert_eq!(affected("Event 'new' on client #317825"), None);
        assert_eq!(affected("Event 'new' on sink-input #112"), None);
        assert_eq!(affected("Event 'change' on card #52"), None);
        assert_eq!(affected("\n"), None);
    }

    #[test]
    fn changing_volume_preserves_the_microphone_without_querying_it() {
        let known = Levels { microphone: parse("Volume: 0.21 [MUTED]"), ..Levels::default() };
        let next = Changed::Output.read(Some(&known), |node| {
            assert_eq!(node, SPEAKERS);
            parse("Volume: 0.42")
        });
        assert_eq!(next.microphone, known.microphone);
        assert_eq!(next.volume, parse("Volume: 0.42"));
    }

    #[test]
    fn a_mixed_burst_updates_both_ends() {
        let mut changes = Vec::new();
        scripted(
            "echo \"Event 'change' on sink #1\"; echo \"Event 'change' on source #2\"; echo \"Event 'change' on sink #1\"",
            |what| changes.push(what),
        );
        assert_eq!(changes, [Changed::Output, Changed::Both]);
    }

    #[test]
    fn a_reply_is_a_level_and_whether_it_is_muted() {
        assert_eq!(parse("Volume: 0.42\n"), Some(Volume { level: 42, muted: false }));
        assert_eq!(parse("Volume: 1.25 [MUTED]\n"), Some(Volume { level: 125, muted: true }));
        // What `wpctl` prints with no PipeWire to ask goes to stderr.
        assert_eq!(parse(""), None);
    }

    #[test]
    fn noise_is_never_answered() {
        let mut looks = 0;
        scripted(
            "echo \"Event 'new' on client #1\"; echo \"Event 'new' on sink-input #2\"",
            |_| looks += 1,
        );
        assert_eq!(looks, 0);
    }

    #[test]
    fn a_burst_is_answered_at_once_and_once_more_at_the_end() {
        let mut looks = 0;
        scripted(
            "for change in 1 2 3 4 5 6; do echo \"Event 'change' on sink #56\"; done",
            |_| looks += 1,
        );
        assert_eq!(looks, 2, "one look for the first event, one for the five behind it");
    }

    #[test]
    fn changes_further_apart_than_the_settle_are_each_answered() {
        let mut looks = 0;
        scripted(
            "echo \"Event 'change' on sink #56\"; sleep 0.3; echo \"Event 'change' on source #57\"",
            |_| looks += 1,
        );
        assert_eq!(looks, 2);
    }
}
