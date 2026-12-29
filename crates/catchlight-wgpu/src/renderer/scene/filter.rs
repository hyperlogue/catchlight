//! Lazy plane filters. Each pipeline compiles only on its first defocused frame.
use super::{BlurMode, BlurTier, CompositeTexture, PAGE_BYTES, WgpuRenderer, disk};

/// Each pass reads its kernel from a page of its own.
pub(super) const fn passes(mode: BlurMode, tier: BlurTier) -> usize {
    const { assert!(size_of::<disk::Uniform>() as u64 <= PAGE_BYTES) };
    match mode {
        BlurMode::Disk if tier.reduction == 1 => 1,
        BlurMode::Gaussian | BlurMode::Disk => 2,
    }
}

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
    /// Filters the first of `images` into the last, through the one between
    /// them when it takes two passes.
    pub(super) fn apply(
        &self,
        base: &mut WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        images: &[&CompositeTexture],
        tier: BlurTier,
        first_page: usize,
    ) {
        for (i, pair) in images.windows(2).enumerate() {
            let (source, dest) = (pair[0], pair[1]);
            // The last pass crops the border away.
            let crop = if i + 2 == images.len() {
                let (width, height) = dest.size();
                [
                    width as f32 / tier.size.0 as f32 / tier.reduction as f32,
                    height as f32 / tier.size.1 as f32 / tier.reduction as f32,
                ]
            } else {
                [1., 1.]
            };
            let page = first_page + i;
            let kernel = bytemuck::cast_slice_mut::<_, f32>(base.tables.page(page));
            let length = match self.mode {
                BlurMode::Gaussian => {
                    let axis = [[1., 0.], [0., 1.]][i];
                    // Paired samples require a texel-centred grid. Upsampling
                    // in the vertical pass moves the samples off that grid.
                    let taps = if i == 0 || tier.reduction == 1 {
                        2.
                    } else {
                        1.
                    };
                    let [[x, y], [width, height]] = [axis, crop];
                    kernel[..8].copy_from_slice(&[x, y, tier.sigma, taps, width, height, 0., 0.]);
                    8
                }
                BlurMode::Disk => {
                    let sigma = if i == 0 { tier.sigma } else { 0. };
                    let disk = disk::kernel(sigma, tier.size, crop);
                    let disk = disk.as_flattened();
                    kernel[..disk.len()].copy_from_slice(disk);
                    disk.len()
                }
            };
            self.pass(base, encoder, source, dest, page, length * size_of::<f32>());
        }
    }
}

const PRELUDE: &str = r"
struct Vertex { @builtin(position) position:vec4f, @location(0) uv:vec2f }
@vertex fn vs(@builtin(vertex_index) id:u32)->Vertex{
    let uv=vec2f(f32((id<<1u)&2u),f32(id&2u));
    return Vertex(vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.),uv);
}
@group(0) @binding(0) var source:texture_2d<f32>;
@group(0) @binding(1) var linear_sampler:sampler;
";

const GAUSSIAN: &str = r"
struct Kernel { axis:vec2f, sigma:f32, taps:f32, crop:vec2f, pad:vec2f }
@group(0) @binding(2) var<uniform> kernel:Kernel;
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

const DISK: &str = r"
struct Kernel { crop:vec2f, count:f32, pad:f32, taps:array<vec4f, MAX_TAPS> }
@group(0) @binding(2) var<uniform> kernel:Kernel;

@fragment fn fs(in: Vertex) -> @location(0) vec4f {
    let uv = (in.uv - vec2f(0.5)) * kernel.crop + vec2f(0.5);
    var total = vec4f(0.);
    for (var i = 0u; i < u32(kernel.count); i++) {
        let tap = kernel.taps[i];
        total += tap.z * textureSampleLevel(source, linear_sampler, uv + tap.xy, 0.);
    }
    return total;
}
";

impl Filter {
    fn new(base: &WgpuRenderer, mode: BlurMode) -> Self {
        let (label, shader) = match mode {
            BlurMode::Gaussian => ("Gaussian", format!("{PRELUDE}{GAUSSIAN}")),
            BlurMode::Disk => (
                "Circular aperture",
                format!("{PRELUDE}const MAX_TAPS = {};\n{DISK}", disk::MAX_TAPS),
            ),
        };
        let device = &base.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(shader.into()),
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
        base: &WgpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        source: &CompositeTexture,
        dest: &CompositeTexture,
        page: usize,
        kernel_bytes: usize,
    ) {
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
                        buffer: &base.tables.buffer,
                        offset: page as u64 * PAGE_BYTES,
                        size: wgpu::BufferSize::new(kernel_bytes as u64),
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
