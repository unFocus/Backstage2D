// The lighting pass: channels and lights → linear light. Alpha carries the
// lit ultraviolet, for the final pass.

struct Light {
    // Stage x, y, and its height above the plane.
    position: vec3<f32>,
    // The distance at which it has dimmed to half.
    radius: f32,
    color: vec3<f32>,
    _pad: f32,
}

struct Lighting {
    // Physical pixels → stage.
    inverse0: vec2<f32>,
    inverse1: vec2<f32>,
    inverse2: vec2<f32>,
    unlit: f32,
    _pad: f32,
    ambient: vec4<f32>,
    lights: array<Light, 2>,
}

@group(0) @binding(0) var<uniform> lighting: Lighting;
@group(0) @binding(1) var color_channel: texture_2d<f32>;
@group(0) @binding(2) var normal_height_channel: texture_2d<f32>;
@group(0) @binding(3) var emission_channel: texture_2d<f32>;
@group(0) @binding(4) var uv_channel: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i & 1u) * 4.0 - 1.0;
    let y = f32(i >> 1u) * 4.0 - 1.0;
    return vec4(x, y, 0.0, 1.0);
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let albedo = to_linear(textureLoad(color_channel, pixel, 0).rgb);
    let normal_height = textureLoad(normal_height_channel, pixel, 0);
    let emission = to_linear(min(textureLoad(emission_channel, pixel, 0).rgb, vec3(1.0)));
    let uv = textureLoad(uv_channel, pixel, 0).r;

    if lighting.unlit > 0.5 {
        return vec4(albedo, uv);
    }

    let p = lighting.inverse0 * position.x + lighting.inverse1 * position.y + lighting.inverse2;
    let tilt = normal_height.xy;
    let normal = vec3(tilt, sqrt(max(1.0 - dot(tilt, tilt), 0.0)));
    var received = lighting.ambient.rgb;
    for (var i = 0; i < 2; i += 1) {
        let light = lighting.lights[i];
        if light.radius <= 0.0 {
            continue;
        }
        let to_light = vec3(light.position.xy - p, light.position.z - normal_height.z);
        let distance = length(to_light);
        let falloff = 1.0 / (1.0 + (distance / light.radius) * (distance / light.radius));
        received += light.color * max(dot(normal, to_light / distance), 0.0) * falloff;
    }
    let brightness = dot(received, vec3(0.2126, 0.7152, 0.0722));
    // Emission ignores the darkness. The brighter of the two, not their sum,
    // so that light falling on a glowing surface can't clip it away from its
    // own hue.
    return vec4(max(albedo * received, emission), uv * brightness);
}
