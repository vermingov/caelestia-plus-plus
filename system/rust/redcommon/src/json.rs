//! Just enough JSON for redwall's UI protocol and rule store.
//!
//! The protocol is six message shapes of flat string/number/bool fields, and
//! the rule file is a map of maps. Pulling a parser crate into a root daemon
//! on the packet path to handle that is a poor trade, so this is the subset,
//! written out.

use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    /// Signed integers beyond the consecutive integer range of f64.
    Wide(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(n) if *n >= 0.0 && n.is_finite() => Some(*n as u64),
            Json::Wide(n) => u64::try_from(*n).ok(),
            _ => None,
        }
    }

    pub fn str_field(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Json::as_str)
    }

    pub fn bool_field(&self, key: &str, default: bool) -> bool {
        self.get(key).and_then(Json::as_bool).unwrap_or(default)
    }

    pub fn dump(&self) -> String {
        let mut out = String::new();
        self.write_to(&mut out);
        out
    }

    fn write_to(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Wide(n) => {
                let _ = write!(out, "{n}");
            }
            Json::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 9e15 {
                    let _ = write!(out, "{}", *n as i64);
                } else {
                    let _ = write!(out, "{}", n);
                }
            }
            Json::Str(s) => write_string(s, out),
            Json::Arr(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write_to(out);
                }
                out.push(']');
            }
            Json::Obj(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_string(k, out);
                    out.push(':');
                    v.write_to(out);
                }
                out.push('}');
            }
        }
    }
}

/// Append one quoted JSON string, including the surrounding quotes.
pub fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Builds an object from `(key, value)` pairs, for composing protocol messages.
pub fn obj<const N: usize>(fields: [(&str, Json); N]) -> Json {
    let mut m = BTreeMap::new();
    for (k, v) in fields {
        m.insert(k.to_string(), v);
    }
    Json::Obj(m)
}

pub fn s(v: impl Into<String>) -> Json {
    Json::Str(v.into())
}

pub fn n(v: impl Into<f64>) -> Json {
    Json::Num(v.into())
}

/// Keep ordinary protocol numbers in the same representation while
/// preserving all the digits of integer settings during a read and rewrite.
pub fn integer(value: i64) -> Json {
    if value.unsigned_abs() >= 1 << 53 {
        Json::Wide(value)
    } else {
        Json::Num(value as f64)
    }
}

/// Read a quoted string at the cursor. Leave the input alone on failure.
pub fn take_string(input: &mut &str) -> Option<String> {
    let mut p = Parser { b: input.as_bytes(), i: 0 };
    let value = p.string()?;
    *input = &input[p.i..];
    Some(value)
}

pub fn parse(input: &str) -> Option<Json> {
    let bytes = input.as_bytes();
    let mut p = Parser { b: bytes, i: 0 };
    p.skip_ws();
    let v = p.value()?;
    p.skip_ws();
    if p.i == bytes.len() {
        Some(v)
    } else {
        None
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        if self.i < self.b.len() && self.b[self.i] == c {
            self.i += 1;
            Some(())
        } else {
            None
        }
    }

    fn literal(&mut self, word: &str) -> Option<()> {
        if self.b[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Some(())
        } else {
            None
        }
    }

    fn value(&mut self) -> Option<Json> {
        self.skip_ws();
        match *self.b.get(self.i)? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => self.string().map(Json::Str),
            b't' => self.literal("true").map(|_| Json::Bool(true)),
            b'f' => self.literal("false").map(|_| Json::Bool(false)),
            b'n' => self.literal("null").map(|_| Json::Null),
            _ => self.number(),
        }
    }

    fn object(&mut self) -> Option<Json> {
        self.eat(b'{')?;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.eat(b'}').is_some() {
            return Some(Json::Obj(map));
        }
        loop {
            self.skip_ws();
            let k = self.string()?;
            self.skip_ws();
            self.eat(b':')?;
            let v = self.value()?;
            map.insert(k, v);
            self.skip_ws();
            if self.eat(b',').is_some() {
                continue;
            }
            self.eat(b'}')?;
            return Some(Json::Obj(map));
        }
    }

    fn array(&mut self) -> Option<Json> {
        self.eat(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.eat(b']').is_some() {
            return Some(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws();
            if self.eat(b',').is_some() {
                continue;
            }
            self.eat(b']')?;
            return Some(Json::Arr(items));
        }
    }

    fn string(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut out = String::new();
        loop {
            match *self.b.get(self.i)? {
                b'"' => {
                    self.i += 1;
                    return Some(out);
                }
                b'\\' => self.i += 1,
                _ => {
                    // Both delimiters are on UTF-8 boundaries. Copy each
                    // run of unescaped text in one go.
                    let start = self.i;
                    self.i += 1;
                    while !matches!(*self.b.get(self.i)?, b'"' | b'\\') {
                        self.i += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.b[start..self.i]).ok()?);
                    continue;
                }
            }
            let escaped = *self.b.get(self.i)?;
            self.i += 1;
            out.push(match escaped {
                b'"' | b'\\' | b'/' => escaped as char,
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => self.unicode()?,
                _ => return None,
            });
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let mut code = 0;
        for &byte in self.b.get(self.i..self.i + 4)? {
            code = (code << 4) | (byte as char).to_digit(16)?;
        }
        self.i += 4;
        Some(code)
    }

    fn unicode(&mut self) -> Option<char> {
        let high = self.hex4()?;
        if (0xd800..=0xdbff).contains(&high) && self.b[self.i..].starts_with(b"\\u") {
            self.i += 2;
            let low = self.hex4()?;
            if (0xdc00..=0xdfff).contains(&low) {
                return char::from_u32(0x10000 + ((high - 0xd800) << 10) + low - 0xdc00);
            }
            // Leave an unrelated escape for the next iteration.
            self.i -= 6;
        }
        Some(char::from_u32(high).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.i;
        while self.i < self.b.len()
            && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        {
            self.i += 1;
        }
        let token = std::str::from_utf8(&self.b[start..self.i]).ok()?;
        if token.len() >= 16 {
            if let Ok(value) = token.parse::<i64>() {
                return Some(integer(value));
            }
        }
        // A non-finite result would serialize as invalid JSON on the next save.
        token.parse::<f64>().ok().filter(|n| n.is_finite()).map(Json::Num)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_protocol_messages() {
        let msg = obj([
            ("t", s("ask")),
            ("id", n(7u32)),
            ("exe", s("/usr/bin/curl")),
            ("port", n(443u32)),
        ]);
        let parsed = parse(&msg.dump()).unwrap();
        assert_eq!(parsed.str_field("t"), Some("ask"));
        assert_eq!(parsed.get("id").unwrap().as_u64(), Some(7));
    }

    #[test]
    fn escapes_and_unicode_survive() {
        let v = s("a\"b\\c\nd\tKøbenhavn");
        let back = parse(&v.dump()).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn escaped_pairs_decode_as_one_character_without_swallowing_unpaired_escapes() {
        for (encoded, expected) in [
            (r#""a\ud83c\udf3f\t🌿""#, "a🌿\t🌿"),
            (r#""\ud800\u0041\udfff""#, "�A�"),
            (r#""\ud800\ud800\udc00""#, "�\u{10000}"),
            (r#""\udbff\udfff""#, "\u{10ffff}"),
        ] {
            assert_eq!(parse(encoded), Some(s(expected)));
        }
        for truncated in [r#""foo"#, r#""foo\"#, r#""\ud800\u12""#, r#""\ud800\uZZZZ""#] {
            assert!(parse(truncated).is_none());
        }
    }

    #[test]
    fn integer_settings_keep_all_digits() {
        for value in [i64::MIN, -(1 << 53) - 1, (1 << 53) - 1, 1 << 53, (1 << 53) + 1, i64::MAX] {
            let text = value.to_string();
            let parsed = parse(&text).unwrap();
            assert_eq!(parsed, integer(value));
            assert_eq!(parsed.dump(), text);
            assert_eq!(parsed.as_u64(), u64::try_from(value).ok());
        }
        assert_eq!(parse("1234567890123456"), Some(Json::Num(1234567890123456.)));
        assert_eq!(parse("1.23456789012345"), Some(Json::Num(1.23456789012345)));
        assert!(parse("1e400").is_none());
    }

    #[test]
    fn rejects_trailing_garbage() {
        assert!(parse("{\"a\":1} junk").is_none());
        assert!(parse("{\"a\":}").is_none());
    }

    #[test]
    fn nested_rule_store_parses() {
        let src = r#"{"/usr/bin/x":{"action":"allow","name":"x","added":12}}"#;
        let v = parse(src).unwrap();
        assert_eq!(
            v.get("/usr/bin/x").unwrap().str_field("action"),
            Some("allow")
        );
    }
}
