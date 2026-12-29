use super::{context, list, part, quad, renderer, upload};
use crate::renderer::MeshError;
use crate::{RenderList, RendererError, StencilMode, WgpuRenderer};
use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use catchlight_core::{BlendMode, DecodedTexture};

fn triangle(uvs: usize, indices: Vec<u16>) -> ClmMesh {
    ClmMesh {
        verts: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
        uvs: vec![0.0; uvs * 2],
        indices: ClmIndices::U16(indices),
        origin: [0.0; 2],
    }
}

/// A refused mesh leaves the others resident, wherever it stands.
#[test]
fn a_broken_mesh_is_refused_by_itself() {
    let good = triangle(3, vec![0, 1, 2]);
    let short = triangle(2, vec![0, 1, 2]);
    let outside = triangle(3, vec![0, 1, 9]);
    let mut renderer = renderer(StencilMode::Auto);
    let refused = upload(&mut renderer, &[short, good.clone(), outside.clone()]);
    assert!(
        matches!(
            refused[..],
            [
                MeshError::VertexUvMismatch {
                    mesh_id: 0,
                    vertices: 3,
                    uvs: 2,
                },
                MeshError::IndexOutOfBounds {
                    mesh_id: 2,
                    index: 9,
                    vertices: 3,
                },
            ]
        ),
        "{refused:?}"
    );
    assert_eq!(renderer.live_mesh_slots(), 1);

    // Again, now over meshes of the same size.
    assert!(upload(&mut renderer, &[good.clone(), good.clone()]).is_empty());
    let refused = upload(&mut renderer, &[good, outside]);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(renderer.live_mesh_slots(), 1);
}

#[test]
fn a_partial_triangle_and_missing_uvs_are_tolerated() {
    let mut renderer = renderer(StencilMode::Auto);
    let meshes = [triangle(3, vec![0, 1, 2, 0]), triangle(0, vec![0, 1, 2])];
    assert!(upload(&mut renderer, &meshes).is_empty());
    assert_eq!(renderer.live_mesh_slots(), 2);
}

#[test]
fn a_mesh_replaced_in_place_draws_its_new_shape() {
    let mut ctx = context(64, StencilMode::Auto, &vec![quad(1.0, 1.0); 2]);
    let list = list(vec![part(1, 0.0, BlendMode::Normal)]);
    let clear = Some(wgpu::Color::TRANSPARENT);
    let covered = |ctx: &crate::RenderContext| {
        let pixels = ctx.read_rgba().unwrap();
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count()
    };
    ctx.render(&list, clear);
    assert_eq!(covered(&ctx), 32 * 32);
    upload(&mut ctx.renderer, &[quad(1.0, 1.0), quad(0.5, 0.5)]);
    ctx.render(&list, clear);
    assert_eq!(covered(&ctx), 16 * 16);
}

#[test]
fn a_texture_the_device_cannot_hold_is_refused() {
    let mut renderer: WgpuRenderer = renderer(StencilMode::Auto);
    let limit = renderer.max_texture_dimension();
    let mut refuse = |width, height, bytes| {
        let texture = DecodedTexture {
            width,
            height,
            rgba: vec![0; bytes].into(),
        };
        renderer.upload_textures([(0, &texture)]).unwrap_err()
    };
    for (width, height) in [(0, 1), (1, 0), (limit + 1, 1)] {
        let error = refuse(width, height, 0);
        assert!(
            matches!(error, RendererError::TextureDimensionsOutOfRange { .. }),
            "{error:?}"
        );
    }
    let error = refuse(2, 2, 15);
    assert!(
        matches!(
            error,
            RendererError::TextureByteLengthMismatch {
                expected: 16,
                actual: 15,
                ..
            }
        ),
        "{error:?}"
    );
}

#[test]
fn uploads_release_decoded_pixels_and_replace_texture_dimensions() {
    let mut ctx = context(64, StencilMode::Auto, &[quad(1.0, 1.0)]);
    let mut texture = DecodedTexture {
        width: 1,
        height: 2,
        rgba: vec![255, 0, 0, 255, 0, 0, 255, 255].into(),
    };
    let pixels = std::sync::Arc::downgrade(&texture.rgba);
    let mut list = RenderList::default();
    list.root_drawables.push(part(0, 0.0, BlendMode::Normal));
    ctx.renderer.upload_textures([(0, &texture)]).unwrap();
    ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    let vertical = ctx.read_rgba().unwrap();

    texture.width = 2;
    texture.height = 1;
    ctx.renderer.upload_textures([(0, &texture)]).unwrap();
    drop(texture);
    assert!(
        pixels.upgrade().is_none(),
        "the GPU upload must not retain CPU pixels"
    );
    ctx.render(&list, Some(wgpu::Color::TRANSPARENT));
    let horizontal = ctx.read_rgba().unwrap();
    assert_ne!(
        vertical, horizontal,
        "the replacement uses its new dimensions"
    );
    assert!(horizontal.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
}
