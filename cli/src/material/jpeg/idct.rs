//! Integer inverse discrete cosine transform for one 8×8 block.

use super::clamp_byte;

/// One row or column of the integer IDCT, from jidctint's DCT_ISLOW.
#[allow(clippy::too_many_arguments)]
fn idct_1d(s0: i32, s1: i32, s2: i32, s3: i32, s4: i32, s5: i32, s6: i32, s7: i32) -> [i32; 8] {
    // The constants are the DCT basis scaled by 1<<12.
    const fn f2f(x: f64) -> i32 {
        (x * 4096.0 + 0.5) as i32
    }
    const fn fsh(x: i32) -> i32 {
        x * 4096
    }

    let p2 = s2;
    let p3 = s6;
    let p1 = (p2 + p3).wrapping_mul(f2f(0.5411961));
    let t2 = p1.wrapping_add(p3.wrapping_mul(f2f(-1.847759065)));
    let t3 = p1.wrapping_add(p2.wrapping_mul(f2f(0.765366865)));
    let p2 = s0;
    let p3 = s4;
    let t0 = fsh(p2.wrapping_add(p3));
    let t1 = fsh(p2.wrapping_sub(p3));
    let x0 = t0.wrapping_add(t3);
    let x3 = t0.wrapping_sub(t3);
    let x1 = t1.wrapping_add(t2);
    let x2 = t1.wrapping_sub(t2);

    let mut t0 = s7;
    let mut t1 = s5;
    let mut t2 = s3;
    let mut t3 = s1;
    let p3 = t0.wrapping_add(t2);
    let p4 = t1.wrapping_add(t3);
    let p1 = t0.wrapping_add(t3);
    let p2 = t1.wrapping_add(t2);
    let p5 = (p3.wrapping_add(p4)).wrapping_mul(f2f(1.175875602));
    t0 = t0.wrapping_mul(f2f(0.298631336));
    t1 = t1.wrapping_mul(f2f(2.053119869));
    t2 = t2.wrapping_mul(f2f(3.072711026));
    t3 = t3.wrapping_mul(f2f(1.501321110));
    let p1 = p5.wrapping_add(p1.wrapping_mul(f2f(-0.899976223)));
    let p2 = p5.wrapping_add(p2.wrapping_mul(f2f(-2.562915447)));
    let p3 = p3.wrapping_mul(f2f(-1.961570560));
    let p4 = p4.wrapping_mul(f2f(-0.390180644));
    t3 = t3.wrapping_add(p1.wrapping_add(p4));
    t2 = t2.wrapping_add(p2.wrapping_add(p3));
    t1 = t1.wrapping_add(p2.wrapping_add(p4));
    t0 = t0.wrapping_add(p1.wrapping_add(p3));

    [x0, x1, x2, x3, t0, t1, t2, t3]
}

pub(super) fn idct_block(out: &mut [u8], offset: usize, stride: usize, data: &[i16; 64]) {
    // A DC-only block is constant. The same scaled bias reduces to 4
    // before dividing the coefficient by eight.
    if data[1..] == [0; 63] {
        let v = clamp_byte(((data[0] as i32 + 4) >> 3) + 128);
        for i in 0..8 {
            let at = offset + i * stride;
            out[at..at + 8].fill(v);
        }
        return;
    }
    let mut val = [0i32; 64];

    for i in 0..8 {
        let d = |k: usize| data[i + k * 8] as i32;
        if (1..8).all(|k| d(k) == 0) {
            // A column with only a DC term is flat; skip the transform.
            let dcterm = d(0) * 4;
            for k in 0..8 {
                val[i + k * 8] = dcterm;
            }
        } else {
            let [x0, x1, x2, x3, t0, t1, t2, t3] =
                idct_1d(d(0), d(1), d(2), d(3), d(4), d(5), d(6), d(7));
            // Undo the 1<<12 scaling but keep two extra bits of precision.
            let (x0, x1, x2, x3) = (x0 + 512, x1 + 512, x2 + 512, x3 + 512);
            val[i] = (x0 + t3) >> 10;
            val[i + 56] = (x0 - t3) >> 10;
            val[i + 8] = (x1 + t2) >> 10;
            val[i + 48] = (x1 - t2) >> 10;
            val[i + 16] = (x2 + t1) >> 10;
            val[i + 40] = (x2 - t1) >> 10;
            val[i + 24] = (x3 + t0) >> 10;
            val[i + 32] = (x3 - t0) >> 10;
        }
    }

    for i in 0..8 {
        let v = &val[i * 8..i * 8 + 8];
        let [x0, x1, x2, x3, t0, t1, t2, t3] =
            idct_1d(v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]);
        // 1<<12 from the constants, 1<<2 from the first pass and 1<<3 from the
        // two sqrt(8) scalings: 1<<17 to remove, rounded, plus the 128 that
        // turns -128..127 into 0..255.
        let bias = 65536 + (128 << 17);
        let (x0, x1, x2, x3) = (x0 + bias, x1 + bias, x2 + bias, x3 + bias);
        let o = offset + i * stride;
        out[o] = clamp_byte((x0 + t3) >> 17);
        out[o + 7] = clamp_byte((x0 - t3) >> 17);
        out[o + 1] = clamp_byte((x1 + t2) >> 17);
        out[o + 6] = clamp_byte((x1 - t2) >> 17);
        out[o + 2] = clamp_byte((x2 + t1) >> 17);
        out[o + 5] = clamp_byte((x2 - t1) >> 17);
        out[o + 3] = clamp_byte((x3 + t0) >> 17);
        out[o + 4] = clamp_byte((x3 - t0) >> 17);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn flat_blocks_round_signed_dc_and_leave_row_padding_alone() {
        for (dc, pixel) in [
            (i16::MIN, 0), (-1020, 1), (-5, 127), (-4, 128),
            (3, 128), (4, 129), (1011, 254), (i16::MAX, 255),
        ] {
            let mut data = [0; 64];
            data[0] = dc;
            let mut out = [73; 80];
            super::idct_block(&mut out, 1, 10, &data);
            for row in out.chunks_exact(10) {
                assert_eq!(&row[1..9], &[pixel; 8], "DC {dc}");
                assert_eq!((row[0], row[9]), (73, 73));
            }
        }
    }
}
