use std::fs;

use anyhow::Result;
use catchlight_core::{
    EncodedTexture, ModelTexture,
    formats::clm::{self, ClmFile, TextureAlpha, TextureEncoding},
    texture::unpremultiply_linear_from_srgb_inplace,
};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};

pub fn run() -> Result<()> {
    let root = crate::workspace_root()?;
    let source = fs::read(root.join("assets/characters/lan-hero.clm"))?;
    let mut lan = clm::decode(&source)?;
    compact(&mut lan)?;
    let output = root.join("packages/tyrano/dist");
    fs::create_dir_all(&output)?;
    let bytes = lan.encode()?;
    fs::write(output.join("lan-hero.clm"), &bytes)?;
    eprintln!("Tyrano Lan: {} -> {} bytes", source.len(), bytes.len());
    Ok(())
}

fn compact(lan: &mut ClmFile) -> Result<()> {
    // The 600 × 900 portrait already samples the two large hair textures at
    // their first mip. Filter in premultiplied linear colour, as at runtime.
    for texture in &mut lan.textures {
        let source = EncodedTexture::from(&ModelTexture {
            encoding: texture.encoding,
            alpha: texture.alpha,
            data: texture.data.as_slice().into(),
        });
        let (width, height) = source.dimensions()?;
        if width.max(height) <= 1024 {
            continue;
        }
        let mut small = source.decode()?.halved();
        unpremultiply_linear_from_srgb_inplace(&mut small.rgba);
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Best, FilterType::Adaptive)
            .write_image(
                &small.rgba,
                small.width,
                small.height,
                ExtendedColorType::Rgba8,
            )?;
        texture.data = png;
        texture.encoding = TextureEncoding::Png;
        texture.alpha = TextureAlpha::Straight;
    }
    Ok(())
}
