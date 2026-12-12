//! The firewall and the exploit guard, read from their own sockets.
//!
//! Both daemons speak the same contract: newline-delimited JSON over a Unix
//! socket, pushing `{"t":"rules",…}` and `{"t":"ask",…}` as things change.
//! The shell has its own client for this; the bar has one too rather than
//! asking the shell, because asking the shell means spawning `qs`, and `qs`
//! boots a QML runtime — which on a three-second tick was most of what this
//! whole process cost.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

/// Where each daemon listens, under `/run`: both are root-owned sockets,
/// group-readable by the user the desktop runs as.
///
/// `CAELESTIA_GUARD_RUN` puts that somewhere else, which is how the test rig
/// answers with a daemon of its own instead of the machine's: a verdict is
/// not something to try out on the real one.
const SOCKETS: [(&str, &str); 2] = [("firewall", "redwall/ui.sock"), ("protection", "redguard/ui.sock")];

fn socket(path: &str) -> std::path::PathBuf {
    let run = std::env::var_os("CAELESTIA_GUARD_RUN").unwrap_or_else(|| "/run".into());
    std::path::PathBuf::from(run).join(path)
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Guards {
    pub connected: bool,
    /// Apps waiting on a verdict, plus anything the guard has frozen.
    pub pending: i64,
    pub rules: i64,
}

/// One daemon's picture of the world, plus the socket to answer it on.
#[derive(Default)]
struct Daemon {
    connected: bool,
    /// Whether the daemon is enforcing at all; rules are kept either way.
    enabled: bool,
    /// Applications waiting on a verdict right now.
    pending: Vec<Value>,
    /// Every remembered rule.
    rules: Vec<Value>,
    /// The write half, held so a verdict can be sent back down the same
    /// connection the prompt arrived on.
    socket: Option<UnixStream>,
    /// Wake a disconnected reader without waiting for its retry delay.
    reader: Option<std::thread::Thread>,
}

/// One daemon's state, as the panel draws it.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    pub name: String,
    pub connected: bool,
    pub enabled: bool,
    pub pending: Vec<Value>,
    pub rules: Vec<Value>,
}

#[derive(Default)]
struct State {
    daemons: Vec<(&'static str, Mutex<Daemon>)>,
    changed: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl State {
    fn daemon(&self, which: &str) -> Option<MutexGuard<'_, Daemon>> {
        let (_, daemon) = self.daemons.iter().find(|(name, _)| *name == which)?;
        daemon.lock().ok()
    }

    /// The listener can request a snapshot, so release daemon locks first.
    fn said(&self) {
        if let Ok(listener) = self.changed.lock()
            && let Some(then) = listener.as_ref()
        {
            then();
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // The readers block on duplicate descriptors. Closing only the
        // writers would leave the readers waiting indefinitely.
        for (_, daemon) in &mut self.daemons {
            let daemon = daemon.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(socket) = daemon.socket.take() {
                let _ = socket.shutdown(Shutdown::Both);
            }
            if let Some(reader) = daemon.reader.take() {
                reader.unpark();
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct Watcher {
    state: Arc<State>,
}

impl Watcher {
    /// Readers reconnect as long as a caller still owns this watcher.
    pub fn start() -> Watcher {
        let daemons = SOCKETS.iter().map(|&(name, _)| (name, Mutex::default())).collect();
        let state = Arc::new(State { daemons, changed: Mutex::default() });
        for (name, path) in SOCKETS {
            let weak = Arc::downgrade(&state);
            let reader = std::thread::spawn(move || read_forever(name, &socket(path), weak));
            if let Some(mut daemon) = state.daemon(name) {
                daemon.reader = Some(reader.thread().clone());
            }
        }
        Watcher { state }
    }

    /// Calls `then` whenever anything either daemon says has changed what
    /// `detail` would answer. One listener: the panel that draws it.
    pub fn on_change(&self, then: impl Fn() + Send + 'static) {
        if let Ok(mut listener) = self.state.changed.lock() {
            *listener = Some(Box::new(then));
        }
    }

    /// The counts, which is all the bar's shield needs.
    pub fn read(&self) -> Guards {
        let mut guards = Guards::default();
        for (_, daemon) in &self.state.daemons {
            let Ok(daemon) = daemon.lock() else { continue };
            if daemon.connected {
                guards.connected = true;
                guards.pending += daemon.pending.len() as i64;
                guards.rules += daemon.rules.len() as i64;
            }
        }
        guards
    }

    /// Everything, which is what the panel draws.
    pub fn detail(&self) -> Vec<Detail> {
        self.state.daemons
            .iter()
            .filter_map(|(name, daemon)| {
                let daemon = daemon.lock().ok()?;
                Some(Detail {
                    name: name.to_string(),
                    connected: daemon.connected,
                    enabled: daemon.enabled,
                    pending: daemon.pending.clone(),
                    rules: daemon.rules.clone(),
                })
            })
            .collect()
    }

    /// Sends one message to one daemon, on the connection its prompts arrived
    /// on — a second connection would be a second client as far as it is
    /// concerned.
    fn send(&self, which: &str, message: Value) {
        let encoded = format!("{message}\n");
        let Some(mut daemon) = self.state.daemon(which) else { return };
        if let Some(socket) = daemon.socket.as_mut() {
            let _ = socket.write_all(encoded.as_bytes());
        }
    }

    /// Answers one prompt. `remember` turns the answer into a standing rule.
    pub fn verdict(&self, which: &str, id: i64, action: &str, remember: bool) {
        if action != "allow" && action != "deny" {
            return;
        }
        self.send(which, json!({ "t": "verdict", "id": id, "action": action, "remember": remember }));
        // Taken out here as well as by the daemon's own reply, so the prompt
        // leaves the panel the moment it is answered.
        if let Some(mut daemon) = self.state.daemon(which) {
            daemon.pending.retain(|prompt| prompt.get("id").and_then(Value::as_i64) != Some(id));
        }
    }

    pub fn set_rule(&self, which: &str, exe: &str, action: &str, name: &str) {
        if action != "allow" && action != "deny" {
            return;
        }
        self.send(which, json!({ "t": "setrule", "exe": exe, "action": action, "name": name }));
    }

    pub fn delete_rule(&self, which: &str, exe: &str) {
        self.send(which, json!({ "t": "delrule", "exe": exe }));
    }

    pub fn set_enabled(&self, which: &str, enabled: bool) {
        self.send(which, json!({ "t": "setenabled", "enabled": enabled }));
    }
}

fn read_forever(name: &str, path: &std::path::Path, state: Weak<State>) {
    while state.strong_count() != 0 {
        let Ok(socket) = UnixStream::connect(path) else {
            // Already disconnected. A failed retry changes no visible state.
            std::thread::park_timeout(Duration::from_secs(5));
            continue;
        };
        read_session(name, socket, &state);
        if state.strong_count() == 0 {
            return;
        }
        eprintln!("caelestia-bar: {name} daemon disconnected, reconnecting");
        std::thread::park_timeout(Duration::from_secs(2));
    }
}

fn read_session(name: &str, mut socket: UnixStream, weak: &Weak<State>) {
    let Ok(reader) = socket.try_clone() else { return };
    {
        let Some(state) = weak.upgrade() else { return };
        let _ = socket.write_all(b"{\"t\":\"getrules\"}\n");
        let Some(mut daemon) = state.daemon(name) else { return };
        daemon.connected = true;
        daemon.enabled = true;
        daemon.socket = Some(socket);
        drop(daemon);
        state.said();
    }

    // Neither the watcher nor its locks are held across a blocking read.
    for line in BufReader::new(reader).lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str(&line) else { continue };
        let Some(state) = weak.upgrade() else { return };
        let changed = state.daemon(name).is_some_and(|mut daemon| apply(message, &mut daemon));
        if changed {
            state.said();
        }
    }

    let Some(state) = weak.upgrade() else { return };
    let Some(mut daemon) = state.daemon(name) else { return };
    daemon.connected = false;
    daemon.pending.clear();
    daemon.socket = None;
    drop(daemon);
    state.said();
}

/// Updates the snapshot. Rules and resolution messages also acknowledge
/// answers removed optimistically by verdict, so always publish those.
fn apply(mut message: Value, daemon: &mut Daemon) -> bool {
    match message.get("t").and_then(Value::as_str) {
        Some("rules") => {
            if let Some(rules) = message.get_mut("rules").and_then(Value::as_array_mut) {
                daemon.rules = std::mem::take(rules);
            }
            if let Some(pending) = message.get_mut("pending").and_then(Value::as_array_mut) {
                daemon.pending = std::mem::take(pending);
            }
            if !daemon.pending.is_empty() && !daemon.rules.is_empty() {
                let ruled: HashSet<_> = daemon.rules.iter().filter_map(|rule| rule.get("exe").and_then(Value::as_str)).collect();
                daemon.pending.retain(|prompt| !prompt.get("exe").and_then(Value::as_str).is_some_and(|exe| ruled.contains(exe)));
            }
        }
        Some("ask") => {
            let id = message.get("id").and_then(Value::as_i64);
            if daemon.pending.iter().any(|prompt| prompt.get("id").and_then(Value::as_i64) == id) {
                return false;
            }
            daemon.pending.push(message);
        }
        Some("resolved") => {
            let exe = message.get("exe").and_then(Value::as_str).unwrap_or_default();
            daemon.pending.retain(|prompt| prompt.get("exe").and_then(Value::as_str).unwrap_or_default() != exe);
        }
        Some("state") => {
            let enabled = message.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            return std::mem::replace(&mut daemon.enabled, enabled) != enabled;
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(line: &str, daemon: &mut Daemon) -> bool {
        serde_json::from_str(line).is_ok_and(|message| apply(message, daemon))
    }

    #[test]
    fn a_rules_message_sets_both_lists() {
        let mut daemon = Daemon::default();
        receive(
            r#"{"t":"rules","rules":[{"exe":"/usr/bin/curl"}],"pending":[{"id":1,"exe":"/usr/bin/wget"}]}"#,
            &mut daemon,
        );
        assert_eq!(daemon.rules.len(), 1);
        assert_eq!(daemon.pending.len(), 1);
    }

    #[test]
    fn a_prompt_whose_app_gains_a_rule_is_answered() {
        // The rule may have been added from the shell's panel or by another
        // client; either way the prompt is stale and must not stay up.
        let mut daemon = Daemon::default();
        receive(r#"{"t":"ask","id":1,"exe":"/usr/bin/curl"}"#, &mut daemon);
        assert_eq!(daemon.pending.len(), 1);

        receive(r#"{"t":"rules","rules":[{"exe":"/usr/bin/curl"}]}"#, &mut daemon);
        assert!(daemon.pending.is_empty());
    }

    #[test]
    fn the_same_prompt_twice_is_one_prompt() {
        let mut daemon = Daemon::default();
        assert!(receive(r#"{"t":"ask","id":4,"exe":"/usr/bin/ssh"}"#, &mut daemon));
        assert!(!receive(r#"{"t":"ask","id":4,"exe":"/usr/bin/ssh"}"#, &mut daemon));
        assert_eq!(daemon.pending.len(), 1);
    }

    #[test]
    fn a_resolution_clears_that_application() {
        let mut daemon = Daemon::default();
        receive(r#"{"t":"ask","id":1,"exe":"/usr/bin/curl"}"#, &mut daemon);
        receive(r#"{"t":"ask","id":2,"exe":"/usr/bin/wget"}"#, &mut daemon);
        receive(r#"{"t":"resolved","exe":"/usr/bin/curl"}"#, &mut daemon);

        assert_eq!(daemon.pending.len(), 1);
        assert_eq!(daemon.pending[0]["exe"], "/usr/bin/wget");
    }

    #[test]
    fn the_master_switch_is_the_daemons_to_report() {
        let mut daemon = Daemon::default();
        receive(r#"{"t":"state","enabled":false}"#, &mut daemon);
        assert!(!daemon.enabled);
    }

    #[test]
    fn an_unknown_message_changes_nothing() {
        let mut daemon = Daemon { rules: vec![json!({"exe": "/usr/bin/curl"})], ..Daemon::default() };
        assert!(!receive(r#"{"t":"somethingnew","whatever":true}"#, &mut daemon));
        assert!(!receive("not json at all", &mut daemon));
        assert_eq!(daemon.rules.len(), 1);
    }

    #[test]
    fn partial_snapshots_keep_unmentioned_fields_and_unmatched_prompts() {
        let mut daemon = Daemon::default();
        receive(r#"{"t":"rules","rules":[{"exe":"one"},{"exe":"one"},{"name":"two"}]}"#, &mut daemon);
        receive(r#"{"t":"rules","pending":[{"id":1,"exe":"one"},{"id":2,"exe":"two"},{"id":3}]}"#, &mut daemon);
        assert_eq!(daemon.rules.len(), 3);
        assert_eq!(daemon.pending, [json!({"id":2,"exe":"two"}), json!({"id":3})]);
        receive(r#"{"t":"rules","rules":[{"exe":"two"}],"pending":null}"#, &mut daemon);
        assert_eq!(daemon.pending, [json!({"id":3})]);
    }

    #[test]
    fn a_session_uses_one_socket_and_ends_on_the_last_handle() {
        use std::sync::mpsc;

        let state = State { daemons: vec![("demo", Mutex::default())], changed: Mutex::default() };
        let watcher = Watcher { state: Arc::new(state) };
        let (sent, received) = mpsc::channel();
        let weak = Arc::downgrade(&watcher.state);
        watcher.on_change(move || {
            // Callbacks must be able to take snapshots without deadlocking.
            let state = weak.upgrade().unwrap();
            let daemon = state.daemon("demo").unwrap();
            sent.send((daemon.connected, daemon.pending.len())).unwrap();
        });

        let (client, mut server) = UnixStream::pair().unwrap();
        let timeout = Duration::from_secs(2);
        server.set_read_timeout(Some(timeout)).unwrap();
        let mut replies = BufReader::new(server.try_clone().unwrap()).lines();
        let weak = Arc::downgrade(&watcher.state);
        let thread = std::thread::spawn(move || read_session("demo", client, &weak));
        assert_eq!(replies.next().unwrap().unwrap(), r#"{"t":"getrules"}"#);
        assert_eq!(received.recv_timeout(timeout).unwrap(), (true, 0));
        server.write_all(b"{\"t\":\"ask\",\"id\":7,\"exe\":\"test\"}\n").unwrap();
        assert_eq!(received.recv_timeout(timeout).unwrap(), (true, 1));

        let last = watcher.clone();
        drop(watcher);
        last.verdict("demo", 7, "invalid", false);
        assert_eq!(last.read().pending, 1);
        last.verdict("demo", 7, "deny", false);
        let reply: Value = serde_json::from_str(&replies.next().unwrap().unwrap()).unwrap();
        assert_eq!(reply, json!({"t":"verdict","id":7,"action":"deny","remember":false}));
        assert_eq!(last.read().pending, 0);
        server.write_all(b"{\"t\":\"resolved\",\"exe\":\"test\"}\n").unwrap();
        assert_eq!(received.recv_timeout(timeout).unwrap(), (true, 0));
        drop(last);
        assert!(replies.next().is_none());
        thread.join().unwrap();
    }

}
