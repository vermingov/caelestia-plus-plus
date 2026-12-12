//! The same card names in Settings, the bar and Performance. The saved
//! choice is a stable PCI slot, even when two cards have the same model.

use cae_core::{gpus::Gpu, system::Snapshot};

pub(super) const AUTO: &str = "";
pub(super) const OFF: &str = "None";

pub(super) fn model(cards: &[Gpu], card: &Gpu) -> String {
    let name = card.name.trim();
    if name.is_empty() || cards.iter().any(|other| other.slot != card.slot && other.name.trim() == name) {
        let number = cards.iter().position(|other| other.slot == card.slot).unwrap_or_default() + 1;
        if name.is_empty() { format!("GPU {number}") } else { format!("GPU {number} · {name}") }
    } else {
        name.to_string()
    }
}

/// Follow a newly chosen slot immediately. Auto and older vendor preferences
/// can only be resolved by a sample taken for that preference.
pub(super) fn selection<'a>(preference: &'a str, cards: &'a [Gpu], current: Option<&'a Gpu>) -> (&'a str, String) {
    match preference {
        AUTO if cards.is_empty() => (AUTO, "Auto · No GPU detected".to_string()),
        AUTO => (AUTO, current.map_or_else(|| "Auto".to_string(), |card| format!("Auto · {}", model(cards, card)))),
        OFF => (OFF, "Off".to_string()),
        slot => match cards.iter().find(|card| card.slot.eq_ignore_ascii_case(slot)).or(current) {
            Some(card) => (&card.slot, model(cards, card)),
            None => (slot, "Selected GPU unavailable".to_string()),
        },
    }
}

/// Keep a missing selection visible so the user can tell it has gone away.
pub(super) fn visible(system: &Snapshot) -> bool {
    system.gpu_card().is_some() || !matches!(system.gpu_type.as_str(), AUTO | OFF)
}

pub(super) fn monitored(system: &Snapshot) -> String {
    monitored_card(&system.gpus, system.gpu_index)
}

pub(super) fn monitored_card(cards: &[Gpu], selected: Option<usize>) -> String {
    selected.and_then(|index| cards.get(index)).map_or_else(|| "Selected GPU unavailable".into(), |card| model(cards, card))
}

pub(super) fn vram((used, total): (u64, u64)) -> String {
    const GIB: f64 = 1_073_741_824.;
    format!("VRAM {:.1} / {:.1} GiB", used as f64 / GIB, total as f64 / GIB)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_models_have_distinct_labels() {
        let card = |slot: &str| Gpu { name: "RTX 4070".into(), slot: slot.into(), driver: "nvidia".into() };
        let cards = [card("0000:01:00.0"), card("0000:02:00.0")];
        assert_eq!(model(&cards[..1], &cards[0]), "RTX 4070");
        assert_eq!(model(&cards, &cards[0]), "GPU 1 · RTX 4070");
        assert_eq!(model(&cards, &cards[1]), "GPU 2 · RTX 4070");
    }

    #[test]
    fn auto_names_the_sampled_card_and_explicit_choices_follow_the_slot() {
        let cards = [
            Gpu { name: "Radeon 680M".into(), driver: "amdgpu".into(), slot: "0000:74:00.0".into() },
            Gpu { name: "RTX 4070".into(), driver: "nvidia".into(), slot: "0000:01:00.0".into() },
        ];
        let selected = Some(&cards[1]);
        assert_eq!(selection(AUTO, &cards, selected), (AUTO, "Auto · RTX 4070".into()));
        assert_eq!(selection("NVIDIA", &cards, selected), ("0000:01:00.0", "RTX 4070".into()));
        assert_eq!(selection("0000:74:00.0", &cards, None), ("0000:74:00.0", "Radeon 680M".into()));
        assert_eq!(selection(OFF, &cards, None).1, "Off");
        assert_eq!(selection("0000:09:00.0", &cards, None).1, "Selected GPU unavailable");
    }

    #[test]
    fn missing_metrics_do_not_hide_a_chosen_gpu() {
        let mut sample = Snapshot::default();
        assert!(!visible(&sample));
        sample.gpu_type = "0000:09:00.0".into();
        assert!(visible(&sample));
        assert_eq!(monitored(&sample), "Selected GPU unavailable");
        sample.gpu_type = OFF.into();
        assert!(!visible(&sample));
    }
}
