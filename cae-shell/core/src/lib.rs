//! Shell state and desktop integrations, independent of the renderer.
//! Re-export the shared Linux services for the native app.

pub use cae_platform::{
    children, commands, gpus, guards, hypr, icons, launcher, logo, media, notifs, paths, scheme, services, signals, spectrum,
    startup, system, tray, volume,
};

pub mod about;
pub mod battery;
pub use cae_platform::services::bluetooth;
pub mod checkup;
pub mod config;
pub mod features;
pub mod gamemode;
pub mod handover;
pub mod hyprmod;
pub mod idling;
pub mod levels;
pub mod logind;
pub mod lyrics;
pub mod machine;
pub mod monitors;
pub mod network;
pub mod recorder;
pub mod tell;
pub mod unlocking;
pub mod session;
pub mod streams;
pub mod thumbs;
pub mod updates;
pub mod weather;
pub mod web;
