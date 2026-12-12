// The cinema, a mark at a time.
//
// Every mark is a quad: a centre and two half-axes on the screen, which say
// where the mark lies and how it is turned and stretched, and what it is.
// Each is worked out here, where it is drawn, from its own few numbers —
// including the procedural cloth and eyes. Only the coast and the supplied
// portrait are textures. Every frame is one instanced draw.
// Everything is premultiplied: a mark that covers what is behind it
// has alpha, and light that covers nothing is added to it with none.
//
// Written for Vulkan's own coordinates: y runs down the screen, and clip
// space the same way.

struct Film {
    size: vec2<f32>,
    // Seconds since the picture began, for what shimmers on its own.
    time: f32,
    // 1 where the surface encodes what it is given, which then has to be
    // linear light.
    linearise: f32,
};

var<immediate> film: Film;

@group(0) @binding(0) var portrait: texture_2d<f32>;
@group(0) @binding(1) var pixels: sampler;
@group(0) @binding(2) var coast: texture_2d<f32>;

// What the kinds are, as `marks.rs` numbers them.
const SHAPE: u32 = 0u;
const GLOW: u32 = 1u;
const STROKE: u32 = 2u;
const MOTE: u32 = 3u;
const CLOTH: u32 = 4u;
const SPRITE: u32 = 5u;
const EYE: u32 = 6u;
const SCENE: u32 = 7u;

struct Mark {
    // The centre, and the half-axis along the mark's own x.
    @location(0) at: vec4<f32>,
    // The half-axis along its own y, what kind it is, and how much of it
    // shows.
    @location(1) across: vec4<f32>,
    @location(2) first: vec4<f32>,
    @location(3) second: vec4<f32>,
    @location(4) p: vec4<f32>,
    @location(5) q: vec4<f32>,
};

struct Out {
    @builtin(position) position: vec4<f32>,
    // Where in the mark this is, in pixels along its own axes from its
    // centre.
    @location(0) local: vec2<f32>,
    // The screen pixel, for what is laid over the screen as a whole.
    @location(1) screen: vec2<f32>,
    @location(2) @interpolate(flat) half: vec2<f32>,
    @location(3) @interpolate(flat) kind_alpha: vec2<f32>,
    @location(4) @interpolate(flat) first: vec4<f32>,
    @location(5) @interpolate(flat) second: vec4<f32>,
    @location(6) @interpolate(flat) p: vec4<f32>,
    @location(7) @interpolate(flat) q: vec4<f32>,
};

@vertex
fn place(@builtin(vertex_index) corner: u32, mark: Mark) -> Out {
    let u = mark.at.zw;
    let v = mark.across.xy;
    let half = vec2(length(u), length(v));
    // Two pixels of room round every mark, for its edge to soften into.
    let grow = vec2(1.0) + 2.0 / max(half, vec2(0.001));
    let corner_at = vec2(f32(corner & 1u) * 2.0 - 1.0, f32(corner >> 1u) * 2.0 - 1.0) * grow;
    let screen = mark.at.xy + u * corner_at.x + v * corner_at.y;
    var out: Out;
    out.position = vec4(screen / film.size * 2.0 - 1.0, 0.0, 1.0);
    out.local = corner_at * half;
    out.screen = screen;
    out.half = half;
    out.kind_alpha = mark.across.zw;
    out.first = mark.first;
    out.second = mark.second;
    out.p = mark.p;
    out.q = mark.q;
    return out;
}

// -- Light and colour ------------------------------------------------------

fn decoded(colour: vec3<f32>) -> vec3<f32> {
    if film.linearise > 0.5 {
        return pow(max(colour, vec3(0.0)), vec3(2.2));
    }
    return colour;
}

/// `colour` covering `cover` of the pixel, premultiplied.
fn paint(colour: vec3<f32>, cover: f32) -> vec4<f32> {
    return vec4(decoded(colour) * cover, cover);
}

/// Light added to whatever is there, covering nothing.
fn shine(colour: vec3<f32>, amount: f32) -> vec4<f32> {
    return vec4(decoded(colour) * amount, 0.0);
}

/// `top` over `under`, both premultiplied.
fn over(top: vec4<f32>, under: vec4<f32>) -> vec4<f32> {
    return top + under * (1.0 - top.a);
}

/// How much of a pixel lies inside a distance of `d`, with an edge `soft`
/// pixels wide at the least. Every distance here is in the screen's own
/// pixels already, so the least is one.
fn inside(d: f32, soft: f32) -> f32 {
    let edge = max(1.0, soft);
    return clamp(0.5 - d / edge, 0.0, 1.0);
}

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

fn noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let at = fract(p);
    let smooth_at = at * at * (3.0 - 2.0 * at);
    let a = hash(cell);
    let b = hash(cell + vec2(1.0, 0.0));
    let c = hash(cell + vec2(0.0, 1.0));
    let d = hash(cell + vec2(1.0, 1.0));
    return mix(mix(a, b, smooth_at.x), mix(c, d, smooth_at.x), smooth_at.y);
}

// -- Distances -------------------------------------------------------------

fn round_box(p: vec2<f32>, half: vec2<f32>, radius: f32) -> f32 {
    let r = min(radius, min(half.x, half.y));
    let q = abs(p) - half + r;
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn ellipse(p: vec2<f32>, radii: vec2<f32>) -> f32 {
    let k0 = length(p / radii);
    let k1 = length(p / (radii * radii));
    return k0 * (k0 - 1.0) / max(k1, 0.00001);
}

/// A triangle with its points `r` from its centre, one straight up.
fn triangle(p_in: vec2<f32>, r: f32) -> f32 {
    let k = sqrt(3.0);
    var p = vec2(abs(p_in.x) - r * k * 0.5, -p_in.y + r * 0.5);
    if p.x + k * p.y > 0.0 {
        p = vec2(p.x - k * p.y, -k * p.x - p.y) / 2.0;
    }
    p.x = p.x - clamp(p.x, -r * k, 0.0);
    return -length(p) * sign(p.y);
}

/// The outline of the six-pointed star, `width` thick.
fn hexagram(p: vec2<f32>, r: f32, width: f32) -> f32 {
    let up = abs(triangle(p, r));
    let down = abs(triangle(vec2(p.x, -p.y), r));
    return min(up, down) - width * 0.5;
}

// -- The kinds -------------------------------------------------------------

/// A box or an oval, filled top to bottom, with an edge drawn round it.
/// p: corner radius, edge width, softness, 1 for an oval.
/// q: the edge's colour and how much of it shows.
fn shape(local: vec2<f32>, half: vec2<f32>, first: vec4<f32>, second: vec4<f32>, p: vec4<f32>, q: vec4<f32>) -> vec4<f32> {
    var d: f32;
    if p.w > 0.5 {
        d = ellipse(local, half);
    } else {
        d = round_box(local, half, p.x);
    }
    let along = clamp(local.y / half.y * 0.5 + 0.5, 0.0, 1.0);
    let fill = mix(first, second, along);
    var colour = paint(fill.rgb, fill.a * inside(d, p.z));
    if p.y > 0.0 {
        let ring = inside(abs(d + p.y * 0.5) - p.y * 0.5, p.z) * q.a;
        colour = over(paint(q.rgb, ring), colour);
    }
    return colour;
}

/// Light falling away from the middle.
/// first: its colour and strength. p.x: how quickly it falls away.
fn glow(local: vec2<f32>, half: vec2<f32>, first: vec4<f32>, p: vec4<f32>) -> vec4<f32> {
    let r2 = dot(local / half, local / half);
    let fade = exp(-r2 * p.x) * clamp(1.0 - r2, 0.0, 1.0);
    return shine(first.rgb, first.a * fade);
}

/// A stroke of light: a line with round ends, bright in its core and
/// glowing round it, drawn from one end to the other as far as `p.w` and
/// from as far as `p.z`.
/// first, second: the colour at the tail and at the head.
/// p: core radius, glow radius, from, to. q.x: how strong the glow is,
/// q.y: how much it covers rather than lights.
fn stroke(local: vec2<f32>, half: vec2<f32>, first: vec4<f32>, second: vec4<f32>, p: vec4<f32>, q: vec4<f32>) -> vec4<f32> {
    let reach = p.x + p.y;
    let length_half = max(half.x - reach, 0.0);
    // `from` and `to` are words WGSL keeps for itself.
    let start = -length_half + 2.0 * length_half * p.z;
    let end = -length_half + 2.0 * length_half * p.w;
    if end <= start {
        return vec4(0.0);
    }
    let x = clamp(local.x, start, end);
    let d = length(vec2(local.x - x, local.y)) - p.x;
    let along = (x + length_half) / (2.0 * length_half);
    let colour = mix(first, second, along);
    let core = inside(d, 0.0) * colour.a;
    let around = clamp(max(d, 0.0) / max(p.y, 0.001), 0.0, 1.0);
    let halo = (1.0 - around) * (1.0 - around) * q.x * colour.a * (1.0 - core);
    if q.y > 0.95 {
        // A polished blue face and a silver bevel. The light moves along
        // the metal independently of the point tracing the two triangles.
        let bevel = smoothstep(-0.25, -0.07, d / p.x);
        let glint = 1.0 - smoothstep(0.0, 0.14, abs(along - 0.5 - 0.7 * sin(film.time * 2.1)));
        let tilt = local.y / p.x;
        let steel = mix(vec3(0.04, 0.21, 0.54), vec3(0.58, 0.83, 1.0), clamp(0.46 - 0.53 * tilt + 0.4 * glint, 0.0, 1.0));
        let silver = vec3(0.66, 0.82, 1.0) * (0.9 + 0.29 * tilt);
        let face = mix(steel, silver, bevel) + vec3(0.47, 0.39, 0.22) * glint;
        return paint(face, core) + shine(vec3(0.18, 0.44, 1.0), halo * 0.76);
    }
    let hot = mix(colour.rgb, vec3(1.0), 0.33 * q.x);
    return vec4(decoded(hot) * core, core * q.y) + shine(colour.rgb, halo);
}

/// A mote out of focus: a disc of light, softer the further it is from the
/// plane in focus, with the faint bright rim a lens gives it.
/// first: its colour and strength. p.x: how far out of focus, p.y: rim.
fn mote(local: vec2<f32>, half: vec2<f32>, first: vec4<f32>, p: vec4<f32>) -> vec4<f32> {
    let r = length(local) / half.x;
    let edge = mix(0.12, 0.75, p.x);
    let disc = 1.0 - smoothstep(1.0 - edge, 1.0, r);
    let rim = smoothstep(1.0 - edge * 1.6, 1.0 - edge * 0.4, r) * disc * p.y;
    let body = disc * (0.55 + 0.45 * (1.0 - r * r));
    return shine(first.rgb, first.a * (body + rim * 0.8));
}

/// Undo a traveling fold in the projected cloth, then evaluate all the
/// printing and seams in coordinates attached to the fabric. The hoist
/// is pinned. Amplitude grows toward the free edge.
fn cloth(local: vec2<f32>, half: vec2<f32>, first: vec4<f32>, second: vec4<f32>, p: vec4<f32>, q: vec4<f32>) -> vec4<f32> {
    let size = 2.0 * half / (vec2(1.0) + p.zw);
    let uv = local / size + 0.5;
    let u = clamp(uv.x, 0.0, 1.0);
    let fold = u * 9.4 - p.x + 0.95 * uv.y + 0.48 * sin(uv.y * 3.2 + u * 4.0 - p.x * 0.32);
    let curl = u * 18.8 - p.x * 1.53 - uv.y * 1.82;
    let wave = sin(fold);
    let ripple = sin(curl);
    let drop = u * (1.0 - u) * 0.135;
    let st = vec2(uv.x + u * (0.03 + 0.029 * wave + 0.009 * ripple),
                  uv.y - drop - u * (p.y * wave + 0.018 * ripple + 0.011 * q.x));
    let seam = min(st, 1.0 - st) * size;
    let edge = min(seam.x, seam.y);
    if edge < -1.0 {
        return vec4(0.0);
    }
    let stripe = abs(abs(st.y - 0.5) - 0.3125) - 0.0625;
    let emblem = hexagram((st - 0.5) * size, size.y * 0.184, size.y * 0.026);
    let ink = inside(min(stripe * size.y, emblem), 1.4);

    // Tilt the normal towards a soft key light. Short tight pleats
    // originate at the ties and broaden out as they travel downwind.
    let pleat = (1.0 - u) * sin(uv.x * 39.0 - p.x * 0.58 + 3.8 * uv.y);
    let slope = cos(fold) + 0.38 * cos(curl) + 0.22 * pleat;
    let spec = max(0.0, 1.0 - abs(slope + 0.43));
    let tuck = sin(uv.x * 32.0 + abs(uv.y - 0.5) * 11.0 - 0.33 * p.x) * (1.0 - u) * (1.0 - u);
    let shadow = 0.80 + 0.135 * wave - 0.137 * slope + 0.039 * ripple - 0.08 * st.y + 0.039 * tuck;
    var cloth_colour = mix(first.rgb, second.rgb, ink) * shadow;
    cloth_colour += vec3(0.095, 0.13, 0.19) * (0.53 + 0.32 * pleat + spec * spec * q.y * 4.0);
    let hem = edge / size.y;
    cloth_colour *= 1.0 - 0.09 * (1.0 - smoothstep(0.007, 0.009, hem));
    cloth_colour += vec3(0.09 * inside(abs(edge - 0.01 * size.y) - 0.4, 1.0));
    // Stationary fibre grain, attenuated when the flag is in the distance.
    let thread = hash(floor(st * size * 0.77)) - 0.5;
    cloth_colour += vec3(thread * 0.024 * smoothstep(160.0, 450.0, size.y));
    return paint(cloth_colour, inside(-edge, 1.35));
}

fn sprite(local: vec2<f32>, half: vec2<f32>, first: vec4<f32>, p: vec4<f32>) -> vec4<f32> {
    let at = local / half * 0.5 + 0.5;
    if any(at < vec2(0.0)) || any(at > vec2(1.0)) {
        return vec4(0.0);
    }
    let texel = textureSampleLevel(portrait, pixels, at, 0.0);
    let size = vec2<f32>(textureDimensions(portrait));
    let beyond = textureSampleLevel(portrait, pixels, at + p.xy / size, 0.0).a;
    let rim = texel.a * (1.0 - beyond) * first.a;
    return texel + shine(first.rgb, rim);
}

/// Radial fibres, an amber collarette and a dark limbal ring. Only the
/// close-up resolves the fine fibres or needs the star pupil.
fn iris(uv: vec2<f32>, r: f32, base: vec3<f32>, hero: bool, star: f32, radius: f32) -> vec3<f32> {
    let edge = 1.0 - smoothstep(0.82, 1.0, r);
    var rgb = base * (0.25 + 0.6 * edge);
    var pupil = r - 0.36;
    if hero {
        let angle = atan2(uv.y, uv.x + 0.00001);
        let spoke = vec2(angle * 41.0 + sin(angle * 24.0 + r * 15.0) * 0.52, r * 3.4);
        let strands = noise(spoke) * 0.7 + noise(spoke * vec2(3.2, 1.8)) * 0.3;
        let ring = 1.0 - smoothstep(0.0, 0.17, abs(r - 0.46 - 0.13 * strands));
        let tint = mix(base, vec3(0.88, 0.62, 0.21), ring * 0.62);
        rgb = tint * (0.14 + edge * (0.08 + 1.22 * strands)) * (0.85 + 0.4 * uv.y);
        if star > 0.0 {
            let points = min(triangle(uv, 0.65), triangle(vec2(uv.x, -uv.y), 0.65));
            pupil = mix(pupil, points, star);
            rgb += vec3(0.4, 0.76, 1.0) * star * exp(-abs(pupil) * 15.0);
        }
    }
    let core = mix(rgb, vec3(0.007, 0.016, 0.036), inside(pupil * radius, 1.4));
    let line = inside((abs(pupil) - 0.009) * radius, 1.6);
    return core + vec3(0.78, 0.91, 1.0) * star * line;
}

/// p = lid opening, gaze x/y, close-up. q = blink and star transition.
/// The lid centre and travel are shared with the two jaws in acts.rs.
fn eye(local: vec2<f32>, half: vec2<f32>, first: vec4<f32>, second: vec4<f32>, p: vec4<f32>, q: vec4<f32>) -> vec4<f32> {
    let uv = local / half;
    let hero = p.w > 0.5;
    let x = uv.x * select(1.0, 1.18, hero);
    let arc = 1.0 - x * x;
    let seam = 0.08 - 0.132 * x * x - 0.041 * x;
    let open = p.x * (1.0 - q.x * 0.95);
    let y = uv.y - seam;
    let top = y + 0.72 * open * arc * (1.0 + 0.075 * x);
    let bottom = 0.55 * open * arc * (1.0 - 0.10 * x) - y;
    let margin = min(top, bottom);
    let lid = min(margin * half.y, (1.0 - abs(x)) * half.x);
    var result = vec4(0.0);
    if hero {
        let falloff = 1.0 - smoothstep(0.49, 1.0, dot(uv, uv));
        if falloff < 0.001 {
            return result;
        }
        let curve = max(0.0, arc);
        let crease = abs(top + (0.115 + 0.043 * x) * curve);
        let brow = max(0.0, 1.0 - abs(y + 0.34) * 2.2);
        let relief = 0.32 + 0.37 * curve - 0.22 * uv.x - 0.13 * brow;
        let bevel = 0.19 * exp(-abs(bottom + 0.043) * 29.0) - 0.24 * exp(-crease * 36.0);
        let fold = exp(-abs(bottom + 0.16 * curve) * 40.0);
        let pores = (hash(floor(uv * half)) - 0.5) * 0.065;
        let tone = second.rgb * vec3(0.81, 0.83, 0.97) * (relief + pores + bevel - 0.11 * fold);
        // Faint tapered hairs follow the curve, strongest on a shut lid.
        let root = hash(vec2(floor((x + top * x * 0.32) * 54.0), 0.0));
        let hairs = (1.0 - smoothstep(0.0, 0.09, abs(top))) * root * (1.0 - 0.45 * open);
        let lash = min(1.0, exp(-abs(margin) * 37.0) + hairs * 0.45) * smoothstep(0.0, 0.2, arc);
        let skin = mix(tone, vec3(0.025, 0.016, 0.026), lash);
        result = paint(skin, falloff);
    }
    if open < 0.001 || lid < -1.0 {
        return result;
    }
    let radius = half.y * 0.645;
    let gaze = vec2(p.y * half.x * 0.35, (0.01 + p.z * 0.29) * half.y);
    let lens = (local - gaze) / radius;
    let r = length(lens);
    let sphere = 1.0 - 0.39 * x * x - 0.24 * uv.y * uv.y;
    var white = mix(vec3(0.93, 0.92, 0.89), vec3(0.84, 0.49, 0.44), x * x * x * x) * sphere;
    if r * radius < radius + 1.5 {
        let pigment = iris(lens, r, first.rgb, hero, q.y, radius);
        white = mix(white, pigment, inside((r - 1.0) * radius, 2.8));
    }
    let shade = (0.40 + 0.60 * smoothstep(0.0, 0.38, top)) * (0.6 + 0.4 * smoothstep(0.0, 0.13, bottom));
    let tear = 0.3 * exp(-abs(bottom - 0.024) * 140.0) * max(0.0, arc);
    let glint = length(lens + vec2(0.425, 0.365));
    let pin = length(lens + vec2(0.245, 0.445));
    let catchlight = 0.93 * inside((glint - 0.112) * radius, 1.5) + 0.84 * inside((pin - 0.036) * radius, 1.4);
    let reflection = 0.12 * exp(-glint * glint * 5.5) + tear + catchlight;
    let rgb = white * shade + vec3(0.86, 0.94, 1.0) * reflection;
    return over(paint(rgb, inside(-lid, 1.6)), result);
}

/// p = waterfront mix, city exposure, light at the cut, slow pulse.
/// q = centre of the latest burst in pixels, radius, remaining energy.
fn scene(screen: vec2<f32>, first: vec4<f32>, second: vec4<f32>, p: vec4<f32>, q: vec4<f32>) -> vec4<f32> {
    let uv = screen / film.size;
    let pos = uv - vec2(0.5, 0.46);
    let d = dot(pos, pos);
    let key = pos.x + pos.y * 0.58;
    let beam = max(0.0, 1.0 - abs(key + 0.03 * p.w) * 3.0);
    let backlight = exp(-d * 9.0);
    var rgb = mix(first.rgb, vec3(0.114, 0.263, 0.439), backlight * (0.61 + 0.23 * p.w) + beam * beam * 0.16);
    if p.x > 0.0 {
        // Crop at the sides on portrait displays. On wide displays keep
        // the waterline in place while cropping the sky and foreground.
        let coast_size = vec2<f32>(textureDimensions(coast));
        let ratio = film.size.x / film.size.y * (coast_size.y / coast_size.x);
        let crop = min(vec2(1.0), vec2(ratio, 1.0 / ratio));
        var at = vec2(0.5, 0.787) + (uv - vec2(0.5, 0.75)) * crop;
        var light = vec3(0.0);
        if uv.y > 0.75 {
            let depth = smoothstep(0.75, 0.90, uv.y);
            let chop = noise(vec2(at.x * 24.0, at.y * 430.0 + film.time * 1.3));
            at.x += (chop - 0.5) * (0.001 + 0.009 * depth);
            let dx = (screen.x - q.x) / max(1.0, q.z) + (chop - 0.5) * 0.1;
            let reflection = exp(-dx * dx * (110.0 - 65.0 * depth)) * smoothstep(0.38, 0.84, chop);
            light = second.rgb * reflection * q.w * 0.88;
        } else if q.w > 0.0 {
            let delta = (screen - q.xy) / max(1.0, q.z);
            light = second.rgb * exp(-dot(delta, delta) * 4.5) * q.w * 0.26;
        }
        var coast_rgb = textureSampleLevel(coast, pixels, at, 0.0).rgb;
        if film.linearise > 0.5 {
            // An sRGB texture was already decoded by the sampler. Bring
            // it back to the palette's space before paint converts once.
            coast_rgb = pow(coast_rgb, vec3(1.0 / 2.2));
        }
        rgb = mix(rgb, coast_rgb * (0.58 + 0.55 * p.y) + light * p.y, p.x);
    }
    rgb += vec3(0.18, 0.29, 0.46) * p.z * backlight;
    let vignette = 1.0 - 0.51 * smoothstep(0.1, 0.49, d);
    let dither = (hash(floor(screen)) - 0.5) / 190.0;
    return paint(rgb * vignette + dither, 0.974);
}

@fragment
fn shade(in: Out) -> @location(0) vec4<f32> {
    let kind = u32(in.kind_alpha.x + 0.5);
    let alpha = in.kind_alpha.y;
    var colour = vec4(0.0);
    switch kind {
        case SHAPE: { colour = shape(in.local, in.half, in.first, in.second, in.p, in.q); }
        case GLOW: { colour = glow(in.local, in.half, in.first, in.p); }
        case STROKE: { colour = stroke(in.local, in.half, in.first, in.second, in.p, in.q); }
        case MOTE: { colour = mote(in.local, in.half, in.first, in.p); }
        case CLOTH: { colour = cloth(in.local, in.half, in.first, in.second, in.p, in.q); }
        case SPRITE: { colour = sprite(in.local, in.half, in.first, in.p); }
        case EYE: { colour = eye(in.local, in.half, in.first, in.second, in.p, in.q); }
        case SCENE: { colour = scene(in.screen, in.first, in.second, in.p, in.q); }
        default: {}
    }
    return colour * alpha;
}
