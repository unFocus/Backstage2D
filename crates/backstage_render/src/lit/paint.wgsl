// `tessellate::GpuPaint` and how a paint colours a point (as in scene.wgsl).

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

// sRGB as authored → linear light. Values past 1 (an HDR colour transform)
// keep rising.
fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

// A triangle covering the target.
fn fullscreen_position(i: u32) -> vec4<f32> {
    let x = f32(i & 1u) * 4.0 - 1.0;
    let y = f32(i >> 1u) * 4.0 - 1.0;
    return vec4(x, y, 0.0, 1.0);
}
