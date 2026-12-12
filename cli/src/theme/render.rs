//! Palette renderers. Files, process launches and desktop state belong to
//! the appliers in the parent module.

use std::fmt::Write;

use crate::scheme::Colours;

pub(super) fn lookup<'a>(colours: &'a Colours, name: &str) -> Option<&'a str> {
    colours.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

pub(super) fn gen_conf(colours: &Colours) -> String {
    let mut out = String::new();
    for (name, colour) in colours {
        writeln!(out, "${name} = {colour}").unwrap();
    }
    out
}

pub(super) fn gen_lua(colours: &Colours) -> String {
    let mut lua = String::from("return {\n");
    for (name, colour) in colours {
        writeln!(lua, "  {name} = \"{colour}\",").unwrap();
    }
    lua.push('}');
    lua
}

pub(super) fn gen_scss(colours: &Colours) -> String {
    let mut out = String::new();
    for (name, colour) in colours {
        writeln!(out, "${name}: #{colour};").unwrap();
    }
    out
}

/// Split on the opening marker first. A nested or unclosed marker then
/// stays literal, and the next valid hole can still be filled.
fn fill(template: &str, open: &str, close: &str, emit: impl Fn(&str, &mut String) -> bool) -> String {
    let mut parts = template.split(open);
    let mut out = String::with_capacity(template.len());
    out.push_str(parts.next().unwrap());
    for part in parts {
        if let Some((body, tail)) = part.split_once(close) {
            if emit(body, &mut out) {
                out.push_str(tail);
                continue;
            }
        }
        out.push_str(open);
        out.push_str(part);
    }
    out
}

/// Plain substitutions require the exact spacing in "{{ $name }}".
pub(super) fn gen_replace(colours: &Colours, template: &str, hash: bool) -> String {
    fill(template, "{{ $", " }}", |name, out| {
        let Some(value) = lookup(colours, name) else { return false };
        if hash {
            out.push('#');
        }
        out.push_str(value);
        true
    })
}

/// Dynamic templates accept "{{ mode }}" and "{{ name.form }}". Only
/// format the colours and forms the template actually uses.
pub(super) fn gen_replace_dynamic(colours: &Colours, template: &str, mode: &str) -> String {
    fill(template, "{{", "}}", |body, out| {
        if body.contains('\n') {
            return false;
        }
        let body = body.trim();
        if body == "mode" {
            out.push_str(mode);
            return true;
        }
        let Some((name, form)) = body.split_once('.') else { return false };
        // The dynamic palette used to be a map, so its last duplicate wins.
        let Some((_, code)) = colours.iter().rev().find(|(n, _)| n == name) else { return false };
        write_form(out, code, form)
    })
}

fn write_form(out: &mut String, code: &str, form: &str) -> bool {
    if !code.is_ascii() {
        return false;
    }
    let padded;
    let code = if code.len() < 8 {
        padded = format!("{code:f<8}");
        &padded
    } else {
        code
    };
    let channel = |i: usize| u8::from_str_radix(&code[i..i + 2], 16).unwrap_or(0);
    match form {
        "hex" => out.push_str(&code[..6]),
        "hexalpha" => out.push_str(&code[..8]),
        "rgb" => write!(out, "rgb({},{},{})", channel(0), channel(2), channel(4)).unwrap(),
        "rgbalpha" => write!(out, "rgba({},{},{},{})", channel(0), channel(2), channel(4), channel(6)).unwrap(),
        _ => return false,
    }
    true
}

/// The escape sequence that repaints every open terminal: foreground,
/// background, cursor, selection, then the sixteen palette slots.
pub(super) fn gen_sequences(colours: &Colours) -> String {
    let mut out = String::new();
    let mut push = |name: &str, fields: &[u32]| {
        if let Some(colour) = lookup(colours, name) {
            out.push_str("\x1b]");
            for field in fields {
                write!(out, "{field};").unwrap();
            }
            write!(out, "rgb:{}/{}/{}\x1b\\", &colour[..2], &colour[2..4], &colour[4..6]).unwrap();
        }
    };
    push("onSurface", &[10]);
    push("surface", &[11]);
    push("secondary", &[12]);
    push("secondary", &[17]);
    for i in 0..16u32 {
        push(&format!("term{i}"), &[4, i]);
    }
    push("primary", &[4, 16]);
    push("secondary", &[4, 17]);
    push("tertiary", &[4, 18]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> Colours {
        vec![
            ("primary".to_string(), "aabbcc".to_string()),
            ("surface".to_string(), "112233".to_string()),
        ]
    }

    #[test]
    fn the_three_flat_formats_list_every_colour() {
        let colours = palette();
        assert_eq!(gen_conf(&colours), "$primary = aabbcc\n$surface = 112233\n");
        assert_eq!(gen_scss(&colours), "$primary: #aabbcc;\n$surface: #112233;\n");
        assert_eq!(gen_lua(&colours), "return {\n  primary = \"aabbcc\",\n  surface = \"112233\",\n}");
    }

    #[test]
    fn replacement_honours_the_hash_flag() {
        let colours = palette();
        assert_eq!(gen_replace(&colours, "a {{ $primary }} b", false), "a aabbcc b");
        assert_eq!(gen_replace(&colours, "a {{ $primary }} b", true), "a #aabbcc b");
        assert_eq!(gen_replace(&colours, "{{ $missing }}", true), "{{ $missing }}");
    }

    #[test]
    fn dynamic_replacement_covers_every_form() {
        let colours = palette();
        let filled = gen_replace_dynamic(
            &colours,
            "{{ primary.hex }} {{ primary.hexalpha }} {{ primary.rgb }} {{ primary.rgbalpha }} {{ mode }}",
            "dark",
        );
        assert_eq!(filled, "aabbcc aabbccff rgb(170,187,204) rgba(170,187,204,255) dark");
    }

    #[test]
    fn a_hole_naming_nothing_is_left_alone() {
        let colours = palette();
        for template in ["{{ nope.hex }}", "{{ primary.nope }}", "{{ primary }}", "{{ a.b.c }}", "{{ unclosed"] {
            assert_eq!(gen_replace_dynamic(&colours, template, "dark"), template, "{template}");
        }
    }

    #[test]
    fn a_hole_spanning_a_newline_is_not_a_hole() {
        let colours = palette();
        let template = "{{ primary.\nhex }}";
        assert_eq!(gen_replace_dynamic(&colours, template, "dark"), template);
    }

    #[test]
    fn sequences_carry_the_sixteen_terminal_slots() {
        let mut colours = palette();
        colours.push(("onSurface".to_string(), "ffffff".to_string()));
        colours.push(("secondary".to_string(), "00ff00".to_string()));
        colours.push(("tertiary".to_string(), "0000ff".to_string()));
        for i in 0..16 {
            colours.push((format!("term{i}"), format!("{:02x}0000", i * 16)));
        }
        let sequences = gen_sequences(&colours);
        assert!(sequences.contains("\x1b]11;rgb:11/22/33\x1b\\"), "background");
        assert!(sequences.contains("\x1b]4;15;rgb:f0/00/00\x1b\\"), "bright white slot");
        assert_eq!(sequences.matches("\x1b]").count(), 23);
    }

    #[test]
    fn plain_replacement_keeps_spacing_and_unknown_markers_literal() {
        let text = "ø {{ $primary }}{{ $primary }} {{ $primary}} {{ $missing {{ $surface }}";
        assert_eq!(gen_replace(&palette(), text, true), "ø #aabbcc#aabbcc {{ $primary}} {{ $missing #112233");
    }

    #[test]
    fn dynamic_forms_preserve_padding_alpha_and_nested_markers() {
        let mut colours = palette();
        colours.push(("primary".into(), "ff01".into()));
        colours.push(("tint".into(), "aabbcc80".into()));
        let text = "✨ {{ broken {{primary.hexalpha}}{{tint.rgbalpha}}{{mode}} {{";
        assert_eq!(gen_replace_dynamic(&colours, text, "light"), "✨ {{ broken ff01ffffrgba(170,187,204,128)light {{");
        assert_eq!(gen_replace(&colours, "{{ $primary }}", false), "aabbcc");
    }

    fn digest(text: &str) -> String {
        let mut hasher = crate::sha256::Sha256::new();
        hasher.update(text.as_bytes());
        crate::sha256::hex(&hasher.finish())
    }

    /// Every template the CLI ships, rendered three ways against four real
    /// palettes, against what the Python produces for the same inputs.
    #[test]
    fn templates_render_exactly_as_python_renders_them() {
        use redcommon::json::Json;

        let vectors = redcommon::json::parse(include_str!("../../tests/theme-vectors.json"))
            .expect("reference vectors are readable");
        let probe = vectors.str_field("probe").expect("probe template");
        let Some(Json::Arr(entries)) = vectors.get("palettes") else { panic!("no palettes") };

        let Some(templates_dir) = crate::paths::templates_dir() else {
            eprintln!("no caelestia package installed; skipping");
            return;
        };

        let mut checked = 0usize;
        for entry in entries {
            let label = entry.str_field("label").expect("label");
            let mode = entry.str_field("mode").expect("mode");
            let Some(Json::Arr(pairs)) = entry.get("colours") else { panic!("no colours") };
            let colours: Colours = pairs
                .iter()
                .map(|pair| {
                    let Json::Arr(pair) = pair else { panic!("pairs") };
                    match (&pair[0], &pair[1]) {
                        (Json::Str(k), Json::Str(v)) => (k.clone(), v.clone()),
                        _ => panic!("pairs are strings"),
                    }
                })
                .collect();

            assert_eq!(digest(&gen_conf(&colours)), entry.str_field("conf").unwrap(), "{label}: conf");
            assert_eq!(digest(&gen_lua(&colours)), entry.str_field("lua").unwrap(), "{label}: lua");
            assert_eq!(digest(&gen_scss(&colours)), entry.str_field("scss").unwrap(), "{label}: scss");
            assert_eq!(gen_sequences(&colours), entry.str_field("sequences").unwrap(), "{label}: sequences");
            assert_eq!(
                gen_replace_dynamic(&colours, probe, mode),
                entry.str_field("probe").unwrap(),
                "{label}: the awkward-cases probe"
            );
            checked += 5;

            let Some(Json::Obj(templates)) = entry.get("templates") else { panic!("no templates") };
            for (name, expected) in templates {
                let source = std::fs::read_to_string(templates_dir.join(name))
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                for (how, ours) in [
                    ("plain", gen_replace(&colours, &source, false)),
                    ("hash", gen_replace(&colours, &source, true)),
                    ("dynamic", gen_replace_dynamic(&colours, &source, mode)),
                ] {
                    assert_eq!(
                        digest(&ours),
                        expected.str_field(how).unwrap(),
                        "{label}: {name} rendered {how}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked >= 200, "only {checked} renders checked");
    }
}
