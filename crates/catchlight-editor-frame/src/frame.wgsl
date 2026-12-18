// Overlay colours arrive sRGB-encoded with straight alpha and are blended
// premultiplied in those encoded values, as a browser composites SVG over a
// canvas. A target that encodes to sRGB itself is given linear values
// instead: opaque colours still land exactly, but blends happen in linear
// light.
override srgb_target: bool;

struct Frame {
    // Target pixels.
    size: vec2f,
    // Target pixels per logical pixel.
    scale: f32,
    // 0 plain, 1 dots, 2 checker.
    background: u32,
    canvas: vec4f,
    dots: vec4f,
    checker: vec4f,
    checker_alt: vec4f,
    // Where the frame's top-left sits in the target, in target pixels;
    // fragment positions are the target's, so patterns and the stage are
    // read from it.
    origin: vec2f,
}

@group(0) @binding(0) var<uniform> frame: Frame;

// The model's stage (premultiplied linear in an sRGB texture), or an image.
@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var picture_sampler: sampler;

fn encode(linear: vec3f) -> vec3f {
    let low = linear * 12.92;
    let high = 1.055 * pow(linear, vec3f(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3f(0.0031308));
}

fn decode(encoded: vec3f) -> vec3f {
    let low = encoded / 12.92;
    let high = pow((encoded + 0.055) / 1.055, vec3f(2.4));
    return select(high, low, encoded <= vec3f(0.04045));
}

// Premultiplied, sRGB-encoded colour as the target takes it.
fn finish(color: vec4f) -> vec4f {
    if (!srgb_target || color.a <= 0.0) {
        return color;
    }
    return vec4f(decode(color.rgb / color.a) * color.a, color.a);
}

// Target pixels, origin top-left and y down, to clip space.
fn clip_of(pixel: vec2f) -> vec4f {
    return vec4f(pixel.x / frame.size.x * 2.0 - 1.0, 1.0 - pixel.y / frame.size.y * 2.0, 0.0, 1.0);
}

// How much of the pixel centred at `x` the span `lo..hi` covers, by a
// one-pixel box filter. Empty when `hi < lo`.
fn span(lo: f32, hi: f32, x: f32) -> f32 {
    return clamp(min(hi, x + 0.5) - max(lo, x - 0.5), 0.0, 1.0);
}

struct Full {
    @builtin(position) position: vec4f,
}

@vertex
fn full_vertex(@builtin(vertex_index) index: u32) -> Full {
    let corner = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return Full(vec4f(corner * 2.0 - 1.0, 0.0, 1.0));
}

// In logical pixels, as the web editor's stage draws them.
const DOT_SPACING: f32 = 24.0;
const DOT_RADIUS: f32 = 0.7;
const CHECKER_TILE: f32 = 20.0;

@fragment
fn background(in: Full) -> @location(0) vec4f {
    let logical = (in.position.xy - frame.origin) / frame.scale;
    var color = frame.canvas.rgb;
    switch frame.background {
        case 1u: {
            // Each dot sits in the middle of its tile.
            let cell = logical - floor(logical / DOT_SPACING) * DOT_SPACING;
            let offset = (cell - DOT_SPACING * 0.5) * frame.scale;
            let cover = clamp(DOT_RADIUS * frame.scale - length(offset) + 0.5, 0.0, 1.0);
            color = mix(color, frame.dots.rgb, frame.dots.a * cover);
        }
        case 2u: {
            // The alternate colour fills each tile's top-right and
            // bottom-left quarters.
            let cell = logical - floor(logical / CHECKER_TILE) * CHECKER_TILE;
            let right = cell.x >= CHECKER_TILE * 0.5;
            let low = cell.y >= CHECKER_TILE * 0.5;
            color = select(frame.checker.rgb, frame.checker_alt.rgb, right != low);
        }
        default: {}
    }
    return finish(vec4f(color, 1.0));
}

// Transparent scene previews keep the checkerboard out of the blend passes.
@fragment
fn model(in: Full) -> @location(0) vec4f {
    var color = textureLoad(picture, vec2i(in.position.xy - frame.origin), 0);
    if (frame.background == 2u && color.a < 1.0) {
        let tile = floor((in.position.xy - frame.origin) / (frame.scale * CHECKER_TILE * 0.5));
        let alternate = (u32(tile.x + tile.y) & 1u) != 0u;
        let checker = select(frame.checker.rgb, frame.checker_alt.rgb, alternate);
        color = vec4f(color.rgb + (1.0 - color.a) * decode(checker), 1.0);
    }
    if (srgb_target) {
        return vec4f(color.rgb, 1.0);
    }
    return vec4f(encode(color.rgb), 1.0);
}

struct Shape {
    // Logical pixels; what each point means depends on `kind`.
    @location(0) a: vec2f,
    @location(1) b: vec2f,
    @location(2) c: vec2f,
    // Line: width. Rect: _, stroke width. Circle: radius, stroke width.
    @location(3) size: vec2f,
    @location(4) fill: vec4f,
    @location(5) stroke: vec4f,
    // 0 line, 1 triangle, 2 rect, 3 circle.
    @location(6) kind: u32,
}

struct Shaded {
    @builtin(position) position: vec4f,
    // Line: along and across it from its start. Circle: from its centre.
    // Otherwise the pixel itself. In target pixels.
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) kind: u32,
    @location(2) @interpolate(flat) p0: vec2f,
    @location(3) @interpolate(flat) p1: vec2f,
    @location(4) @interpolate(flat) p2: vec2f,
    @location(5) @interpolate(flat) size: vec2f,
    @location(6) @interpolate(flat) fill: vec4f,
    @location(7) @interpolate(flat) stroke: vec4f,
}

@vertex
fn shape_vertex(@builtin(vertex_index) index: u32, shape: Shape) -> Shaded {
    var quad = array(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
        vec2f(0.0, 0.0), vec2f(1.0, 1.0), vec2f(0.0, 1.0),
    );
    let k = quad[index];
    let p0 = shape.a * frame.scale;
    let p1 = shape.b * frame.scale;
    let p2 = shape.c * frame.scale;
    let size = shape.size * frame.scale;
    // One pixel past every edge, for the antialiased fringe.
    var pixel: vec2f;
    var local: vec2f;
    switch shape.kind {
        case 0u: {
            let along = p1 - p0;
            let len = length(along);
            let dir = select(vec2f(1.0, 0.0), along / len, len > 0.0);
            let normal = vec2f(-dir.y, dir.x);
            let reach = size.x * 0.5 + 1.0;
            local = vec2f(mix(-1.0, len + 1.0, k.x), mix(-reach, reach, k.y));
            pixel = p0 + dir * local.x + normal * local.y;
        }
        case 1u: {
            let lo = min(p0, min(p1, p2)) - 1.0;
            let hi = max(p0, max(p1, p2)) + 1.0;
            pixel = mix(lo, hi, k);
            local = pixel;
        }
        case 2u: {
            let grow = size.y * 0.5 + 1.0;
            pixel = mix(min(p0, p1) - grow, max(p0, p1) + grow, k);
            local = pixel;
        }
        default: {
            let reach = size.x + size.y * 0.5 + 1.0;
            local = mix(vec2f(-reach), vec2f(reach), k);
            pixel = p0 + local;
        }
    }
    return Shaded(clip_of(pixel), local, shape.kind, p0, p1, p2, size, shape.fill, shape.stroke);
}

// Signed distance from `p` to the triangle, negative inside.
fn triangle_distance(p: vec2f, p0: vec2f, p1: vec2f, p2: vec2f) -> f32 {
    let e0 = p1 - p0;
    let e1 = p2 - p1;
    let e2 = p0 - p2;
    let v0 = p - p0;
    let v1 = p - p1;
    let v2 = p - p2;
    let q0 = v0 - e0 * clamp(dot(v0, e0) / max(dot(e0, e0), 1e-12), 0.0, 1.0);
    let q1 = v1 - e1 * clamp(dot(v1, e1) / max(dot(e1, e1), 1e-12), 0.0, 1.0);
    let q2 = v2 - e2 * clamp(dot(v2, e2) / max(dot(e2, e2), 1e-12), 0.0, 1.0);
    let s = sign(e0.x * e2.y - e0.y * e2.x);
    let d = min(
        min(
            vec2f(dot(q0, q0), s * (v0.x * e0.y - v0.y * e0.x)),
            vec2f(dot(q1, q1), s * (v1.x * e1.y - v1.y * e1.x)),
        ),
        vec2f(dot(q2, q2), s * (v2.x * e2.y - v2.y * e2.x)),
    );
    return -sqrt(d.x) * sign(d.y);
}

@fragment
fn shape_fragment(in: Shaded) -> @location(0) vec4f {
    var fill_cover = 0.0;
    var stroke_cover = 0.0;
    switch in.kind {
        case 0u: {
            let half = in.size.x * 0.5;
            stroke_cover = span(0.0, length(in.p1 - in.p0), in.local.x) * span(-half, half, in.local.y);
        }
        case 1u: {
            fill_cover = clamp(0.5 - triangle_distance(in.local, in.p0, in.p1, in.p2), 0.0, 1.0);
        }
        case 2u: {
            let lo = min(in.p0, in.p1);
            let hi = max(in.p0, in.p1);
            let at = in.local;
            fill_cover = span(lo.x, hi.x, at.x) * span(lo.y, hi.y, at.y);
            // Centred on the edge, as SVG strokes are.
            let half = in.size.y * 0.5;
            let outer = span(lo.x - half, hi.x + half, at.x) * span(lo.y - half, hi.y + half, at.y);
            let inner = span(lo.x + half, hi.x - half, at.x) * span(lo.y + half, hi.y - half, at.y);
            stroke_cover = outer - inner;
        }
        default: {
            let distance = length(in.local);
            let radius = in.size.x;
            let half = in.size.y * 0.5;
            fill_cover = clamp(radius - distance + 0.5, 0.0, 1.0);
            stroke_cover = span(radius - half, radius + half, distance);
        }
    }
    let fill = in.fill.a * fill_cover;
    let stroke = in.stroke.a * stroke_cover;
    // The stroke over the fill.
    let color = vec4f(
        in.stroke.rgb * stroke + in.fill.rgb * fill * (1.0 - stroke),
        stroke + fill * (1.0 - stroke),
    );
    return finish(color);
}

struct Image {
    // The texture's top-left, top-right, bottom-right and bottom-left
    // corners, in logical pixels.
    @location(0) top_left: vec2f,
    @location(1) top_right: vec2f,
    @location(2) bottom_right: vec2f,
    @location(3) bottom_left: vec2f,
    @location(4) opacity: f32,
}

struct Textured {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) opacity: f32,
}

@vertex
fn image_vertex(@builtin(vertex_index) index: u32, image: Image) -> Textured {
    var corners = array(image.top_left, image.top_right, image.bottom_right, image.bottom_left);
    var uvs = array(vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0), vec2f(0.0, 1.0));
    var order = array(0u, 1u, 2u, 0u, 2u, 3u);
    let corner = order[index];
    return Textured(clip_of(corners[corner] * frame.scale), uvs[corner], image.opacity);
}

// Model textures hold premultiplied linear colour; drawn as the web editor
// draws them, straight sRGB under the image's opacity.
@fragment
fn image_fragment(in: Textured) -> @location(0) vec4f {
    let color = textureSample(picture, picture_sampler, in.uv);
    let alpha = color.a * in.opacity;
    if (srgb_target) {
        return vec4f(color.rgb * in.opacity, alpha);
    }
    if (color.a <= 0.0) {
        return vec4f(0.0);
    }
    let straight = encode(clamp(color.rgb / color.a, vec3f(0.0), vec3f(1.0)));
    return vec4f(straight * alpha, alpha);
}
