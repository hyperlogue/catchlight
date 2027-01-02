//! Decoding a model's textures apart from the page's own thread.
//!
//! A worker holds an instance of this module of its own, without the
//! JavaScript around it, so what it calls takes and gives plain bytes.

use catchlight_core::EncodedTexture;
use catchlight_core::formats::clm::texture_places;
use catchlight_core::texture::TextureFormat;
use wasm_bindgen::prelude::*;

const FORMATS: [TextureFormat; 3] = [TextureFormat::Png, TextureFormat::Tga, TextureFormat::Webp];

/// The textures of a `.clm` file in its order, four numbers each: where its
/// bytes begin and end, how it is stored, and how many texels it has. Empty
/// for a file that is better left to [`crate::Player::new`].
#[must_use]
#[wasm_bindgen(js_name = texturePlaces)]
pub fn places(clm: &[u8]) -> Vec<u32> {
    let places = texture_places(clm).unwrap_or_default();
    let numbers = places.iter().flat_map(|place| {
        let format = FORMATS.iter().position(|format| *format == place.format);
        let stored = format.unwrap_or_default() * 2 + usize::from(place.premultiplied);
        let (width, height) = place.size;
        [
            place.bytes.start as u32,
            place.bytes.end as u32,
            stored as u32,
            width * height,
        ]
    });
    numbers.collect()
}

/// Decodes one texture, stored as [`places`] says, for
/// [`crate::Player::load_texture`]. `undefined` when it cannot be read.
#[must_use]
#[wasm_bindgen(js_name = prepareTexture)]
pub fn prepare_texture(data: Vec<u8>, stored: u32) -> Option<Vec<u8>> {
    let texture = EncodedTexture {
        format: *FORMATS.get(stored as usize / 2)?,
        data: data.into(),
        premultiplied: stored % 2 == 1,
    };
    // No worker knows the GPU's limit. Whoever loads it does, and decodes the
    // few again that come out too large without one.
    Some(texture.prepare(0, u32::MAX).ok()?.into_bytes())
}
