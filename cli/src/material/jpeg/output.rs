//! Chroma upsampling and conversion of component planes to RGB scanlines.

use super::{clamp_byte, Decoder, Image};

/// How a chroma plane is stretched back up to the luma grid. JPEG's filters
/// are a weighted average of the two nearest samples, not a plain stretch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resample {
    None,
    V2,
    H2,
    Hv2,
    Generic,
}

fn div4(x: i32) -> u8 {
    (x >> 2) as u8
}

fn div16(x: i32) -> u8 {
    (x >> 4) as u8
}

fn resample_row(kind: Resample, out: &mut [u8], near: &[u8], far: &[u8], w: usize, hs: usize) -> bool {
    match kind {
        Resample::None => return false,
        Resample::V2 => {
            for i in 0..w {
                out[i] = div4(3 * near[i] as i32 + far[i] as i32 + 2);
            }
        }
        Resample::H2 => {
            if w == 1 {
                out[0] = near[0];
                out[1] = near[0];
            } else {
                out[0] = near[0];
                out[1] = div4(near[0] as i32 * 3 + near[1] as i32 + 2);
                for i in 1..w - 1 {
                    let n = 3 * near[i] as i32 + 2;
                    out[i * 2] = div4(n + near[i - 1] as i32);
                    out[i * 2 + 1] = div4(n + near[i + 1] as i32);
                }
                out[(w - 1) * 2] = div4(near[w - 2] as i32 * 3 + near[w - 1] as i32 + 2);
                out[(w - 1) * 2 + 1] = near[w - 1];
            }
        }
        Resample::Hv2 => {
            if w == 1 {
                let v = div4(3 * near[0] as i32 + far[0] as i32 + 2);
                out[0] = v;
                out[1] = v;
            } else {
                let mut t1 = 3 * near[0] as i32 + far[0] as i32;
                out[0] = div4(t1 + 2);
                for i in 1..w {
                    let t0 = t1;
                    t1 = 3 * near[i] as i32 + far[i] as i32;
                    out[i * 2 - 1] = div16(3 * t0 + t1 + 8);
                    out[i * 2] = div16(3 * t1 + t0 + 8);
                }
                out[w * 2 - 1] = div4(t1 + 2);
            }
        }
        Resample::Generic => {
            for i in 0..w {
                for j in 0..hs {
                    out[i * hs + j] = near[i];
                }
            }
        }
    }
    true
}

/// stb rounds at a 4096 scale and only then shifts up to 1<<20 — not the same
/// value as rounding at 1<<20 directly, and the difference is visible.
fn float2fixed(x: f32) -> i32 {
    (((x * 4096.0 + 0.5) as i32) << 8) as i32
}

fn ycbcr_to_rgb_row(out: &mut [u8], y: &[u8], pcb: &[u8], pcr: &[u8], count: usize) {
    for i in 0..count {
        let y_fixed = ((y[i] as i32) << 20) + (1 << 19); // rounding
        let cr = pcr[i] as i32 - 128;
        let cb = pcb[i] as i32 - 128;
        let r = y_fixed + cr * float2fixed(1.40200);
        // The low sixteen bits of the cb term are masked off, which is stb's,
        // and is part of what the SSE2 kernel reproduces.
        let g = y_fixed + (cr * -float2fixed(0.71414)) + ((cb * -float2fixed(0.34414)) & -65536);
        let b = y_fixed + cb * float2fixed(1.77200);
        out[i * 3] = clamp_byte(r >> 20);
        out[i * 3 + 1] = clamp_byte(g >> 20);
        out[i * 3 + 2] = clamp_byte(b >> 20);
    }
}

/// Multiply two 0..255 values as if they were 0..1, rounded — for CMYK.
fn blinn_8x8(x: u8, y: u8) -> u8 {
    let t = x as u32 * y as u32 + 128;
    ((t + (t >> 8)) >> 8) as u8
}

struct ResampleState {
    hs: usize,
    vs: usize,
    ystep: usize,
    w_lores: usize,
    ypos: usize,
    line0: usize,
    line1: usize,
}

pub(super) fn rgb(d: &Decoder<'_>) -> Image {
    let n = 3usize;
    let is_rgb = d.img_n == 3 && (d.rgb_components == 3 || (d.app14_colour_transform == 0 && !d.jfif));
    let decode_n = d.img_n;

    let mut kinds = Vec::with_capacity(decode_n);
    let mut linebufs: Vec<Vec<u8>> = Vec::with_capacity(decode_n);
    let mut state = Vec::with_capacity(decode_n);
    for k in 0..decode_n {
        let hs = d.h_max / d.comp[k].h;
        let vs = d.v_max / d.comp[k].v;
        kinds.push(match (hs, vs) {
            (1, 1) => Resample::None,
            (1, 2) => Resample::V2,
            (2, 1) => Resample::H2,
            (2, 2) => Resample::Hv2,
            _ => Resample::Generic,
        });
        // Room to upsample off the edge by up to four.
        linebufs.push(if kinds[k] == Resample::None { Vec::new() } else { vec![0u8; d.img_x + 3] });
        state.push(ResampleState { hs, vs, ystep: vs >> 1, w_lores: (d.img_x + hs - 1) / hs, ypos: 0, line0: 0, line1: 0 });
    }

    let mut output = vec![0u8; n * d.img_x * d.img_y];

    for j in 0..d.img_y {
        // The frame header accepts one, three or four components. Borrow each
        // row until conversion, before the next row reuses the line buffers.
        let mut rows: [&[u8]; 4] = [&[]; 4];
        for (k, linebuf) in linebufs.iter_mut().enumerate() {
            let r = &mut state[k];
            let y_bot = r.ystep >= (r.vs >> 1);
            let (near, far) = if y_bot { (r.line1, r.line0) } else { (r.line0, r.line1) };
            let w2 = d.comp[k].w2;
            let near = &d.comp[k].data[near..near + w2];
            let far = &d.comp[k].data[far..far + w2];
            let used = resample_row(kinds[k], linebuf, near, far, r.w_lores, r.hs);
            rows[k] = if used { linebuf } else { near };

            r.ystep += 1;
            if r.ystep >= r.vs {
                r.ystep = 0;
                r.line0 = r.line1;
                r.ypos += 1;
                if r.ypos < d.comp[k].y {
                    r.line1 += w2;
                }
            }
        }

        let out = &mut output[n * d.img_x * j..n * d.img_x * (j + 1)];
        match d.img_n {
            3 if is_rgb => {
                for i in 0..d.img_x {
                    out[i * 3] = rows[0][i];
                    out[i * 3 + 1] = rows[1][i];
                    out[i * 3 + 2] = rows[2][i];
                }
            }
            3 => ycbcr_to_rgb_row(out, rows[0], rows[1], rows[2], d.img_x),
            4 if d.app14_colour_transform == 0 => {
                for i in 0..d.img_x {
                    let m = rows[3][i];
                    out[i * 3] = blinn_8x8(rows[0][i], m);
                    out[i * 3 + 1] = blinn_8x8(rows[1][i], m);
                    out[i * 3 + 2] = blinn_8x8(rows[2][i], m);
                }
            }
            4 if d.app14_colour_transform == 2 => {
                ycbcr_to_rgb_row(out, rows[0], rows[1], rows[2], d.img_x);
                for i in 0..d.img_x {
                    let m = rows[3][i];
                    for c in 0..3 {
                        out[i * 3 + c] = blinn_8x8(255 - out[i * 3 + c], m);
                    }
                }
            }
            4 => ycbcr_to_rgb_row(out, rows[0], rows[1], rows[2], d.img_x),
            _ => {
                for i in 0..d.img_x {
                    let v = rows[0][i];
                    out[i * 3] = v;
                    out[i * 3 + 1] = v;
                    out[i * 3 + 2] = v;
                }
            }
        }
    }

    Image { width: d.img_x, height: d.img_y, rgb: output }
}
