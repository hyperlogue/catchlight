//! Lazy plane filters. Each pipeline compiles only on its first defocused frame.
use super::{BlurMode, BlurTier, CompositeTexture, PartUniform, WgpuRenderer};

#[derive(Default)]
pub(super) struct Filters {
    gaussian: Option<Filter>,
    disk: Option<Filter>,
}

impl Filters {
    pub(super) fn get(&mut self, base: &WgpuRenderer, mode: BlurMode) -> &Filter {
        match mode {
            BlurMode::Gaussian => &mut self.gaussian,
            BlurMode::Disk => &mut self.disk,
        }
        .get_or_insert_with(|| Filter::new(base, mode))
    }
}

pub(super) struct Filter {
    pipeline: wgpu::RenderPipeline,
    mode: BlurMode,
}

impl Filter {
    pub(super) fn apply(
        &self,
        base: &mut WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        source: &CompositeTexture,
        out: &CompositeTexture,
        tier: BlurTier,
        intermediate: impl FnOnce(&WgpuRenderer) -> CompositeTexture,
    ) {
        let x = out.texture.width() as f32 / tier.size.0 as f32 / tier.reduction as f32;
        let y = out.texture.height() as f32 / tier.size.1 as f32 / tier.reduction as f32;
        match self.mode {
            BlurMode::Gaussian => {
                let tmp = intermediate(base);
                self.pass(
                    base,
                    encoder,
                    source,
                    &tmp,
                    [1., 0., tier.sigma, 2., 1., 1., 0., 0.],
                );
                // Paired samples require a texel-centred grid. Upsampling
                // in the vertical pass moves the samples off that grid.
                let taps = if tier.reduction == 1 { 2. } else { 1. };
                self.pass(
                    base,
                    encoder,
                    &tmp,
                    out,
                    [0., 1., tier.sigma, taps, x, y, 0., 0.],
                );
            }
            BlurMode::Disk => {
                if tier.reduction > 1 {
                    let tmp = intermediate(base);
                    self.pass(
                        base,
                        encoder,
                        source,
                        &tmp,
                        [0., 0., tier.sigma, 0., 1., 1., 0., 0.],
                    );
                    self.pass(base, encoder, &tmp, out, [0., 0., 0., 0., x, y, 0., 0.]);
                } else {
                    self.pass(
                        base,
                        encoder,
                        source,
                        out,
                        [0., 0., tier.sigma, 0., x, y, 0., 0.],
                    );
                }
            }
        }
    }
}

const PRELUDE: &str = r"
struct Vertex { @builtin(position) position:vec4f, @location(0) uv:vec2f }
@vertex fn vs(@builtin(vertex_index) id:u32)->Vertex{
    let uv=vec2f(f32((id<<1u)&2u),f32(id&2u));
    return Vertex(vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.),uv);
}
struct Kernel { axis:vec2f, sigma:f32, taps:f32, crop:vec2f, pad:vec2f }
@group(0) @binding(0) var source:texture_2d<f32>;
@group(0) @binding(1) var linear_sampler:sampler;
@group(0) @binding(2) var<uniform> kernel:Kernel;
";

const GAUSSIAN: &str = r"
@fragment fn fs(in:Vertex)->@location(0) vec4f{
    let uv=(in.uv-vec2f(0.5))*kernel.crop+vec2f(0.5);
    let unit=kernel.axis/vec2f(textureDimensions(source));
    var total=textureSampleLevel(source,linear_sampler,uv,0.);
    var weight=1.;
    let radius=i32(ceil(3.*kernel.sigma));
    let taps=i32(kernel.taps);
    for(var i=1;i<=radius;i+=taps){
        let a=f32(i)/kernel.sigma;
        let b=f32(i+1)/kernel.sigma;
        let w0=exp(-0.5*a*a);
        let w1=select(0.,exp(-0.5*b*b),taps==2 && i<radius);
        let w=w0+w1;
        let shift=(f32(i)+w1/max(w,1e-20))*unit;
        total+=w*(textureSampleLevel(source,linear_sampler,uv-shift,0.)+
                  textureSampleLevel(source,linear_sampler,uv+shift,0.));
        weight+=2.*w;
    }
    return total/weight;
}
";

// Fractional coverage at the rim avoids stepping as the focus moves.
// Adjacent texels in a row share one weighted bilinear sample.
const DISK: &str = r"
@fragment fn fs(in: Vertex) -> @location(0) vec4f {
    let uv = (in.uv - vec2f(0.5)) * kernel.crop + vec2f(0.5);
    if kernel.sigma == 0. {
        return textureSampleLevel(source, linear_sampler, uv, 0.);
    }
    let unit = 1. / vec2f(textureDimensions(source));
    let edge = 2. * kernel.sigma + 0.5;
    let radius = i32(floor(edge));
    var total = vec4f(0.);
    var weight = 0.;
    for (var j = -radius; j <= radius; j++) {
        let y = f32(j);
        let extent = i32(sqrt(max(0., edge * edge - y * y)));
        for (var i = -extent; i <= extent; i += 2) {
            let x = vec2f(f32(i), f32(i + 1));
            let w = clamp(vec2f(edge) - sqrt(x * x + vec2f(y * y)), vec2f(0.), vec2f(1.));
            let sum = w.x + w.y;
            let delta = vec2f(x.x + w.y / max(sum, 1e-8), y);
            total += sum * textureSampleLevel(source, linear_sampler, uv + delta * unit, 0.);
            weight += sum;
        }
    }
    return total / weight;
}
";

impl Filter {
    fn new(base: &WgpuRenderer, mode: BlurMode) -> Self {
        let (label, fragment) = match mode {
            BlurMode::Gaussian => ("Gaussian", GAUSSIAN),
            BlurMode::Disk => ("Circular aperture", DISK),
        };
        let device = &base.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(format!("{PRELUDE}{fragment}").into()),
        });
        Self {
            mode,
            pipeline: device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    targets: &[Some(base.shared.surface_format.into())],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            }),
        }
    }
    fn pass(
        &self,
        base: &mut WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        source: &CompositeTexture,
        dest: &CompositeTexture,
        data: [f32; 8],
    ) {
        // Each pass needs a distinct aligned slot until the submit completes.
        const { assert!(size_of::<[f32; 8]>() <= size_of::<PartUniform>()) };
        let offset = base.part_uniforms.reserve(base.shared.part_uniform_stride);
        let bytes = bytemuck::cast_slice(&data);
        base.part_uniforms.write(offset, bytes);
        let group = base.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Scene filter source"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&base.shared.blit_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: base.part_uniforms.buffer(),
                        offset,
                        size: wgpu::BufferSize::new(bytes.len() as u64),
                    }),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Scene filter pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dest.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
