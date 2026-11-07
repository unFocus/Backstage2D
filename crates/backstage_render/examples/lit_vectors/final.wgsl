// The final pass: channels remapped to visible colour, and encoded for the
// display. Perception modes live here (ADR 0010).

struct Remap {
    // 0 is human colour, 1 is bee vision, and between blends.
    bee: f32,
    // 0 lit, 1 albedo, 2 normal map, 3 all three side by side.
    mode: f32,
    // Side by side: each panel's width, in pixels.
    panel_width: f32,
    _pad: f32,
}

@group(0) @binding(0) var<uniform> remap: Remap;
@group(0) @binding(1) var lit: texture_2d<f32>;
@group(0) @binding(2) var color_channel: texture_2d<f32>;
@group(0) @binding(3) var normal_height_channel: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i & 1u) * 4.0 - 1.0;
    let y = f32(i >> 1u) * 4.0 - 1.0;
    return vec4(x, y, 0.0, 1.0);
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

// Lit colour, remapped and encoded for the display.
fn lit_view(pixel: vec2<i32>) -> vec3<f32> {
    let texel = textureLoad(lit, pixel, 0);
    // Bees see ultraviolet, blue, and green, and no red. The usual false
    // colour shifts each down one: ultraviolet → red, blue → green, green → blue.
    let bee = vec3(texel.a, texel.b, texel.g);
    let shown = mix(texel.rgb, bee, remap.bee);
    return to_srgb(clamp(shown, vec3(0.0), vec3(1.0)));
}

// The channel as authored: its values are already what a display should show.
fn albedo_view(pixel: vec2<i32>) -> vec3<f32> {
    return textureLoad(color_channel, pixel, 0).rgb;
}

// As a normal map file stores it: flat is (0.5, 0.5, 1), and green points up.
fn normal_view(pixel: vec2<i32>) -> vec3<f32> {
    let tilt = textureLoad(normal_height_channel, pixel, 0).xy;
    let z = sqrt(max(1.0 - dot(tilt, tilt), 0.0));
    return vec3(tilt.x, -tilt.y, z) * 0.5 + 0.5;
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var pixel = vec2<i32>(position.xy);
    var mode = i32(remap.mode);
    if mode == 3 {
        // Albedo, normal map, and lit, left to right.
        let width = i32(remap.panel_width);
        let panel = pixel.x / width;
        pixel.x -= panel * width;
        mode = (panel + 1) % 3;
    }
    if mode == 1 {
        return vec4(albedo_view(pixel), 1.0);
    }
    if mode == 2 {
        return vec4(normal_view(pixel), 1.0);
    }
    return vec4(lit_view(pixel), 1.0);
}
