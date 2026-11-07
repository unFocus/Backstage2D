// The art pass: one target per named channel (ADR 0010).

struct Globals {
    // Stage → physical pixels.
    view0: vec2<f32>,
    view1: vec2<f32>,
    view2: vec2<f32>,
    viewport: vec2<f32>,
}

struct Relief {
    origin: vec2<f32>,
    // 1 / (the map's size in local units).
    inverse_size: vec2<f32>,
}

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var relief_map: texture_2d<f32>;
@group(1) @binding(1) var relief_sampler: sampler;
@group(1) @binding(2) var<uniform> relief: Relief;

struct VertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
    // Per item: the transform, how it turns normals, and its channels.
    @location(2) m0: vec2<f32>,
    @location(3) m1: vec2<f32>,
    @location(4) m2: vec2<f32>,
    @location(5) n0: vec2<f32>,
    @location(6) n1: vec2<f32>,
    // Uniform scale, emission, uv.
    @location(7) params: vec3<f32>,
}

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) n0: vec2<f32>,
    @location(3) @interpolate(flat) n1: vec2<f32>,
    @location(4) @interpolate(flat) params: vec3<f32>,
}

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    let stage = in.m0 * in.pos.x + in.m1 * in.pos.y + in.m2;
    let px = globals.view0 * stage.x + globals.view1 * stage.y + globals.view2;
    let ndc = px / globals.viewport * 2.0 - 1.0;
    var out: VertexOut;
    out.position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
    out.local = in.pos;
    out.color = in.color;
    out.n0 = in.n0;
    out.n1 = in.n1;
    out.params = in.params;
    return out;
}

struct Channels {
    @location(0) color: vec4<f32>,
    // World normal xy, height in stage units.
    @location(1) normal_height: vec4<f32>,
    @location(2) emission: vec4<f32>,
    @location(3) uv: vec4<f32>,
}

@fragment
fn fs_main(in: VertexOut) -> Channels {
    let map_uv = (in.local - relief.origin) * relief.inverse_size;
    let texel = textureSampleLevel(relief_map, relief_sampler, map_uv, 0.0);
    let tilt = length(texel.xy);
    let turned = in.n0 * texel.x + in.n1 * texel.y;
    // Keep the tilt: a non-uniform scale shouldn't change how steep it is.
    let normal = select(vec2(0.0), normalize(turned) * tilt, tilt > 1e-4 && length(turned) > 1e-6);

    let alpha = in.color.a;
    var out: Channels;
    out.color = in.color;
    out.normal_height = vec4(normal, texel.z * in.params.x, alpha);
    out.emission = vec4(in.color.rgb * in.params.y, alpha);
    // The alpha travels for blending; an R8 target keeps only the red.
    out.uv = vec4(in.params.z, 0.0, 0.0, alpha);
    return out;
}
