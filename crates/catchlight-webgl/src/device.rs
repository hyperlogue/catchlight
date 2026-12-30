//! The objects wgpu is entered through. All stand for the one context.

use std::future::ready;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use web_sys::{HtmlCanvasElement, WebGl2RenderingContext as Gl};
use wgpu::custom;

use super::commands::{Encoder, Recorded};
use super::context::Context;
use super::resources::{
    BindGroup, BindGroupHandle, Buffer, BufferHandle, Layout, Nothing, Pipeline, PipelineHandle,
    Sampler, SamplerHandle, Texture, TextureHandle,
};
use super::shader::Module;
use super::surface::{Frame, Surface};
use super::{opaque, ours};

/// An instance whose adapter is `canvas`'s WebGL2 context, and which makes
/// surfaces for no other canvas.
pub fn instance(canvas: HtmlCanvasElement) -> Result<wgpu::Instance, String> {
    let context = Rc::new(Context::new(canvas)?);
    Ok(wgpu::Instance::from_custom(Instance(context)))
}

struct Instance(Rc<Context>);

impl custom::InstanceInterface for Instance {
    fn new(_: wgpu::InstanceDescriptor) -> Self {
        // `instance` makes the only ones.
        std::process::abort()
    }

    unsafe fn create_surface(
        &self,
        _: wgpu::SurfaceTargetUnsafe,
    ) -> Result<custom::DispatchSurface, wgpu::CreateSurfaceError> {
        Ok(custom::DispatchSurface::custom(Surface::new(
            self.0.clone(),
        )))
    }

    fn request_adapter(
        &self,
        _: &wgpu::RequestAdapterOptions<'_, '_>,
    ) -> Pin<Box<dyn custom::RequestAdapterFuture>> {
        let adapter = custom::DispatchAdapter::custom(Adapter(self.0.clone()));
        Box::pin(ready(Ok(adapter)))
    }

    fn poll_all_devices(&self, _: bool) -> bool {
        true
    }

    fn wgsl_language_features(&self) -> wgpu::WgslLanguageFeatures {
        wgpu::WgslLanguageFeatures::empty()
    }

    fn enumerate_adapters(
        &self,
        _: wgpu::Backends,
    ) -> Pin<Box<dyn custom::EnumerateAdapterFuture>> {
        let adapter = custom::DispatchAdapter::custom(Adapter(self.0.clone()));
        Box::pin(ready(vec![adapter]))
    }
}

struct Adapter(Rc<Context>);

fn limits(context: &Context) -> wgpu::Limits {
    wgpu::Limits {
        max_texture_dimension_2d: context.number(Gl::MAX_TEXTURE_SIZE),
        min_uniform_buffer_offset_alignment: context.number(Gl::UNIFORM_BUFFER_OFFSET_ALIGNMENT),
        ..wgpu::Limits::downlevel_webgl2_defaults()
    }
}

const fn info() -> wgpu::AdapterInfo {
    wgpu::AdapterInfo::new(wgpu::DeviceType::Other, wgpu::Backend::Gl)
}

impl custom::AdapterInterface for Adapter {
    fn request_device(
        &self,
        _: &wgpu::DeviceDescriptor<'_>,
    ) -> Pin<Box<dyn custom::RequestDeviceFuture>> {
        let device = custom::DispatchDevice::custom(Device {
            limits: limits(&self.0),
            context: self.0.clone(),
        });
        let queue = custom::DispatchQueue::custom(Queue(self.0.clone()));
        Box::pin(ready(Ok((device, queue))))
    }

    fn is_surface_supported(&self, _: &custom::DispatchSurface) -> bool {
        true
    }

    fn features(&self) -> wgpu::Features {
        wgpu::Features::empty()
    }

    fn limits(&self) -> wgpu::Limits {
        limits(&self.0)
    }

    fn downlevel_capabilities(&self) -> wgpu::DownlevelCapabilities {
        wgpu::DownlevelCapabilities {
            flags: wgpu::DownlevelFlags::empty(),
            ..Default::default()
        }
    }

    fn get_info(&self) -> wgpu::AdapterInfo {
        info()
    }

    fn get_texture_format_features(&self, _: wgpu::TextureFormat) -> wgpu::TextureFormatFeatures {
        wgpu::TextureFormatFeatures {
            allowed_usages: wgpu::TextureUsages::all(),
            flags: wgpu::TextureFormatFeatureFlags::empty(),
        }
    }

    fn get_presentation_timestamp(&self) -> wgpu::PresentationTimestamp {
        wgpu::PresentationTimestamp::INVALID_TIMESTAMP
    }

    fn cooperative_matrix_properties(&self) -> Vec<wgpu::wgt::CooperativeMatrixProperties> {
        Vec::new()
    }
}

struct Device {
    context: Rc<Context>,
    limits: wgpu::Limits,
}

impl custom::DeviceInterface for Device {
    fn features(&self) -> wgpu::Features {
        wgpu::Features::empty()
    }

    fn limits(&self) -> wgpu::Limits {
        self.limits.clone()
    }

    fn adapter_info(&self) -> wgpu::AdapterInfo {
        info()
    }

    fn create_shader_module(
        &self,
        desc: wgpu::ShaderModuleDescriptor<'_>,
        _: wgpu::ShaderRuntimeChecks,
    ) -> custom::DispatchShaderModule {
        custom::DispatchShaderModule::custom(Module::find(desc.label))
    }

    fn create_bind_group_layout(
        &self,
        desc: &wgpu::BindGroupLayoutDescriptor<'_>,
    ) -> custom::DispatchBindGroupLayout {
        custom::DispatchBindGroupLayout::custom(Layout::new(desc))
    }

    fn create_bind_group(&self, desc: &wgpu::BindGroupDescriptor<'_>) -> custom::DispatchBindGroup {
        custom::DispatchBindGroup::custom(BindGroupHandle(Rc::new(BindGroup::new(desc))))
    }

    fn create_pipeline_layout(
        &self,
        _: &wgpu::PipelineLayoutDescriptor<'_>,
    ) -> custom::DispatchPipelineLayout {
        custom::DispatchPipelineLayout::custom(Nothing)
    }

    fn create_render_pipeline(
        &self,
        desc: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> custom::DispatchRenderPipeline {
        let pipeline = Pipeline::new(&self.context, desc).map(Rc::new);
        custom::DispatchRenderPipeline::custom(PipelineHandle(pipeline))
    }

    fn create_buffer(&self, desc: &wgpu::BufferDescriptor<'_>) -> custom::DispatchBuffer {
        let buffer = Rc::new(Buffer::new(&self.context, desc));
        custom::DispatchBuffer::custom(BufferHandle(buffer))
    }

    fn create_texture(&self, desc: &wgpu::TextureDescriptor<'_>) -> custom::DispatchTexture {
        let size = (desc.size.width, desc.size.height);
        let texture = Texture::new(&self.context, desc.format, size, desc.mip_level_count);
        custom::DispatchTexture::custom(TextureHandle(Rc::new(texture)))
    }

    fn create_sampler(&self, desc: &wgpu::SamplerDescriptor<'_>) -> custom::DispatchSampler {
        let sampler = Rc::new(Sampler::new(&self.context, desc));
        custom::DispatchSampler::custom(SamplerHandle(sampler))
    }

    fn create_command_encoder(
        &self,
        _: &wgpu::CommandEncoderDescriptor<'_>,
    ) -> custom::DispatchCommandEncoder {
        custom::DispatchCommandEncoder::custom(Encoder(Rc::default()))
    }

    fn set_device_lost_callback(&self, callback: custom::BoxDeviceLostCallback) {
        self.context.when_lost(callback);
    }

    fn poll(&self, _: wgpu::wgt::PollType<u64>) -> Result<wgpu::PollStatus, wgpu::PollError> {
        Ok(wgpu::PollStatus::QueueEmpty)
    }

    // Nothing raises an error to catch: what a browser refuses it logs.

    fn on_uncaptured_error(&self, _: Arc<dyn wgpu::UncapturedErrorHandler>) {}

    fn push_error_scope(&self, _: wgpu::ErrorFilter) -> u32 {
        0
    }

    fn pop_error_scope(&self, _: u32) -> Pin<Box<dyn custom::PopErrorScopeFuture>> {
        Box::pin(ready(None))
    }

    // What follows is never called.

    unsafe fn create_shader_module_passthrough(
        &self,
        _: &wgpu::ShaderModuleDescriptorPassthrough<'_>,
    ) -> custom::DispatchShaderModule {
        custom::DispatchShaderModule::custom(Module(&[]))
    }

    fn create_mesh_pipeline(
        &self,
        _: &wgpu::MeshPipelineDescriptor<'_>,
    ) -> custom::DispatchRenderPipeline {
        custom::DispatchRenderPipeline::custom(PipelineHandle(None))
    }

    fn create_compute_pipeline(
        &self,
        _: &wgpu::ComputePipelineDescriptor<'_>,
    ) -> custom::DispatchComputePipeline {
        custom::DispatchComputePipeline::custom(Nothing)
    }

    unsafe fn create_pipeline_cache(
        &self,
        _: &wgpu::PipelineCacheDescriptor<'_>,
    ) -> custom::DispatchPipelineCache {
        custom::DispatchPipelineCache::custom(Nothing)
    }

    fn create_external_texture(
        &self,
        _: &wgpu::ExternalTextureDescriptor<'_>,
        _: &[&wgpu::TextureView],
    ) -> custom::DispatchExternalTexture {
        custom::DispatchExternalTexture::custom(Nothing)
    }

    fn create_blas(
        &self,
        _: &wgpu::CreateBlasDescriptor<'_>,
        _: wgpu::BlasGeometrySizeDescriptors,
    ) -> (Option<u64>, custom::DispatchBlas) {
        (None, custom::DispatchBlas::custom(Nothing))
    }

    fn create_tlas(&self, _: &wgpu::CreateTlasDescriptor<'_>) -> custom::DispatchTlas {
        custom::DispatchTlas::custom(Nothing)
    }

    fn create_query_set(&self, _: &wgpu::QuerySetDescriptor<'_>) -> custom::DispatchQuerySet {
        custom::DispatchQuerySet::custom(Nothing)
    }

    fn create_render_bundle_encoder(
        &self,
        _: &wgpu::RenderBundleEncoderDescriptor<'_>,
    ) -> custom::DispatchRenderBundleEncoder {
        custom::DispatchRenderBundleEncoder::custom(Nothing)
    }

    unsafe fn start_graphics_debugger_capture(&self) {}

    unsafe fn stop_graphics_debugger_capture(&self) {}

    fn get_internal_counters(&self) -> wgpu::InternalCounters {
        wgpu::InternalCounters::default()
    }

    fn generate_allocator_report(&self) -> Option<wgpu::AllocatorReport> {
        None
    }

    fn destroy(&self) {}
}

struct Queue(Rc<Context>);

impl custom::QueueInterface for Queue {
    fn write_buffer(&self, buffer: &custom::DispatchBuffer, offset: u64, data: &[u8]) {
        ours!(buffer, BufferHandle).write(offset, data);
    }

    fn write_texture(
        &self,
        texture: wgpu::TexelCopyTextureInfo<'_>,
        data: &[u8],
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    ) {
        ours!(texture.texture, TextureHandle).write(
            texture.origin,
            texture.mip_level,
            data,
            layout,
            size,
        );
    }

    fn submit(
        &self,
        command_buffers: &mut dyn Iterator<Item = custom::DispatchCommandBuffer>,
    ) -> u64 {
        for commands in command_buffers {
            self.0.run(&ours!(commands, Recorded, 0).borrow());
        }
        0
    }

    fn get_timestamp_period(&self) -> f32 {
        1.0
    }

    fn on_submitted_work_done(&self, callback: custom::BoxSubmittedWorkDoneCallback) {
        callback();
    }

    fn present(&self, detail: &custom::DispatchSurfaceOutputDetail) {
        if let Some(frame) = ours!(detail, Frame) {
            self.0.present(frame);
        }
    }

    // What follows is never called.

    fn create_staging_buffer(
        &self,
        _: wgpu::BufferSize,
    ) -> Option<custom::DispatchQueueWriteBuffer> {
        None
    }

    fn validate_write_buffer(
        &self,
        _: &custom::DispatchBuffer,
        _: u64,
        _: wgpu::BufferSize,
    ) -> Option<()> {
        None
    }

    fn write_staging_buffer(
        &self,
        _: &custom::DispatchBuffer,
        _: u64,
        _: &custom::DispatchQueueWriteBuffer,
    ) {
    }

    fn copy_external_image_to_texture(
        &self,
        _: &wgpu::CopyExternalImageSourceInfo,
        _: wgpu::CopyExternalImageDestInfo<&wgpu::Texture>,
        _: wgpu::Extent3d,
    ) {
    }

    fn compact_blas(&self, _: &custom::DispatchBlas) -> (Option<u64>, custom::DispatchBlas) {
        (None, custom::DispatchBlas::custom(Nothing))
    }
}

opaque!(Instance, Adapter, Device, Queue);
