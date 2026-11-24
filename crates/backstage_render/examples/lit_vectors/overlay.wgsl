// The stats overlay: one quad per glyph, plus a backing box, cut from a font
// atlas texel by texel so it stays crisp.

struct Screen {
    size: vec2<f32>,
    _pad: vec2<f32>,
}

@group(0) @binding(0) var<uniform> screen: Screen;
@group(0) @binding(1) var font: texture_2d<f32>;

struct QuadIn {
    @builtin(vertex_index) corner: u32,
    // Pixels: x, y, width, height.
    @location(0) rect: vec4<f32>,
    // Atlas texels: x, y, width, height.
    @location(1) texels: vec4<f32>,
    @location(2) color: vec4<f32>,
}

struct QuadOut {
    @builtin(position) position: vec4<f32>,
    @location(0) texel: vec2<f32>,
    @location(1) @interpolate(flat) cell: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_main(in: QuadIn) -> QuadOut {
    // Two triangles: (0,0) (1,0) (0,1), (0,1) (1,0) (1,1).
    var corners = array(vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0));
    let corner = corners[in.corner];
    let pixel = in.rect.xy + corner * in.rect.zw;
    let ndc = pixel / screen.size * 2.0 - 1.0;
    var out: QuadOut;
    out.position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
    out.texel = in.texels.xy + corner * in.texels.zw;
    out.cell = in.texels;
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: QuadOut) -> @location(0) vec4<f32> {
    let texel = clamp(floor(in.texel), in.cell.xy, in.cell.xy + in.cell.zw - 1.0);
    let coverage = textureLoad(font, vec2<i32>(texel), 0).r;
    if coverage == 0.0 {
        discard;
    }
    return vec4(in.color.rgb, in.color.a * coverage);
}
