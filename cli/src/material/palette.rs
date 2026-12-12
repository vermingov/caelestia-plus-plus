//! A tonal palette: one hue and chroma, every tone from 0 to 100.
//!
//! Ported from materialyoucolor's `palettes/tonal_palette.py`.

use super::hct::Hct;
use super::math::round_half_to_even;
use super::solver::solve_to_int;

/// The tone at which a hue and chroma are most themselves.
///
/// Walks tones towards 50 looking for the lightest one that still holds the
/// chroma asked for, because a palette's identity should not be a colour the
/// gamut had to flatten.
fn key_colour(hue: f64, requested_chroma: f64) -> Hct {
    const PIVOT: usize = 50;
    const EPSILON: f64 = 0.01;

    // Integer tones are bounded and chroma is nonnegative.
    let mut cache = [-1.0; 101];
    let mut max_chroma = |tone: usize| {
        if cache[tone] < 0.0 {
            cache[tone] = Hct::from_hct(hue, 200.0, tone as f64).chroma();
        }
        cache[tone]
    };

    let (mut lower, mut upper) = (0usize, 100usize);
    while lower < upper {
        let mid = (lower + upper) / 2;
        let chroma = max_chroma(mid);
        if chroma >= requested_chroma - EPSILON {
            if lower.abs_diff(PIVOT) < upper.abs_diff(PIVOT) {
                upper = mid;
            } else if lower == mid {
                break;
            } else {
                lower = mid;
            }
        } else if chroma < max_chroma(mid + 1) {
            lower = mid + 1;
        } else {
            upper = mid;
        }
    }
    Hct::from_hct(hue, requested_chroma, lower as f64)
}

#[derive(Debug, Clone, Copy)]
pub struct TonalPalette {
    pub hue: f64,
    pub chroma: f64,
    pub key_colour: Hct,
}

impl TonalPalette {
    pub fn from_hct(hct: Hct) -> TonalPalette {
        TonalPalette {
            hue: hct.hue(),
            chroma: hct.chroma(),
            key_colour: hct,
        }
    }

    pub fn from_hue_and_chroma(hue: f64, chroma: f64) -> TonalPalette {
        TonalPalette {
            hue,
            chroma,
            key_colour: key_colour(hue, chroma),
        }
    }

    pub fn tone(&self, tone: f64) -> u32 {
        // Yellow at tone 99 is the one place the gamut misbehaves enough to
        // be worth averaging its neighbours instead.
        if tone == 99.0 && Hct::is_yellow(self.hue) {
            return average(self.tone(98.0), self.tone(100.0));
        }
        solve_to_int(self.hue, self.chroma, tone)
    }

    pub fn get_hct(&self, tone: f64) -> Hct {
        Hct::from_int(self.tone(tone))
    }
}

fn average(a: u32, b: u32) -> u32 {
    let channel = |shift: u32| {
        let first = ((a >> shift) & 0xff) as f64;
        let second = ((b >> shift) & 0xff) as f64;
        (round_half_to_even((first + second) / 2.0) as u32) & 0xff
    };
    (0xff << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use redcommon::json::Json;

    fn num(value: &Json) -> f64 {
        match value {
            Json::Num(n) => *n,
            _ => f64::NAN,
        }
    }

    #[test]
    fn palettes_match_the_library() {
        let vectors = redcommon::json::parse(include_str!("../../tests/palette-vectors.json"))
            .expect("reference vectors are readable");

        let Some(Json::Arr(keys)) = vectors.get("from_hue_chroma") else {
            panic!("no key colour vectors")
        };
        for case in keys {
            let Json::Arr(fields) = case else { continue };
            let (hue, chroma, expected) = (num(&fields[0]), num(&fields[1]), num(&fields[2]) as u32);
            let ours = TonalPalette::from_hue_and_chroma(hue, chroma);
            assert_eq!(
                ours.key_colour.to_int(),
                expected,
                "key colour for hue {hue}, chroma {chroma}"
            );
        }

        let Some(Json::Arr(rows)) = vectors.get("tone") else { panic!("no tone vectors") };
        for row in rows {
            let Json::Arr(fields) = row else { continue };
            let palette = TonalPalette::from_hue_and_chroma(num(&fields[0]), num(&fields[1]));
            let Json::Arr(tones) = &fields[2] else { continue };
            for pair in tones {
                let Json::Arr(pair) = pair else { continue };
                let (tone, expected) = (num(&pair[0]), num(&pair[1]) as u32);
                assert_eq!(
                    palette.tone(tone),
                    expected,
                    "tone {tone} of hue {}, chroma {}",
                    palette.hue,
                    palette.chroma
                );
            }
        }
    }
}
