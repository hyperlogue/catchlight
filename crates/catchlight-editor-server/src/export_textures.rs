//! A `.clm`'s textures re-encoded as WebP for an export.

use std::collections::HashSet;

use catchlight_core::formats::clm::{ClmFile, ClmTexture, TextureEncoding};
use catchlight_core::{Model, ModelNodeKind, TexId};
use catchlight_editor_protocol::{DEFAULT_WEBP_QUALITY, ExportTextures};
use catchlight_extension_scene::{Item, Scene};
use rayon::prelude::*;

use crate::EditorError;

/// The longest side a WebP can hold, in pixels.
const MAX_SIDE: u32 = 16383;

/// `model`'s `.clm`, its PNG and TGA textures compressed. One that would not
/// get smaller, or is already WebP, keeps its bytes, so exporting an export
/// loses nothing more.
pub fn compress(model: &Model, textures: ExportTextures) -> Result<ClmFile, EditorError> {
    let (lossy, quality) = match textures {
        ExportTextures::Original => return Ok(model.to_clm_file()?),
        ExportTextures::WebpAuto => (scenery(model), DEFAULT_WEBP_QUALITY),
        ExportTextures::WebpLossless => (HashSet::new(), DEFAULT_WEBP_QUALITY),
        ExportTextures::Webp { quality } => (model.texture_ids().iter().collect(), quality),
    };
    let (lossless_config, lossy_config) = (lossless_config()?, lossy_config(quality)?);
    let mut file = model.to_clm_file()?;
    file.textures.par_iter_mut().try_for_each(|texture| {
        let config = if lossy.contains(&texture.id) {
            &lossy_config
        } else {
            &lossless_config
        };
        compress_one(texture, config)
    })?;
    Ok(file)
}

/// The textures drawn only by a scene's background and foreground: by items
/// in layers that hold no character. None when the scene cannot be read.
fn scenery(model: &Model) -> HashSet<&TexId> {
    let scene = model.extension::<Scene>().ok();
    let Some(plan) = scene.and_then(|scene| scene.resolve(model).ok()) else {
        return HashSet::new();
    };
    let items: HashSet<&str> = plan
        .layout
        .layers()
        .filter(|layer| {
            let mut items = layer.items.iter();
            items.all(|item| matches!(item, Item::Local { .. }))
        })
        .flat_map(|layer| layer.items.iter().map(Item::id))
        .collect();
    let (mut scenery, mut characters) = (HashSet::new(), HashSet::new());
    for id in model.node_ids() {
        let Some(ModelNodeKind::Part(part)) = model.node(id).map(|node| &node.kind) else {
            continue;
        };
        let Some(texture) = part.albedo() else {
            continue;
        };
        // By owner, not layer: a character's hand can be routed to a layer in
        // front of it that is otherwise scenery.
        let route = plan.routes.get(id);
        if route.is_some_and(|route| items.contains(route.owner.as_str())) {
            scenery.insert(texture);
        } else {
            characters.insert(texture);
        }
    }
    &scenery - &characters
}

fn lossless_config() -> Result<webp::WebPConfig, EditorError> {
    let mut config = base_config()?;
    config.lossless = 1;
    config.quality = 75.0;
    Ok(config)
}

fn lossy_config(quality: u8) -> Result<webp::WebPConfig, EditorError> {
    if !(1..=100).contains(&quality) {
        return Err(EditorError::BadRequest(format!(
            "a WebP quality is 1 to 100, not {quality}"
        )));
    }
    let mut config = base_config()?;
    config.quality = f32::from(quality);
    // Halved chroma taken by plain averaging greys the thin colour edges of
    // line art.
    config.use_sharp_yuv = 1;
    Ok(config)
}

fn base_config() -> Result<webp::WebPConfig, EditorError> {
    let mut config = webp::WebPConfig::new()
        .map_err(|()| EditorError::Image("the WebP encoder did not start".into()))?;
    config.method = 4;
    config.alpha_quality = 100;
    Ok(config)
}

fn compress_one(texture: &mut ClmTexture, config: &webp::WebPConfig) -> Result<(), EditorError> {
    let format = match texture.encoding {
        TextureEncoding::Png => image::ImageFormat::Png,
        TextureEncoding::Tga => image::ImageFormat::Tga,
        TextureEncoding::Webp => return Ok(()),
    };
    let failed =
        |what: &dyn std::fmt::Display| EditorError::Image(format!("texture {} {what}", texture.id));
    let image = image::load_from_memory_with_format(&texture.data, format)
        .map_err(|error| failed(&format_args!("does not decode: {error}")))?
        .into_rgba8();
    let (width, height) = image.dimensions();
    if width.max(height) > MAX_SIDE {
        return Ok(());
    }
    let webp = webp::Encoder::from_rgba(&image, width, height)
        .encode_advanced(config)
        .map_err(|error| failed(&format_args!("does not encode as WebP: {error:?}")))?;
    if webp.len() < texture.data.len() {
        texture.data = webp.to_vec();
        texture.encoding = TextureEncoding::Webp;
    }
    Ok(())
}
