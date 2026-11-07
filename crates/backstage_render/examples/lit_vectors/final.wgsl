// The final pass: channels remapped to visible colour, and encoded for the
// display. Perception modes live here (ADR 0010).

struct Remap {
    // 0 is human colour, 1 is bee vision, and between blends.
    bee: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

@group(0) @binding(0) var<uniform> remap: Remap;
@group(0) @binding(1) var lit: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i & 1u) * 4.0 - 1.0;
    let y = f32(i >> 1u) * 4.0 - 1.0;
    return vec4(x, y, 0.0, 1.0);
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = textureLoad(lit, vec2<i32>(position.xy), 0);
    // Bees see ultraviolet, blue, and green, and no red. The usual false
    // colour shifts each down one: ultraviolet → red, blue → green, green → blue.
    let bee = vec3(texel.a, texel.b, texel.g);
    let shown = mix(texel.rgb, bee, remap.bee);
    return vec4(to_srgb(clamp(shown, vec3(0.0), vec3(1.0))), 1.0);
}
