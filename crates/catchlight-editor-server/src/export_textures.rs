//! A `.clm`'s textures re-encoded as WebP for an export.

use catchlight_core::formats::clm::{ClmFile, ClmTexture, TextureEncoding};
use catchlight_editor_protocol::ExportTextures;
use rayon::prelude::*;

use crate::EditorError;

/// The longest side a WebP can hold, in pixels.
const MAX_SIDE: u32 = 16383;

/// Compresses `file`'s PNG and TGA textures. One that would not get smaller,
/// or is already WebP, keeps its bytes, so exporting an export loses nothing
/// more.
pub fn compress(file: &mut ClmFile, textures: ExportTextures) -> Result<(), EditorError> {
    let Some(config) = config(textures)? else {
        return Ok(());
    };
    file.textures
        .par_iter_mut()
        .try_for_each(|texture| compress_one(texture, &config))
}

/// How to encode each texture; `None` to leave them all as they are.
fn config(textures: ExportTextures) -> Result<Option<webp::WebPConfig>, EditorError> {
    let mut config = webp::WebPConfig::new()
        .map_err(|()| EditorError::Image("the WebP encoder did not start".into()))?;
    config.method = 4;
    config.alpha_quality = 100;
    match textures {
        ExportTextures::Original => return Ok(None),
        ExportTextures::WebpLossless => {
            config.lossless = 1;
            config.quality = 75.0;
        }
        ExportTextures::Webp { quality } => {
            if !(1..=100).contains(&quality) {
                return Err(EditorError::BadRequest(format!(
                    "a WebP quality is 1 to 100, not {quality}"
                )));
            }
            config.quality = f32::from(quality);
            // Halved chroma taken by plain averaging greys the thin colour
            // edges of line art.
            config.use_sharp_yuv = 1;
        }
    }
    Ok(Some(config))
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
