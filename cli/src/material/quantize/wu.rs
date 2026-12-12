//! Build the starting palette by splitting the RGB histogram into boxes.

use super::{argb_from_rgb, MAX_COLOURS};

const INDEX_BITS: usize = 5;
const INDEX_COUNT: usize = (1 << INDEX_BITS) + 1;
const TOTAL_SIZE: usize = INDEX_COUNT * INDEX_COUNT * INDEX_COUNT;

#[derive(Clone, Copy, Default)]
struct Box3 {
    r0: usize,
    r1: usize,
    g0: usize,
    g1: usize,
    b0: usize,
    b1: usize,
    vol: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Red,
    Green,
    Blue,
}

fn index_of(r: usize, g: usize, b: usize) -> usize {
    (r << (INDEX_BITS * 2)) + (r << (INDEX_BITS + 1)) + (g << INDEX_BITS) + r + g + b
}

struct Moments {
    weights: Vec<i64>,
    r: Vec<i64>,
    g: Vec<i64>,
    b: Vec<i64>,
    squared: Vec<f64>,
}

impl Moments {
    /// A 32-cube histogram of the image, then turned into 3D prefix sums so
    /// any box's totals are eight lookups rather than a scan.
    fn build(pixels: &[u32]) -> Moments {
        let mut m = Moments {
            weights: vec![0; TOTAL_SIZE],
            r: vec![0; TOTAL_SIZE],
            g: vec![0; TOTAL_SIZE],
            b: vec![0; TOTAL_SIZE],
            squared: vec![0.0; TOTAL_SIZE],
        };

        for pixel in pixels {
            let red = ((pixel & 0x00ff_0000) >> 16) as i64;
            let green = ((pixel & 0x0000_ff00) >> 8) as i64;
            let blue = (pixel & 0x0000_00ff) as i64;
            let bits_to_remove = 8 - INDEX_BITS;
            let index = index_of(
                (red as usize >> bits_to_remove) + 1,
                (green as usize >> bits_to_remove) + 1,
                (blue as usize >> bits_to_remove) + 1,
            );
            m.weights[index] += 1;
            m.r[index] += red;
            m.g[index] += green;
            m.b[index] += blue;
            m.squared[index] += (red * red + green * green + blue * blue) as f64;
        }

        for r in 1..INDEX_COUNT {
            let mut area = [0i64; INDEX_COUNT];
            let mut area_r = [0i64; INDEX_COUNT];
            let mut area_g = [0i64; INDEX_COUNT];
            let mut area_b = [0i64; INDEX_COUNT];
            let mut area_2 = [0f64; INDEX_COUNT];
            for g in 1..INDEX_COUNT {
                let (mut line, mut line_r, mut line_g, mut line_b) = (0i64, 0i64, 0i64, 0i64);
                let mut line_2 = 0f64;
                for b in 1..INDEX_COUNT {
                    let index = index_of(r, g, b);
                    line += m.weights[index];
                    line_r += m.r[index];
                    line_g += m.g[index];
                    line_b += m.b[index];
                    line_2 += m.squared[index];

                    area[b] += line;
                    area_r[b] += line_r;
                    area_g[b] += line_g;
                    area_b[b] += line_b;
                    area_2[b] += line_2;

                    let previous = index_of(r - 1, g, b);
                    m.weights[index] = m.weights[previous] + area[b];
                    m.r[index] = m.r[previous] + area_r[b];
                    m.g[index] = m.g[previous] + area_g[b];
                    m.b[index] = m.b[previous] + area_b[b];
                    m.squared[index] = m.squared[previous] + area_2[b];
                }
            }
        }
        m
    }
}

fn top(cube: &Box3, direction: Direction, position: usize, moment: &[i64]) -> i64 {
    match direction {
        Direction::Red => {
            moment[index_of(position, cube.g1, cube.b1)] - moment[index_of(position, cube.g1, cube.b0)]
                - moment[index_of(position, cube.g0, cube.b1)]
                + moment[index_of(position, cube.g0, cube.b0)]
        }
        Direction::Green => {
            moment[index_of(cube.r1, position, cube.b1)] - moment[index_of(cube.r1, position, cube.b0)]
                - moment[index_of(cube.r0, position, cube.b1)]
                + moment[index_of(cube.r0, position, cube.b0)]
        }
        Direction::Blue => {
            moment[index_of(cube.r1, cube.g1, position)] - moment[index_of(cube.r1, cube.g0, position)]
                - moment[index_of(cube.r0, cube.g1, position)]
                + moment[index_of(cube.r0, cube.g0, position)]
        }
    }
}

fn bottom(cube: &Box3, direction: Direction, moment: &[i64]) -> i64 {
    match direction {
        Direction::Red => {
            -moment[index_of(cube.r0, cube.g1, cube.b1)] + moment[index_of(cube.r0, cube.g1, cube.b0)]
                + moment[index_of(cube.r0, cube.g0, cube.b1)]
                - moment[index_of(cube.r0, cube.g0, cube.b0)]
        }
        Direction::Green => {
            -moment[index_of(cube.r1, cube.g0, cube.b1)] + moment[index_of(cube.r1, cube.g0, cube.b0)]
                + moment[index_of(cube.r0, cube.g0, cube.b1)]
                - moment[index_of(cube.r0, cube.g0, cube.b0)]
        }
        Direction::Blue => {
            -moment[index_of(cube.r1, cube.g1, cube.b0)] + moment[index_of(cube.r1, cube.g0, cube.b0)]
                + moment[index_of(cube.r0, cube.g1, cube.b0)]
                - moment[index_of(cube.r0, cube.g0, cube.b0)]
        }
    }
}

fn volume(cube: &Box3, moment: &[i64]) -> i64 {
    moment[index_of(cube.r1, cube.g1, cube.b1)] - moment[index_of(cube.r1, cube.g1, cube.b0)]
        - moment[index_of(cube.r1, cube.g0, cube.b1)]
        + moment[index_of(cube.r1, cube.g0, cube.b0)]
        - moment[index_of(cube.r0, cube.g1, cube.b1)]
        + moment[index_of(cube.r0, cube.g1, cube.b0)]
        + moment[index_of(cube.r0, cube.g0, cube.b1)]
        - moment[index_of(cube.r0, cube.g0, cube.b0)]
}

fn variance(cube: &Box3, m: &Moments) -> f64 {
    let dr = volume(cube, &m.r) as f64;
    let dg = volume(cube, &m.g) as f64;
    let db = volume(cube, &m.b) as f64;
    let s = &m.squared;
    let xx = s[index_of(cube.r1, cube.g1, cube.b1)] - s[index_of(cube.r1, cube.g1, cube.b0)]
        - s[index_of(cube.r1, cube.g0, cube.b1)]
        + s[index_of(cube.r1, cube.g0, cube.b0)]
        - s[index_of(cube.r0, cube.g1, cube.b1)]
        + s[index_of(cube.r0, cube.g1, cube.b0)]
        + s[index_of(cube.r0, cube.g0, cube.b1)]
        - s[index_of(cube.r0, cube.g0, cube.b0)];
    let hypotenuse = dr * dr + dg * dg + db * db;
    xx - hypotenuse / volume(cube, &m.weights) as f64
}

/// The cut position along one axis that splits the box into the two halves
/// with the most separated means.
#[allow(clippy::too_many_arguments)]
fn maximize(
    cube: &Box3,
    direction: Direction,
    first: usize,
    last: usize,
    cut: &mut i64,
    whole_w: i64,
    whole_r: i64,
    whole_g: i64,
    whole_b: i64,
    m: &Moments,
) -> f64 {
    let bottom_r = bottom(cube, direction, &m.r);
    let bottom_g = bottom(cube, direction, &m.g);
    let bottom_b = bottom(cube, direction, &m.b);
    let bottom_w = bottom(cube, direction, &m.weights);

    let mut max = 0.0f64;
    *cut = -1;

    for i in first..last {
        let mut half_r = bottom_r + top(cube, direction, i, &m.r);
        let mut half_g = bottom_g + top(cube, direction, i, &m.g);
        let mut half_b = bottom_b + top(cube, direction, i, &m.b);
        let mut half_w = bottom_w + top(cube, direction, i, &m.weights);
        if half_w == 0 {
            continue;
        }
        let mut temp = (half_r as f64 * half_r as f64
            + half_g as f64 * half_g as f64
            + half_b as f64 * half_b as f64)
            / half_w as f64;

        half_r = whole_r - half_r;
        half_g = whole_g - half_g;
        half_b = whole_b - half_b;
        half_w = whole_w - half_w;
        if half_w == 0 {
            continue;
        }
        temp += (half_r as f64 * half_r as f64
            + half_g as f64 * half_g as f64
            + half_b as f64 * half_b as f64)
            / half_w as f64;

        if temp > max {
            max = temp;
            *cut = i as i64;
        }
    }
    max
}

fn cut(box1: &mut Box3, box2: &mut Box3, m: &Moments) -> bool {
    let whole_r = volume(box1, &m.r);
    let whole_g = volume(box1, &m.g);
    let whole_b = volume(box1, &m.b);
    let whole_w = volume(box1, &m.weights);

    let (mut cut_r, mut cut_g, mut cut_b) = (0i64, 0i64, 0i64);
    let max_r = maximize(box1, Direction::Red, box1.r0 + 1, box1.r1, &mut cut_r, whole_w, whole_r, whole_g, whole_b, m);
    let max_g = maximize(box1, Direction::Green, box1.g0 + 1, box1.g1, &mut cut_g, whole_w, whole_r, whole_g, whole_b, m);
    let max_b = maximize(box1, Direction::Blue, box1.b0 + 1, box1.b1, &mut cut_b, whole_w, whole_r, whole_g, whole_b, m);

    let direction = if max_r >= max_g && max_r >= max_b {
        if cut_r < 0 {
            return false;
        }
        Direction::Red
    } else if max_g >= max_r && max_g >= max_b {
        Direction::Green
    } else {
        Direction::Blue
    };

    box2.r1 = box1.r1;
    box2.g1 = box1.g1;
    box2.b1 = box1.b1;

    match direction {
        Direction::Red => {
            box1.r1 = cut_r as usize;
            box2.r0 = cut_r as usize;
            box2.g0 = box1.g0;
            box2.b0 = box1.b0;
        }
        Direction::Green => {
            box2.r0 = box1.r0;
            box1.g1 = cut_g as usize;
            box2.g0 = cut_g as usize;
            box2.b0 = box1.b0;
        }
        Direction::Blue => {
            box2.r0 = box1.r0;
            box2.g0 = box1.g0;
            box1.b1 = cut_b as usize;
            box2.b0 = cut_b as usize;
        }
    }

    box1.vol = ((box1.r1 - box1.r0) * (box1.g1 - box1.g0) * (box1.b1 - box1.b0)) as i64;
    box2.vol = ((box2.r1 - box2.r0) * (box2.g1 - box2.g0) * (box2.b1 - box2.b0)) as i64;
    true
}

/// Wu's algorithm: repeatedly split whichever box holds the most variance,
/// then take each box's average colour.
pub(super) fn quantize(pixels: &[u32], max_colours: usize) -> Vec<u32> {
    if max_colours == 0 || max_colours > MAX_COLOURS || pixels.is_empty() {
        return Vec::new();
    }

    let m = Moments::build(pixels);
    let mut cubes = vec![Box3::default(); MAX_COLOURS];
    cubes[0].r1 = INDEX_COUNT - 1;
    cubes[0].g1 = INDEX_COUNT - 1;
    cubes[0].b1 = INDEX_COUNT - 1;

    let mut volume_variance = vec![0.0f64; MAX_COLOURS];
    let mut max_colours = max_colours;
    let mut next = 0usize;
    let mut i = 1usize;
    while i < max_colours {
        let (left, right) = cubes.split_at_mut(i.max(next + 1));
        let (a, b) = if next < i {
            (&mut left[next], &mut right[0])
        } else {
            unreachable!("the box being split always comes before the new one")
        };
        if cut(a, b, &m) {
            volume_variance[next] = if cubes[next].vol > 1 { variance(&cubes[next], &m) } else { 0.0 };
            volume_variance[i] = if cubes[i].vol > 1 { variance(&cubes[i], &m) } else { 0.0 };
        } else {
            volume_variance[next] = 0.0;
            i -= 1;
        }

        next = 0;
        let mut temp = volume_variance[0];
        for j in 1..=i {
            if volume_variance[j] > temp {
                temp = volume_variance[j];
                next = j;
            }
        }
        if temp <= 0.0 {
            max_colours = i + 1;
            break;
        }
        i += 1;
    }

    let mut out = Vec::new();
    for cube in cubes.iter().take(max_colours) {
        let weight = volume(cube, &m.weights);
        if weight > 0 {
            let red = (volume(cube, &m.r) / weight) as i32;
            let green = (volume(cube, &m.g) / weight) as i32;
            let blue = (volume(cube, &m.b) / weight) as i32;
            out.push(argb_from_rgb(red, green, blue));
        }
    }
    out
}
