//! Search the static settings schema. Build the index on the first edit
//! and release it with the settings window.

use cae_core::logo::VisualMode;
use gpui::SharedString;

use super::store::Source;
use super::{Page, ROOTS, schema};

/// Something the search found: what it is called, where it is, and the page
/// to open for it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    /// A page's own glyph, for a page. A row has none.
    pub(super) glyph: Option<&'static str>,
    pub(super) label: SharedString,
    pub(super) place: SharedString,
    pub(super) page: Page,
    pub(super) row: Option<Source>,
}

/// How many the side of the window has room to show.
const MOST_FOUND: usize = 14;

struct Entry {
    title: String,
    aliases: String,
    hit: Found,
}

pub(super) struct Index(Vec<Entry>);

impl Index {
    pub(super) fn new() -> Self {
        let mut entries = Vec::new();
        let mut add = |hit: Found, aliases: &str| {
            entries.push(Entry { title: hit.label.to_lowercase(), aliases: aliases.to_lowercase(), hit });
        };

        for root in ROOTS.iter().copied().flatten() {
            add(
                Found {
                    glyph: Some(root.glyph),
                    label: root.page.title(),
                    place: "".into(),
                    page: root.page.clone(),
                    row: None,
                },
                root.also,
            );
        }

        // Pairing and GPU assignment must pass their parent pages' device checks.
        let modes = VisualMode::ALL.map(VisualMode::name).join("\n");
        let visualiser = format!("audio spectrum\nvisualiser mode\n{modes}");
        for (symbol, page) in schema::destinations().chain([
            ("wallpaper", Page::Wallpapers),
            ("palette", Page::Colours),
            ("volume_up", Page::AppVolumes),
            ("apps", Page::AllApps),
        ]) {
            let aliases = if page == Page::Visualiser { visualiser.as_str() } else { "" };
            add(
                Found {
                    glyph: Some(symbol),
                    label: page.title(),
                    place: page.parent().map(|p| p.title()).unwrap_or_default(),
                    row: None,
                    page,
                },
                aliases,
            );
        }

        for schema::Listed { page, row, under, place } in schema::every_row() {
            add(
                Found { glyph: None, label: row.label.into(), place, page, row: Some(row.at) },
                &format!("{}\n{under}", row.note),
            );
        }
        Self(entries)
    }

    pub(super) fn find(&self, query: &str) -> Vec<Found> {
        let query = query.trim().to_lowercase();
        let query = if query.contains("visualizer") { query.replace("visualizer", "visualiser") } else { query };
        let mut hits = Vec::with_capacity(MOST_FOUND);
        let mut exact = false;
        for entry in &self.0 {
            // Even a full page of partial matches must not hide an exact title.
            if !exact && entry.title == query {
                hits.truncate(MOST_FOUND - 1);
                hits.insert(0, entry.hit.clone());
                exact = true;
            } else if hits.len() < MOST_FOUND && (entry.title.contains(&query) || entry.aliases.contains(&query)) {
                hits.push(entry.hit.clone());
            }
            if exact && hits.len() == MOST_FOUND {
                break;
            }
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_opens_nested_pages_by_their_displayed_titles() {
        let index = Index::new();
        for (_, page) in schema::destinations().chain([("wallpaper", Page::Wallpapers), ("palette", Page::Colours)]) {
            assert_eq!(index.find(&page.title()).first().map(|hit| &hit.page), Some(&page));
        }
        assert_eq!(index.find("visualizer")[0].page, Page::Visualiser);
        assert_eq!(index.find("visualiser mode")[0].page, Page::Visualiser);
        assert_eq!(index.find("ribbon")[0].page, Page::Visualiser);
        assert_eq!(index.find("  GlAss TiNt ")[0].page, Page::Look);
        assert_eq!(index.find("CPU")[0].place, "Panels › Bar › System monitor");
        assert_eq!(index.find("Memory")[0].place, "Panels › Bar › System monitor");
        assert_eq!(index.find("Workspaces shown")[0].place, "Panels › Bar › Workspaces");
        assert!(index.find("unlikely missing setting").is_empty());
    }

    #[test]
    fn search_respects_device_availability_checks() {
        let index = Index::new();
        assert_eq!(index.find(&Page::Pairing.title())[0].page, Page::Bluetooth);
        assert_eq!(index.find(&Page::AppGpus.title())[0].page, Page::Apps);
    }

    #[test]
    fn exact_title_wins_even_beyond_the_visible_matches() {
        let mut index = Index::new();
        let last = index.0.last().unwrap().title.clone();
        let expected = index.0.iter().find(|entry| entry.title == last).unwrap().hit.clone();
        for entry in &mut index.0 {
            entry.aliases = last.clone();
        }
        let hits = index.find(&last);
        assert_eq!(hits.len(), MOST_FOUND);
        assert_eq!(hits[0], expected);
    }
}
