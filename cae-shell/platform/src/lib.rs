//! Linux desktop services shared by the shell, bar and launcher.

pub mod children;
pub mod commands;
pub mod gpus;
pub mod guards;
pub mod hypr;
pub mod icons;
pub mod launcher;
pub mod logo;
pub mod media;
pub mod notifs;
pub mod paths;
pub mod scheme;
pub mod services;
#[path = "../../../shared/sha256.rs"]
mod sha256;
pub mod signals;
pub mod spectrum;
pub mod startup;
pub mod system;
pub mod tray;
pub mod volume;
mod watcher;
