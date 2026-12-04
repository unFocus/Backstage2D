// The art pass of a lit frame (ADR 0010): each item into four channels.
// Requires paint.wgsl.

struct Globals {
    viewport: vec2<f32>,
}

struct Relief {
    // Local coordinates of the map's corner, and 1 / its size in local units.
    origin: vec2<f32>,
    inverse_size: vec2<f32>,
}

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var<storage, read> paints: array<Paint>;
// Per paint: emission, gloss, shininess, and glass's refraction (-1: not glass).
@group(1) @binding(1) var<storage, read> surfaces: array<vec4<f32>>;
@group(1) @binding(2) var relief_map: texture_2d<f32>;
@group(1) @binding(3) var relief_sampler: sampler;
@group(1) @binding(4) var<uniform> relief: Relief;

struct VertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) paint: u32,
    // Per item: local → physical pixels, how it turns normals, its colour
    // transform, opacity, and how local heights become stage units.
    @location(2) m0: vec2<f32>,
    @location(3) m1: vec2<f32>,
    @location(4) m2: vec2<f32>,
    @location(5) n0: vec2<f32>,
    @location(6) n1: vec2<f32>,
    @location(7) multiply: vec4<f32>,
    @location(8) add: vec4<f32>,
    @location(9) opacity_height: vec2<f32>,
}

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) paint: u32,
    @location(2) @interpolate(flat) n0: vec2<f32>,
    @location(3) @interpolate(flat) n1: vec2<f32>,
    @location(4) @interpolate(flat) multiply: vec4<f32>,
    @location(5) @interpolate(flat) add: vec4<f32>,
    @location(6) @interpolate(flat) opacity_height: vec2<f32>,
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    let p = v.m0 * v.pos.x + v.m1 * v.pos.y + v.m2;
    var out: VertexOut;
    out.position = vec4(p.x / globals.viewport.x * 2.0 - 1.0, 1.0 - p.y / globals.viewport.y * 2.0, 0.0, 1.0);
    out.local = v.pos;
    out.paint = v.paint;
    out.n0 = v.n0;
    out.n1 = v.n1;
    out.multiply = v.multiply;
    out.add = v.add;
    out.opacity_height = v.opacity_height;
    return out;
}

struct Channels {
    // The colour as authored (sRGB), for lighting. A colour transform past
    // 1 is scaled back into range here, keeping its hue, and the excess
    // goes into the emission strength.
    @location(0) albedo: vec4<f32>,
    // Stage normal xy, height in stage units.
    @location(1) normal_height: vec4<f32>,
    // Emission strength (linear light per unit of albedo), gloss, shininess.
    @location(2) surface: vec4<f32>,
    // Glass: coverage, refraction / 64.
    @location(3) glass: vec4<f32>,
}

@fragment
fn fs_main(in: VertexOut) -> Channels {
    let texel = textureSampleLevel(relief_map, relief_sampler, (in.local - relief.origin) * relief.inverse_size, 0.0);
    let tilt = length(texel.xy);
    let turned = in.n0 * texel.x + in.n1 * texel.y;
    // Keep the tilt: a non-uniform scale shouldn't change how steep it is.
    let normal = select(vec2(0.0), normalize(turned) * tilt, tilt > 1e-4 && length(turned) > 1e-6);

    // Not clamped: a colour transform past 1 brightens what glows.
    let c = paint_color(paints[in.paint], in.local) * in.multiply + in.add;
    let alpha = clamp(c.a, 0.0, 1.0) * in.opacity_height.x;
    let surface = surfaces[in.paint];
    let rgb = max(c.rgb, vec3(0.0));
    let over = max(max(rgb.r, max(rgb.g, rgb.b)), 1.0);
    var out: Channels;
    out.albedo = vec4(rgb / over, alpha);
    out.normal_height = vec4(normal, texel.z * in.opacity_height.y, alpha);
    out.surface = vec4(surface.x * to_linear(vec3(over)).x, surface.y, surface.z, alpha);
    // Anything else drawn over glass covers it.
    let glass = vec4(1.0, clamp(surface.w / 64.0, 0.0, 1.0), 0.0, alpha);
    out.glass = select(vec4(0.0, 0.0, 0.0, alpha), glass, surface.w >= 0.0);
    return out;
}
