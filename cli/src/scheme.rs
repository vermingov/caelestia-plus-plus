//! Active scheme selection, persistence and on-demand palette generation.

mod catalogue;

use catalogue::file_colours_ordered;
pub use catalogue::{all_colours, flavours, modes, names};

use std::path::Path;

use redcommon::json;

use crate::{paths, sha256};

/// The nine Material variants, in the order the CLI lists them.
pub const VARIANTS: [&str; 9] = [
    "tonalspot",
    "vibrant",
    "expressive",
    "fidelity",
    "fruitsalad",
    "monochrome",
    "neutral",
    "rainbow",
    "content",
];

/// The scheme generated from the wallpaper rather than shipped as a file.
pub const DYNAMIC: &str = "dynamic";

#[derive(Debug, Clone)]
pub struct Current {
    pub name: String,
    pub flavour: String,
    pub mode: String,
    pub variant: String,
}

pub fn current() -> Option<Current> {
    let text = std::fs::read_to_string(paths::scheme_state_path()).ok()?;
    let parsed = json::parse(&text)?;
    Some(Current {
        name: parsed.str_field("name")?.to_string(),
        flavour: parsed.str_field("flavour")?.to_string(),
        mode: parsed.str_field("mode")?.to_string(),
        variant: parsed.str_field("variant")?.to_string(),
    })
}

/// A palette in the order it was written, because the generated Hyprland and
/// SCSS files list every colour and a reordered file is a spurious diff.
pub type Colours = Vec<(String, String)>;

/// Reads a flat `{"name": "value"}` object keeping the file's own key order.
/// The shared JSON parser sorts its keys, which is right for the daemons and
/// wrong here: these colours are written out as a list, and a reordered list
/// is a diff in every themed config file.
fn ordered_object(text: &str) -> Colours {
    fn read(text: &str) -> Option<Colours> {
        let (_, mut rest) = text.split_once('{')?;
        let mut pairs = Vec::new();
        loop {
            rest = rest.trim_start();
            let key = json::take_string(&mut rest)?;
            rest = rest.trim_start().strip_prefix(':')?.trim_start();
            pairs.push((key, json::take_string(&mut rest)?));
            rest = rest.trim_start();
            if rest.starts_with('}') {
                return Some(pairs);
            }
            rest = rest.strip_prefix(',')?;
        }
    }
    // A partial cache is a miss. It must not replace the complete palette.
    read(text).unwrap_or_default()
}

/// The theme hook omits the space after commas. All other consumers use
/// Python's default JSON spacing. Keep both in the original palette order.
pub fn dump_object(pairs: &Colours, separator: &str) -> String {
    let mut out = String::new();
    write_object(&mut out, pairs, separator);
    out
}

fn write_object(out: &mut String, pairs: &Colours, separator: &str) {
    let size = pairs.iter().map(|(k, v)| k.len() + v.len() + 6 + separator.len()).sum::<usize>();
    out.reserve(size + 2);
    out.push('{');
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        json::write_string(k, out);
        out.push_str(": ");
        json::write_string(v, out);
    }
    out.push('}');
}

/// Which scheme is in use, colours and all, in the order it was stored.
pub struct Scheme {
    pub name: String,
    pub flavour: String,
    pub mode: String,
    pub variant: String,
    pub colours: Colours,
}

/// Keep the same inode between runs. A waiting command may already have it open.
pub fn lock(dir: &Path) -> Result<std::fs::File, String> {
    let path = dir.join("theme.lock");
    let acquire = || -> std::io::Result<_> {
        std::fs::create_dir_all(dir)?;
        let file = std::fs::File::options().write(true).create(true).truncate(false).open(&path)?;
        file.lock()?;
        Ok(file)
    };
    acquire().map_err(|e| format!("cannot lock {}: {e}", path.display()))
}

impl Scheme {
    /// The stored scheme, or the default one if nothing has been set yet.
    pub fn load() -> Result<Scheme, String> {
        let (scheme, fresh) = Self::read_or_default()?;
        if fresh {
            // Wallpaper previews can use the default even on read-only storage.
            let _lock = match lock(&paths::caelestia_state_dir()) {
                Ok(file) => file,
                Err(e) => {
                    eprintln!("caelestia: {e}");
                    return Ok(scheme);
                }
            };
            // A concurrent selection may have published while we waited.
            if let Some(stored) = Self::stored() {
                return Ok(stored);
            }
            if let Err(e) = scheme.save() {
                eprintln!("caelestia: {e}");
            }
        }
        Ok(scheme)
    }

    /// Keep a first-run default in memory until all requested edits are valid.
    pub fn read_or_default() -> Result<(Scheme, bool), String> {
        if let Some(scheme) = Self::stored() {
            return Ok((scheme, false));
        }
        let mut scheme = Scheme {
            name: "catppuccin".to_string(),
            flavour: "mocha".to_string(),
            mode: "dark".to_string(),
            variant: "tonalspot".to_string(),
            colours: Vec::new(),
        };
        scheme.colours = file_colours_ordered(&scheme.name, &scheme.flavour, &scheme.mode)
            .ok_or_else(|| "the default scheme is not installed".to_string())?;
        Ok((scheme, true))
    }

    fn stored() -> Option<Scheme> {
        let text = std::fs::read_to_string(paths::scheme_state_path()).ok()?;
        let parsed = json::parse(&text)?;
        let colours_text = text.find("\"colours\"").map(|at| &text[at..]).unwrap_or("");
        Some(Scheme {
            name: parsed.str_field("name")?.to_string(),
            flavour: parsed.str_field("flavour")?.to_string(),
            mode: parsed.str_field("mode")?.to_string(),
            variant: parsed.str_field("variant")?.to_string(),
            colours: ordered_object(colours_text),
        })
    }

    pub fn json(&self) -> String {
        let mut out = String::with_capacity(128);
        out.push_str("{\"name\": ");
        json::write_string(&self.name, &mut out);
        out.push_str(", \"flavour\": ");
        json::write_string(&self.flavour, &mut out);
        out.push_str(", \"mode\": ");
        json::write_string(&self.mode, &mut out);
        out.push_str(", \"variant\": ");
        json::write_string(&self.variant, &mut out);
        out.push_str(", \"colours\": ");
        write_object(&mut out, &self.colours, ", ");
        out.push('}');
        out
    }

    pub fn save(&self) -> Result<(), String> {
        let body = self.json();
        let path = paths::scheme_state_path();
        paths::atomic_write(&path, &body)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    /// Select fields in dependency order. A new scheme can change which
    /// flavours and modes exist, and a new flavour can change the modes.
    /// Return whether the final palette needs to be resolved.
    pub fn select(
        &mut self,
        name: Option<&str>,
        flavour: Option<&str>,
        mode: Option<&str>,
        variant: Option<&str>,
    ) -> Result<bool, String> {
        let mut changed = false;
        if let Some(name) = name.filter(|n| *n != self.name) {
            let valid = names();
            if !valid.iter().any(|n| n == name) {
                return Err(format!(
                    "\"{name}\" is not a valid scheme.\nValid schemes are: {valid:?}"
                ));
            }
            self.name = name.to_string();
            let flavours = flavours(&self.name);
            if !flavours.contains(&self.flavour) {
                self.flavour = flavours.first().cloned().unwrap_or_default();
            }
            self.match_mode();
            changed = true;
        }

        if let Some(flavour) = flavour.filter(|f| *f != self.flavour) {
            let valid = flavours(&self.name);
            if !valid.iter().any(|f| f == flavour) {
                return Err(format!(
                    "\"{flavour}\" is not a valid flavour of scheme \"{}\".\nValid flavours are: {valid:?}",
                    self.name
                ));
            }
            self.flavour = flavour.to_string();
            self.match_mode();
            changed = true;
        }

        if let Some(mode) = mode.filter(|m| *m != self.mode) {
            let valid = modes(&self.name, &self.flavour);
            if !valid.iter().any(|m| m == mode) {
                return Err(format!(
                    "scheme \"{} {}\" does not have a {mode} mode.\nValid modes: {valid:?}",
                    self.name, self.flavour
                ));
            }
            self.mode = mode.to_string();
            changed = true;
        }

        if let Some(variant) = variant.filter(|v| *v != self.variant) {
            self.variant = variant.to_string();
            changed = true;
        }
        Ok(changed)
    }

    fn match_mode(&mut self) {
        let modes = modes(&self.name, &self.flavour);
        if !modes.contains(&self.mode) {
            self.mode = modes.first().cloned().unwrap_or_default();
        }
    }

    /// A scheme picked at random from everything installed.
    pub fn set_random(&mut self) -> Result<(), String> {
        let names = names();
        self.name = pick(&names).ok_or("no schemes installed")?;
        let flavours = flavours(&self.name);
        self.flavour = pick(&flavours).ok_or("scheme has no flavours")?;
        let modes = modes(&self.name, &self.flavour);
        self.mode = pick(&modes).ok_or("scheme has no modes")?;
        Ok(())
    }

    pub fn update_colours(&mut self) -> Result<(), String> {
        self.colours = if self.name == DYNAMIC {
            dynamic_colours(&self.variant, &self.flavour, &self.mode)?
        } else {
            file_colours_ordered(&self.name, &self.flavour, &self.mode).ok_or_else(|| {
                // Usually a scheme that was installed once and is not any
                // more, left behind in the state file by a package update.
                format!(
                    "scheme \"{} {}\" has no {} colours installed.\nPick one that is: {}",
                    self.name,
                    self.flavour,
                    self.mode,
                    names().join(", ")
                )
            })?
        };
        self.save()
    }
}

/// Enough randomness to pick a scheme; the clock is the only entropy this
/// needs and the only one available without a dependency.
fn pick(options: &[String]) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize)
        .unwrap_or(0);
    Some(options[nanos % options.len()].clone())
}

/// The generated palette for the current wallpaper, from the cache if it is
/// there and generated if it is not.
pub fn dynamic_colours(variant: &str, flavour: &str, mode: &str) -> Result<Colours, String> {
    dynamic_colours_for(&paths::wallpaper_thumbnail_path(), variant, flavour, mode)
}

/// The same, for a thumbnail that is not the one currently set — which is how
/// `wallpaper --print` answers for an image without switching to it.
pub fn dynamic_colours_for(
    thumbnail: &std::path::Path,
    variant: &str,
    flavour: &str,
    mode: &str,
) -> Result<Colours, String> {
    let hash = sha256::file_hex(thumbnail).ok_or(
        "no wallpaper set. Set one with `caelestia wallpaper` before setting a dynamic scheme.",
    )?;

    let base = paths::scheme_cache_dir().join(&hash);
    let cached = base.join(variant).join(flavour).join(format!("{mode}.json"));
    if let Ok(text) = std::fs::read_to_string(&cached) {
        let colours = ordered_object(&text);
        if !colours.is_empty() {
            return Ok(colours);
        }
    }

    let seed = seed_for(thumbnail, &base)?;
    let colours = crate::material::generator::gen_scheme(variant, flavour, mode, seed);
    if let Err(e) = paths::atomic_write(&cached, &dump_object(&colours, ", ")) {
        eprintln!("caelestia: cannot cache {}: {e}", cached.display());
    }
    Ok(colours)
}

/// The wallpaper's dominant colour. Quantising an image is the expensive half
/// of generating a scheme, so the answer is kept beside the palettes — the
/// Python writes this file too, but reads it back in a way that always fails,
/// so it re-quantises on every change.
fn seed_for(thumbnail: &std::path::Path, base: &std::path::Path) -> Result<crate::material::hct::Hct, String> {
    let cache = base.join("score.json");
    if let Some(argb) = std::fs::read_to_string(&cache).ok().and_then(|t| t.trim().parse::<u32>().ok()) {
        return Ok(crate::material::hct::Hct::from_int(argb));
    }
    let bytes = std::fs::read(thumbnail).map_err(|e| format!("cannot read the wallpaper thumbnail: {e}"))?;
    let seed = crate::material::score::score_image(&bytes)?;
    if let Err(e) = paths::atomic_write(&cache, &seed.to_int().to_string()) {
        eprintln!("caelestia: cannot cache {}: {e}", cache.display());
    }
    Ok(seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_writer_uses_the_same_lock_after_release() {
        let dir = std::env::temp_dir().join(format!("cae-scheme-lock-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let first = lock(&dir).unwrap();
        let waiting = std::fs::File::open(dir.join("theme.lock")).unwrap();
        assert!(matches!(waiting.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        drop(first);
        let next = lock(&dir).unwrap();
        assert!(matches!(waiting.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        drop(next);
        waiting.try_lock().unwrap();
        assert!(lock(&dir.join("theme.lock")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn selection_validates_in_order_before_resolving_the_palette() {
        let mut scheme = Scheme {
            name: DYNAMIC.into(),
            flavour: "default".into(),
            mode: "dark".into(),
            variant: "tonalspot".into(),
            colours: vec![("primary".into(), "123456".into())],
        };
        assert!(!scheme
            .select(None, Some("default"), Some("dark"), None)
            .unwrap());
        assert!(scheme
            .select(None, Some("hard"), Some("light"), Some("vibrant"))
            .unwrap());
        assert_eq!(scheme.flavour, "hard");
        assert_eq!(scheme.mode, "light");
        assert_eq!(scheme.variant, "vibrant");

        let error = scheme
            .select(None, Some("default"), Some("bad"), None)
            .unwrap_err();
        assert!(error.contains("dynamic default"));
        assert_eq!(scheme.colours[0].1, "123456");
    }

    #[test]
    fn the_state_file_says_what_is_in_use() {
        let Some(current) = current() else { return };
        assert!(!current.name.is_empty());
        assert!(["dark", "light"].contains(&current.mode.as_str()));
        assert!(VARIANTS.contains(&current.variant.as_str()), "{}", current.variant);
    }

    #[test]
    fn the_ordered_reader_keeps_the_file_order() {
        let text = r#"{"zebra": "ffffff", "apple": "000000", "mid": "112233"}"#;
        let pairs = ordered_object(text);
        assert_eq!(
            pairs,
            vec![
                ("zebra".to_string(), "ffffff".to_string()),
                ("apple".to_string(), "000000".to_string()),
                ("mid".to_string(), "112233".to_string()),
            ],
            "a sorting parser would have put apple first"
        );
    }

    #[test]
    fn the_ordered_reader_survives_escapes_and_whitespace() {
        let text = "{\n  \"a\\\"b\": \"one\\\\two\",\n  \"c\": \"three\"\n}";
        assert_eq!(
            ordered_object(text),
            vec![
                ("a\"b".to_string(), "one\\two".to_string()),
                ("c".to_string(), "three".to_string()),
            ]
        );
    }

    #[test]
    fn dumping_round_trips_through_the_reader() {
        let pairs: Colours = vec![
            ("primary".to_string(), "aabbcc".to_string()),
            ("odd\"name\\\t\u{1}".to_string(), "ddeeff".to_string()),
        ];
        assert_eq!(ordered_object(&dump_object(&pairs, ", ")), pairs);
    }

    #[test]
    fn hooks_and_previews_keep_order_spacing_and_valid_json() {
        let pairs = vec![("z".into(), "ff".into()), ("a".into(), "00".into())];
        assert_eq!(dump_object(&pairs, ","), r#"{"z": "ff","a": "00"}"#);
        assert_eq!(dump_object(&pairs, ", "), r#"{"z": "ff", "a": "00"}"#);
        assert_eq!(ordered_object(r#"{"\ud83d\udc1a": "a\tb"}"#), [("🐚".into(), "a\tb".into())]);
        assert!(ordered_object(r#"{"ok": "00", "missing": "#).is_empty());
    }

    /// Regenerates every palette the Python already cached for the wallpaper
    /// on this machine, and checks the two agree name for name, in order.
    #[test]
    fn generated_palettes_match_the_ones_python_cached() {
        let Some(hash) = sha256::file_hex(&paths::wallpaper_thumbnail_path()) else { return };
        let base = paths::scheme_cache_dir().join(hash);
        let Ok(variants) = std::fs::read_dir(&base) else { return };

        let mut checked = 0usize;
        for variant in variants.flatten().filter(|e| e.path().is_dir()) {
            let Ok(flavours) = std::fs::read_dir(variant.path()) else { continue };
            for flavour in flavours.flatten().filter(|e| e.path().is_dir()) {
                let Ok(modes) = std::fs::read_dir(flavour.path()) else { continue };
                for mode in modes.flatten().filter(|e| e.path().is_file()) {
                    let path = mode.path();
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
                    let (variant, flavour) = (
                        variant.file_name().to_string_lossy().into_owned(),
                        flavour.file_name().to_string_lossy().into_owned(),
                    );
                    let Ok(text) = std::fs::read_to_string(&path) else { continue };
                    let theirs = ordered_object(&text);
                    if theirs.is_empty() {
                        continue;
                    }

                    let seed = seed_for(&paths::wallpaper_thumbnail_path(), &base)
                        .unwrap_or_else(|e| panic!("{e}"));
                    let ours = crate::material::generator::gen_scheme(&variant, &flavour, stem, seed);
                    assert_eq!(
                        ours.len(),
                        theirs.len(),
                        "{variant}/{flavour}/{stem}: colour count"
                    );
                    for (ours, theirs) in ours.iter().zip(&theirs) {
                        assert_eq!(ours, theirs, "{variant}/{flavour}/{stem}");
                    }
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "no cached palettes to check against");
    }
}
