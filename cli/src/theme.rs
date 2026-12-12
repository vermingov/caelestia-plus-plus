//! Pushing a palette out to everything that is not the shell.
//!
//! Terminals, Hyprland, GTK, Qt, btop, htop, nvtop, fuzzel, cava, Discord,
//! Spicetify, Zed, Warp, Chromium and whatever the user dropped in their own
//! templates directory. Each is a template with `{{ $name }}` holes in it,
//! filled and written atomically.
//!
//! Ported from `caelestia.utils.theme`.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config;
use crate::hypr;
use crate::paths::{self, atomic_write};
use crate::proc;

use crate::scheme::{Colours, Scheme};

mod render;
use render::{gen_conf, gen_lua, gen_replace, gen_replace_dynamic, gen_scss, gen_sequences, lookup};

// ---- appliers ------------------------------------------------------------

fn template(name: &str) -> Option<String> {
    std::fs::read_to_string(paths::templates_dir()?.join(name)).ok()
}

fn write(path: PathBuf, content: &str) {
    if let Err(e) = atomic_write(&path, content) {
        eprintln!("caelestia: cannot write {}: {e}", path.display());
    }
}

/// Repaint every terminal that will accept the write, and leave the sequence
/// on disk so new ones can pick it up.
fn apply_terms(sequences: &str) {
    write(paths::caelestia_state_dir().join("sequences.txt"), sequences);

    let Ok(entries) = std::fs::read_dir("/dev/pts") else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // Non-blocking, and never becoming our controlling terminal: a
        // terminal that is wedged must not wedge the theme change too.
        write_nonblocking(&entry.path(), sequences.as_bytes());
    }
}

fn write_nonblocking(path: &Path, bytes: &[u8]) {
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return };
    // SAFETY: the path is a valid NUL-terminated C string, and the buffer
    // outlives the call.
    unsafe {
        let fd = libc_open(c_path.as_ptr(), O_WRONLY | O_NONBLOCK | O_NOCTTY);
        if fd < 0 {
            return;
        }
        libc_write(fd, bytes.as_ptr() as *const core::ffi::c_void, bytes.len());
        libc_close(fd);
    }
}

const O_WRONLY: i32 = 1;
const O_NONBLOCK: i32 = 0o4000;
const O_NOCTTY: i32 = 0o400;

unsafe extern "C" {
    #[link_name = "open"]
    fn libc_open(path: *const core::ffi::c_char, flags: i32, ...) -> i32;
    #[link_name = "write"]
    fn libc_write(fd: i32, buf: *const core::ffi::c_void, count: usize) -> isize;
    #[link_name = "close"]
    fn libc_close(fd: i32) -> i32;
}

fn is_lua_config() -> bool {
    hypr::message("status")
        .and_then(|status| status.str_field("configProvider").map(|p| p == "lua"))
        .unwrap_or(false)
}

fn apply_hypr(conf: &str, lua: bool) {
    let extension = if lua { "lua" } else { "conf" };
    write(paths::config_dir().join(format!("hypr/scheme/current.{extension}")), conf);
}

/// Discord themes are SCSS, so this is the one applier that needs a compiler.
fn apply_discord(scss: &str) {
    let Some(templates) = paths::templates_dir() else { return };
    let tmp = std::env::temp_dir().join(format!("caelestia-scss-{}", std::process::id()));
    if std::fs::create_dir_all(&tmp).is_err() {
        return;
    }
    let _ = std::fs::write(tmp.join("_colours.scss"), scss);

    let source = templates.join("discord.scss");
    let compiled = proc::capture_text(
        "sass",
        &["-I", tmp.to_str().unwrap_or("/tmp"), source.to_str().unwrap_or("")],
    );
    let _ = std::fs::remove_dir_all(&tmp);

    let Some(compiled) = compiled else { return };
    for client in ["Equicord", "Vencord", "BetterDiscord", "equibop", "vesktop", "legcord"] {
        write(paths::config_dir().join(client).join("themes/caelestia.theme.css"), &compiled);
    }
}

fn apply_pandora(colours: &Colours, mode: &str) {
    let Some(source) = template("pandora.json") else { return };
    let filled = gen_replace(colours, &source, true).replace("{{ $mode }}", mode);
    write(paths::data_dir().join("PandoraLauncher/themes/caelestia.json"), &filled);
}

fn apply_spicetify(colours: &Colours, mode: &str) {
    let Some(source) = template(&format!("spicetify-{mode}.ini")) else { return };
    write(
        paths::config_dir().join("spicetify/Themes/caelestia/color.ini"),
        &gen_replace(colours, &source, false),
    );
}

fn apply_fuzzel(colours: &Colours) {
    let Some(source) = template("fuzzel.ini") else { return };
    write(paths::config_dir().join("fuzzel/fuzzel.ini"), &gen_replace(colours, &source, false));
}

/// btop, htop and cava reread their theme on SIGUSR2 rather than restarting.
fn apply_btop(colours: &Colours) {
    let Some(source) = template("btop.theme") else { return };
    write(paths::config_dir().join("btop/themes/caelestia.theme"), &gen_replace(colours, &source, true));
    proc::run("killall", &["-USR2", "btop"]);
}

fn apply_nvtop(colours: &Colours) {
    let Some(source) = template("nvtop.colors") else { return };
    write(paths::config_dir().join("nvtop/nvtop.colors"), &gen_replace(colours, &source, true));
}

fn apply_htop(colours: &Colours) {
    let Some(source) = template("htop.theme") else { return };
    write(paths::config_dir().join("htop/htoprc"), &gen_replace(colours, &source, true));
    proc::run("killall", &["-USR2", "htop"]);
}

fn apply_cava(colours: &Colours) {
    let Some(source) = template("cava.conf") else { return };
    write(paths::config_dir().join("cava/config"), &gen_replace(colours, &source, true));
    proc::run("killall", &["-USR2", "cava"]);
}

fn apply_gtk(colours: &Colours, mode: &str, icon_theme: Option<&str>) {
    let (Some(gtk), Some(thunar)) = (template("gtk.css"), template("thunar.css")) else { return };
    let gtk = gen_replace(colours, &gtk, true);
    let thunar = gen_replace(colours, &thunar, true);
    for version in ["gtk-3.0", "gtk-4.0"] {
        write(paths::config_dir().join(version).join("gtk.css"), &gtk);
        write(paths::config_dir().join(version).join("thunar.css"), &thunar);
    }

    proc::run("dconf", &["write", "/org/gnome/desktop/interface/gtk-theme", "'adw-gtk3-dark'"]);
    proc::run("dconf", &["write", "/org/gnome/desktop/interface/color-scheme", &format!("'prefer-{mode}'")]);
    let icons = icon_theme.map(str::to_string).unwrap_or_else(|| format!("Papirus-{}", capitalise(mode)));
    proc::run("dconf", &["write", "/org/gnome/desktop/interface/icon-theme", &format!("'{icons}'")]);

    if let Some(primary) = lookup(colours, "primary") {
        sync_papirus_colours(primary);
    }
}

fn apply_qt(colours: &Colours, mode: &str, icon_theme: Option<&str>) {
    if let Some(source) = template(&format!("qt{mode}.colors")) {
        write(paths::config_dir().join("qtengine/caelestia.colors"), &gen_replace(colours, &source, true));
    }
    let Some(source) = template("qtengine.json") else { return };
    let mut config = source.replace("{{ $mode }}", &capitalise(mode));
    if let Some(icons) = icon_theme {
        let stock = format!("\"iconTheme\": \"Papirus-{}\"", capitalise(mode));
        config = config.replace(&stock, &format!("\"iconTheme\": \"{icons}\""));
    }
    write(paths::config_dir().join("qtengine/config.json"), &config);
}

fn apply_warp(colours: &Colours, mode: &str) {
    let Some(source) = template("warp.yaml") else { return };
    let warp_mode = if mode == "dark" { "darker" } else { "lighter" };
    let filled = gen_replace(colours, &source, true).replace("{{ $warp_mode }}", warp_mode);
    write(paths::data_dir().join("warp-terminal/themes/caelestia.yaml"), &filled);
}

/// Chromium takes its window colour from a managed policy, which lives under
/// /etc — so this is the one applier that needs root, and it asks for it
/// non-interactively or gives up.
fn apply_chromium(colours: &Colours) {
    let Some(surface) = lookup(colours, "surface") else { return };
    let policy = format!(
        "{{\"BrowserThemeColor\": \"#{surface}\", \"BrowserColorScheme\": \"device\"}}"
    );

    for (command, dir) in [
        ("chromium", "/etc/chromium/policies/managed"),
        ("brave", "/etc/brave/policies/managed"),
        ("google-chrome-stable", "/etc/opt/chrome/policies/managed"),
    ] {
        if !proc::which(command) {
            continue;
        }
        if !Path::new(dir).is_dir() {
            proc::run("sudo", &["-n", "mkdir", "-p", dir]);
        }
        if !Path::new(dir).is_dir() {
            eprintln!("caelestia: unable to create {dir}");
            continue;
        }
        let target = format!("{dir}/caelestia.json");
        proc::spawn_detached_with_input("sudo", &["-n", "tee", &target], policy.as_bytes());
        proc::run(command, &["--refresh-platform-policy", "--no-startup-window"]);
    }
}

/// Zed's file watcher does not follow symlinks, so a linked theme has to be
/// replaced by a real file before writing.
fn apply_zed(colours: &Colours, mode: &str) {
    let path = paths::config_dir().join("zed/themes/caelestia.json");
    if path.is_symlink() {
        let _ = std::fs::remove_file(&path);
    }
    let Some(source) = template("zed.json") else { return };
    write(path, &gen_replace_dynamic(colours, &source, mode));
}

fn apply_user_templates(colours: &Colours, mode: &str) {
    let dir = paths::user_templates_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        if !entry.path().is_file() {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(entry.path()) else { continue };
        write(paths::theme_dir().join(entry.file_name()), &gen_replace_dynamic(colours, &source, mode));
    }
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// ---- papirus -------------------------------------------------------------

/// Papirus ships folder icons in a fixed set of colours, so the scheme's
/// primary is matched to the nearest named one rather than recoloured.
fn sync_papirus_colours(hex: &str) {
    if !proc::which("papirus-folders") {
        return;
    }
    let installed = [
        PathBuf::from("/usr/share/icons/Papirus"),
        PathBuf::from("/usr/share/icons/Papirus-Dark"),
        paths::home().join(".local/share/icons/Papirus"),
        paths::home().join(".icons/Papirus"),
    ];
    if !installed.iter().any(|p| p.exists()) {
        return;
    }

    let channel = |i: usize| u32::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
    let (r, g, b) = (channel(0), channel(1), channel(2));
    let brightness = r.max(g).max(b);
    let min = r.min(g).min(b);
    let saturation = ((brightness - min) * 100).checked_div(brightness).unwrap_or(0);

    let colour = if saturation < 20 {
        if brightness < 85 {
            "black"
        } else if brightness < 170 {
            "grey"
        } else {
            "white"
        }
    } else if saturation < 60 && brightness > 180 {
        hue_colour(r, g, b, brightness, true)
    } else {
        hue_colour(r, g, b, brightness, false)
    };

    proc::spawn_detached("sudo", &["-n", "papirus-folders", "-C", colour, "-u"]);
}

fn hue_colour(r: u32, g: u32, b: u32, brightness: u32, pale: bool) -> &'static str {
    if b > r && b > g {
        let r_ratio = r * 100 / b;
        let g_ratio = g * 100 / b;
        let rg_diff = r.abs_diff(g);
        if r_ratio > 70 && g_ratio > 70 {
            // Both channels high against blue: a light blue, and which way it
            // leans decides between violet and cyan.
            if rg_diff < 15 {
                "blue"
            } else if r > g {
                "violet"
            } else {
                "cyan"
            }
        } else if r_ratio > 60 && r > g {
            "violet"
        } else if g_ratio > 60 && g > r {
            "cyan"
        } else {
            "blue"
        }
    } else if r > g && r > b {
        if g > b + 30 {
            let rg_ratio = g * 100 / r;
            if pale {
                if rg_ratio > 70 && brightness < 220 {
                    "palebrown"
                } else {
                    "paleorange"
                }
            } else if rg_ratio > 70 && brightness < 180 {
                "brown"
            } else {
                "orange"
            }
        } else if b > g + 20 || pale {
            "pink"
        } else {
            "red"
        }
    } else if g > r && g > b {
        if r > b + 30 {
            "yellow"
        } else {
            "green"
        }
    } else {
        "grey"
    }
}

// ---- the whole pass ------------------------------------------------------

/// Serialize the read, state change and synchronous writers as one operation.
/// A hook can invoke the CLI itself, so run it after releasing the lock.
pub fn change(select: impl FnOnce() -> Result<Scheme, String>) -> Result<Scheme, String> {
    let lock = crate::scheme::lock(&paths::caelestia_state_dir())?;
    let scheme = select()?;
    let hook = apply_colours(&scheme.colours, &scheme.mode);
    drop(lock);
    if let Some(hook) = hook {
        run_post_hook(&hook, &scheme, None);
    }
    Ok(scheme)
}

fn apply_colours(colours: &Colours, mode: &str) -> Option<String> {
    let config = config::user_config();
    let theme = config.get("theme");
    let enabled = |key: &str| theme.is_none_or(|t| t.bool_field(key, true));
    let string = |key: &str| theme.and_then(|t| t.str_field(key)).filter(|v| !v.is_empty());

    if enabled("enableTerm") {
        apply_terms(&gen_sequences(colours));
    }
    if enabled("enableHypr") {
        let lua = is_lua_config();
        apply_hypr(&if lua { gen_lua(colours) } else { gen_conf(colours) }, lua);
    }
    if enabled("enableDiscord") {
        apply_discord(&gen_scss(colours));
    }
    if enabled("enableSpicetify") {
        apply_spicetify(colours, mode);
    }
    if enabled("enablePandora") {
        apply_pandora(colours, mode);
    }
    if enabled("enableFuzzel") {
        apply_fuzzel(colours);
    }
    if enabled("enableBtop") {
        apply_btop(colours);
    }
    if enabled("enableNvtop") {
        apply_nvtop(colours);
    }
    if enabled("enableHtop") {
        apply_htop(colours);
    }
    let icon_theme = string(&format!("iconTheme{}", capitalise(mode))).or_else(|| string("iconTheme"));
    if enabled("enableGtk") {
        apply_gtk(colours, mode, icon_theme);
    }
    if enabled("enableQt") {
        apply_qt(colours, mode, icon_theme);
    }
    if enabled("enableWarp") {
        apply_warp(colours, mode);
    }
    if enabled("enableChromium") {
        apply_chromium(colours);
    }
    if enabled("enableZed") {
        apply_zed(colours, mode);
    }
    if enabled("enableCava") {
        apply_cava(colours);
    }
    apply_user_templates(colours, mode);

    string("postHook").map(str::to_owned)
}

/// A hook can trigger the other kind of change. Only suppress a hook
/// already running in this chain of CLI invocations.
fn hook_command(wallpaper: bool) -> Option<Command> {
    let guard = if wallpaper { "CAELESTIA_WALLPAPER_HOOK" } else { "CAELESTIA_THEME_HOOK" };
    if std::env::var_os(guard).is_some() {
        return None;
    }
    let mut command = Command::new("sh");
    command.env(guard, "1");
    Some(command)
}

pub fn run_post_hook(hook: &str, current: &Scheme, wallpaper: Option<(&Path, &Path)>) {
    let Some(mut command) = hook_command(wallpaper.is_some()) else { return };
    let separator = if let Some((wall, thumbnail)) = wallpaper {
        command.env("WALLPAPER_PATH", wall).env("THUMBNAIL_PATH", thumbnail);
        ", "
    } else {
        ","
    };
    let _ = command
        .args(["-c", hook])
        .env("SCHEME_NAME", &current.name)
        .env("SCHEME_FLAVOUR", &current.flavour)
        .env("SCHEME_MODE", &current.mode)
        .env("SCHEME_VARIANT", &current.variant)
        .env("SCHEME_COLOURS", crate::scheme::dump_object(&current.colours, separator))
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_only_guard_their_own_kind() {
        use std::ffi::OsStr;

        for (wallpaper, guard) in [(true, "CAELESTIA_WALLPAPER_HOOK"), (false, "CAELESTIA_THEME_HOOK")] {
            let command = hook_command(wallpaper);
            if std::env::var_os(guard).is_some() {
                assert!(command.is_none());
            } else {
                let command = command.unwrap();
                assert!(command.get_envs().eq([(OsStr::new(guard), Some(OsStr::new("1")))]));
            }
        }
    }

    #[test]
    fn papirus_picks_a_named_colour_for_each_hue() {
        assert_eq!(hue_colour(0x11, 0x22, 0xcc, 0xcc, false), "blue");
        assert_eq!(hue_colour(0xcc, 0x22, 0x11, 0xcc, false), "red");
        assert_eq!(hue_colour(0x22, 0xcc, 0x11, 0xcc, false), "green");
        assert_eq!(hue_colour(0xcc, 0xaa, 0x11, 0xcc, false), "orange");
        assert_eq!(hue_colour(0x11, 0x11, 0x11, 0x11, false), "grey");
    }
}
