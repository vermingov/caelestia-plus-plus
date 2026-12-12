//! Huffman tables and coefficient decoding for baseline and progressive scans.

use super::{idct::idct_block, is_restart, Decoder, DEZIGZAG, FAST_BITS, MARKER_NONE};

const BMASK: [u32; 17] = [
    0, 1, 3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535,
];
const JBIAS: [i32; 16] = [
    0, -1, -3, -7, -15, -31, -63, -127, -255, -511, -1023, -2047, -4095, -8191, -16383, -32767,
];

#[derive(Clone)]
pub(super) struct Huffman {
    fast: [u8; 1 << FAST_BITS],
    code: [u16; 256],
    values: [u8; 256],
    size: [u8; 257],
    maxcode: [u32; 18],
    delta: [i32; 17],
}

impl Default for Huffman {
    fn default() -> Huffman {
        Huffman {
            fast: [255; 1 << FAST_BITS],
            code: [0; 256],
            values: [0; 256],
            size: [0; 257],
            maxcode: [0; 18],
            delta: [0; 17],
        }
    }
}

impl Huffman {
    fn build(&mut self, counts: &[i32; 16]) -> Result<(), String> {
        let mut k = 0usize;
        for (i, count) in counts.iter().enumerate() {
            for _ in 0..*count {
                if k >= 257 {
                    return Err("bad size list".into());
                }
                self.size[k] = (i + 1) as u8;
                k += 1;
            }
        }
        self.size[k] = 0;

        let mut code: u32 = 0;
        let mut k = 0usize;
        for j in 1..=16usize {
            self.delta[j] = k as i32 - code as i32;
            if self.size[k] == j as u8 {
                while self.size[k] == j as u8 {
                    self.code[k] = code as u16;
                    code += 1;
                    k += 1;
                }
                if code - 1 >= 1 << j {
                    return Err("bad code lengths".into());
                }
            }
            self.maxcode[j] = code << (16 - j);
            code <<= 1;
        }
        self.maxcode[17] = 0xffff_ffff;

        self.fast = [255; 1 << FAST_BITS];
        for i in 0..k {
            let s = self.size[i] as usize;
            if s <= FAST_BITS {
                let c = (self.code[i] as usize) << (FAST_BITS - s);
                for j in 0..(1 << (FAST_BITS - s)) {
                    self.fast[c + j] = i as u8;
                }
            }
        }
        Ok(())
    }

    /// Decodes magnitude and value together for short AC codes, so the common
    /// case never touches the slow path.
    fn build_fast_ac(&self, fast_ac: &mut [i16; 1 << FAST_BITS]) {
        for i in 0..(1 << FAST_BITS) {
            let fast = self.fast[i];
            fast_ac[i] = 0;
            if fast < 255 {
                let rs = self.values[fast as usize] as i32;
                let run = (rs >> 4) & 15;
                let magbits = rs & 15;
                let len = self.size[fast as usize] as i32;

                if magbits != 0 && len + magbits <= FAST_BITS as i32 {
                    let mut k = ((i << len) & ((1 << FAST_BITS) - 1)) >> (FAST_BITS - magbits as usize);
                    let m = 1usize << (magbits - 1);
                    let k = if k < m {
                        k = k.wrapping_add((!0usize << magbits).wrapping_add(1));
                        k as isize
                    } else {
                        k as isize
                    };
                    if (-128..=127).contains(&k) {
                        fast_ac[i] = ((k as i32 * 256) + (run * 16) + (len + magbits)) as i16;
                    }
                }
            }
        }
    }
}

impl Decoder<'_> {
    pub(super) fn read_huffman_tables(&mut self) -> Result<bool, String> {
        let mut l = self.get16be() as i32 - 2;
        while l > 0 {
            let q = self.get8();
            let tc = q >> 4;
            let th = (q & 15) as usize;
            if tc > 1 || th > 3 {
                return Err("bad DHT header".into());
            }
            let mut sizes = [0i32; 16];
            let mut n = 0usize;
            for size in &mut sizes {
                *size = self.get8() as i32;
                n += *size as usize;
            }
            if n > 256 {
                return Err("bad DHT header".into());
            }
            l -= 17;
            if tc == 0 {
                self.huff_dc[th].build(&sizes)?;
                for i in 0..n {
                    self.huff_dc[th].values[i] = self.get8();
                }
            } else {
                self.huff_ac[th].build(&sizes)?;
                for i in 0..n {
                    self.huff_ac[th].values[i] = self.get8();
                }
                let mut fast_ac = [0i16; 1 << FAST_BITS];
                self.huff_ac[th].build_fast_ac(&mut fast_ac);
                self.fast_ac[th] = fast_ac;
            }
            l -= n as i32;
        }
        Ok(l == 0)
    }

    fn grow_buffer(&mut self) {
        loop {
            let b = if self.nomore { 0u32 } else { self.get8() as u32 };
            if b == 0xff {
                let mut c = self.get8();
                while c == 0xff {
                    c = self.get8();
                }
                if c != 0 {
                    self.marker = c;
                    self.nomore = true;
                    return;
                }
                // A stuffed zero: the 0xff is a literal data byte, so it goes
                // into the bit buffer unchanged.
            }
            self.code_buffer |= b << (24 - self.code_bits);
            self.code_bits += 8;
            if self.code_bits > 24 {
                return;
            }
        }
    }

    fn huff_decode(&mut self, dc: bool, which: usize) -> i32 {
        if self.code_bits < 16 {
            self.grow_buffer();
        }
        let h = if dc { &self.huff_dc[which] } else { &self.huff_ac[which] };

        let c = ((self.code_buffer >> (32 - FAST_BITS)) & ((1 << FAST_BITS) - 1)) as usize;
        let k = h.fast[c];
        if k < 255 {
            let s = h.size[k as usize] as i32;
            if s > self.code_bits {
                return -1;
            }
            let value = h.values[k as usize] as i32;
            self.code_buffer <<= s;
            self.code_bits -= s;
            return value;
        }

        // Longer than the fast table covers: find the code length by comparing
        // against the pre-shifted maxcode table.
        let temp = self.code_buffer >> 16;
        let mut k = FAST_BITS + 1;
        while k < 18 && temp >= h.maxcode[k] {
            k += 1;
        }
        if k == 17 || k == 18 {
            self.code_bits -= 16;
            return -1;
        }
        if k as i32 > self.code_bits {
            return -1;
        }
        let c = (((self.code_buffer >> (32 - k)) & BMASK[k]) as i32) + h.delta[k];
        if !(0..256).contains(&c) {
            return -1;
        }
        let value = h.values[c as usize] as i32;
        self.code_bits -= k as i32;
        self.code_buffer <<= k;
        value
    }

    /// JPEG's combined receive-and-extend: read n bits, then sign-extend.
    fn extend_receive(&mut self, n: i32) -> i32 {
        if self.code_bits < n {
            self.grow_buffer();
        }
        if self.code_bits < n {
            return 0;
        }
        let sgn = self.code_buffer >> 31;
        let k = self.code_buffer.rotate_left(n as u32);
        self.code_buffer = k & !BMASK[n as usize];
        let k = k & BMASK[n as usize];
        self.code_bits -= n;
        k.wrapping_add((JBIAS[n as usize] as u32) & sgn.wrapping_sub(1)) as i32
    }

    fn get_bits(&mut self, n: i32) -> i32 {
        if self.code_bits < n {
            self.grow_buffer();
        }
        if self.code_bits < n {
            return 0;
        }
        let k = self.code_buffer.rotate_left(n as u32);
        self.code_buffer = k & !BMASK[n as usize];
        self.code_bits -= n;
        (k & BMASK[n as usize]) as i32
    }

    fn get_bit(&mut self) -> bool {
        if self.code_bits < 1 {
            self.grow_buffer();
        }
        if self.code_bits < 1 {
            return false;
        }
        let k = self.code_buffer;
        self.code_buffer <<= 1;
        self.code_bits -= 1;
        k & 0x8000_0000 != 0
    }

    fn reset(&mut self) {
        self.code_bits = 0;
        self.code_buffer = 0;
        self.nomore = false;
        for c in &mut self.comp {
            c.dc_pred = 0;
        }
        self.marker = MARKER_NONE;
        self.todo = if self.restart_interval > 0 { self.restart_interval } else { 0x7fff_ffff };
        self.eob_run = 0;
    }

    // ---- block decoding --------------------------------------------------

    fn decode_block(&mut self, data: &mut [i16; 64], b: usize) -> Result<(), String> {
        if self.code_bits < 16 {
            self.grow_buffer();
        }
        let (hd, ha, tq) = (self.comp[b].hd, self.comp[b].ha, self.comp[b].tq);
        let t = self.huff_decode(true, hd);
        if !(0..=15).contains(&t) {
            return Err("bad huffman code".into());
        }
        *data = [0; 64];

        let diff = if t != 0 { self.extend_receive(t) } else { 0 };
        let dc = self.comp[b].dc_pred.wrapping_add(diff);
        self.comp[b].dc_pred = dc;
        data[0] = (dc * self.dequant[tq][0] as i32) as i16;

        let mut k = 1usize;
        loop {
            if self.code_bits < 16 {
                self.grow_buffer();
            }
            let c = ((self.code_buffer >> (32 - FAST_BITS)) & ((1 << FAST_BITS) - 1)) as usize;
            let r = self.fast_ac[ha][c] as i32;
            if r != 0 {
                k += ((r >> 4) & 15) as usize;
                let s = r & 15;
                if s > self.code_bits {
                    return Err("bad huffman code".into());
                }
                self.code_buffer <<= s;
                self.code_bits -= s;
                let zig = DEZIGZAG[k];
                k += 1;
                data[zig] = ((r >> 8) * self.dequant[tq][zig] as i32) as i16;
            } else {
                let rs = self.huff_decode(false, ha);
                if rs < 0 {
                    return Err("bad huffman code".into());
                }
                let s = rs & 15;
                let r = rs >> 4;
                if s == 0 {
                    if rs != 0xf0 {
                        break;
                    }
                    k += 16;
                } else {
                    k += r as usize;
                    let zig = DEZIGZAG[k];
                    k += 1;
                    data[zig] = (self.extend_receive(s) * self.dequant[tq][zig] as i32) as i16;
                }
            }
            if k >= 64 {
                break;
            }
        }
        Ok(())
    }

    fn decode_block_prog_dc(&mut self, data: &mut [i16; 64], b: usize) -> Result<(), String> {
        if self.spec_end != 0 {
            return Err("can't merge dc and ac".into());
        }
        if self.code_bits < 16 {
            self.grow_buffer();
        }
        if self.succ_high == 0 {
            *data = [0; 64];
            let t = self.huff_decode(true, self.comp[b].hd);
            if !(0..=15).contains(&t) {
                return Err("can't merge dc and ac".into());
            }
            let diff = if t != 0 { self.extend_receive(t) } else { 0 };
            let dc = self.comp[b].dc_pred.wrapping_add(diff);
            self.comp[b].dc_pred = dc;
            data[0] = (dc * (1 << self.succ_low)) as i16;
        } else if self.get_bit() {
            data[0] = data[0].wrapping_add((1 << self.succ_low) as i16);
        }
        Ok(())
    }

    fn decode_block_prog_ac(&mut self, data: &mut [i16; 64], ha: usize) -> Result<(), String> {
        if self.spec_start == 0 {
            return Err("can't merge dc and ac".into());
        }

        if self.succ_high == 0 {
            let shift = self.succ_low;
            if self.eob_run != 0 {
                self.eob_run -= 1;
                return Ok(());
            }
            let mut k = self.spec_start;
            loop {
                if self.code_bits < 16 {
                    self.grow_buffer();
                }
                let c = ((self.code_buffer >> (32 - FAST_BITS)) & ((1 << FAST_BITS) - 1)) as usize;
                let r = self.fast_ac[ha][c] as i32;
                if r != 0 {
                    k += (r >> 4) & 15;
                    let s = r & 15;
                    if s > self.code_bits {
                        return Err("bad huffman code".into());
                    }
                    self.code_buffer <<= s;
                    self.code_bits -= s;
                    let zig = DEZIGZAG[k as usize];
                    k += 1;
                    data[zig] = ((r >> 8) * (1 << shift)) as i16;
                } else {
                    let rs = self.huff_decode(false, ha);
                    if rs < 0 {
                        return Err("bad huffman code".into());
                    }
                    let s = rs & 15;
                    let r = rs >> 4;
                    if s == 0 {
                        if r < 15 {
                            self.eob_run = (1 << r) - 1;
                            if r != 0 {
                                self.eob_run += self.get_bits(r);
                            }
                            break;
                        }
                        k += 16;
                    } else {
                        k += r;
                        let zig = DEZIGZAG[k as usize];
                        k += 1;
                        data[zig] = (self.extend_receive(s) * (1 << shift)) as i16;
                    }
                }
                if k > self.spec_end {
                    break;
                }
            }
            return Ok(());
        }

        // Refinement pass: every coefficient already placed gets one more bit,
        // and the runs are counted only over the ones still zero.
        let bit = 1i16 << self.succ_low;
        if self.eob_run != 0 {
            self.eob_run -= 1;
            for k in self.spec_start..=self.spec_end {
                let p = &mut data[DEZIGZAG[k as usize]];
                if *p != 0 && self.get_bit() && (*p & bit) == 0 {
                    *p = if *p > 0 { *p + bit } else { *p - bit };
                }
            }
            return Ok(());
        }

        let mut k = self.spec_start;
        loop {
            let rs = self.huff_decode(false, ha);
            if rs < 0 {
                return Err("bad huffman code".into());
            }
            let s = rs & 15;
            let mut r = rs >> 4;
            let mut value = 0i16;
            if s == 0 {
                if r < 15 {
                    self.eob_run = (1 << r) - 1;
                    if r != 0 {
                        self.eob_run += self.get_bits(r);
                    }
                    r = 64; // force the end of the block
                }
                // r == 15 writes sixteen zeroes, which the run below already does
            } else {
                if s != 1 {
                    return Err("bad huffman code".into());
                }
                value = if self.get_bit() { bit } else { -bit };
            }

            while k <= self.spec_end {
                let index = DEZIGZAG[k as usize];
                k += 1;
                if data[index] != 0 {
                    if self.get_bit() && (data[index] & bit) == 0 {
                        data[index] = if data[index] > 0 { data[index] + bit } else { data[index] - bit };
                    }
                } else {
                    if r == 0 {
                        data[index] = value;
                        break;
                    }
                    r -= 1;
                }
            }
            if k > self.spec_end {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn parse_entropy_coded_data(&mut self) -> Result<(), String> {
        self.reset();

        if !self.progressive {
            if self.scan_n == 1 {
                let n = self.order[0];
                let w = (self.comp[n].x + 7) >> 3;
                let h = (self.comp[n].y + 7) >> 3;
                let mut data = [0i16; 64];
                for j in 0..h {
                    for i in 0..w {
                        self.decode_block(&mut data, n)?;
                        let (w2, offset) = (self.comp[n].w2, self.comp[n].w2 * j * 8 + i * 8);
                        idct_block(&mut self.comp[n].data, offset, w2, &data);
                        self.todo -= 1;
                        if self.todo <= 0 {
                            if self.code_bits < 24 {
                                self.grow_buffer();
                            }
                            if !is_restart(self.marker) {
                                return Ok(());
                            }
                            self.reset();
                        }
                    }
                }
                return Ok(());
            }

            let mut data = [0i16; 64];
            for j in 0..self.mcu_y {
                for i in 0..self.mcu_x {
                    for k in 0..self.scan_n {
                        let n = self.order[k];
                        for y in 0..self.comp[n].v {
                            for x in 0..self.comp[n].h {
                                let x2 = (i * self.comp[n].h + x) * 8;
                                let y2 = (j * self.comp[n].v + y) * 8;
                                self.decode_block(&mut data, n)?;
                                let (w2, offset) = (self.comp[n].w2, self.comp[n].w2 * y2 + x2);
                                idct_block(&mut self.comp[n].data, offset, w2, &data);
                            }
                        }
                    }
                    self.todo -= 1;
                    if self.todo <= 0 {
                        if self.code_bits < 24 {
                            self.grow_buffer();
                        }
                        if !is_restart(self.marker) {
                            return Ok(());
                        }
                        self.reset();
                    }
                }
            }
            return Ok(());
        }

        if self.scan_n == 1 {
            let n = self.order[0];
            let w = (self.comp[n].x + 7) >> 3;
            let h = (self.comp[n].y + 7) >> 3;
            for j in 0..h {
                for i in 0..w {
                    let base = 64 * (i + j * self.comp[n].coeff_w);
                    let mut data: [i16; 64] = self.comp[n].coeff[base..base + 64].try_into().unwrap();
                    if self.spec_start == 0 {
                        self.decode_block_prog_dc(&mut data, n)?;
                    } else {
                        let ha = self.comp[n].ha;
                        self.decode_block_prog_ac(&mut data, ha)?;
                    }
                    self.comp[n].coeff[base..base + 64].copy_from_slice(&data);
                    self.todo -= 1;
                    if self.todo <= 0 {
                        if self.code_bits < 24 {
                            self.grow_buffer();
                        }
                        if !is_restart(self.marker) {
                            return Ok(());
                        }
                        self.reset();
                    }
                }
            }
            return Ok(());
        }

        for j in 0..self.mcu_y {
            for i in 0..self.mcu_x {
                for k in 0..self.scan_n {
                    let n = self.order[k];
                    for y in 0..self.comp[n].v {
                        for x in 0..self.comp[n].h {
                            let x2 = i * self.comp[n].h + x;
                            let y2 = j * self.comp[n].v + y;
                            let base = 64 * (x2 + y2 * self.comp[n].coeff_w);
                            let mut data: [i16; 64] =
                                self.comp[n].coeff[base..base + 64].try_into().unwrap();
                            self.decode_block_prog_dc(&mut data, n)?;
                            self.comp[n].coeff[base..base + 64].copy_from_slice(&data);
                        }
                    }
                }
                self.todo -= 1;
                if self.todo <= 0 {
                    if self.code_bits < 24 {
                        self.grow_buffer();
                    }
                    if !is_restart(self.marker) {
                        return Ok(());
                    }
                    self.reset();
                }
            }
        }
        Ok(())
    }

    /// A progressive image is only dequantized and transformed once every scan
    /// has contributed its bits.
    pub(super) fn finish_progressive(&mut self) {
        for n in 0..self.img_n {
            let w = (self.comp[n].x + 7) >> 3;
            let h = (self.comp[n].y + 7) >> 3;
            let tq = self.comp[n].tq;
            for j in 0..h {
                for i in 0..w {
                    let base = 64 * (i + j * self.comp[n].coeff_w);
                    let mut data = [0i16; 64];
                    for k in 0..64 {
                        data[k] = self.comp[n].coeff[base + k].wrapping_mul(self.dequant[tq][k] as i16);
                    }
                    let (w2, offset) = (self.comp[n].w2, self.comp[n].w2 * j * 8 + i * 8);
                    idct_block(&mut self.comp[n].data, offset, w2, &data);
                }
            }
        }
    }
}
