// Instanced quads: kind 0 = solid fill, 1 = mask glyph (tinted), 2 = color glyph.
// Colors are premultiplied, gamma space (egui's framebuffer is non-sRGB). Instance UVs are in
// atlas texels and normalized here, so growing the atlas never invalidates instances.
// The atlas has one mip level, so sampling is at an explicit level 0 (valid in non-uniform flow).
// Glyphs are cut on the CPU one cell past their span (ADR-0032), not at their cells: backgrounds are an earlier layer of the instance buffer.

// An unfocused pane is drawn `dim` of the way toward `dim_to` (the default background): every
// premultiplied color c becomes mix(c, dim_to * c.a, dim), so alpha is kept.
struct Uniforms {
    viewport: vec2<f32>,
    dim: f32,
    _pad: f32,
    dim_to: vec4<f32>,
};

@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(1) @binding(0) var<uniform> u: Uniforms;

struct Instance {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) kind: u32,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
    let p = inst.pos + corner * inst.size;
    var out: VOut;
    out.pos = vec4<f32>(p.x / u.viewport.x * 2.0 - 1.0, 1.0 - p.y / u.viewport.y * 2.0, 0.0, 1.0);
    let dims = vec2<f32>(textureDimensions(atlas));
    out.uv = mix(inst.uv.xy, inst.uv.zw, corner) / dims;
    out.color = inst.color;
    out.kind = inst.kind;
    return out;
}

fn dimmed(c: vec4<f32>) -> vec4<f32> {
    return mix(c, u.dim_to * c.a, u.dim);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    if in.kind == 0u {
        return dimmed(in.color);
    }
    let t = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0);
    if in.kind == 1u {
        return dimmed(in.color * t.a);
    }
    return dimmed(t);
}
