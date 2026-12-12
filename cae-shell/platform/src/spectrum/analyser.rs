//! Frequency analysis and smoothing for the desktop and legacy bars.

use super::{ATTACK, BARS, DECAY, LEAST, LOUDER, NEIGHBOURS, QUIETER, RATE, WINDOW};

/// The twiddle factors for one window size, computed once.
///
/// They depend only on the window length, and the transform needs a thousand
/// of them per call — recomputing a sine and cosine for each, forty-three
/// times a second, was most of what the analyser cost.
fn twiddles() -> &'static [(f32, f32)] {
    static TWIDDLES: std::sync::OnceLock<Vec<(f32, f32)>> = std::sync::OnceLock::new();
    TWIDDLES.get_or_init(|| {
        let mut factors = Vec::with_capacity(WINDOW);
        let mut span = 2;
        while span < WINDOW {
            let angle = std::f32::consts::PI / span as f32;
            for group in 0..span {
                factors.push((-angle * group as f32).sin_cos());
            }
            span <<= 1;
        }
        factors
    })
}

/// Where each bar's slice of the spectrum starts, in bins.
///
/// Logarithmic, because hearing is: a linear split gives twenty bars of treble
/// nobody can hear and one bar containing every note anybody is playing.
fn band_edges() -> [usize; BARS + 1] {
    // A pure logarithmic scale maps the first few bands to the very
    // same FFT bin. Offset the low end to give every band at least one
    // bin, skipping DC. Keep logarithmic spacing through the treble.
    let high = 12_000.0 / (RATE / WINDOW as f32);
    std::array::from_fn(|bar| {
        let fraction = bar as f32 / BARS as f32;
        (8. * ((high + 7.) / 8.).powf(fraction) - 7.).round() as usize
    })
}

/// Turns one window of samples into one frame of bars.
pub(super) struct Analyser {
    window: Vec<(usize, f32, f32)>,
    edges: [usize; BARS + 1],
    real: [f32; WINDOW],
    imaginary: [f32; WINDOW],
    levels: [f32; BARS],
    /// What each band has been reaching lately.
    ///
    /// A fixed tilt cannot even this row out. How much energy sits in a band
    /// depends on the music, not only on the frequency: a track with a busy
    /// bass and nothing at 4kHz drew a mountain at one end and a flat line
    /// at the other, and the same tilt that fixed that track ruined the
    /// next. Each band is measured against what it has been doing instead,
    /// so a band that is quiet in this song still has somewhere to move.
    loudest: [f32; BARS],
}

impl Analyser {
    pub(super) fn new() -> Analyser {
        // The first FFT pass pairs samples half a window apart. Store
        // their indices and Hann weights in the order the pass consumes them.
        let hann = |i: usize| {
            let phase = std::f32::consts::TAU * i as f32 / (WINDOW - 1) as f32;
            0.5 - 0.5 * phase.cos()
        };
        let window = (0..WINDOW / 2)
            .map(|pair| {
                let at = pair.reverse_bits() >> (usize::BITS - (WINDOW / 2).ilog2());
                (at, hann(at), hann(at + WINDOW / 2))
            })
            .collect();
        Analyser {
            window,
            edges: band_edges(),
            real: [0.; WINDOW],
            imaginary: [0.; WINDOW],
            levels: [0.; BARS],
            loudest: [LEAST; BARS],
        }
    }

    /// Write the first butterfly directly in bit-reversed order. Its inputs
    /// are real, so the first pass needs neither swaps nor imaginary products.
    fn transform(&mut self, samples: &[f32]) {
        for (out, &(at, left, right)) in self.real.as_chunks_mut::<2>().0.iter_mut().zip(&self.window) {
            let a = samples[at] * left;
            let b = samples[at + WINDOW / 2] * right;
            out[0] = a + b;
            out[1] = a - b;
        }
        self.imaginary.fill(0.);
        let (real, imaginary) = (&mut self.real, &mut self.imaginary);
        let factors = twiddles();
        let mut factor = 0;
        let mut span = 2;
        while span < WINDOW {
            let step = span << 1;
            // Walk contiguous butterfly pairs, so each pass streams through
            // both arrays once rather than jumping a whole span at a time.
            let weights = &factors[factor..factor + span];
            for (re, im) in real.chunks_exact_mut(step).zip(imaginary.chunks_exact_mut(step)) {
                let (lo_r, hi_r) = re.split_at_mut(span);
                let (lo_i, hi_i) = im.split_at_mut(span);
                for group in 0..span {
                    let (sin, cos) = weights[group];
                    let r = cos * hi_r[group] - sin * hi_i[group];
                    let i = cos * hi_i[group] + sin * hi_r[group];
                    hi_r[group] = lo_r[group] - r;
                    hi_i[group] = lo_i[group] - i;
                    lo_r[group] += r;
                    lo_i[group] += i;
                }
            }
            factor += span;
            span = step;
        }
    }

    pub(super) fn frame(&mut self, samples: &[f32]) -> [f32; BARS] {
        self.transform(samples);

        let mut heard = [0.0f32; BARS];
        for (bar, amplitude) in heard.iter_mut().enumerate() {
            let (from, to) = (self.edges[bar], self.edges[bar + 1]);
            // Magnitude is monotonic. Only the loudest bin needs a root.
            let mut power = 0.0f32;
            for bin in from..to.min(WINDOW / 2) {
                let (re, im) = (self.real[bin], self.imaginary[bin]);
                power = power.max(re * re + im * im);
            }
            let peak = power.sqrt();

            // Decibels, then normalised: amplitude is a ratio, and a linear
            // bar of a ratio is a bar that only ever moves at the very top.
            let decibels = 20.0 * (peak / WINDOW as f32 * 2.0 + 1e-9).log10();
            let level = ((decibels + 62.0) / 62.0).clamp(0.0, 1.0);

            // Treble carries far less energy than bass and would otherwise
            // never leave the floor. A gentler tilt than before, because the
            // band's own reference below does most of this work now and the
            // two together overshot.
            let tilt = 1.0 + 0.45 * (bar as f32 / BARS as f32);
            *amplitude = (level * tilt).clamp(0.0, 1.0);

            // Measured against what this band has been reaching.
            let rate = if *amplitude > self.loudest[bar] { LOUDER } else { QUIETER };
            self.loudest[bar] += (*amplitude - self.loudest[bar]) * rate;
            self.loudest[bar] = self.loudest[bar].max(LEAST);
            // Leave headroom for transients. Normalising exclusively
            // against a band's recent peak pins steady chords at 100%.
            *amplitude = (*amplitude / (0.32 + 0.68 * self.loudest[bar])).min(1.0);
        }

        // Across, then through time. The ends lean on the one neighbour they
        // have rather than on a nought that is not there, which would pull
        // the first and last bars down for no reason.
        for (bar, level) in self.levels.iter_mut().enumerate() {
            let left = heard[bar.saturating_sub(1)];
            let right = heard[(bar + 1).min(BARS - 1)];
            let target = heard[bar] * (1.0 - NEIGHBOURS) + (left + right) / 2.0 * NEIGHBOURS;
            let rate = if target > *level { ATTACK } else { DECAY };
            *level += (target - *level) * rate;
        }
        self.levels
    }

    /// The envelope of a silent window is known without an FFT. Keep the
    /// adaptive gain in step too, so the next note starts at the same level.
    pub(super) fn release(&mut self) -> [f32; BARS] {
        for (reference, level) in self.loudest.iter_mut().zip(&mut self.levels) {
            *reference = (*reference - *reference * QUIETER).max(LEAST);
            *level -= *level * DECAY;
        }
        self.levels
    }
}

#[cfg(test)]
/// One window of a 1kHz tone at half scale.
pub(super) fn tone() -> Vec<f32> {
    (0..WINDOW)
        .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / RATE).sin() * 0.5)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pure tone should light the band that contains it and leave the rest
    /// alone. This is the whole contract: if the transform or the banding is
    /// wrong, the bars are decorative noise rather than the music.
    #[test]
    fn a_tone_lands_in_one_band() {
        let mut analyser = Analyser::new();
        let tone = tone();

        // Several frames, because the smoothing means one frame only gets
        // part of the way there.
        let mut bars = [0.0; BARS];
        for _ in 0..40 {
            bars = analyser.frame(&tone);
        }

        let loudest = bars
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).expect("levels are never NaN"))
            .map(|(index, _)| index)
            .expect("there is always a loudest band");

        let edges = band_edges();
        let bin = (1000.0 / (RATE / WINDOW as f32)) as usize;
        let expected = (0..BARS)
            .find(|band| edges[*band] <= bin && bin < edges[band + 1])
            .expect("1kHz falls inside the analysed range");

        // Within a band either way: a tone that sits between two bins leaks
        // into both, and the treble tilt can lift the higher neighbour past
        // the band the tone is nominally in. Two bands out would mean the
        // banding itself is wrong.
        assert!(
            loudest.abs_diff(expected) <= 1,
            "1kHz is in band {expected} but lit band {loudest}"
        );

        // And the rest of the spectrum should be nowhere near it, or the
        // transform is smearing energy across every band.
        let far = bars[..expected.saturating_sub(3)].iter().fold(0.0f32, |peak, l| peak.max(*l));
        assert!(far < bars[loudest] * 0.5, "bass bands reached {far} on a 1kHz tone");
    }

    #[test]
    fn a_bar_no_longer_jumps_most_of_the_way_in_one_frame() {
        // The complaint this answers is "too reactive". A bar that arrives
        // in one or two frames is following the analyser's noise as much as
        // the music: every window of a real signal differs from the last
        // whether or not anything audible changed.
        let mut analyser = Analyser::new();
        let loud = tone();
        let reached = |analyser: &mut Analyser, frames: usize| {
            let mut last = [0.0; BARS];
            for _ in 0..frames {
                last = analyser.frame(&loud);
            }
            last.iter().cloned().fold(0.0f32, f32::max)
        };
        let after_one = reached(&mut analyser, 1);
        assert!(after_one < 0.45, "a single frame takes it to {after_one}, which is a jump not a rise");

        // It still gets there, and well within the time a note lasts.
        let mut analyser = Analyser::new();
        let after_fifteen = reached(&mut analyser, 15);
        assert!(after_fifteen > 0.7, "a second of the same tone only reaches {after_fifteen}");
    }

    #[test]
    fn a_quiet_band_still_has_somewhere_to_move() {
        // The complaint this answers is that it looked like mountains. Real
        // music is loud at one end and thin at the other, and white noise is
        // not — a row fed noise comes out even whatever the code does, which
        // is why the first version of this test passed without the fix and
        // proved nothing.
        //
        // So: a heavy low note and a faint high one, which is most music.
        // Without each band being measured against itself, the high band
        // sits on the floor for the whole song.
        let mut analyser = Analyser::new();
        let window: Vec<f32> = (0..WINDOW)
            .map(|at| {
                let time = at as f32 / RATE;
                (time * std::f32::consts::TAU * 110.0).sin() * 0.5
                    + (time * std::f32::consts::TAU * 6000.0).sin() * 0.012
            })
            .collect();
        let mut bars = [0.0; BARS];
        for _ in 0..200 {
            bars = analyser.frame(&window);
        }

        // Check the bins containing the tones. The last four bands now
        // start above 7 kHz and should be quiet in this sample.
        let at = |hz: f32| {
            let bin = (hz * WINDOW as f32 / RATE).round() as usize;
            bars[analyser.edges.partition_point(|edge| *edge <= bin) - 1]
        };
        let (low, high) = (at(110.), at(6000.));
        assert!(bars[BARS - 4..].iter().all(|level| *level < 0.1));
        assert!(low > 0.5, "the loud note only reaches {low}");
        assert!(high > 0.3, "the faint note is left at {high} while the loud one is at {low}");
    }

    #[test]
    fn a_bar_is_pulled_toward_the_ones_beside_it() {
        // One band loud and its neighbours silent is what a picket fence
        // looks like. The neighbours should come up with it and it should
        // come down toward them, or the row rattles instead of moving.
        let mut analyser = Analyser::new();
        let mut spike = vec![0.0f32; WINDOW];
        for (at, sample) in spike.iter_mut().enumerate() {
            *sample = (at as f32 * std::f32::consts::TAU * 1000.0 / RATE).sin() * 0.5;
        }
        let mut bars = [0.0; BARS];
        for _ in 0..40 {
            bars = analyser.frame(&spike);
        }
        let loudest = bars.iter().cloned().fold(0.0f32, f32::max);
        let at = bars.iter().position(|level| *level == loudest).unwrap();
        let beside = [at.saturating_sub(1), (at + 1).min(BARS - 1)]
            .iter()
            .map(|near| bars[*near])
            .fold(0.0f32, f32::max);
        assert!(beside > loudest * 0.15, "the neighbours of a loud band sit at {beside} against {loudest}");
    }

    #[test]
    fn quiet_tail_tracks_zero_input_without_transforming() {
        let mut next = Analyser::new();
        let mut expected = Analyser::new();
        let tone = tone();
        for _ in 0..50 {
            next.frame(&tone);
            expected.frame(&tone);
        }
        for _ in 0..60 {
            assert_eq!(next.release(), expected.frame(&[0.; WINDOW]));
            assert_eq!(next.loudest, expected.loudest);
        }
        assert_eq!(next.frame(&tone), expected.frame(&tone));
    }

    #[test]
    fn silence_is_flat() {
        let mut analyser = Analyser::new();
        let mut bars = [1.0; BARS];
        for _ in 0..60 {
            bars = analyser.frame(&[0.0; WINDOW]);
        }
        assert!(bars.iter().all(|level| *level < 0.01), "silence did not drain");
    }

    #[test]
    fn the_transform_round_trips_a_constant() {
        // A DC signal has all its energy in bin zero and none anywhere else,
        // which catches a bit-reversal or butterfly that is subtly wrong.
        let mut analyser = Analyser::new();
        for (_, left, right) in &mut analyser.window {
            *left = 1.;
            *right = 1.;
        }
        analyser.transform(&[1.; WINDOW]);
        assert_eq!(analyser.real[0], WINDOW as f32);
        assert!(analyser.real[1..].iter().all(|&bin| bin == 0.));
        assert!(analyser.imaginary.iter().all(|&bin| bin == 0.));
    }

    #[test]
    fn a_single_impulse_has_the_expected_phase_in_every_bin() {
        let mut analyser = Analyser::new();
        let mut input = [0.; WINDOW];
        let at = 237;
        input[at] = 1.;
        analyser.transform(&input);
        let gain = 0.5 - 0.5 * (std::f32::consts::TAU * at as f32 / (WINDOW - 1) as f32).cos();
        for bin in 0..WINDOW {
            let phase = -std::f32::consts::TAU * ((at * bin) % WINDOW) as f32 / WINDOW as f32;
            assert!((analyser.real[bin] - gain * phase.cos()).abs() < 1e-5);
            assert!((analyser.imaginary[bin] - gain * phase.sin()).abs() < 1e-5);
        }
    }

    #[test]
    fn bands_rise_and_never_run_backwards() {
        let edges = band_edges();
        assert_eq!(edges[0], 1);
        assert!(edges[BARS] <= WINDOW / 2);
        for pair in edges.windows(2) {
            assert!(pair[1] > pair[0], "band has no bins: {pair:?}");
        }
    }
}
