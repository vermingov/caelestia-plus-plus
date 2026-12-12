//! Decode the pipe-separated system check output without running a probe.

use std::borrow::Cow;
use std::collections::HashMap;

use super::Version;

/// What the probe script printed, split up but not yet understood.
#[derive(Debug, Default)]
pub struct Probed<'a> {
    /// Keep each line in the original probe buffer. Only compound keys
    /// and the version names that outlive the scan need storage.
    fields: HashMap<Cow<'a, str>, &'a str>,
    /// The privileged halves.
    pub(super) halves: HashMap<String, Version>,
}

impl<'a> Probed<'a> {
    /// One field of a line, or "" where the line or the field is missing.
    pub(super) fn at(&self, key: &str, index: usize) -> &str {
        self.fields.get(key).and_then(|fields| fields.split('|').nth(index)).unwrap_or_default()
    }

    pub(super) fn first(&self, key: &str) -> &str {
        self.at(key, 0)
    }

    /// A counted field, which the script prints as a number and sometimes
    /// leaves empty.
    pub(super) fn count(&self, key: &str, index: usize) -> i64 {
        self.at(key, index).trim().parse().unwrap_or(0)
    }

    pub(super) fn read(printed: &'a str) -> Self {
        let mut probed = Probed::default();
        for line in printed.trim().lines() {
            let (key, values) = match line.split_once('|') {
                Some(pair) => pair,
                None if matches!(line, "ver" | "bin" | "pkg") => continue,
                None => (line, ""),
            };
            match key {
                "ver" => {
                    let mut parts = values.split('|');
                    let dir = parts.next().unwrap_or_default();
                    let number = |field: Option<&str>| field.and_then(|value| value.parse().ok()).unwrap_or(0);
                    let repo = number(parts.next());
                    let installed = number(parts.next());
                    let enabled = parts.next() == Some("1");
                    probed.halves.insert(dir.to_string(), Version { repo, installed, enabled });
                }
                "bin" | "pkg" => {
                    let (name, rest) = values.split_once('|').unwrap_or((values, ""));
                    probed.fields.insert(Cow::Owned(format!("{key}.{name}")), rest);
                }
                _ => {
                    probed.fields.insert(Cow::Borrowed(key), values);
                }
            }
        }
        probed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_line_is_read_by_its_key() {
        let probed = Probed::read("bin|wl-copy|ok\nbin|swappy|missing\ndisk|71\nfailed|2|foo.service bar.service\n");
        assert_eq!(probed.first("bin.wl-copy"), "ok");
        assert_eq!(probed.first("bin.swappy"), "missing");
        assert_eq!(probed.count("disk", 0), 71);
        assert_eq!(probed.at("failed", 1), "foo.service bar.service");
        assert_eq!(probed.first("nothing-printed-this"), "", "a key the script did not print reads empty");
    }

    #[test]
    fn the_privileged_halves_come_out_with_their_versions() {
        let probed = Probed::read("ver|max-perf|7|5|1\nver|bed-mode|2|0|0\n");
        assert_eq!(probed.halves["max-perf"], Version { repo: 7, installed: 5, enabled: true });
        assert_eq!(probed.halves["bed-mode"], Version { repo: 2, installed: 0, enabled: false });
    }

    #[test]
    fn named_fields_keep_empty_columns_and_incomplete_records_use_defaults() {
        let probed = Probed::read("pkg|audio|ok||v3\nver|power|bad\nbin\n");
        assert_eq!(probed.first("pkg.audio"), "ok");
        assert_eq!(probed.at("pkg.audio", 1), "");
        assert_eq!(probed.at("pkg.audio", 2), "v3");
        assert_eq!(probed.halves["power"], Version::default());
        assert!(!probed.fields.contains_key("bin."));
    }
}
