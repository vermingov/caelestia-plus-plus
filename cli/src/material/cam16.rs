//! CAM16, the appearance model HCT's hue and chroma come from.
//!
//! Ported from materialyoucolor's `hct/cam16.py`.

use std::f64::consts::PI;

use super::colour::{argb_from_xyz, xyz_from_argb};
use super::math::{sanitize_degrees_double, signum};
use super::viewing::{self, ViewingConditions};

#[derive(Debug, Clone, Copy)]
pub struct Cam16 {
    pub hue: f64,
    pub chroma: f64,
    pub j: f64,
}

impl Cam16 {
    pub fn from_int_in(argb: u32, vc: &ViewingConditions) -> Cam16 {
        let [x, y, z] = xyz_from_argb(argb);
        Cam16::from_xyz_in(x, y, z, vc)
    }

    pub fn from_xyz_in(x: f64, y: f64, z: f64, vc: &ViewingConditions) -> Cam16 {
        let r_c = 0.401288 * x + 0.650173 * y - 0.051461 * z;
        let g_c = -0.250268 * x + 1.204414 * y + 0.045854 * z;
        let b_c = -0.002079 * x + 0.048952 * y + 0.953127 * z;

        let r_d = vc.rgb_d[0] * r_c;
        let g_d = vc.rgb_d[1] * g_c;
        let b_d = vc.rgb_d[2] * b_c;

        let r_af = ((vc.fl * r_d.abs()) / 100.0).powf(0.42);
        let g_af = ((vc.fl * g_d.abs()) / 100.0).powf(0.42);
        let b_af = ((vc.fl * b_d.abs()) / 100.0).powf(0.42);

        let r_a = (signum(r_d) * 400.0 * r_af) / (r_af + 27.13);
        let g_a = (signum(g_d) * 400.0 * g_af) / (g_af + 27.13);
        let b_a = (signum(b_d) * 400.0 * b_af) / (b_af + 27.13);

        let a = (11.0 * r_a + -12.0 * g_a + b_a) / 11.0;
        let b = (r_a + g_a - 2.0 * b_a) / 9.0;
        let u = (20.0 * r_a + 20.0 * g_a + 21.0 * b_a) / 20.0;
        let p2 = (40.0 * r_a + 20.0 * g_a + b_a) / 20.0;

        let hue = sanitize_degrees_double(b.atan2(a) * 180.0 / PI);

        let ac = p2 * vc.nbb;
        let j = 100.0 * (ac / vc.aw).powf(vc.c * vc.z);

        // The hue wheel is cut at 20.14 degrees, not at zero.
        let hue_prime = if hue < 20.14 { hue + 360.0 } else { hue };
        let e_hue = 0.25 * ((hue_prime * PI / 180.0 + 2.0).cos() + 3.8);
        let p1 = (50000.0 / 13.0) * e_hue * vc.nc * vc.ncb;
        let t = (p1 * (a * a + b * b).sqrt()) / (u + 0.305);
        let alpha = t.powf(0.9) * (1.64 - 0.29f64.powf(vc.n)).powf(0.73);
        let chroma = alpha * (j / 100.0).sqrt();
        Cam16 { hue, chroma, j }
    }

    /// Only blending needs uniform coordinates. HCT stops at hue and chroma.
    pub fn ucs_from_int(argb: u32) -> [f64; 3] {
        let vc = viewing::standard();
        let Cam16 { hue, chroma, j } = Cam16::from_int_in(argb, vc);
        let hue_radians = hue * PI / 180.0;
        let m = chroma * vc.f_l_root;
        let jstar = ((1.0 + 100.0 * 0.007) * j) / (1.0 + 0.007 * j);
        let mstar = (1.0 / 0.0228) * (1.0 + 0.0228 * m).ln();
        [jstar, mstar * hue_radians.cos(), mstar * hue_radians.sin()]
    }

    /// From a point in CAM16-UCS, which is the space blending happens in.
    pub fn from_ucs(jstar: f64, astar: f64, bstar: f64) -> Cam16 {
        Cam16::from_ucs_in(jstar, astar, bstar, viewing::standard())
    }

    pub fn from_ucs_in(jstar: f64, astar: f64, bstar: f64, vc: &ViewingConditions) -> Cam16 {
        let m = (astar * astar + bstar * bstar).sqrt();
        let big_m = ((m * 0.0228).exp() - 1.0) / 0.0228;
        let chroma = big_m / vc.f_l_root;
        let mut hue = bstar.atan2(astar).to_degrees();
        if hue < 0.0 {
            hue += 360.0;
        }
        let j = jstar / (1.0 - (jstar - 100.0) * 0.007);
        Cam16 { hue, chroma, j }
    }

    pub fn to_int(&self) -> u32 {
        self.viewed(viewing::standard())
    }

    pub fn viewed(&self, vc: &ViewingConditions) -> u32 {
        let [x, y, z] = self.xyz_in(vc);
        argb_from_xyz(x, y, z)
    }

    fn xyz_in(&self, vc: &ViewingConditions) -> [f64; 3] {
        let alpha = if self.chroma == 0.0 || self.j == 0.0 {
            0.0
        } else {
            self.chroma / (self.j / 100.0).sqrt()
        };
        let t = (alpha / (1.64 - 0.29f64.powf(vc.n)).powf(0.73)).powf(1.0 / 0.9);
        let h_rad = self.hue * PI / 180.0;

        let e_hue = 0.25 * ((h_rad + 2.0).cos() + 3.8);
        let ac = vc.aw * (self.j / 100.0).powf(1.0 / vc.c / vc.z);
        let p1 = e_hue * (50000.0 / 13.0) * vc.nc * vc.ncb;
        let p2 = ac / vc.nbb;

        let h_sin = h_rad.sin();
        let h_cos = h_rad.cos();
        let gamma = 23.0 * (p2 + 0.305) * t / (23.0 * p1 + 11.0 * t * h_cos + 108.0 * t * h_sin);
        let a = gamma * h_cos;
        let b = gamma * h_sin;
        let r_a = (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0;
        let g_a = (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0;
        let b_a = (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0;

        let undo = |adapted: f64| {
            let base = ((27.13 * adapted.abs()) / (400.0 - adapted.abs())).max(0.0);
            signum(adapted) * (100.0 / vc.fl) * base.powf(1.0 / 0.42)
        };
        let r_f = undo(r_a) / vc.rgb_d[0];
        let g_f = undo(g_a) / vc.rgb_d[1];
        let b_f = undo(b_a) / vc.rgb_d[2];

        [
            1.86206786 * r_f - 1.01125463 * g_f + 0.14918677 * b_f,
            0.38752654 * r_f + 0.62144744 * g_f - 0.00897398 * b_f,
            -0.01584150 * r_f - 0.03412294 * g_f + 1.04996444 * b_f,
        ]
    }
}
