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
@group(1) @binding(3) var<storage, read> paints: array<Paint>;

// `tessellate::GpuPaint`, as in the engine's scene.wgsl.
struct Paint {
    kind: u32,        // 0 solid, 1 linear, 2 radial
    stop_count: u32,
    radius: f32,
    _pad: f32,
    p0: vec2<f32>,
    p1: vec2<f32>,
    stops: array<vec4<f32>, 8>,
    offsets: array<vec4<f32>, 2>,
}

fn stop_offset(p: Paint, i: u32) -> f32 {
    return p.offsets[i / 4u][i % 4u];
}

fn paint_color(p: Paint, local: vec2<f32>) -> vec4<f32> {
    if p.kind == 0u || p.stop_count <= 1u {
        return p.stops[0];
    }
    var t: f32;
    if p.kind == 1u {
        let d = p.p1 - p.p0;
        t = dot(local - p.p0, d) / max(dot(d, d), 1e-12);
    } else {
        t = length(local - p.p0) / max(p.radius, 1e-6);
    }
    t = clamp(t, 0.0, 1.0);
    if t <= stop_offset(p, 0u) {
        return p.stops[0];
    }
    for (var i = 1u; i < p.stop_count; i++) {
        let hi = stop_offset(p, i);
        if t <= hi {
            let lo = stop_offset(p, i - 1u);
            return mix(p.stops[i - 1u], p.stops[i], (t - lo) / max(hi - lo, 1e-6));
        }
    }
    return p.stops[p.stop_count - 1u];
}

struct VertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) paint: u32,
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
    @location(1) @interpolate(flat) paint: u32,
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
    out.paint = in.paint;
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

    let color = paint_color(paints[in.paint], in.local);
    let alpha = color.a;
    var out: Channels;
    out.color = color;
    out.normal_height = vec4(normal, texel.z * in.params.x, alpha);
    out.emission = vec4(color.rgb * in.params.y, alpha);
    // The alpha travels for blending; an R8 target keeps only the red.
    out.uv = vec4(in.params.z, 0.0, 0.0, alpha);
    return out;
}
