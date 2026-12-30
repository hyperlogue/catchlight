// The renderer prepends MAX_TAPS.

struct Kernel {
    crop: vec2f,
    count: f32,
    pad: f32,
    taps: array<vec4f, MAX_TAPS>,
}

@group(0) @binding(2) var<uniform> kernel: Kernel;

@fragment
fn fs(in: Vertex) -> @location(0) vec4f {
    let uv = (in.uv - vec2f(0.5)) * kernel.crop + vec2f(0.5);
    var total = vec4f(0.0);
    for (var i = 0u; i < u32(kernel.count); i++) {
        let tap = kernel.taps[i];
        total += tap.z * textureSampleLevel(source, linear_sampler, uv + tap.xy, 0.0);
    }
    return total;
}
