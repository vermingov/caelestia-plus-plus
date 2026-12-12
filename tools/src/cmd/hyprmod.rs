//! The bridge between the settings UI and the Hyprland config.
//!
//! Three surfaces, all of them writing Lua that `hyprland.lua` loads last so
//! an override wins over the base config:
//!
//!   - the curated knobs in `variables.lua`, edited in place so the file the
//!     user wrote keeps its comments and its shape;
//!   - overrides on any of Hyprland's several hundred options, plus custom
//!     keybinds and monitor layout, kept in one JSON state file and
//!     regenerated into Lua on every change;
//!   - a live apply, by `eval` where the option supports it and a reload
//!     where it does not.
//!
//! Ported from `assets/hyprmod-ctl.py`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use redcommon::json::{self, Json};

mod knobs;
mod overrides;

/// Knobs Hyprland can take live, without a full reload.
const EVAL_PATHS: [(&str, &str); 17] = [
    ("blurEnabled", "decoration.blur.enabled"),
    ("blurXray", "decoration.blur.xray"),
    ("blurSpecialWs", "decoration.blur.special"),
    ("blurPopups", "decoration.blur.popups"),
    ("blurInputMethods", "decoration.blur.input_methods"),
    ("blurSize", "decoration.blur.size"),
    ("blurPasses", "decoration.blur.passes"),
    ("shadowEnabled", "decoration.shadow.enabled"),
    ("shadowRange", "decoration.shadow.range"),
    ("shadowRenderPower", "decoration.shadow.render_power"),
    ("windowRounding", "decoration.rounding"),
    ("workspaceGaps", "general.gaps_workspaces"),
    ("windowGapsIn", "general.gaps_in"),
    ("windowGapsOut", "general.gaps_out"),
    ("windowBorderSize", "general.border_size"),
    ("touchpadDisableTyping", "input.touchpad.disable_while_typing"),
    ("touchpadScrollFactor", "input.touchpad.scroll_factor"),
];

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

// ---- values --------------------------------------------------------------

/// A knob's value. Lua and JSON both need it, and the two spell it
/// differently, so it is kept as itself rather than as text.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

impl Value {
    fn to_lua(&self) -> String {
        match self {
            Value::Bool(v) => (if *v { "true" } else { "false" }).to_string(),
            Value::Int(v) => v.to_string(),
            // Lua takes the same shortest round-trippable form Python's %g
            // produces, which is not Rust's default float formatting.
            Value::Float(v) => format_g(*v),
            Value::Str(v) => json::s(v.clone()).dump(),
        }
    }

    fn to_json(&self) -> Json {
        match self {
            Value::Bool(v) => Json::Bool(*v),
            Value::Int(v) => json::integer(*v),
            Value::Float(v) => Json::Num(*v),
            Value::Str(v) => json::s(v.clone()),
        }
    }

    fn from_json(value: &Json) -> Option<Value> {
        Some(match value {
            Json::Bool(v) => Value::Bool(*v),
            Json::Wide(v) => Value::Int(*v),
            Json::Num(v) if v.fract() == 0.0 => Value::Int(*v as i64),
            Json::Num(v) => Value::Float(*v),
            Json::Str(v) => Value::Str(v.clone()),
            _ => return None,
        })
    }
}

/// Python's `%g`: six significant digits, trailing zeros trimmed, an exponent
/// only when the number needs one.
fn format_g(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    let exponent = value.abs().log10().floor() as i32;
    if !(-5..6).contains(&exponent) {
        let mantissa = value / 10f64.powi(exponent);
        return format!("{}e{}{:02}", trim_zeros(&format!("{mantissa:.5}")), if exponent < 0 { "-" } else { "+" }, exponent.abs());
    }
    trim_zeros(&format!("{:.*}", (5 - exponent).max(0) as usize, value))
}

fn trim_zeros(text: &str) -> String {
    if !text.contains('.') {
        return text.to_string();
    }
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A value typed on the command line: the shape decides the type.
fn parse_cli_value(raw: &str) -> Value {
    parse_number_or_bool(raw).unwrap_or_else(|| Value::Str(raw.to_string()))
}

fn parse_number_or_bool(raw: &str) -> Option<Value> {
    match raw {
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        _ if looks_like_integer(raw) => raw.parse().ok().map(Value::Int),
        _ if looks_like_float(raw) => raw.parse::<f64>().ok().filter(|v| v.is_finite()).map(Value::Float),
        _ => None,
    }
}

/// `-?\d+`, and nothing else — `1e3` and `+1` are strings, as they are to the
/// regex this replaces.
fn looks_like_integer(raw: &str) -> bool {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// `-?\d*\.\d+`: a decimal point with digits after it.
fn looks_like_float(raw: &str) -> bool {
    let body = raw.strip_prefix('-').unwrap_or(raw);
    let Some((whole, fraction)) = body.split_once('.') else { return false };
    whole.bytes().all(|b| b.is_ascii_digit())
        && !fraction.is_empty()
        && fraction.bytes().all(|b| b.is_ascii_digit())
}

/// `decoration.blur.size` and a value become `{decoration={blur={size=8}}}`.
fn nested_config(name: &str, value: &Value) -> String {
    name.rsplit([':', '.']).fold(value.to_lua(), |table, part| format!("{{{part}={table}}}"))
}

// ---- compositor ----------------------------------------------------------

fn hypr_socket() -> Result<PathBuf, String> {
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("/run/user/{}", unsafe { getuid() }));
    if let Ok(signature) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        return Ok(PathBuf::from(format!("{runtime}/hypr/{signature}/.socket.sock")));
    }
    // No signature: the most recently touched instance is the live one.
    let entries = std::fs::read_dir(format!("{runtime}/hypr")).map_err(|_| "no hyprland socket".to_string())?;
    entries
        .flatten()
        .map(|e| e.path().join(".socket.sock"))
        .filter(|p| p.exists())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
        .ok_or_else(|| "no hyprland socket".to_string())
}

unsafe extern "C" {
    fn getuid() -> u32;
}

fn send(command: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(hypr_socket()?).map_err(|e| e.to_string())?;
    stream.write_all(command.as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = vec![0u8; 8192];
    let read = stream.read(&mut reply).unwrap_or(0);
    Ok(String::from_utf8_lossy(&reply[..read]).into_owned())
}

fn run_command(program: &str, args: &[&str]) {
    let _ = std::process::Command::new(program).args(args).status();
}

/// Push a knob change into the running compositor: by `eval` where the option
/// takes one, and otherwise by reloading the config.
fn apply_knob_live(key: &str, value: &Value) -> Result<(), String> {
    if key == "cursorTheme" || key == "cursorSize" {
        let knobs = knobs::read();
        let text = |name: &str| match knobs.get(name) {
            Some(Value::Str(v)) => v.clone(),
            Some(other) => other.to_lua(),
            None => String::new(),
        };
        let (theme, size) = (text("cursorTheme"), text("cursorSize"));
        run_command("hyprctl", &["setcursor", &theme, &size]);
        run_command("gsettings", &["set", "org.gnome.desktop.interface", "cursor-theme", &theme]);
        run_command("gsettings", &["set", "org.gnome.desktop.interface", "cursor-size", &size]);
        return Ok(());
    }
    match EVAL_PATHS.iter().find(|(name, _)| *name == key) {
        Some((_, path)) => {
            send(&format!("eval hl.config({})", nested_config(path, value)))?;
        }
        None => {
            send("reload")?;
        }
    }
    Ok(())
}

// ---- commands ------------------------------------------------------------

pub fn run(args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        ["dump"] => {
            let knobs: BTreeMap<String, Json> =
                knobs::read().into_iter().map(|(k, v)| (k, v.to_json())).collect();
            println!("{}", Json::Obj(knobs).dump());
            Ok(())
        }
        ["set", key, raw] => knobs::set(key, raw).and_then(|value| apply_knob_live(key, &value)),
        ["schema"] => match std::process::Command::new("hyprctl").arg("descriptions").output() {
            Ok(out) => {
                print!("{}", String::from_utf8_lossy(&out.stdout));
                Ok(())
            }
            Err(e) => Err(format!("hyprctl: {e}")),
        },
        ["overrides"] => overrides::list(false),
        ["binds"] => overrides::list(true),
        ["sync-binds"] => overrides::shortcuts::sync().map_err(|e| format!("sync-binds: {e}")),
        ["set-option", name, raw] => overrides::set_option(name, raw),
        ["unset-option", name] => overrides::unset_option(name),
        ["add-bind", combo, kind, value] => overrides::add_bind(combo, kind, value, ""),
        ["add-bind", combo, kind, value, flags] => overrides::add_bind(combo, kind, value, flags),
        ["del-bind", index] => overrides::del_bind(index, None),
        ["del-bind", index, expected] => overrides::del_bind(index, Some(expected)),
        ["set-monitor", name, raw] => overrides::set_monitor(name, raw),
        ["del-monitor", name] => overrides::del_monitor(name),
        ["set-primary", name] => overrides::set_primary(name),
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };

    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("caelestia-tools hyprmod: {e}");
            1
        }
    }
}

const USAGE: &str = "\
hyprmod — the settings UI's bridge to the Hyprland config

Curated knobs (variables.lua):
  dump                    scalar knobs as JSON
  set KEY VALUE           rewrite knob, apply live (eval or reload)

Full option surface (overrides on top of the lua config):
  schema                  hyprctl descriptions passthrough
  overrides               current overrides state as JSON
  set-option NAME VALUE   override any option (name like decoration:blur:size)
  unset-option NAME       drop an override, reload to restore config value

Custom keybinds:
  add-bind COMBO KIND VALUE [FLAGS]   kind: exec | global | lua
  del-bind INDEX [EXPECTED_JSON]      optionally check the complete shortcut before removal
  binds                   custom binds as JSON
  sync-binds              refresh generated shell shortcuts without reloading

Monitor layout:
  set-monitor NAME JSON   save one monitor's config, apply live
  del-monitor NAME        forget a monitor
  set-primary NAME        pin workspace 1 to NAME (\"\" clears)";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_print_the_way_python_prints_them() {
        assert_eq!(format_g(1.0), "1");
        assert_eq!(format_g(0.5), "0.5");
        assert_eq!(format_g(-0.25), "-0.25");
        assert_eq!(format_g(1.5000000001), "1.5");
        assert_eq!(format_g(1234567.0), "1.23457e+06");
        assert_eq!(format_g(0.0000001), "1e-07");
        assert_eq!(format_g(0.0), "0");
    }

    #[test]
    fn integer_settings_keep_the_same_value_in_json_and_lua() {
        for raw in ["9007199254740993", "-4611686018427387895", "9223372036854775807"] {
            let value = parse_cli_value(raw);
            assert_eq!(value.to_lua(), raw);
            assert_eq!(value.to_json().dump(), raw);
            assert_eq!(Value::from_json(&json::parse(raw).unwrap()), Some(value));
        }
        assert!(parse_number_or_bool(&format!("{}.5", "9".repeat(400))).is_none());
    }

    #[test]
    fn a_dotted_option_becomes_a_nested_lua_table() {
        let value = Value::Int(8);
        assert_eq!(nested_config("decoration:blur.size", &value), "{decoration={blur={size=8}}}");
        assert_eq!(nested_config("general", &Value::Bool(false)), "{general=false}");
    }

    #[test]
    fn command_line_values_take_the_type_their_shape_implies() {
        assert_eq!(parse_cli_value("true"), Value::Bool(true));
        assert_eq!(parse_cli_value("12"), Value::Int(12));
        assert_eq!(parse_cli_value("-1.5"), Value::Float(-1.5));
        assert_eq!(parse_cli_value("2560x1440"), Value::Str("2560x1440".into()));
        assert_eq!(parse_cli_value("+1"), Value::Str("+1".into()));
    }
}
