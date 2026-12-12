//! The five acts, laid out as marks, back to front.
//!
//! One: a star drawn in light, a stroke at a time, that bursts and hangs
//! there. Two: the flag on its pole, waving. Three: night over a city, and
//! fireworks. Four: the still portrait surrounded by watching eyes.
//! Five: a sleeping eye opens in extreme close-up.
//!
//! Everything is a reading off the clock: where a thing is, how much of it
//! shows, and how it is turned, are worked out afresh for every frame from
//! the time alone.

use std::f32::consts::{PI, TAU};

use super::marks::{Cam, Colour, Eye, Fill, Marks, Stroke, faded, hex};
use super::{FACE, FLAG, SKY, Stage, WAKE, in_cubic, in_out_quad, in_out_sine, out_back, out_cubic, through};

// The colours, once, by what they are rather than what they are made of.
const NIGHT: Colour = hex(0x020817, 1.);
const INK: Colour = hex(0xf4f7ff, 1.);
const BLUE: Colour = hex(0x3d6bff, 1.);
const PALE_BLUE: Colour = hex(0x9db6ff, 1.);
const HAZE: Colour = hex(0x4d79ff, 1.);
const FLAG_BLUE: Colour = hex(0x0038b8, 1.);
const CLOTH: Colour = hex(0xf6f8fb, 1.);
const GOLD: Colour = hex(0xf2c95c, 1.);
const IRIS: Colour = hex(0x419dc8, 1.);
const SKIN: Colour = hex(0xd19474, 1.);

/// The fireworks: when each bursts after the night begins, where, as shares
/// of the screen, in what, and how big. The last is the finale.
const BURSTS: [(u128, (f32, f32), Colour, f32); 6] = [
    (560, (0.30, 0.30), BLUE, 1.0),
    (900, (0.69, 0.31), INK, 1.1),
    (1260, (0.50, 0.38), GOLD, 0.9),
    (1620, (0.21, 0.30), INK, 0.95),
    (1960, (0.79, 0.33), BLUE, 1.0),
    (2280, (0.52, 0.30), PALE_BLUE, 1.35),
];

/// Each shell has a fixed set of velocities. Project its sphere once
/// per playback, then animate just the shared drag and fall each frame.
pub struct Sparks {
    paths: [Vec<(f32, f32)>; BURSTS.len()],
}

impl Sparks {
    pub fn new() -> Self {
        let paths = std::array::from_fn(|index| {
            let count = if BURSTS[index].3 > 1.2 { 120 } else { 84 };
            let salt = index as u32 * 13;
            (0..count).map(|spark| {
                let turn = spark as f32 / count as f32 + (wander(spark, salt + 7) - 0.5) * 0.02;
                let (dy, dx) = (turn * TAU).sin_cos();
                let z = 2. * wander(spark, salt + 8) - 1.;
                let speed = (1. - z * z).sqrt() * (0.9 + 0.2 * wander(spark, salt + 10));
                (dx * speed, dy * speed)
            }).collect()
        });
        Self { paths }
    }
}

/// When, after the waking begins, the pupil starts to turn into a star,
/// once the eye has been open long enough to look around.
const STARS: u128 = 2450;

/// How long a rocket climbs before it bursts, and how long a burst lasts.
const CLIMB: u128 = 520;
const BURNS: f32 = 1.8;

/// Everything that shakes the picture, and how hard: each burst, by its
/// size, and the clamps landing, which is the one that is meant to be felt.
pub fn jolts() -> impl Iterator<Item = (u128, f32)> {
    BURSTS.iter().map(|&(at, _, _, size)| (SKY + at, 0.8 + size))
        .chain(std::iter::once((WAKE + 1480, 4.5)))
}

pub fn lay(stage: &Stage, marks: &mut Marks, sparks: &Sparks) {
    marks.begin(stage.screen());
    let dim = stage.reveal * stage.fading;
    if dim <= 0.001 {
        return;
    }
    let bars = (stage.height * 0.064 * stage.reveal).round();
    let now = stage.now;
    let city = showing(now, (FLAG - 360, WAKE), 1400, 550);
    let focus = showing(now, (SKY - 480, FACE), 780, 550);
    let (colour, light) = if (SKY..FACE + 550).contains(&now) { burst_light(stage) } else { (INK, [0.; 4]) };
    let mood = [city, focus, stage.flash(), stage.pulse];
    marks.scene(bars, NIGHT, colour, light, mood, dim);
    motes(stage, marks);
    flag(stage, marks);
    star(stage, marks);
    fireworks(stage, marks, sparks);
    eye_rain(stage, marks);
    portrait(stage, marks);
    awakening(stage, marks);

    // Keep the mattes in front of particles without shading the entire
    // display again. Rounded to physical pixels to keep the horizon stable.
    let black = Fill::flat(hex(0x000000, 1.));
    for top in [0., stage.height - bars] {
        marks.rect(&Cam::STILL, (0., top, stage.width, bars), black, dim);
    }
}

/// How much of an act shows: up over `rise` from its start, down over `fall`
/// from its end.
fn showing(now: u128, (from, to): (u128, u128), rise: u128, fall: u128) -> f32 {
    if now < from || now >= to + fall {
        return 0.;
    }
    let up = if rise == 0 { 1. } else { through(now, from, rise) };
    up.min(1. - through(now, to, fall))
}

/// A value that swings between `-amp` and `+amp` for ever, one way in
/// `half`, the other in `half`.
fn sway(now: u128, half: u128, amp: f32) -> f32 {
    let round = now % (half * 2);
    let at = if round < half { in_out_sine(round as f32 / half as f32) } else { 1. - in_out_sine((round - half) as f32 / half as f32) };
    (at * 2. - 1.) * amp
}

/// A number between nought and one that is always the same for the same
/// thing, so that nothing about the crowds need be kept between frames.
fn wander(index: usize, salt: u32) -> f32 {
    let mut state = (index as u32).wrapping_mul(2_654_435_761).wrapping_add(salt.wrapping_mul(97_531)) | 1;
    state ^= state << 13;
    state ^= state >> 17;
    state ^= state << 5;
    (state % 10_000) as f32 / 10_000.
}

fn between((ax, ay): (f32, f32), (bx, by): (f32, f32), at: f32) -> (f32, f32) {
    (ax + (bx - ax) * at, ay + (by - ay) * at)
}

fn blend(a: Colour, b: Colour, at: f32) -> Colour {
    std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * at)
}

/// How far round a clock of `period` it is, nought to one.
fn round(now: u128, period: u128) -> f32 {
    (now % period) as f32 / period as f32
}

// -- Behind everything -----------------------------------------------------

/// Motes drifting up, all the way through, in three planes: far ones small,
/// slow and nearly sharp; the middle ones in focus; near ones large, quick,
/// and blurred into discs of light the way a lens renders what is too close
/// to it.
fn motes(stage: &Stage, marks: &mut Marks) {
    // (how many, how long one takes to rise, size, strength, wander, blur)
    const PLANES: [(usize, u128, f32, f32, f32, f32); 3] =
        [(40, 12_000, 0.6, 0.32, 5., 0.3), (26, 7_600, 1.0, 0.58, 14., 0.05), (12, 4_800, 3.4, 0.32, 26., 0.9)];
    // The night has stars of its own.
    let quiet = 1. - 0.88 * showing(stage.now, (SKY, FACE), 300, 150);
    let dim = stage.reveal * stage.fading * quiet;
    for (plane, &(count, period, size, strength, wobble, blur)) in PLANES.iter().enumerate() {
        let clock = round(stage.now, period);
        let salt = plane as u32 * 977;
        for index in 0..count {
            let lane = wander(index + plane * 71, 1 + salt);
            let drift = wander(index + plane * 71, 2 + salt);
            let at = (clock + drift) % 1.;
            let x = lane * stage.width + (at * 12.6 + drift * 9.).sin() * wobble * stage.unit;
            let y = stage.height * (1.1 - at * 1.2);
            let radius = (1.4 + (index % 3) as f32 * 0.9) * size * stage.unit;
            let colour = if index % 4 == 0 { GOLD } else { PALE_BLUE };
            let alpha = (at * PI).sin() * 0.9 * strength * dim;
            marks.mote(&stage.cam, (x, y), radius, faded(colour, alpha), blur);
        }
    }
}

// -- Act one: the star -----------------------------------------------------

/// The star's two triangles, each three corners, for a star `width` across
/// centred on `centre`.
fn hexagram((cx, cy): (f32, f32), width: f32) -> [[(f32, f32); 3]; 2] {
    let radius = width / 2. / 1.2;
    let corner = |turn: f32| (cx + radius * (turn * TAU).cos(), cy + radius * (turn * TAU).sin());
    [std::array::from_fn(|at| corner(-0.25 + at as f32 / 3.)), std::array::from_fn(|at| corner(0.25 + at as f32 / 3.))]
}

fn star(stage: &Stage, marks: &mut Marks) {
    let now = stage.now;
    let alpha = stage.reveal * stage.fading * showing(now, (0, FLAG), 0, 320);
    if alpha <= 0.001 {
        return;
    }
    let width = stage.width.min(stage.height) * 0.58;
    let centre = (stage.width / 2., stage.middle_y);

    let arrive = out_back(through(now, 0, 1500), 1.4);
    let scale = (0.62 + 0.38 * arrive) * (0.97 + stage.pulse * 0.04);
    let turn = ((1. - arrive) * -12. + sway(now, 2400, 2.5)) / 360.;
    let cam = stage.cam.about(centre, turn, scale, scale);

    // Drawn on, a side at a time, both triangles at once.
    let drawing = in_out_sine(through(now, 220, 1050));
    let hot = 0.5 + stage.pulse * 0.15;
    let core = Stroke { width: width * 0.023, glow: width * 0.022, strength: hot, solid: 1., ..Stroke::light(INK, 0., 0., 0.) };
    let haze = Stroke { width: width * 0.02, glow: width * 0.073, strength: 0.16 + stage.pulse * 0.08, ..Stroke::light(BLUE, 0., 0., 0.) };
    for corners in hexagram(centre, width) {
        for side in 0..3 {
            let share = (drawing * 3. - side as f32).clamp(0., 1.);
            if share <= 0. {
                continue;
            }
            let (from, to) = (corners[side], corners[(side + 1) % 3]);
            marks.stroke(&cam, from, to, Stroke { drawn: (0., share), ..haze }, alpha);
            marks.stroke(&cam, from, to, Stroke { drawn: (0., share), ..core }, alpha);
            // The point of light drawing it.
            if share < 1. {
                marks.glow(&cam, between(from, to, share), width * 0.08, faded(INK, 0.8 * alpha), 3.5);
            }
        }
    }

    // Whole: a burst of light, a ring thrown out, and a streak across the
    // lens, the way a bright light flares in an anamorphic one.
    const WHOLE: u128 = 1270;
    if (WHOLE..WHOLE + 1400).contains(&now) {
        let burst = out_cubic(through(now, WHOLE, 1500));
        let flare = 1. - through(now, WHOLE, 1400);
        marks.glow(&stage.cam, centre, width * (0.8 + burst * 0.6), faded(INK, flare * 0.45 * alpha), 3.);
        let ring = width * (0.4 + burst * 0.47);
        let edge = (4. - 3. * burst).max(1.2) * stage.unit;
        marks.oval(&stage.cam, centre, (ring, ring), Fill::flat(faded(INK, 0.)).edged(faded(INK, (1. - burst) * 0.7), edge), alpha);
        let across = stage.cam.point(centre).1;
        let streak = Stroke::light(PALE_BLUE, 1.2 * stage.unit, 16. * stage.unit, 1.);
        marks.stroke(&Cam::STILL, (0., across), (stage.width, across), streak, flare * 0.8 * alpha);
    }
}

// -- Act two: the flag -----------------------------------------------------

fn flag(stage: &Stage, marks: &mut Marks) {
    let now = stage.now;
    // Up twice: its own act, then small and high over the portrait.
    let alpha = stage.fading * (showing(now, (FLAG, SKY), 350, 120) + showing(now, (FACE, WAKE), 500, 400));
    if alpha <= 0.001 {
        return;
    }
    let unit = stage.unit;
    let width = (stage.width * 0.65).min(stage.height * 0.72);
    let height = width * 8. / 11.;
    // Off the left edge until its act, then swept in past the mark and back.
    let from = -width * 1.2;
    let to = stage.width * 0.53 - width / 2.;
    let x = from + (to - from) * out_cubic(through(now, FLAG, 1050));
    let lifted = in_out_quad(through(now, FACE, 800));
    let middle_y = stage.height * (0.48 - 0.165 * lifted);
    let scale = 1. - 0.695 * lifted;
    let y = middle_y - height / 2.;

    let cam = stage.cam.about((x + width / 2., middle_y), 0., scale, scale);

    // The pole, its shine, and the gilded knob on top.
    let pole_w = (width * 0.016).max(4. * unit);
    let pole_x = x - pole_w - width * 0.012;
    let pole = (pole_x, y - height * 0.052, pole_w, stage.height * 1.5 / scale);
    marks.rect(&cam, pole, Fill::down(hex(0xf1f4f9, 1.), hex(0x8a93a3, 1.)).rounded(pole_w / 2.), alpha);
    marks.rect(&cam, (pole_x + pole_w * 0.2, pole.1 + pole_w, pole_w * 0.25, pole.3 - pole_w * 2.), Fill::flat(hex(0xffffff, 0.55)).rounded(pole_w * 0.12), alpha);
    let knob = pole_w * 1.12;
    let knob_at = (pole_x + pole_w / 2., pole.1 - knob * 0.5);
    marks.oval(&cam, knob_at, (knob, knob), Fill::down(hex(0xfbe9a6, 1.), hex(0xa8822a, 1.)), alpha);
    marks.glow(&cam, (knob_at.0 - knob * 0.3, knob_at.1 - knob * 0.35), knob * 0.7, faded(INK, 0.7 * alpha), 5.);

    for offset in [0.027, 0.973] {
        let cy = y + offset * height;
        let ring = (pole_x - pole_w * 0.16, cy - pole_w * 0.35, x - pole_x + pole_w, pole_w * 0.7);
        marks.rect(&cam, ring, Fill::down(hex(0xffdf98, 1.), hex(0x6b4828, 1.)).rounded(pole_w * 0.2), alpha);
    }
    let time = now as f32 * 0.001;
    let phase = time * 3.65 + 0.36 * (time * 2.1).sin();
    let gust = 0.064 + 0.014 * (time * 1.9).sin();
    marks.cloth(&cam, (x, y, width, height), (CLOTH, FLAG_BLUE), (phase, gust), (time.sin(), 0.16), alpha);
}

// -- Act three: the night --------------------------------------------------

/// Where the light of the latest burst is on the screen, how far it reaches
/// and how bright it still is.
fn burst_light(stage: &Stage) -> (Colour, [f32; 4]) {
    let since_night = stage.now.saturating_sub(SKY);
    let latest = BURSTS.iter().rev().find(|(at, ..)| since_night >= *at);
    let Some(&(at, (fx, fy), colour, size)) = latest else { return (INK, [0.; 4]) };
    let since = (since_night - at) as f32 / 1000.;
    let at = stage.cam.point((stage.width * fx, stage.height * fy));
    let reach = stage.width.min(stage.height) * 0.7 * size * stage.cam.scale();
    (colour, [at.0, at.1, reach, (-since * 2.2).exp() * size])
}

fn fireworks(stage: &Stage, marks: &mut Marks, sparks: &Sparks) {
    if stage.now < SKY {
        return;
    }
    let presence = stage.fading * showing(stage.now, (SKY, FACE), 0, 120);
    if presence <= 0.001 {
        return;
    }
    let since_night = stage.now - SKY;
    for (index, &(at, (fx, fy), colour, size)) in BURSTS.iter().enumerate() {
        let centre = (stage.width * fx, stage.height * fy);
        let launch = at.saturating_sub(CLIMB);
        if since_night < launch {
            continue;
        }
        if since_night < at {
            rocket(stage, marks, centre, through(since_night, launch, CLIMB), presence);
        } else {
            burst(stage, marks, &sparks.paths[index], centre, (since_night - at) as f32 / 1000., (colour, size), presence);
        }
    }
}

/// A rocket climbing to where it bursts, slowing as it goes, shedding
/// sparks.
fn rocket(stage: &Stage, marks: &mut Marks, centre: (f32, f32), progress: f32, presence: f32) {
    let unit = stage.unit;
    let centre = stage.cam.point(centre);
    let from = (centre.0 - stage.width * 0.02, stage.height * 0.739);
    let climb = out_cubic(progress);
    let head = between(from, centre, climb);
    let behind = between(from, centre, (climb - 0.09).max(0.));
    let trail = Stroke { tail: faded(GOLD, 0.), head: INK, ..Stroke::light(INK, 1.6 * unit, 6. * unit, 0.9) };
    marks.stroke(&Cam::STILL, behind, head, trail, presence);
    marks.glow(&Cam::STILL, head, 11. * unit, faded(INK, 0.8 * presence), 3.);
    for spark in 0..5 {
        let back = climb - 0.05 - spark as f32 * 0.045;
        if back <= 0. {
            continue;
        }
        let at = between(from, centre, back);
        let fallen = (spark as f32 + 1.) * 5. * unit * progress;
        let across = (wander(spark, 5) - 0.5) * 8. * unit;
        marks.mote(&Cam::STILL, (at.0 + across, at.1 + fallen), 1.5 * unit, faded(GOLD, 0.7 * (1. - back / climb.max(0.01)) * presence), 0.15);
    }
}

/// One burst, `since` seconds after it went: a flash, and sparks thrown out
/// in every direction, dragged by the air, pulled down, fading — each drawn
/// as the streak it makes in the time a frame is open.
fn burst(stage: &Stage, marks: &mut Marks, paths: &[(f32, f32)], centre: (f32, f32), since: f32, (colour, size): (Colour, f32), presence: f32) {
    if since > BURNS {
        return;
    }
    let unit = stage.unit;
    let reach = stage.width.min(stage.height) * 0.24 * size;
    let finale = size > 1.2;
    let fade = (1. - since / BURNS).powf(1.12);

    let flash = (1. - since / 0.35).max(0.);
    marks.glow(&stage.cam, centre, reach * 0.75, faded(blend(colour, INK, 0.4), flash * 0.5 * presence), 2.2);

    const DRAG: f32 = 2.4;
    let gravity = stage.height * 0.16;
    // Three trail lengths share the same drag and gravity.
    let travel = |t: f32| (reach * (1. - (-DRAG * t).exp()), 0.5 * gravity * t * t);
    let tip = travel(since);
    let tails = [0.092, 0.16, 0.22].map(|exposure| travel((since - exposure).max(0.)));
    let hot = blend(INK, colour, (since / 0.3).min(1.));
    let copper = blend(GOLD, hex(0xfb7931, 1.), (since / BURNS).min(1.));
    let white = blend(hot, INK, 0.6);
    let radius = unit * (1. - since / BURNS * 0.6);
    for (spark, &(dx, dy)) in paths.iter().enumerate() {
        let position = |(out, fall): (f32, f32)| (centre.0 + dx * out, centre.1 + dy * out + fall);
        let head = position(tip);
        let tail = position(tails[spark % tails.len()]);
        let twinkle = if finale || spark % 3 == 0 { 0.78 + 0.22 * (since * 38. + spark as f32 * 1.7).sin() } else { 1. };
        let ember = match spark % 7 {
            0 | 1 => copper,
            2 => white,
            _ => hot,
        };
        let width = if spark % 3 == 0 { 1.9 } else { 1.3 };
        let streak = Stroke {
            tail: faded(ember, 0.025),
            head: ember,
            ..Stroke::light(ember, width * radius, 4.8 * unit, 0.95)
        };
        marks.stroke(&stage.cam, tail, head, streak, fade * twinkle * presence);
        // Gold crackles as it dies.
        if colour == GOLD && since > 1.0 && wander(spark, 9 + (since * 20.) as u32) > 0.7 {
            marks.glow(&stage.cam, head, 5. * unit, faded(INK, 0.8 * fade * presence), 4.);
        }
    }
}

// -- Act four: the face ----------------------------------------------------

pub fn portrait_height(width: f32, height: f32) -> f32 {
    (height * 0.60).min(width)
}

fn portrait(stage: &Stage, marks: &mut Marks) {
    let now = stage.now;
    let alpha = stage.fading * showing(now, (FACE, WAKE), 600, 600);
    if alpha <= 0.001 {
        return;
    }
    // A fixed still. The light, cloth and falling eyes carry the motion.
    let height = portrait_height(stage.width, stage.height);
    let width = height * 0.8;
    let x = (stage.width - width) * 0.5;
    let y = stage.height * 0.96 - height;
    marks.glow(&Cam::STILL, (stage.width * 0.5, y + height * 0.38), height * 0.54, faded(HAZE, 0.26 * alpha), 2.);
    marks.portrait(&Cam::STILL, (x, y, width, height), faded(hex(0xa9c4ff, 1.), 0.45), (2., -2.), alpha);
}

/// Eyes falling past, every one of them watching the middle of the screen.
fn eye_rain(stage: &Stage, marks: &mut Marks) {
    let now = stage.now;
    let alpha = stage.fading * showing(now, (FACE, WAKE), 600, 600);
    if alpha <= 0.001 {
        return;
    }
    let clock = round(now - FACE, 3400);
    for index in 0..22usize {
        let lane = wander(index, 3);
        let drop = wander(index, 4);
        let at = (clock + drop) % 1.;
        // Some nearer than others: bigger, and fastest across the screen.
        let depth = 0.75 + (index % 3) as f32 * 0.25;
        let width = (34. + (index % 3) as f32 * 10.) * stage.unit * depth;
        let height = width * 0.58;
        let x = lane * stage.width + (at * 12.6 + drop * 6.3).sin() * 30. * stage.unit;
        let y = -height + (stage.height + height * 2.) * at;
        let shown = ((at * PI).sin() * 1.8).min(1.) * alpha;
        if shown <= 0. {
            continue;
        }
        let blink = ((at * 18.8 + drop * 40.).sin() - 0.86).max(0.) / 0.14;
        let mid = (x + width / 2., y + height / 2.);
        let cam = stage.cam.turned(mid, (at * 6.3 + drop * 6.3).sin() * 16. / 360.);
        let across = ((stage.width / 2. - mid.0) / (stage.width / 2.)).clamp(-1., 1.);
        let down = ((stage.height * 0.45 - mid.1) / (stage.height / 2.)).clamp(-1., 1.);
        marks.glow(&cam, mid, width * 0.85, faded(PALE_BLUE, 0.14 * shown), 2.);
        let eye = Eye { iris: IRIS, skin: SKIN, open: 1., look: (across, down), blink, star: 0., in_face: false };
        marks.eye(&cam, (x, y, width, height), eye, shown);
    }
}

// -- Act five: the waking --------------------------------------------------

fn awakening(stage: &Stage, marks: &mut Marks) {
    let now = stage.now;
    let alpha = stage.fading * through(now, WAKE, 600);
    if alpha <= 0.001 {
        return;
    }
    let since = now - WAKE;
    let w = (stage.width * 0.56).min(stage.height * 0.98);
    let h = w * 0.54;
    let socket = ((stage.width - w) * 0.5, (stage.height - h) * 0.5, w, h);
    let grip = in_cubic(through(now, WAKE + 1100, 380));
    let open = out_back(through(now, WAKE + 1620, 620), 1.15);
    let star = in_out_sine(through(now, WAKE + STARS, 750));
    let gaze = looking(since.saturating_sub(2240));
    let eye = Eye {
        iris: IRIS, skin: SKIN, open, look: (gaze * 0.65, gaze.abs() * -0.15), blink: 0., star, in_face: true,
    };
    let cam = &stage.cam;
    marks.eye(cam, socket, eye, alpha);
    if grip > 0. {
        clamps(marks, cam, socket, grip, open, stage.height, alpha);
    }
    if since < 1620 {
        for offset in [0, 360, 720] {
            let at = through(since, offset, 900);
            if at > 0. && at < 1. {
                let x = socket.0 + w * (0.77 + 0.06 * at + 0.02 * (at * TAU).sin());
                let y = socket.1 + h * (0.38 - 0.32 * at);
                letter_z(marks, cam, (x, y), h * (0.048 + 0.055 * at), (at * PI).sin() * alpha);
            }
        }
    }
}

/// A Z, in strokes of light.
fn letter_z(marks: &mut Marks, cam: &Cam, (x, y): (f32, f32), size: f32, alpha: f32) {
    let stroke = Stroke { solid: 0.6, ..Stroke::light(INK, size * 0.07, size * 0.3, 0.55) };
    let (left, right, top, bottom) = (x, x + size * 0.8, y, y + size);
    marks.stroke(cam, (left, top), (right, top), stroke, alpha);
    marks.stroke(cam, (right, top), (left, bottom), stroke, alpha);
    marks.stroke(cam, (left, bottom), (right, bottom), stroke, alpha);
}

/// Where it is looking, once it is looking at all: about, then back, then
/// about again, on a clock of its own.
fn looking(since: u128) -> f32 {
    match since % 3240 {
        at if at < 240 => out_cubic(at as f32 / 240.),
        at if at < 860 => 1.,
        at if at < 1160 => 1. - 2. * out_cubic((at - 860) as f32 / 300.),
        at if at < 1640 => -1.,
        at if at < 1900 => -1. + 1.35 * out_cubic((at - 1640) as f32 / 260.),
        at if at < 2600 => 0.35,
        at if at < 2840 => 0.35 - 0.35 * out_cubic((at - 2600) as f32 / 240.),
        _ => 0.,
    }
}

/// The two jaws approach from opposite sides, meeting at the seam in
/// film.wgsl. All dimensions follow the eye even on a portrait output.
fn clamps(marks: &mut Marks, cam: &Cam, (x, y, w, h): (f32, f32, f32, f32), grip: f32, open: f32, screen: f32, alpha: f32) {
    let cx = x + w * 0.5;
    let seam = y + h * 0.54;
    let width = w * 0.265;
    let height = h * 0.052;
    let shaft = height * 0.57;
    let dark = hex(0x101924, 1.);
    let steel = Fill::down(hex(0xdce9f8, 1.), hex(0x394756, 1.)).rounded(height * 0.45).edged(dark, height * 0.07);
    let brass = Fill::down(hex(0xffe6a3, 1.), hex(0x82421a, 1.)).edged(dark, height * 0.04);
    for (side, travel) in [(-1., 0.36), (1., 0.275)] {
        let cy = seam + side * (h * travel * open + height * 0.6 + (1. - grip) * screen * 0.65);
        let end = if side < 0. { cy - screen } else { cy };
        for sign in [-1., 1.] {
            let pin = cx + sign * width * 0.39;
            marks.rect(cam, (pin - shaft * 0.5, end, shaft, screen), Fill::flat(dark), alpha);
            marks.rect(cam, (pin - shaft * 0.31, end, shaft * 0.55, screen), Fill::flat(hex(0x526576, 1.)), alpha);
            marks.rect(cam, (pin - shaft * 0.3, end, shaft * 0.12, screen), Fill::flat(hex(0xe4f0ff, 1.)), alpha);
        }
        let left = cx - width * 0.5;
        let shadow = Fill::flat(hex(0x060b16, 0.55)).rounded(height * 0.5).blurred(height * 0.46);
        marks.rect(cam, (left, cy - height * 0.31, width, height), shadow, alpha);
        marks.rect(cam, (left, cy - height * 0.5, width, height), steel, alpha);
        marks.rect(cam, (left + 0.03 * width, cy - height * 0.26, width * 0.94, height * 0.08), Fill::flat(INK), alpha);
        marks.rect(cam, (cx - 0.32 * width, cy + height * 0.04, width * 0.64, height * 0.21), Fill::flat(dark).rounded(height * 0.1), alpha);
        for sign in [-1., 1.] {
            let pin = (cx + sign * width * 0.39, cy);
            marks.oval(cam, pin, (height * 0.28, height * 0.28), brass, alpha);
            marks.oval(cam, pin, (height * 0.1, height * 0.1), Fill::flat(dark), alpha);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(now: u128) -> Vec<super::super::marks::Mark> {
        let stage = Stage::at(now, (1920., 1080.), 1.);
        let mut marks = Marks::with_room();
        lay(&stage, &mut marks, &Sparks::new());
        marks.list
    }

    #[test]
    fn every_act_has_something_in_it_and_no_frame_overflows() {
        let mut marks = Marks::with_room();
        let sparks = Sparks::new();
        for screen in [(1920., 1080.), (1080., 1920.), (3440., 1440.)] {
            for now in (0..super::super::OVER).step_by(17) {
                lay(&Stage::at(now, screen, 1.5), &mut marks, &sparks);
                assert!(marks.list.len() < super::super::marks::MOST, "{} marks at {now} ms", marks.list.len());
                for m in &marks.list {
                    assert!([m.at, m.across, m.first, m.second, m.p, m.q].into_iter().flatten().all(f32::is_finite), "at {now} ms on {screen:?}");
                }
            }
        }
        assert!(frame(0).is_empty());
        assert!(frame(super::super::OVER - 1).is_empty());
        // The busiest moment: the finale bursting over the city.
        let busiest = frame(SKY + 2400).len();
        assert!(busiest > 300, "the finale has its sparks: {busiest}");
        for (act, at) in [("star", 2000), ("flag", FLAG + 1500), ("night", SKY + 1300), ("face", FACE + 1500), ("waking", WAKE + 3000)] {
            assert!(frame(at).len() > 10, "the {act} is empty");
        }
    }

    #[test]
    fn every_burst_has_climbed_before_it_goes_and_is_seen_before_the_cut() {
        for (at, ..) in BURSTS {
            assert!(at >= CLIMB, "a rocket would have to leave before the night began");
            // The last is still burning when we cut away.
            assert!(SKY + at + 300 < FACE, "a burst that goes at {at} is cut before it is seen");
        }
    }

    #[test]
    fn the_pupils_are_stars_well_before_the_picture_goes() {
        // Whole, and held for a second and a half before the fade begins.
        assert!(WAKE + STARS + 750 + 1500 < super::super::TRACK, "the stars have a moment before the fade");
        assert!(STARS > 2240, "not before the eyes are open and looking");
    }

    #[test]
    fn the_star_is_drawn_whole_by_the_time_it_bursts() {
        let drawing = in_out_sine(through(1270, 220, 1050));
        assert!((drawing - 1.).abs() < 0.001);
    }
}
