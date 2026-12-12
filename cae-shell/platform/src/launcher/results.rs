//! The rows returned to the native launcher and both webviews.

use serde::Serialize;

use super::{calc, config, modes, search, variants, wallpapers, Launcher};

/// One row, whatever mode produced it. The front end draws by `kind` — an
/// app has an icon file, a scheme has swatches, a glyph-based row has a
/// Material icon name — so one list component covers every mode.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// What activating this row acts on.
    pub id: String,
    pub name: String,
    pub comment: String,
    /// Absolute path to an icon file, for app rows.
    pub icon: String,
    /// A Material Symbols name, for rows without a file icon.
    pub glyph: String,
    /// `rrggbb` strip, for scheme rows.
    pub swatches: Vec<String>,
    /// The image to show, for wallpaper rows.
    pub preview: String,
    /// The label at the right end: the kind of thing this row is.
    pub trailing: String,
    /// Marked in the list: a favourite app, the scheme already in use.
    pub marked: bool,
    /// What Tab puts in the field. Empty means the name, which is right for
    /// an app; a row reached through a prefix completes to the prefixed form
    /// so that tabbing keeps you inside the mode you are in.
    pub completion: String,
}

/// Everything the front end needs to draw one keystroke's worth of launcher.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Results {
    /// The mode's own name, so the UI can lay wallpapers out as a grid.
    pub mode: String,
    /// How many rows to show before the list scrolls, from the shell's config.
    pub max_shown: usize,
    /// The heading over the list.
    pub label: String,
    /// What Enter will do.
    pub action: String,
    pub entries: Vec<Entry>,
}

/// Capture the expression while holding the index. Starting qalc and
/// reading wallpaper files can then happen without blocking another search.
pub enum Search {
    Ready(Results),
    Calculate { expression: String, max_shown: usize },
}

impl Search {
    pub fn finish(self) -> Results {
        match self {
            Self::Ready(rows) => rows,
            Self::Calculate { expression, max_shown } => Results::new(modes::Mode::Calc, max_shown, calc_entries(&expression)),
        }
    }
}

impl Results {
    fn new(mode: modes::Mode, max_shown: usize, entries: Vec<Entry>) -> Self {
        Self {
            max_shown,
            mode: mode.name().to_owned(),
            label: mode.label().to_owned(),
            action: mode.action().to_owned(),
            entries,
        }
    }

    /// The webviews request a complete list. Native surfaces request only
    /// the visible thumbnails from a separate background worker.
    pub fn with_previews(mut self) -> Self {
        if self.mode == "wallpapers" {
            for entry in &mut self.entries {
                entry.preview = wallpapers::preview_for(&entry.id);
            }
        }
        self
    }
}

impl Launcher {
    /// Ctrl+Enter needs only the current expression, even while the answer
    /// to an earlier calculation is still pending.
    pub fn calculator_expression<'a>(&self, query: &'a str) -> Option<&'a str> {
        let (mode, argument) = modes::parse(query, &self.config);
        (mode == modes::Mode::Calc).then_some(argument)
    }

    pub fn prepare(&self, query: &str) -> Search {
        let (mode, argument) = modes::parse(query, &self.config);
        let max_shown = self.config.launcher.max_shown.clamp(3, 20);
        let entries = match mode {
            modes::Mode::Apps => app_entries(self, argument),
            modes::Mode::Actions => action_entries(self, argument),
            modes::Mode::Calc => return Search::Calculate { expression: argument.to_owned(), max_shown },
            modes::Mode::Scheme => scheme_entries(self, argument),
            modes::Mode::Variant => variant_entries(self, argument),
            modes::Mode::Wallpaper => wallpaper_entries(self, argument),
        };
        Search::Ready(Results::new(mode, max_shown, entries))
    }
}

fn app_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let hidden = &launcher.config.launcher.hidden_apps;
    let favourites = &launcher.config.launcher.favourite_apps;

    search::rank(&launcher.apps, query, &launcher.usage, hidden)
        .into_iter()
        .map(|app| Entry {
            id: app.id.clone(),
            name: app.name.clone(),
            comment: app.comment.clone(),
            icon: launcher.icons.resolve(&app.icon).unwrap_or_default(),
            trailing: "Application".to_string(),
            marked: config::matches_any(favourites, &app.id),
            ..Entry::default()
        })
        .collect()
}

fn action_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    launcher
        .config
        .usable_actions()
        .into_iter()
        .filter(|action| {
            needle.is_empty()
                || action.name.to_lowercase().contains(&needle)
                || action.description.to_lowercase().contains(&needle)
        })
        .map(|action| Entry {
            // An action that leads somewhere completes to where it leads, so
            // tabbing `>sch` puts you in `>scheme ` with the name still to
            // type; one that just runs completes to its own name.
            completion: match action.command.as_slice() {
                [verb, target, ..] if verb == "autocomplete" => format!("{prefix}{target} "),
                _ => format!("{prefix}{}", action.name),
            },
            id: action.name.clone(),
            name: action.name.clone(),
            comment: action.description.clone(),
            glyph: action.icon.clone(),
            trailing: if action.dangerous { "Dangerous".into() } else { "Command".into() },
            ..Entry::default()
        })
        .collect()
}

/// One row, which is the answer. Enter copies it; the row also offers opening
/// the expression in a real calculator.
fn calc_entries(expression: &str) -> Vec<Entry> {
    let (name, id) = calc::evaluate(expression)
        .unwrap_or_else(|| ("Type an expression to calculate".to_string(), String::new()));
    vec![Entry {
        id,
        marked: calc::is_error(&name),
        name,
        glyph: "function".to_string(),
        comment: expression.trim().to_string(),
        trailing: "Calculator".to_string(),
        ..Entry::default()
    }]
}

fn scheme_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    launcher
        .schemes
        .iter()
        .filter(|scheme| needle.is_empty() || scheme.haystack.contains(&needle))
        .map(|scheme| {
            let full = format!("{} {}", scheme.name, scheme.flavour);
            Entry {
                completion: format!("{prefix}scheme {full}"),
                id: format!("{}/{}", scheme.name, scheme.flavour),
                name: capitalise(&scheme.name),
                comment: capitalise(&scheme.flavour),
                swatches: scheme.swatches.clone(),
                trailing: "Scheme".to_string(),
                marked: full == launcher.current_scheme,
                ..Entry::default()
            }
        })
        .collect()
}

fn variant_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    variants::ALL
        .iter()
        .filter(|variant| {
            needle.is_empty()
                || variant.name.to_lowercase().contains(&needle)
                || variant.id.contains(&needle)
        })
        .map(|variant| Entry {
            completion: format!("{prefix}variant {}", variant.id),
            id: variant.id.to_string(),
            name: variant.name.to_string(),
            comment: variant.description.to_string(),
            glyph: variant.icon.to_string(),
            trailing: "Variant".to_string(),
            marked: variant.id == launcher.current_variant,
            ..Entry::default()
        })
        .collect()
}

fn wallpaper_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    launcher
        .wallpapers
        .iter()
        .filter(|wallpaper| needle.is_empty() || wallpaper.haystack.contains(&needle))
        .take(64)
        .map(|wallpaper| Entry {
            completion: format!("{prefix}wallpaper {}", wallpaper.name),
            id: wallpaper.path.clone(),
            name: wallpaper.name.clone(),
            comment: wallpaper.category.clone(),
            trailing: "Wallpaper".to_string(),
            marked: wallpaper.path == launcher.current_wallpaper,
            ..Entry::default()
        })
        .collect()
}

/// Scheme and flavour names are stored lowercase; the list reads better with
/// them capitalised, and nothing downstream sees this form.
fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculation_finishes_without_the_index_and_keeps_the_requested_expression() {
        let search = Search::Calculate { expression: " 10 + 3 ".into(), max_shown: 7 };
        let found = search.finish();
        assert_eq!(found.mode, "calc");
        assert_eq!(found.max_shown, 7);
        assert_eq!(found.action, "Copy");
        assert_eq!(found.entries.len(), 1);
        assert_eq!(found.entries[0].comment, "10 + 3");
        assert_eq!(found.entries[0].id, "13");
    }

    #[test]
    fn spawn_failure_is_a_completed_error_in_both_hosts() {
        // Embedded NUL makes spawn fail without invoking any program.
        let search = Search::Calculate { expression: "1\0+2".into(), max_shown: 5 };
        let found = search.finish().with_previews();
        let row = &found.entries[0];
        assert!(row.marked && row.id.is_empty());
        assert_eq!(row.name, "error: could not start qalc");
    }

    #[test]
    fn an_empty_expression_has_no_copy_target_in_either_host() {
        let search = Search::Calculate { expression: String::new(), max_shown: 5 };
        let found = search.finish().with_previews();
        assert_eq!(found.entries.len(), 1);
        assert!(found.entries[0].id.is_empty());
        assert_eq!(found.entries[0].name, "Type an expression to calculate");
        assert!(found.entries[0].preview.is_empty());
    }
}
