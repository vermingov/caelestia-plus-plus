/// Native spectrum preferences. Density changes how many samples are
/// painted on either side of the centre, never how much audio we record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualMode {
    Bars,
    Wave,
    Mirror,
    Dots,
    Ribbon,
    Classic,
}

impl VisualMode {
    pub const ALL: [Self; 6] = [Self::Bars, Self::Wave, Self::Mirror, Self::Dots, Self::Ribbon, Self::Classic];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bars => "Bars",
            Self::Wave => "Wave",
            Self::Mirror => "Mirror",
            Self::Dots => "Dots",
            Self::Ribbon => "Ribbon",
            Self::Classic => "Classic",
        }
    }

    pub fn read(value: Option<&serde_json::Value>) -> Self {
        let name = value.and_then(serde_json::Value::as_str).unwrap_or_default();
        Self::ALL.into_iter().find(|mode| mode.name().eq_ignore_ascii_case(name)).unwrap_or(Self::Bars)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualColour {
    Accent,
    Blend,
    White,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visualiser {
    pub mode: VisualMode,
    pub full_width: bool,
    pub colour: VisualColour,
    pub density: usize,
    pub height: u8,
    pub opacity: u8,
    pub fps: u8,
}

impl Visualiser {
    pub fn read(bar: Option<&serde_json::Value>, density: Option<&serde_json::Value>) -> Self {
        let option = |key: &str| bar.and_then(|bar| bar.get("visualiser")).and_then(|vis| vis.get(key));
        let number = |value: Option<&serde_json::Value>, fallback: u8, min: u8, max: u8| {
            value.and_then(serde_json::Value::as_f64).map_or(fallback, |n| (n.round() as u8).clamp(min, max))
        };
        Self {
            mode: VisualMode::read(option("mode")),
            full_width: option("placement").and_then(serde_json::Value::as_str) == Some("full"),
            colour: match option("colour").and_then(serde_json::Value::as_str) {
                Some("white") => VisualColour::White,
                Some("blend") => VisualColour::Blend,
                _ => VisualColour::Accent,
            },
            density: number(density, 60, 10, 120) as usize,
            height: number(option("height"), 65, 20, 90),
            opacity: number(option("opacity"), 60, 10, 100),
            fps: match option("refresh").and_then(serde_json::Value::as_str) {
                Some("eco") => 8,
                Some("smooth") => 30,
                _ => 15,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_preferences_keep_old_density_and_bound_bad_values() {
        let bar = serde_json::json!({"visualiser": {
            "mode": "bad", "colour": "blend", "height": 127, "opacity": -2, "refresh": "smooth"
        }});
        let look = Visualiser::read(Some(&bar), Some(&serde_json::json!(96)));
        assert_eq!(look.mode, VisualMode::Bars);
        assert_eq!(look.colour, VisualColour::Blend);
        assert_eq!((look.height, look.opacity, look.density, look.fps), (90, 10, 96, 30));
        for mode in VisualMode::ALL {
            assert_eq!(VisualMode::read(Some(&mode.name().to_ascii_lowercase().into())), mode);
        }
    }
}
