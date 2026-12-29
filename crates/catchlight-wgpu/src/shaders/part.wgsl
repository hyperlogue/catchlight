// Everything a frame draws: parts, and composites blitted from their slots.
//
// Color textures hold premultiplied linear color, sRGB-encoded; the sampler
// decodes it, and every output is premultiplied.
//
// The renderer prepends two constants. They are not `override`s: iOS Safari
// fails to compile the vertex stage when one without a default is given a
// value.
//   PAGE: u32       parts in one binding of the table
//   BORDER: bool    whether to emulate a sampler's transparent border

struct Part {
    // Where the mesh's x axis, y axis and origin land in clip space. A blit's
    // map the viewport, one unit wide and high, to texture coordinates.
    x: vec4f,
    y: vec4f,
    origin: vec4f,
    // .a is the opacity.
    tint: vec4f,
    // .a is the mask threshold.
    screen_tint: vec4f,
}

@group(0) @binding(0) var<uniform> parts: array<Part, PAGE>;

@group(1) @binding(0) var t_color: texture_2d<f32>;
@group(1) @binding(1) var s_color: sampler;

// Both are the target's size, so a fragment reads its own pixel.
@group(2) @binding(0) var t_mask: texture_2d<f32>;
@group(2) @binding(1) var<uniform> mask_channel: vec4f;
@group(2) @binding(2) var t_behind: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) tint: vec4f,
    @location(2) @interpolate(flat) screen_tint: vec4f,
}

@vertex
fn vs_part(
    @location(0) rest: vec2f,
    @location(1) uv: vec2f,
    @location(2) index: u32,
    @location(3) deform: vec2f,
) -> Vertex {
    let part = parts[index];
    let at = rest + deform;
    let position = part.x * at.x + part.y * at.y + part.origin;
    return Vertex(position, uv, part.tint, part.screen_tint);
}

// One triangle that covers the viewport. GL lacks a first instance, so the
// first vertex says which part it is.
@vertex
fn vs_blit(@builtin(vertex_index) vertex: u32) -> Vertex {
    let part = parts[vertex / 3u];
    let corner = vec2f(f32((vertex % 3u) & 1u), f32((vertex % 3u) >> 1u)) * 2.0;
    let position = vec4f(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
    let uv = part.x.xy * corner.x + part.y.xy * corner.y + part.origin.xy;
    return Vertex(position, uv, part.tint, part.screen_tint);
}

fn sample(uv: vec2f) -> vec4f {
    let color = textureSample(t_color, s_color, uv);
    if (!BORDER) {
        return color;
    }
    // A clamped sampler would draw a faint ghost of an opaque texture edge
    // where a triangle's UVs reach it. Scale by how much of the bilinear
    // footprint is inside the texture, per axis.
    let size = vec2f(textureDimensions(t_color));
    let texel = uv * size;
    let inside = clamp(min(texel, size - texel) + 0.5, vec2f(0.0), vec2f(1.0));
    return color * (inside.x * inside.y);
}

fn shade(in: Vertex) -> vec4f {
    if (BORDER && any(in.uv != saturate(in.uv))) {
        discard;
    }
    let color = sample(in.uv);
    let screened = 1.0 - (1.0 - color.rgb) * (1.0 - in.screen_tint.rgb * color.a);
    return vec4f(screened * in.tint.rgb, color.a) * in.tint.a;
}

@fragment
fn fs_main(in: Vertex) -> @location(0) vec4f {
    return shade(in);
}

// Coverage: 1 where the part masks, nothing elsewhere. The blend state and
// write mask decide what a 1 does.
@fragment
fn fs_mask(in: Vertex) -> @location(0) vec4f {
    if (sample(in.uv).a <= in.screen_tint.a) {
        discard;
    }
    return vec4f(1.0);
}

// Blend modes no fixed-function state expresses. The fragment reads the pixel
// behind it from a copy and writes the final one.
//
// KHR_blend_equation_advanced with X = Y = Z = 1, on unpremultiplied operands
// (0 where alpha is 0):
//   R = f(Cs', Cd')*As*Ad + Cs'*As*(1-Ad) + Cd'*Ad*(1-As)
//   A = As + Ad - As*Ad
struct Operands {
    s: vec3f,
    d: vec3f,
    // Weights of the blend, the source alone and the destination alone.
    both: f32,
    source: f32,
    behind: f32,
}

fn unpremultiply(c: vec4f) -> vec3f {
    if (c.a < 0.001) {
        return vec3f(0.0);
    }
    return c.rgb / c.a;
}

fn operands(in: Vertex) -> Operands {
    let s = shade(in);
    let d = textureLoad(t_behind, vec2u(in.position.xy), 0);
    if (s.a < 0.001) {
        discard;
    }
    return Operands(unpremultiply(s), unpremultiply(d), s.a * d.a, s.a * (1.0 - d.a), d.a * (1.0 - s.a));
}

fn composite(o: Operands, blend: vec3f) -> vec4f {
    let rgb = saturate(blend) * o.both + o.s * o.source + o.d * o.behind;
    return vec4f(rgb, o.both + o.source + o.behind);
}

fn overlay(o: Operands) -> vec4f {
    let low = 2.0 * o.s * o.d;
    let high = 1.0 - 2.0 * (1.0 - o.s) * (1.0 - o.d);
    return composite(o, select(low, high, o.d >= vec3f(0.5)));
}

fn color_burn(o: Operands) -> vec4f {
    // A source of 0 burns everything to black.
    return composite(o, 1.0 - (1.0 - o.d) / max(o.s, vec3f(1.0e-4)));
}

fn linear_burn(o: Operands) -> vec4f {
    return composite(o, o.s + o.d - 1.0);
}

@fragment
fn fs_overlay(in: Vertex) -> @location(0) vec4f {
    return overlay(operands(in));
}

@fragment
fn fs_color_burn(in: Vertex) -> @location(0) vec4f {
    return color_burn(operands(in));
}

@fragment
fn fs_linear_burn(in: Vertex) -> @location(0) vec4f {
    return linear_burn(operands(in));
}

// The same four where no stencil clips them: one channel of a texture is 1
// inside the mask.
fn clip_to_mask(in: Vertex) {
    if (dot(textureLoad(t_mask, vec2u(in.position.xy), 0), mask_channel) < 0.5) {
        discard;
    }
}

@fragment
fn fs_main_clipped(in: Vertex) -> @location(0) vec4f {
    clip_to_mask(in);
    return shade(in);
}

@fragment
fn fs_overlay_clipped(in: Vertex) -> @location(0) vec4f {
    clip_to_mask(in);
    return overlay(operands(in));
}

@fragment
fn fs_color_burn_clipped(in: Vertex) -> @location(0) vec4f {
    clip_to_mask(in);
    return color_burn(operands(in));
}

@fragment
fn fs_linear_burn_clipped(in: Vertex) -> @location(0) vec4f {
    clip_to_mask(in);
    return linear_burn(operands(in));
}
