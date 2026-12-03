// Bloom: what's past the threshold, halved in size step by step, then
// added back up the chain (a dual filter). Requires paint.wgsl.

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;
// x: the threshold, in linear light.
@group(0) @binding(2) var<uniform> params: vec4<f32>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VertexOut {
    var out: VertexOut;
    out.position = fullscreen_position(i);
    out.uv = vec2(out.position.x * 0.5 + 0.5, 0.5 - out.position.y * 0.5);
    return out;
}

fn at(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(source, smooth_sampler, uv, 0.0).rgb;
}

// Four bilinear taps around the centre, which weighs most.
fn down(uv: vec2<f32>) -> vec3<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(source));
    return (at(uv) * 4.0 + at(uv + vec2(-t.x, -t.y)) + at(uv + vec2(t.x, -t.y)) + at(uv + vec2(-t.x, t.y))
        + at(uv + vec2(t.x, t.y))) / 8.0;
}

// The first step keeps only light past the threshold, keeping its hue.
@fragment
fn fs_prefilter(in: VertexOut) -> @location(0) vec4<f32> {
    let c = down(in.uv);
    let peak = max(c.r, max(c.g, c.b));
    let kept = max(peak - params.x, 0.0) / max(peak, 1e-4);
    return vec4(c * kept, 1.0);
}

@fragment
fn fs_down(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4(down(in.uv), 1.0);
}

// A tent over the smaller level, added onto the larger one.
@fragment
fn fs_up(in: VertexOut) -> @location(0) vec4<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(source));
    var sum = at(in.uv) * 4.0;
    sum += (at(in.uv + vec2(-t.x, 0.0)) + at(in.uv + vec2(t.x, 0.0)) + at(in.uv + vec2(0.0, -t.y))
        + at(in.uv + vec2(0.0, t.y))) * 2.0;
    sum += at(in.uv + vec2(-t.x, -t.y)) + at(in.uv + vec2(t.x, -t.y)) + at(in.uv + vec2(-t.x, t.y))
        + at(in.uv + vec2(t.x, t.y));
    return vec4(sum / 16.0, 1.0);
}
