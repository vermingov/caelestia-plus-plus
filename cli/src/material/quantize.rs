//! Celebi: Wu's box-cutting, then weighted k-means over the result.
//!
//! Reduces a wallpaper to at most 128 colours with a population each, which is
//! what the scorer then picks the scheme's seed from.
//!
//! Ported from the C++ in materialyoucolor (`quantize/wu.cc`, `wsmeans.cc`,
//! `lab.cc`), which is Google's Material Color Utilities. Two details are not
//! optional: the Lab conversion here is the quantizer's own and rounds
//! differently from the rest of the pipeline, and the k-means starts from
//! cluster assignments drawn from glibc's `rand()` seeded with 42688 — so
//! that generator is reproduced rather than replaced.

use std::collections::{BTreeMap, HashMap};

mod wu;

const MAX_COLOURS: usize = 256;
const WHITE_POINT_D65: [f64; 3] = [95.047, 100.0, 108.883];

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Lab {
    l: f64,
    a: f64,
    b: f64,
}

impl Lab {
    /// Squared distance — the k-means never needs the root except to compare
    /// against the move threshold.
    fn delta_e(&self, other: &Lab) -> f64 {
        let (dl, da, db) = (self.l - other.l, self.a - other.a, self.b - other.b);
        dl * dl + da * da + db * db
    }
}

/// Rounds half away from zero, like C's `round`, not like the banker's
/// rounding the rest of the pipeline inherits from Python.
fn delinearized(rgb_component: f64) -> i32 {
    let normalized = rgb_component / 100.0;
    let value = if normalized <= 0.0031308 {
        normalized * 12.92
    } else {
        1.055 * normalized.powf(1.0 / 2.4) - 0.055
    };
    ((value * 255.0).round() as i32).clamp(0, 255)
}

fn argb_from_rgb(red: i32, green: i32, blue: i32) -> u32 {
    0xff00_0000 | ((red as u32 & 0xff) << 16) | ((green as u32 & 0xff) << 8) | (blue as u32 & 0xff)
}

fn lab_from_int(argb: u32) -> Lab {
    // Each distinct colour uses three of the same 256 channel values.
    static LINEAR: std::sync::OnceLock<[f64; 256]> = std::sync::OnceLock::new();
    let linear = LINEAR.get_or_init(|| std::array::from_fn(|i| super::colour::linearized(i as i64)));
    let [_, r, g, b] = argb.to_be_bytes();
    let (red, green, blue) = (linear[r as usize], linear[g as usize], linear[b as usize]);
    let x = 0.41233895 * red + 0.35762064 * green + 0.18051042 * blue;
    let y = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    let z = 0.01932141 * red + 0.11916382 * green + 0.95034478 * blue;

    const E: f64 = 216.0 / 24389.0;
    const KAPPA: f64 = 24389.0 / 27.0;
    let f = |normalized: f64| {
        if normalized > E {
            normalized.powf(1.0 / 3.0)
        } else {
            (KAPPA * normalized + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (
        f(x / WHITE_POINT_D65[0]),
        f(y / WHITE_POINT_D65[1]),
        f(z / WHITE_POINT_D65[2]),
    );
    Lab { l: 116.0 * fy - 16.0, a: 500.0 * (fx - fy), b: 200.0 * (fy - fz) }
}

fn int_from_lab(lab: Lab) -> u32 {
    const E: f64 = 216.0 / 24389.0;
    const KAPPA: f64 = 24389.0 / 27.0;
    const KE: f64 = 8.0;

    let fy = (lab.l + 16.0) / 116.0;
    let fx = lab.a / 500.0 + fy;
    let fz = fy - lab.b / 200.0;
    let fx3 = fx * fx * fx;
    let x_normalized = if fx3 > E { fx3 } else { (116.0 * fx - 16.0) / KAPPA };
    let y_normalized = if lab.l > KE { fy * fy * fy } else { lab.l / KAPPA };
    let fz3 = fz * fz * fz;
    let z_normalized = if fz3 > E { fz3 } else { (116.0 * fz - 16.0) / KAPPA };
    let x = x_normalized * WHITE_POINT_D65[0];
    let y = y_normalized * WHITE_POINT_D65[1];
    let z = z_normalized * WHITE_POINT_D65[2];

    // The plain sRGB matrix, not the higher-precision one the rest of the
    // pipeline uses; this is what the quantizer was written against.
    let r = 3.2406 * x - 1.5372 * y - 0.4986 * z;
    let g = -0.9689 * x + 1.8758 * y + 0.0415 * z;
    let b = 0.0557 * x - 0.2040 * y + 1.0570 * z;
    argb_from_rgb(delinearized(r), delinearized(g), delinearized(b))
}

/// glibc's `rand`: the TYPE_3 additive-feedback generator, degree 31,
/// separation 3. The k-means seeds its starting assignment with it, so the
/// clustering only reproduces if this sequence does.
struct GlibcRand {
    /// The last 31 words of the feedback register, oldest first.
    window: [u32; 31],
    next: usize,
}

impl GlibcRand {
    fn new(seed: u32) -> GlibcRand {
        let mut r = [0u32; 344];
        r[0] = if seed == 0 { 1 } else { seed };
        for i in 1..31 {
            // Schrage's trick for 16807 * x mod 2^31-1 without overflowing.
            let previous = r[i - 1] as i64;
            let word = 16807 * (previous % 127773) - 2836 * (previous / 127773);
            r[i] = (if word < 0 { word + 2147483647 } else { word }) as u32;
        }
        for i in 31..34 {
            r[i] = r[i - 31];
        }
        // glibc runs ten cycles before handing anything out, so the seed stops
        // showing in the first draws.
        for i in 34..344 {
            r[i] = r[i - 31].wrapping_add(r[i - 3]);
        }
        let mut window = [0u32; 31];
        window.copy_from_slice(&r[313..344]);
        GlibcRand { window, next: 0 }
    }

    fn next(&mut self) -> i32 {
        // window[next] holds the word 31 back; the one three back is 28 later.
        let value = self.window[self.next].wrapping_add(self.window[(self.next + 28) % 31]);
        self.window[self.next] = value;
        self.next = (self.next + 1) % 31;
        (value >> 1) as i32
    }
}

const MAX_ITERATIONS: usize = 100;
// The reference truncates the improvement to an integer before comparing
// it with 3, so a move needs at least four units of Lab distance.
const MIN_IMPROVEMENT: f64 = 4.0;

fn next_cluster(point: Lab, current: usize, clusters: &[Lab], distances: &[f64]) -> usize {
    let previous = point.delta_e(&clusters[current]);
    // Even an exact match cannot save four units below this squared distance.
    if previous < MIN_IMPROVEMENT * MIN_IMPROVEMENT {
        return current;
    }

    let mut best = previous;
    let mut next = current;
    for (j, (&between, cluster)) in distances.iter().zip(clusters).enumerate() {
        // A centre at least twice as far from the current centre cannot win.
        if between >= 4.0 * previous {
            continue;
        }
        let distance = point.delta_e(cluster);
        if distance < best {
            best = distance;
            next = j;
        }
    }
    if next != current && previous.sqrt() - best.sqrt() >= MIN_IMPROVEMENT {
        next
    } else {
        current
    }
}

/// Weighted k-means in Lab, started from Wu's palette. Colours only move
/// cluster when the move is big enough to see, which is what stops it
/// oscillating between near-identical centres.
fn quantize_wsmeans(input_pixels: &[u32], starting_clusters: &[u32]) -> BTreeMap<u32, u32> {
    if starting_clusters.is_empty() || input_pixels.is_empty() {
        return BTreeMap::new();
    }

    // Keep points in first-seen order for the seeded cluster assignments.
    // Once indexed, every iteration can read populations without hashing.
    let mut indices = HashMap::new();
    let mut points = Vec::new();
    let mut counts = Vec::new();
    for &pixel in input_pixels {
        let index = indices.entry(pixel).or_insert_with(|| {
            // The input key is u32, so every distinct index fits in u32.
            let index = points.len() as u32;
            points.push(lab_from_int(pixel));
            counts.push(0i32);
            index
        });
        counts[*index as usize] += 1;
    }
    drop(indices);

    let cluster_count = starting_clusters.len().min(points.len());
    let mut clusters: Vec<Lab> = starting_clusters.iter().map(|c| lab_from_int(*c)).collect();

    let mut rng = GlibcRand::new(42688);
    let mut cluster_indices: Vec<usize> =
        (0..points.len()).map(|_| (rng.next() as usize) % cluster_count).collect();

    let mut pixel_count_sums = [0i32; MAX_COLOURS];
    let mut distances = vec![vec![0.0f64; cluster_count]; cluster_count];

    for iteration in 0..MAX_ITERATIONS {
        for i in 0..cluster_count {
            distances[i][i] = 0.0;
            for j in i + 1..cluster_count {
                let distance = clusters[i].delta_e(&clusters[j]);
                distances[j][i] = distance;
                distances[i][j] = distance;
            }
        }

        let mut colour_moved = false;
        for (&point, index) in points.iter().zip(&mut cluster_indices) {
            let next = next_cluster(point, *index, &clusters, &distances[*index]);
            if next != *index {
                colour_moved = true;
                *index = next;
            }
        }

        if !colour_moved && iteration != 0 {
            break;
        }

        let mut sum_l = [0.0f64; MAX_COLOURS];
        let mut sum_a = [0.0f64; MAX_COLOURS];
        let mut sum_b = [0.0f64; MAX_COLOURS];
        for sum in pixel_count_sums.iter_mut().take(cluster_count) {
            *sum = 0;
        }

        for i in 0..points.len() {
            let index = cluster_indices[i];
            let point = points[i];
            let count = counts[i];
            pixel_count_sums[index] += count;
            sum_l[index] += point.l * count as f64;
            sum_a[index] += point.a * count as f64;
            sum_b[index] += point.b * count as f64;
        }

        for i in 0..cluster_count {
            let count = pixel_count_sums[i];
            clusters[i] = if count == 0 {
                Lab::default()
            } else {
                Lab {
                    l: sum_l[i] / count as f64,
                    a: sum_a[i] / count as f64,
                    b: sum_b[i] / count as f64,
                }
            };
        }
    }

    let mut colour_to_count: BTreeMap<u32, u32> = BTreeMap::new();
    for i in 0..cluster_count {
        let count = pixel_count_sums[i];
        if count > 0 {
            let colour = int_from_lab(clusters[i]);
            *colour_to_count.entry(colour).or_default() += count as u32;
        }
    }
    colour_to_count
}

/// The whole thing: an image's pixels to at most `max_colours` with a
/// population each.
pub fn quantize_celebi(pixels: &[u32], max_colours: usize) -> BTreeMap<u32, u32> {
    let seeds = wu::quantize(pixels, max_colours.min(MAX_COLOURS));
    quantize_wsmeans(pixels, &seeds)
}

/// The pixels of a decoded image, in the order the quantizer wants them:
/// row by row, alpha dropped.
pub fn pixels_of(image: &super::jpeg::Image) -> Vec<u32> {
    let mut out = Vec::with_capacity(image.width * image.height);
    for chunk in image.rgb.chunks_exact(3) {
        out.push(((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | chunk[2] as u32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first values glibc's rand() produces for this seed, taken from a C
    /// program on this machine.
    #[test]
    fn the_random_sequence_is_glibcs() {
        let mut rng = GlibcRand::new(42688);
        let expected = [
            1057348992, 762201445, 1956717003, 540228760, 637815880, 1149054967, 495305702,
            2085833226, 2135573059, 97451330, 1503726733, 1090010579,
        ];
        for (i, want) in expected.iter().enumerate() {
            assert_eq!(rng.next(), *want, "draw {i}");
        }
    }

    #[test]
    fn a_move_requires_four_units_of_improvement() {
        let choose = |current, candidate| {
            let clusters = [current, candidate].map(|l| Lab {
                l,
                ..Lab::default()
            });
            let row = clusters.map(|other| clusters[0].delta_e(&other));
            next_cluster(Lab::default(), 0, &clusters, &row)
        };
        assert_eq!(choose(4.0_f64.next_down(), 0.0), 0);
        assert_eq!(choose(4.0, 0.0), 1);
        assert_eq!(choose(4.0_f64.next_up(), 0.0), 1);
        assert_eq!(choose(5.0, 1.125), 0);
        assert_eq!(choose(5.0, 1.0), 1);
    }

    #[test]
    fn a_single_colour_quantises_to_itself() {
        let pixels = vec![0x0042_85f4u32; 500];
        let result = quantize_celebi(&pixels, 128);
        assert_eq!(result.len(), 1);
        let (colour, count) = result.iter().next().unwrap();
        assert_eq!(*colour & 0x00ff_ffff, 0x0042_85f4);
        assert_eq!(*count, 500);
    }

    #[test]
    fn interleaved_pixels_keep_their_populations() {
        let (red, blue) = (0xffff0000, 0xff0000ff);
        let result = quantize_celebi(&[red, blue, red, blue, red], 2);
        assert_eq!(result, BTreeMap::from([(red, 3), (blue, 2)]));
    }

    #[test]
    fn lab_round_trips_through_the_quantisers_own_conversion() {
        for argb in [0xff00_0000u32, 0xffff_ffff, 0xff42_85f4, 0xfff4_b400, 0xff0f_9d58] {
            let back = int_from_lab(lab_from_int(argb));
            let channel = |c: u32, shift: u32| ((c >> shift) & 0xff) as i32;
            for shift in [16, 8, 0] {
                let delta = (channel(argb, shift) - channel(back, shift)).abs();
                assert!(delta <= 1, "{argb:08x} came back as {back:08x}");
            }
        }
    }

    /// The whole pipeline against the C++ it replaces: decode each image in
    /// the corpus and quantise it, colour for colour and count for count.
    #[test]
    fn images_quantise_exactly_as_the_library_does() {
        use redcommon::json::Json;

        let vectors = redcommon::json::parse(include_str!("../../tests/quantize-vectors.json"))
            .expect("reference vectors are readable");
        let Some(Json::Arr(images)) = vectors.get("images") else { panic!("no images") };

        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/jpeg");
        let mut checked = 0usize;
        for image in images {
            let name = image.str_field("name").expect("image name");
            let bytes = std::fs::read(format!("{dir}/{name}")).expect("test image is readable");
            let decoded = super::super::jpeg::decode(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            let ours = quantize_celebi(&pixels_of(&decoded), 128);

            let Some(Json::Arr(expected)) = image.get("colours") else { panic!("no colours") };
            assert_eq!(ours.len(), expected.len(), "{name}: colour count");
            for (pair, (colour, count)) in expected.iter().zip(&ours) {
                let Json::Arr(pair) = pair else { panic!("pairs") };
                let (Some(their_colour), Some(their_count)) =
                    (pair[0].as_u64(), pair[1].as_u64())
                else {
                    panic!("pairs are numbers")
                };
                assert_eq!(*colour as u64, their_colour, "{name}: colour");
                assert_eq!(*count as u64, their_count, "{name}: count of {colour:08x}");
                checked += 1;
            }
        }
        assert!(checked > 4_000, "only {checked} colours checked");
    }
}
