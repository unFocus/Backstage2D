// The lighting pass of a lit frame: channels and lights → linear light.
// Requires paint.wgsl.

struct Light {
    // Stage coordinates, height above the stage, and where it has dimmed to
    // half (stage units).
    position: vec2<f32>,
    height: f32,
    radius: f32,
    // Linear, times its intensity.
    color: vec4<f32>,
}

struct Lighting {
    // Physical pixels → stage.
    inverse0: vec2<f32>,
    inverse1: vec2<f32>,
    inverse2: vec2<f32>,
    count: u32,
    exposure: f32,
    // Linear.
    ambient: vec4<f32>,
    // What to write (DE-51): 0 light; 1 height, 2 normals, 3 materials, as
    // they are (the final pass leaves them be).
    view: u32,
}

// Heights at or above this many stage units show as white in the height view.
const HEIGHT_RANGE: f32 = 32.0;

// A channel view's colour, as display values (encoded back by the final pass).
fn channel_view(albedo: vec3<f32>, normal_height: vec4<f32>, surface: vec4<f32>, glass: f32) -> vec3<f32> {
    switch lighting.view {
        case 1u: {
            return vec3(clamp(normal_height.z / HEIGHT_RANGE, 0.0, 1.0));
        }
        case 2u: {
            let tilt = normal_height.xy;
            let z = sqrt(max(1.0 - dot(tilt, tilt), 0.0));
            return vec3(tilt * 0.5 + 0.5, z);
        }
        default: {
            // Emission red, gloss green, glass blue, over the art in grey.
            let grey = dot(albedo, vec3(0.2126, 0.7152, 0.0722));
            let marks = clamp(vec3(surface.x, surface.y, glass), vec3(0.0), vec3(1.0));
            return vec3(grey * 0.4) + marks * 0.6;
        }
    }
}

@group(0) @binding(0) var<uniform> lighting: Lighting;
@group(0) @binding(1) var<storage, read> lights: array<Light>;
@group(0) @binding(2) var albedo_channel: texture_2d<f32>;
@group(0) @binding(3) var normal_height_channel: texture_2d<f32>;
// Emission strength, gloss, shininess.
@group(0) @binding(4) var surface_channel: texture_2d<f32>;
@group(0) @binding(5) var glass_channel: texture_2d<f32>;
// The lit backdrop that glass shows (black while lighting the backdrop itself).
@group(0) @binding(6) var backdrop: texture_2d<f32>;
@group(0) @binding(7) var smooth_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return fullscreen_position(i);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let albedo = to_linear(textureLoad(albedo_channel, pixel, 0).rgb);
    let normal_height = textureLoad(normal_height_channel, pixel, 0);
    let surface = textureLoad(surface_channel, pixel, 0);
    let emission = albedo * surface.x;
    let gloss = surface.y;
    let shininess = max(surface.z, 1.0);
    if lighting.view != 0u {
        let albedo_shown = textureLoad(albedo_channel, pixel, 0).rgb;
        let glass_amount = textureLoad(glass_channel, pixel, 0).r;
        let shown = channel_view(albedo_shown, normal_height, surface, glass_amount);
        return vec4(to_linear(shown), 1.0);
    }

    let p = lighting.inverse0 * position.x + lighting.inverse1 * position.y + lighting.inverse2;
    let tilt = normal_height.xy;
    let normal = vec3(tilt, sqrt(max(1.0 - dot(tilt, tilt), 0.0)));
    var received = lighting.ambient.rgb;
    var highlight = vec3(0.0);
    for (var i = 0u; i < lighting.count; i += 1u) {
        let light = lights[i];
        let to_light = vec3(light.position - p, light.height - normal_height.z);
        let distance = max(length(to_light), 1e-4);
        let l = to_light / distance;
        let ratio = distance / light.radius;
        let falloff = 1.0 / (1.0 + ratio * ratio);
        received += light.color.rgb * max(dot(normal, l), 0.0) * falloff;
        if gloss > 0.0 {
            // Blinn-Phong, seen from straight in front.
            let half_way = normalize(l + vec3(0.0, 0.0, 1.0));
            highlight += light.color.rgb * pow(max(dot(normal, half_way), 0.0), shininess) * falloff;
        }
    }
    // Emission ignores the darkness. The brighter of lit colour and
    // emission, not their sum, so light falling on a glowing surface can't
    // wash it out of its own hue (ADR 0010's findings).
    let lit = max(albedo * received, emission) + highlight * gloss;

    // Glass: the backdrop, bent by the surface's tilt and filtered by its
    // colour, with its own highlights and glow.
    let glass = textureLoad(glass_channel, pixel, 0);
    var shown = lit * lighting.exposure;
    if glass.r > 0.0 {
        // Physical pixels per stage unit.
        let fit = 1.0 / max(length(lighting.inverse0), 1e-6);
        let bend = glass.g / glass.r * 64.0 * fit;
        let size = vec2<f32>(textureDimensions(backdrop));
        let behind = textureSampleLevel(backdrop, smooth_sampler, (position.xy + tilt * bend) / size, 0.0).rgb;
        let through = max(behind * albedo, emission * lighting.exposure) + highlight * gloss * lighting.exposure;
        shown = mix(shown, through, glass.r);
    }
    return vec4(shown, 1.0);
}
