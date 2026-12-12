//! `caelestia-tools gpus` — what the per-app GPU picker chooses from.
//!
//! One entry per render node: a short marketing name, the kernel driver, the
//! PCI slot and the node path. The slot is the stable key the shell stores
//! per app; the driver decides which offload variables the launcher injects.

use redcommon::json::{self, Json};

#[path = "../../../shared/render_nodes.rs"]
mod render_nodes;

pub fn run() -> i32 {
    let gpus = render_nodes::list()
        .map(|node| json::obj([
            ("name", json::s(node.label())),
            ("driver", json::s(node.driver)),
            ("slot", json::s(node.slot)),
            ("node", json::s(format!("/dev/dri/{}", node.basename))),
        ]))
        .collect();
    println!("{}", Json::Arr(gpus).dump());
    0
}
