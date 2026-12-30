struct Kernel {
    axis: vec2f,
    sigma: f32,
    taps: f32,
    crop: vec2f,
    pad: vec2f,
}

@group(0) @binding(2) var<uniform> kernel: Kernel;

@fragment
fn fs(in: Vertex) -> @location(0) vec4f {
    let uv = (in.uv - vec2f(0.5)) * kernel.crop + vec2f(0.5);
    let unit = kernel.axis / vec2f(textureDimensions(source));
    var total = textureSampleLevel(source, linear_sampler, uv, 0.0);
    var weight = 1.0;
    let radius = i32(ceil(3.0 * kernel.sigma));
    let taps = i32(kernel.taps);
    for (var i = 1; i <= radius; i += taps) {
        let a = f32(i) / kernel.sigma;
        let b = f32(i + 1) / kernel.sigma;
        let w0 = exp(-0.5 * a * a);
        let w1 = select(0.0, exp(-0.5 * b * b), taps == 2 && i < radius);
        let w = w0 + w1;
        let shift = (f32(i) + w1 / max(w, 1.0e-20)) * unit;
        total += w * (textureSampleLevel(source, linear_sampler, uv - shift, 0.0) +
                      textureSampleLevel(source, linear_sampler, uv + shift, 0.0));
        weight += 2.0 * w;
    }
    return total / weight;
}
