//! redwall's end of the UI protocol: what a freshly-connected bar is told,
//! and what each message it sends back means.
//!
//! The socket itself, its authorisation and its framing are shared with
//! redguard and live in `redcommon::ui_sock`.

use redcommon::json::Json;
use redcommon::ui_sock::{Clients, Handler};

use crate::firewall::{Action, Firewall};

impl Handler for Firewall {
    /// Catch a freshly-launched bar up: current rules, current state, and any
    /// prompt already waiting for an answer.
    fn on_connect(&self, clients: &Clients, client: u64) {
        clients.send_initial(client, self.rules_snapshot(), || self.enabled(), || self.waiting_asks());
    }

    fn on_message(&self, msg: &Json) {
        match msg.str_field("t") {
            Some("verdict") => {
                let Some(id) = msg.get("id").and_then(Json::as_u64) else { return };
                let action = Action::from_ui(msg.str_field("action").unwrap_or("deny"));
                self.apply_verdict(id, action, msg.bool_field("remember", true));
            }
            Some("setrule") => {
                let Some(exe) = msg.str_field("exe") else { return };
                let action = Action::from_ui(msg.str_field("action").unwrap_or("deny"));
                self.set_rule(exe, action, msg.str_field("name"));
            }
            Some("delrule") => {
                if let Some(exe) = msg.str_field("exe") {
                    self.delete_rule(exe);
                }
            }
            Some("getrules") => self.push_rules(),
            // Only ever answered under --simulate, where no packet is held.
            Some("simconnect") => self.inject(msg),
            Some("setenabled") => self.set_enabled(msg.bool_field("enabled", true)),
            _ => {}
        }
    }

    /// No UI left means nobody can answer, and new packets already pass
    /// straight through in that state — so anything still held has to go
    /// through too, or a shell reload would strand it.
    fn on_idle(&self) {
        self.release_all("no UI connected");
    }
}
