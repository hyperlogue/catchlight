//! Reads WebP images.

use std::io::Cursor;

use image_webp::{DecodingError, WebPDecoder};

use super::{DecodedTexture, Pixels, image_len};

fn open(data: &[u8]) -> Result<WebPDecoder<Cursor<&[u8]>>, String> {
    WebPDecoder::new(Cursor::new(data)).map_err(|error| error.to_string())
}

pub fn dimensions(data: &[u8]) -> Result<(u32, u32), String> {
    Ok(open(data)?.dimensions())
}

pub fn decode(data: &[u8]) -> Result<Pixels, String> {
    let mut decoder = open(data)?;
    let (width, height) = decoder.dimensions();
    let has_alpha = decoder.has_alpha();
    let mut rgba = vec![0; image_len(width, height)?];
    let refused = |error: DecodingError| error.to_string();
    if has_alpha {
        decoder.read_image(&mut rgba).map_err(refused)?;
    } else {
        // Read into the last three quarters, and spread out from there.
        let pixels = rgba.len() / 4;
        decoder.read_image(&mut rgba[pixels..]).map_err(refused)?;
        for i in 0..pixels {
            let from = pixels + 3 * i;
            rgba.copy_within(from..from + 3, 4 * i);
            rgba[4 * i + 3] = 255;
        }
    }
    Ok(Pixels {
        has_alpha,
        image: DecodedTexture {
            width,
            height,
            rgba,
        },
    })
}
