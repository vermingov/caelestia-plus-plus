// A continuous double helix drawn with a single instanced strip pipeline.
// All distances are in device pixels. No offscreen glow or depth-of-field pass.
struct Scene {
    size: vec2<f32>,
    axis_origin: vec2<f32>,
    axis_direction: vec2<f32>,
    linearise: f32,
    spare: f32,
    deep: vec4<f32>,
    primary: vec4<f32>,
    hot: vec4<f32>,
};

var<immediate> scene: Scene;

const BALL: f32 = 0.0;
const PAIR: f32 = 1.0;
const LINK: f32 = 2.0;
const MOTE: f32 = 3.0;

fn finish(colour: vec3<f32>, alpha: f32) -> vec4<f32> {
    if scene.linearise > 0.5 {
        // Cubic sRGB decoding for swapchains which encode on store.
        let c = saturate(colour);
        return vec4<f32>(c * (c * (c * 0.305306 + 0.682171) + 0.012523), alpha);
    }
    return vec4<f32>(colour, alpha);
}

@vertex
fn cover(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(index & 1u) * 4 - 1);
    let y = f32(i32(index >> 1u) * 4 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}

// A soft pool of light along the camera axis. The low-amplitude screen-space
// dither is stationary, so dark gradients stay smooth at any refresh rate.
@fragment
fn backdrop(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let p = (at.xy - scene.axis_origin) / min(scene.size.x, scene.size.y);
    let d = scene.axis_direction;
    let across = dot(p, vec2<f32>(d.y, -d.x));
    let along = dot(p, d);
    let field = saturate(1.0 - 2.9 * across * across - 0.87 * along * along);
    let glow = field * field;
    let drift = saturate(0.5 + 0.85 * along + 0.6 * across);
    let haze = mix(scene.deep.rgb, scene.deep.brg, drift * 0.38);
    let sky = vec3<f32>(0.008, 0.012, 0.032) + 0.04 * scene.deep.rgb + haze * (0.32 * glow);
    let noise = fract(52.982 * fract(dot(at.xy, vec2<f32>(0.06711056, 0.00583715))));
    return finish(sky + (noise - 0.5) * 0.005, 1.0);
}

struct Shape {
    @location(0) head: vec4<f32>,
    @location(1) tail: vec4<f32>,
    @location(2) first: vec4<f32>,
    @location(3) second: vec4<f32>,
};

struct Covered {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) first: vec4<f32>,
    @location(1) @interpolate(flat) second: vec4<f32>,
    // Signed local coordinates, radius and optical softness.
    @location(2) local: vec4<f32>,
    // Projected normal, half length and depth illumination.
    @location(3) lens: vec4<f32>,
};

@vertex
fn outline(@builtin(vertex_index) corner: u32, shape: Shape) -> Covered {
    let past = (corner & 1u) == 1u;
    let side = select(-1.0, 1.0, (corner & 2u) == 2u);
    let endpoint = select(shape.head, shape.tail, past);
    let k = shape.first.w;
    let radius = endpoint.z;
    let softness = 0.80 + 0.49 * endpoint.w;
    var span = radius + softness;
    var local = vec2<f32>(0.0);
    var lens = vec4<f32>(0.0);
    var pos = endpoint.xy;
    if k == LINK {
        let section = select(shape.first.xyz, shape.second.xyz, past);
        pos += section.xy * (side * span);
        local.y = side * span;
        lens = vec4<f32>(section.xy, 0.0, section.z);
    } else if k == PAIR {
        let axis = shape.tail.xy - shape.head.xy;
        let length_px = max(length(axis), 0.001);
        let direction = axis / length_px;
        let normal = vec2<f32>(-direction.y, direction.x);
        let sign_end = select(-1.0, 1.0, past);
        pos += (normal * side + direction * sign_end) * span;
        local = vec2<f32>(sign_end * (0.5 * length_px + span), side * span);
        lens = vec4<f32>(normal, 0.5 * length_px, 1.0);
    } else {
        if k == BALL {
            span += radius * 0.54;
        }
        local = vec2<f32>(select(-span, span, past), side * span);
        pos += local;
    }
    let clip = pos / scene.size * 2.0 - 1.0;
    return Covered(vec4<f32>(clip, 0.0, 1.0), shape.first, shape.second, vec4<f32>(local, radius, softness), lens);
}

// Narrow studio reflections across the two curved faces. Power-of-two lobes
// give a hard specular core and a much wider reflected fill.
fn band(x: f32) -> f32 {
    let f = saturate(1.0 - x * x);
    return f * f;
}

@fragment
fn shade(c: Covered) -> @location(0) vec4<f32> {
    let kind = c.first.w;
    let p = c.local.xy;
    let radius = max(c.local.z, 0.001);
    let soft = c.local.w;
    let spread = radius / (radius + soft - 0.8);
    if kind == MOTE {
        let delta = p / (radius + soft);
        let disc = saturate(1.0 - dot(delta, delta));
        let light = c.second.w * (0.28 + 0.72 * spread) * disc * (0.45 + 0.55 * disc);
        return finish(c.first.rgb * light, light * 0.30);
    }
    if kind == LINK {
        let u = p.y / radius;
        let edge = 1.0 - smoothstep(radius - soft, radius + soft, abs(p.y));
        let normal = c.lens.xy;
        let tilt = dot(normal, vec2<f32>(-0.64, -0.768));
        let key = tilt * 0.57;
        let colour = scene.primary.rgb;
        // The opposite strand picks up a second, adjacent wavelength.
        let hue = colour + (c.second.w - 0.5) * 0.94 * (colour.brg - colour.gbr);
        let ink = mix(scene.deep.rgb, saturate(hue), 0.82);
        let shine = band((u - key) * 5.2);
        let bevel = band((abs(u) - 0.85) * 7.0);
        let wire = band((u + key + 0.12) * 13.0);
        let backlight = band(u * 1.25) * 0.38;
        let gleam = mix(scene.hot.rgb, vec3<f32>(1.0), 0.63);
        var lit = ink * (0.33 + backlight + 0.38 * tilt * u);
        lit += gleam * (shine * 0.81 + bevel * 0.67 + wire * 0.37) * spread;
        lit *= c.lens.w;
        let alpha = edge * (0.58 + 0.42 * spread);
        return finish(lit * alpha, alpha);
    }
    if kind == PAIR {
        let cap = max(abs(p.x) - c.lens.z, 0.0);
        let r = sqrt(cap * cap + p.y * p.y);
        let edge = 1.0 - smoothstep(radius - soft, radius + soft, r);
        let u = p.y / radius;
        let diffuse = saturate(0.66 - u * u * 0.36 - 0.38 * u);
        let base = select(c.first.rgb, c.second.rgb, p.x > 0.0);
        let seam = smoothstep(0.0, 0.42 * radius + soft, abs(p.x));
        let end = saturate((c.lens.z - abs(p.x)) / (2.8 * radius));
        let alpha = edge * (0.52 + 0.48 * spread);
        let colour = base * (0.22 + 0.65 * diffuse + 0.57 * band((u + 0.4) * 4.0) * spread);
        return finish(colour * (0.46 + 0.54 * seam) * (0.6 + 0.4 * end) * alpha, alpha);
    }
    // A small clear bead clasps each rung. Only these pixels need a
    // spherical normal, a point highlight and a tight bloom.
    let apart = length(p);
    let edge = 1.0 - smoothstep(radius - soft, radius + soft, apart);
    let xy = p / radius;
    let z = sqrt(max(1.0 - dot(xy, xy), 0.0));
    let light = saturate(dot(xy, vec2<f32>(-0.46, -0.61)) + 0.64 * z);
    let rim = band((apart / radius - 0.87) * 6.7);
    let spot = xy + vec2<f32>(0.29, 0.38);
    let spec = saturate(1.0 - 8.0 * dot(spot, spot));
    let focus = spread * spread;
    let caustic = band((xy.y - 0.63 + 0.45 * xy.x * xy.x) * 6.0) * saturate(1.0 - 1.5 * xy.x * xy.x);
    let body = c.first.rgb * (0.14 + 0.56 * light + (0.86 * rim + 0.68 * caustic) * focus);
    let shine = (spec * spec + 0.36 * (rim + caustic) * light) * focus;
    let alpha = edge * spread;
    let halo = saturate(1.0 - apart / (radius * 1.54 + soft));
    return finish((body + shine) * alpha + c.first.rgb * halo * halo * 0.22, alpha);
}
