// Paints what lies past a circle, in one corner square of the target, over
// what the frame drew there, with gpui's half-pixel antialiasing.

struct Instance {
    // Target pixels: the square's left, top, right and bottom.
    @location(0) rect: vec4f,
    // Target pixels: the circle's centre and radius.
    @location(1) circle: vec3f,
    // Straight alpha, as the target takes it.
    @location(2) color: vec4f,
    // The target's size in pixels.
    @location(3) size: vec2f,
}

struct Varying {
    @builtin(position) position: vec4f,
    @location(0) circle: vec3f,
    @location(1) color: vec4f,
}

@vertex
fn corner_vertex(@builtin(vertex_index) index: u32, instance: Instance) -> Varying {
    let corner = array(vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0), vec2f(0.0, 1.0))[index];
    let pixel = mix(instance.rect.xy, instance.rect.zw, corner);
    var out: Varying;
    out.position = vec4f(pixel.x / instance.size.x * 2.0 - 1.0, 1.0 - pixel.y / instance.size.y * 2.0, 0.0, 1.0);
    out.circle = instance.circle;
    out.color = instance.color;
    return out;
}

@fragment
fn corner_fragment(in: Varying) -> @location(0) vec4f {
    let outside = distance(in.position.xy, in.circle.xy) - in.circle.z;
    return vec4f(in.color.rgb, in.color.a * clamp(outside + 0.5, 0.0, 1.0));
}
