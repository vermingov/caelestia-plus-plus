//! redguard's end of the UI protocol: what a freshly-connected bar is told,
//! and what each message it sends back means.
//!
//! The socket itself, its authorisation and its framing are shared with
//! redwall and live in `redcommon::ui_sock`. The two daemons deliberately
//! speak the same dialect, so the bar's two tabs are the same code twice.

use redcommon::json::Json;
use redcommon::ui_sock::{Clients, Handler};

use crate::guard::{Answer, Guard, Policy};

impl Handler for Guard {
    /// Catch a freshly-launched bar up: current rules, current state, and any
    /// process frozen right now waiting on an answer.
    fn on_connect(&self, clients: &Clients, client: u64) {
        clients.send_initial(client, self.rules_snapshot(), || self.enabled(), || self.waiting_asks());
    }

    fn on_message(&self, msg: &Json) {
        match msg.str_field("t") {
            Some("verdict") => {
                let Some(id) = msg.get("id").and_then(Json::as_u64) else { return };
                // A verdict with no action is a block: the prompt's own
                // default, and the side that cannot be undone by waiting.
                let answer = Answer::from_ui(msg.str_field("action").unwrap_or("block"));
                self.apply_verdict(id, answer, msg.bool_field("remember", true));
            }
            Some("setrule") => {
                let Some(exe) = msg.str_field("exe") else { return };
                let policy = Policy::from_ui(msg.str_field("action").unwrap_or("block"));
                self.set_rule(exe, policy, msg.str_field("name"));
            }
            Some("delrule") => {
                if let Some(exe) = msg.str_field("exe") {
                    self.delete_rule(exe);
                }
            }
            Some("getrules") => self.push_rules(),
            Some("setenabled") => self.set_enabled(msg.bool_field("enabled", true)),
            // Only ever answered under --simulate, where nothing is frozen.
            Some("simdetect") => self.inject(msg),
            _ => {}
        }
    }

    /// No UI left means nobody can answer, and a frozen process the user
    /// cannot see is a hang they cannot explain. The timeout would catch it a
    /// minute later; letting go now is the same decision, sooner.
    fn on_idle(&self) {
        self.release_all("no UI connected");
    }
}
