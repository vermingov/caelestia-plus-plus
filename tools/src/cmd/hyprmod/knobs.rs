//! Editing the curated scalar settings in variables.lua. Keep the rest of the
//! file byte-for-byte, including indentation, comments and other Lua values.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{home, parse_number_or_bool, Value};

fn variables_path() -> PathBuf {
    home().join(".config/hypr/variables.lua")
}

/// One `name = value,` line, split into the parts an edit has to preserve.
struct KnobLine<'a> {
    indent: &'a str,
    key: &'a str,
    between: &'a str,
    value: &'a str,
}

fn match_knob_line(line: &str) -> Option<KnobLine<'_>> {
    let indent_end = line.len() - line.trim_start().len();
    let (indent, rest) = line.split_at(indent_end);

    let key_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    let (key, rest_after_key) = rest.split_at(key_end);
    if key.is_empty() {
        return None;
    }

    let equals = rest_after_key.find('=')?;
    if !rest_after_key[..equals].chars().all(char::is_whitespace) {
        return None;
    }
    let after_equals = &rest_after_key[equals + 1..];
    let value_start = after_equals.len() - after_equals.trim_start().len();
    let between_len = equals + 1 + value_start;
    let (between, value_and_trailer) = rest_after_key.split_at(between_len);

    // The line has to end with a comma and then nothing but whitespace.
    let trimmed = value_and_trailer.trim_end();
    let value = trimmed.strip_suffix(',')?;
    if value.is_empty() {
        return None;
    }
    Some(KnobLine {
        indent,
        key,
        between,
        value,
    })
}

/// The Lua literal a knob line holds, or None for anything this tool will not
/// touch — a table, a function call, a concatenation.
fn parse_scalar(raw: &str) -> Option<Value> {
    let raw = raw.trim();
    if let Some(value) = parse_number_or_bool(raw) {
        return Some(value);
    }
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains('"')).then(|| Value::Str(inner.to_string()))
}

pub(super) fn read() -> BTreeMap<String, Value> {
    let mut knobs = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(variables_path()) else { return knobs };
    for line in text.lines() {
        let Some(knob) = match_knob_line(line) else { continue };
        if let Some(value) = parse_scalar(knob.value) {
            knobs.insert(knob.key.to_string(), value);
        }
    }
    knobs
}

pub(super) fn set(key: &str, raw: &str) -> Result<Value, String> {
    let path = variables_path();
    let mut text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let value = edit(&mut text, key, raw)?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(value)
}

fn edit(text: &mut String, key: &str, raw: &str) -> Result<Value, String> {
    // As in read(), the last scalar determines the type. The original
    // editor updates the first assignment. Never overwrite a table or call.
    let mut range = None;
    let mut current = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if let Some(knob) = match_knob_line(line).filter(|k| k.key == key) {
            let start = offset + knob.indent.len() + key.len() + knob.between.len();
            if let Some(value) = parse_scalar(knob.value) {
                range.get_or_insert(start..start + knob.value.len());
                current = Some(value);
            }
        }
        offset += line.len();
    }
    let (Some(range), Some(current)) = (range, current) else {
        return Err(format!("unknown or non-scalar knob: {key}"));
    };
    let value = match current {
        Value::Bool(_) => Value::Bool(raw == "true"),
        Value::Int(_) | Value::Float(_) => {
            if raw.contains('.') {
                Value::Float(raw.parse().map_err(|_| format!("not a number: {raw}"))?)
            } else {
                Value::Int(raw.parse().map_err(|_| format!("not a number: {raw}"))?)
            }
        }
        Value::Str(_) => Value::Str(raw.to_string()),
    };
    text.replace_range(range, &value.to_lua());
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knob_lines_are_split_without_losing_their_shape() {
        let knob = match_knob_line("    blurSize = 8,").expect("a knob line");
        assert_eq!((knob.indent, knob.key, knob.between, knob.value), ("    ", "blurSize", " = ", "8"));

        let knob = match_knob_line("\tcursorTheme  =  \"Bibata\",  ").expect("a knob line");
        assert_eq!(knob.key, "cursorTheme");
        assert_eq!(knob.value, "\"Bibata\"");

        assert!(match_knob_line("-- a comment").is_none());
        assert!(match_knob_line("  nested = { a = 1 },").is_some(), "a table is a line, just not a scalar");
        assert!(match_knob_line("  noComma = 1").is_none());
        assert!(match_knob_line("  = 1,").is_none());
    }

    #[test]
    fn only_scalars_are_knobs() {
        assert_eq!(parse_scalar("true"), Some(Value::Bool(true)));
        assert_eq!(parse_scalar("-3"), Some(Value::Int(-3)));
        assert_eq!(parse_scalar("0.5"), Some(Value::Float(0.5)));
        assert_eq!(parse_scalar("-.25"), Some(Value::Float(-0.25)));
        assert_eq!(parse_scalar("\"Bibata\""), Some(Value::Str("Bibata".into())));
        assert_eq!(parse_scalar("{ a = 1 }"), None);
        assert_eq!(parse_scalar("some.call()"), None);
        assert_eq!(parse_scalar("1e3"), None, "the regex this replaces does not take exponents");
    }

    #[test]
    fn duplicate_names_never_replace_non_scalar_lua() {
        let mut text = String::from("size = lookup(),\nsize = 1,\n");
        assert_eq!(edit(&mut text, "size", "3"), Ok(Value::Int(3)));
        assert_eq!(text, "size = lookup(),\nsize = 3,\n");
    }

    #[test]
    fn editing_changes_only_the_requested_literal() {
        let mut text = String::from("-- å\n  size  =  2,  \r\n  disabled = false,\n  nested = { 1 },");
        assert_eq!(edit(&mut text, "size", "15"), Ok(Value::Int(15)));
        assert_eq!(text, "-- å\n  size  =  15,  \r\n  disabled = false,\n  nested = { 1 },");
        let before = text.clone();
        assert!(edit(&mut text, "size", "oops").is_err());
        assert!(edit(&mut text, "nested", "2").is_err());
        assert!(edit(&mut text, "missing", "true").is_err());
        assert_eq!(text, before);
    }
}
