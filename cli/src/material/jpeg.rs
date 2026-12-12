//! A baseline and progressive JPEG decoder, matching stb_image.
//!
//! The wallpaper's colour comes from quantizing its thumbnail, and the
//! thumbnail is a JPEG. The library this replaces decodes it with stb_image,
//! so this does too — not any JPEG decoder, but that one: the IDCT rounding,
//! the chroma upsampling filter and the YCbCr fixed-point constants all show
//! up in the final pixels, and a pixel out by one can pick a different
//! dominant colour and shift the whole palette.
//!
//! Ported from `stb_image.h` v2.29, the copy vendored in materialyoucolor.
//! stb ships SSE2 kernels for the IDCT, the 2x2 upsampler and the colour
//! conversion; its own comment says they are bit-identical to the scalar ones,
//! and measured against the C on this machine they are, so only the scalar
//! ones are here.

mod entropy;
mod idct;
mod output;

pub struct Image {
    pub width: usize,
    pub height: usize,
    /// Three bytes per pixel, row by row.
    pub rgb: Vec<u8>,
}

pub fn decode(bytes: &[u8]) -> Result<Image, String> {
    let mut d = Decoder::new(bytes);
    d.decode_image()?;
    Ok(output::rgb(&d))
}

const FAST_BITS: usize = 9;

/// Where a coefficient at position N of the zigzag stream lands in a
/// row-major 8x8 block. The tail of 63s is stb's: it lets corrupt input run
/// past the end without leaving the array.
const DEZIGZAG: [usize; 64 + 15] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27,
    20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63, 63, 63, 63, 63, 63, 63, 63,
    63, 63, 63, 63, 63, 63, 63, 63,
];

const MARKER_NONE: u8 = 0xff;

#[derive(Clone, Default)]
struct Component {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    hd: usize,
    ha: usize,
    dc_pred: i32,
    /// Pixels this component actually covers, before padding out to whole MCUs.
    x: usize,
    y: usize,
    /// The padded plane the IDCT writes into.
    w2: usize,
    h2: usize,
    data: Vec<u8>,
    coeff: Vec<i16>,
    coeff_w: usize,
    coeff_h: usize,
}

struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,

    img_x: usize,
    img_y: usize,
    img_n: usize,

    huff_dc: [entropy::Huffman; 4],
    huff_ac: [entropy::Huffman; 4],
    fast_ac: [[i16; 1 << FAST_BITS]; 4],
    dequant: [[u16; 64]; 4],

    comp: Vec<Component>,
    h_max: usize,
    v_max: usize,
    mcu_w: usize,
    mcu_h: usize,
    mcu_x: usize,
    mcu_y: usize,

    code_buffer: u32,
    code_bits: i32,
    marker: u8,
    nomore: bool,

    progressive: bool,
    scan_n: usize,
    order: [usize; 4],
    spec_start: i32,
    spec_end: i32,
    succ_high: i32,
    succ_low: i32,
    eob_run: i32,
    restart_interval: i32,
    todo: i32,

    jfif: bool,
    app14_colour_transform: i32,
    rgb_components: usize,
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8]) -> Decoder<'a> {
        Decoder {
            bytes,
            pos: 0,
            img_x: 0,
            img_y: 0,
            img_n: 0,
            huff_dc: Default::default(),
            huff_ac: Default::default(),
            fast_ac: [[0; 1 << FAST_BITS]; 4],
            dequant: [[0; 64]; 4],
            comp: Vec::new(),
            h_max: 1,
            v_max: 1,
            mcu_w: 8,
            mcu_h: 8,
            mcu_x: 0,
            mcu_y: 0,
            code_buffer: 0,
            code_bits: 0,
            marker: MARKER_NONE,
            nomore: false,
            progressive: false,
            scan_n: 0,
            order: [0; 4],
            spec_start: 0,
            spec_end: 63,
            succ_high: 0,
            succ_low: 0,
            eob_run: 0,
            restart_interval: 0,
            todo: 0,
            jfif: false,
            app14_colour_transform: -1,
            rgb_components: 0,
        }
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    /// Reads past the end as zero, the way stb's buffer does.
    fn get8(&mut self) -> u8 {
        let byte = self.bytes.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        byte
    }

    fn get16be(&mut self) -> usize {
        let hi = self.get8() as usize;
        (hi << 8) | self.get8() as usize
    }

    fn skip(&mut self, n: usize) {
        self.pos += n;
    }

    fn get_marker(&mut self) -> u8 {
        if self.marker != MARKER_NONE {
            let m = self.marker;
            self.marker = MARKER_NONE;
            return m;
        }
        let mut x = self.get8();
        if x != 0xff {
            return MARKER_NONE;
        }
        while x == 0xff {
            x = self.get8();
        }
        x
    }

    fn process_marker(&mut self, m: u8) -> Result<bool, String> {
        match m {
            MARKER_NONE => Err("expected marker".into()),
            0xdd => {
                if self.get16be() != 4 {
                    return Err("bad DRI len".into());
                }
                self.restart_interval = self.get16be() as i32;
                Ok(true)
            }
            0xdb => {
                let mut l = self.get16be() as i32 - 2;
                while l > 0 {
                    let q = self.get8();
                    let p = q >> 4;
                    let sixteen = p != 0;
                    let t = (q & 15) as usize;
                    if p > 1 {
                        return Err("bad DQT type".into());
                    }
                    if t > 3 {
                        return Err("bad DQT table".into());
                    }
                    for i in 0..64 {
                        let value = if sixteen { self.get16be() as u16 } else { self.get8() as u16 };
                        self.dequant[t][DEZIGZAG[i]] = value;
                    }
                    l -= if sixteen { 129 } else { 65 };
                }
                Ok(l == 0)
            }
            0xc4 => self.read_huffman_tables(),
            0xe0..=0xef | 0xfe => {
                let mut l = self.get16be() as i32;
                if l < 2 {
                    return Err("bad APP len".into());
                }
                l -= 2;
                if m == 0xe0 && l >= 5 {
                    let mut ok = true;
                    for tag in b"JFIF\0" {
                        if self.get8() != *tag {
                            ok = false;
                        }
                    }
                    l -= 5;
                    if ok {
                        self.jfif = true;
                    }
                } else if m == 0xee && l >= 12 {
                    let mut ok = true;
                    for tag in b"Adobe\0" {
                        if self.get8() != *tag {
                            ok = false;
                        }
                    }
                    l -= 6;
                    if ok {
                        self.get8();
                        self.get16be();
                        self.get16be();
                        self.app14_colour_transform = self.get8() as i32;
                        l -= 6;
                    }
                }
                self.skip(l.max(0) as usize);
                Ok(true)
            }
            _ => Err("unknown marker".into()),
        }
    }

    fn process_scan_header(&mut self) -> Result<(), String> {
        let ls = self.get16be();
        self.scan_n = self.get8() as usize;
        if self.scan_n < 1 || self.scan_n > 4 || self.scan_n > self.img_n {
            return Err("bad SOS component count".into());
        }
        if ls != 6 + 2 * self.scan_n {
            return Err("bad SOS len".into());
        }
        for i in 0..self.scan_n {
            let id = self.get8();
            let q = self.get8();
            let Some(which) = self.comp.iter().position(|c| c.id == id) else {
                return Err("bad SOS component".into());
            };
            self.comp[which].hd = (q >> 4) as usize;
            self.comp[which].ha = (q & 15) as usize;
            if self.comp[which].hd > 3 || self.comp[which].ha > 3 {
                return Err("bad huff table".into());
            }
            self.order[i] = which;
        }

        self.spec_start = self.get8() as i32;
        self.spec_end = self.get8() as i32;
        let aa = self.get8() as i32;
        self.succ_high = aa >> 4;
        self.succ_low = aa & 15;
        if self.progressive {
            if self.spec_start > 63
                || self.spec_end > 63
                || self.spec_start > self.spec_end
                || self.succ_high > 13
                || self.succ_low > 13
            {
                return Err("bad SOS".into());
            }
        } else {
            if self.spec_start != 0 || self.succ_high != 0 || self.succ_low != 0 {
                return Err("bad SOS".into());
            }
            self.spec_end = 63;
        }
        Ok(())
    }

    fn process_frame_header(&mut self) -> Result<(), String> {
        let lf = self.get16be();
        if lf < 11 {
            return Err("bad SOF len".into());
        }
        if self.get8() != 8 {
            return Err("only 8-bit JPEG is supported".into());
        }
        self.img_y = self.get16be();
        self.img_x = self.get16be();
        if self.img_y == 0 || self.img_x == 0 {
            return Err("bad dimensions".into());
        }
        let c = self.get8() as usize;
        if c != 3 && c != 1 && c != 4 {
            return Err("bad component count".into());
        }
        self.img_n = c;
        if lf != 8 + 3 * c {
            return Err("bad SOF len".into());
        }

        self.comp = vec![Component::default(); c];
        self.rgb_components = 0;
        for i in 0..c {
            self.comp[i].id = self.get8();
            if c == 3 && self.comp[i].id == b"RGB"[i] {
                self.rgb_components += 1;
            }
            let q = self.get8();
            self.comp[i].h = (q >> 4) as usize;
            self.comp[i].v = (q & 15) as usize;
            if self.comp[i].h == 0 || self.comp[i].h > 4 || self.comp[i].v == 0 || self.comp[i].v > 4 {
                return Err("bad sampling factor".into());
            }
            self.comp[i].tq = self.get8() as usize;
            if self.comp[i].tq > 3 {
                return Err("bad TQ".into());
            }
        }

        self.h_max = self.comp.iter().map(|c| c.h).max().unwrap_or(1);
        self.v_max = self.comp.iter().map(|c| c.v).max().unwrap_or(1);
        for comp in &self.comp {
            if self.h_max % comp.h != 0 || self.v_max % comp.v != 0 {
                return Err("fractional sampling ratio".into());
            }
        }

        self.mcu_w = self.h_max * 8;
        self.mcu_h = self.v_max * 8;
        self.mcu_x = (self.img_x + self.mcu_w - 1) / self.mcu_w;
        self.mcu_y = (self.img_y + self.mcu_h - 1) / self.mcu_h;

        let (mcu_x, mcu_y, h_max, v_max) = (self.mcu_x, self.mcu_y, self.h_max, self.v_max);
        let progressive = self.progressive;
        let (img_x, img_y) = (self.img_x, self.img_y);
        for comp in &mut self.comp {
            comp.x = (img_x * comp.h + h_max - 1) / h_max;
            comp.y = (img_y * comp.v + v_max - 1) / v_max;
            // Padded out to whole MCUs; the surplus is dropped at colour
            // conversion rather than here.
            comp.w2 = mcu_x * comp.h * 8;
            comp.h2 = mcu_y * comp.v * 8;
            comp.data = vec![0u8; comp.w2 * comp.h2];
            if progressive {
                comp.coeff_w = comp.w2 / 8;
                comp.coeff_h = comp.h2 / 8;
                comp.coeff = vec![0i16; comp.w2 * comp.h2];
            }
        }
        Ok(())
    }

    fn decode_header(&mut self) -> Result<(), String> {
        self.jfif = false;
        self.app14_colour_transform = -1;
        self.marker = MARKER_NONE;
        if self.get_marker() != 0xd8 {
            return Err("no SOI".into());
        }
        let mut m = self.get_marker();
        while !matches!(m, 0xc0 | 0xc1 | 0xc2) {
            self.process_marker(m)?;
            m = self.get_marker();
            while m == MARKER_NONE {
                if self.at_eof() {
                    return Err("no SOF".into());
                }
                m = self.get_marker();
            }
        }
        self.progressive = m == 0xc2;
        self.process_frame_header()
    }

    /// Some encoders leave junk after the last scan; step over it, but stop on
    /// anything that looks like a real marker.
    fn skip_junk_at_end(&mut self) -> u8 {
        while !self.at_eof() {
            let mut x = self.get8();
            while x == 0xff {
                if self.at_eof() {
                    return MARKER_NONE;
                }
                x = self.get8();
                if x != 0x00 && x != 0xff {
                    return x;
                }
            }
        }
        MARKER_NONE
    }

    fn decode_image(&mut self) -> Result<(), String> {
        self.restart_interval = 0;
        self.decode_header()?;
        let mut m = self.get_marker();
        while m != 0xd9 {
            if m == 0xda {
                self.process_scan_header()?;
                self.parse_entropy_coded_data()?;
                if self.marker == MARKER_NONE {
                    self.marker = self.skip_junk_at_end();
                }
                m = self.get_marker();
                if is_restart(m) {
                    m = self.get_marker();
                }
            } else if m == 0xdc {
                if self.get16be() != 4 {
                    return Err("bad DNL len".into());
                }
                if self.get16be() != self.img_y {
                    return Err("bad DNL height".into());
                }
                m = self.get_marker();
            } else {
                if !self.process_marker(m)? {
                    return Ok(());
                }
                m = self.get_marker();
            }
            if self.at_eof() && m == MARKER_NONE {
                break;
            }
        }
        if self.progressive {
            self.finish_progressive();
        }
        Ok(())
    }
}

fn is_restart(m: u8) -> bool {
    (0xd0..=0xd7).contains(&m)
}

fn clamp_byte(x: i32) -> u8 {
    x.clamp(0, 255) as u8
}

#[cfg(test)]
mod tests {
    use redcommon::json::Json;

    /// Decoded pixels are compared by hash against what stb_image produces for
    /// the same file, so the corpus costs a few kilobytes rather than a few
    /// megabytes of expected output.
    #[test]
    fn decodes_exactly_what_stb_image_does() {
        let vectors = redcommon::json::parse(include_str!("../../tests/jpeg-vectors.json"))
            .expect("reference vectors are readable");
        let Some(Json::Arr(images)) = vectors.get("images") else { panic!("no images") };

        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/jpeg");
        for image in images {
            let name = image.str_field("name").expect("image name");
            let bytes = std::fs::read(format!("{dir}/{name}")).expect("test image is readable");
            let decoded = crate::material::jpeg::decode(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));

            let expected_w = image.get("width").and_then(Json::as_u64).unwrap() as usize;
            let expected_h = image.get("height").and_then(Json::as_u64).unwrap() as usize;
            assert_eq!((decoded.width, decoded.height), (expected_w, expected_h), "{name}: size");

            let mut hasher = crate::sha256::Sha256::new();
            hasher.update(&decoded.rgb);
            let ours = crate::sha256::hex(&hasher.finish());
            assert_eq!(ours, image.str_field("sha256").unwrap(), "{name}: pixels differ");
        }
        assert!(images.len() >= 30, "corpus shrank");
    }
}
