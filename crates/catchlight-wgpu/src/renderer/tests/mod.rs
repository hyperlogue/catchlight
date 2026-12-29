mod composites;
mod culling;
mod errors;
mod masks;
mod random;
mod uploads;

use super::{MeshError, MeshSource, StencilMode};
use crate::{
    DrawableContent, DrawableInfo, MaskSourceData, RenderContext, RenderList, WgpuRenderer,
};
use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use catchlight_core::{BlendMode, DecodedTexture, MaskMode};
use glam::{Mat4, Vec3, vec3};

/// One device for the whole unit-test binary, never destroyed: NVIDIA's Vulkan
/// driver can hang in `vkDestroyDevice` while other threads are inside it.
fn shared_context() -> (wgpu::Device, wgpu::Queue) {
    static CONTEXT: std::sync::OnceLock<(wgpu::Device, wgpu::Queue)> = std::sync::OnceLock::new();
    CONTEXT
        .get_or_init(|| {
            let gpu =
                pollster::block_on(crate::GpuContext::headless()).expect("a headless adapter");
            (gpu.device, gpu.queue)
        })
        .clone()
}

fn renderer(stencil: StencilMode) -> WgpuRenderer {
    let (device, queue) = shared_context();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let pipelines = crate::Pipelines::new(&device, format, crate::PipelineOptions { stencil });
    WgpuRenderer::from_pipelines(device, queue, pipelines.into())
}

/// Meshes in clip space, by slot, and one opaque white texture.
fn context(size: u32, stencil: StencilMode, meshes: &[ClmMesh]) -> RenderContext {
    let mut renderer = renderer(stencil);
    assert!(upload(&mut renderer, meshes).is_empty());
    // Large enough that its faded border is thinner than a pixel.
    let white = DecodedTexture {
        width: 64,
        height: 64,
        rgba: vec![255; 64 * 64 * 4],
    };
    let white = renderer.upload_texture(&white).unwrap();
    renderer.install_textures([(0, white)]);
    RenderContext::with_renderer(renderer, size, size)
}

fn upload(renderer: &mut WgpuRenderer, meshes: &[ClmMesh]) -> Vec<MeshError> {
    let sources: Vec<_> = (0..)
        .zip(meshes)
        .map(|(slot, mesh)| MeshSource {
            slot,
            mesh,
            uv_crop: None,
            fresh: true,
        })
        .collect();
    renderer.set_meshes(&sources, false)
}

fn quad(width: f32, height: f32) -> ClmMesh {
    let (x, y) = (width / 2.0, height / 2.0);
    ClmMesh {
        verts: vec![-x, -y, x, -y, x, y, -x, y],
        uvs: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        indices: ClmIndices::U16(vec![0, 1, 2, 2, 3, 0]),
        origin: [0.0; 2],
    }
}

fn list(root_drawables: Vec<DrawableInfo>) -> RenderList {
    RenderList {
        root_drawables,
        ..Default::default()
    }
}

fn drawable(content: DrawableContent, opacity: f32, blend_mode: BlendMode) -> DrawableInfo {
    DrawableInfo {
        content,
        z_order: 0.0,
        blend_mode,
        opacity,
        tint: Vec3::ONE,
        screen_tint: Vec3::ZERO,
        mask_sources: Default::default(),
        mask_threshold: 0.5,
    }
}

fn part(slot: u32, x: f32, blend_mode: BlendMode) -> DrawableInfo {
    let content = DrawableContent::Part {
        mesh_id: slot,
        texture_id: 0,
        transform: Mat4::from_translation(vec3(x, 0.0, 0.0)),
    };
    drawable(content, 1.0, blend_mode)
}

fn composite(node_id: u32, opacity: f32, blend_mode: BlendMode) -> DrawableInfo {
    drawable(DrawableContent::Composite { node_id }, opacity, blend_mode)
}

fn place(drawable: &mut DrawableInfo, at: Mat4) {
    if let DrawableContent::Part { transform, .. } = &mut drawable.content {
        *transform = at;
    }
}

fn mask(slot: u32, x: f32, mode: MaskMode) -> MaskSourceData {
    MaskSourceData::Part {
        mesh_id: slot,
        texture_id: 0,
        transform: Mat4::from_translation(vec3(x, 0.0, 0.0)),
        mode,
        mask_threshold: 0.5,
    }
}

fn masked(mut drawable: DrawableInfo, sources: &[MaskSourceData]) -> DrawableInfo {
    drawable.mask_sources.extend(sources.iter().cloned());
    drawable
}

fn tinted(drawable: DrawableInfo, tint: Vec3) -> DrawableInfo {
    DrawableInfo { tint, ..drawable }
}

/// The pixel at a place in clip space.
fn at(pixels: &[u8], size: u32, x: f32, y: f32) -> [u8; 4] {
    let pixel = |v: f32| ((v * 0.5 + 0.5) * size as f32) as usize;
    let first = (pixel(-y) * size as usize + pixel(x)) * 4;
    pixels[first..first + 4].try_into().unwrap()
}
