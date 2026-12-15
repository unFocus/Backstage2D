// The final pass of a lit frame: light plus glow, tone-mapped and encoded
// for the display. Requires paint.wgsl.

@group(0) @binding(0) var lit: texture_2d<f32>;
@group(0) @binding(1) var bloom: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;
// x: bloom's strength; y: 1 shows the light pass's values as they are
// (a channel view), without glow or the tone map.
@group(0) @binding(3) var<uniform> params: vec4<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return fullscreen_position(i);
}

// Up to the knee, light shows as it is. Past it, the brightest channel rolls
// off towards 1 and the others keep their share of it, so hues hold; and
// light far past white burns towards white, as a hot glow does.
const KNEE: f32 = 0.8;

fn tone_map(c: vec3<f32>) -> vec3<f32> {
    let peak = max(c.r, max(c.g, c.b));
    if peak <= KNEE {
        return c;
    }
    let mapped = KNEE + (1.0 - KNEE) * (1.0 - exp(-(peak - KNEE) / (1.0 - KNEE)));
    let burn = clamp((peak - 1.0) / 4.0, 0.0, 1.0) * 0.7;
    return mix(c / peak, vec3(1.0), burn) * mapped;
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(lit));
    let light = textureLoad(lit, vec2<i32>(position.xy), 0).rgb;
    if params.y > 0.0 {
        return vec4(to_srgb(clamp(light, vec3(0.0), vec3(1.0))), 1.0);
    }
    let glow = textureSampleLevel(bloom, smooth_sampler, position.xy / size, 0.0).rgb * params.x;
    return vec4(to_srgb(clamp(tone_map(light + glow), vec3(0.0), vec3(1.0))), 1.0);
}
