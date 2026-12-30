//! Reads WebP images.

mod lossless;
mod lossy;
mod tables;

use super::{DecodedTexture, Pixels, image_len};

/// Red, green, blue and alpha.
type Pixel = [u8; 4];

type Result<T> = std::result::Result<T, &'static str>;

const CUT_SHORT: &str = "it is cut short";

/// What follows a file's signature: chunks of a type and its data.
struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
    type Item = (&'a [u8; 4], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (kind, rest) = self.0.split_first_chunk()?;
        let (len, rest) = rest.split_first_chunk()?;
        let len = u32::from_le_bytes(*len) as usize;
        let (data, rest) = rest.split_at_checked(len)?;
        self.0 = rest.get(len % 2..).unwrap_or_default();
        Some((kind, data))
    }
}

enum Picture<'a> {
    Lossless(&'a [u8]),
    /// With the alpha of its pixels, which it has none of by itself.
    Lossy(&'a [u8], Option<&'a [u8]>),
}

struct File<'a> {
    width: u32,
    height: u32,
    has_alpha: bool,
    picture: Picture<'a>,
}

fn open(data: &[u8]) -> Result<File<'_>> {
    let rest = data.strip_prefix(b"RIFF").and_then(|rest| rest.get(4..));
    let rest = rest.and_then(|rest| rest.strip_prefix(b"WEBP"));
    let (mut told, mut alpha) = (None, None);
    for (kind, data) in Chunks(rest.ok_or("it does not begin as a WebP does")?) {
        let (width, height, has_alpha, picture) = match (kind, data) {
            (b"VP8X", &[flags, _, _, _, w0, w1, w2, h0, h1, h2, ..]) => {
                if flags & 2 != 0 {
                    return Err("it is animated");
                }
                let side = |bytes| u32::from_le_bytes(bytes) + 1;
                told = Some((
                    side([w0, w1, w2, 0]),
                    side([h0, h1, h2, 0]),
                    flags & 16 != 0,
                ));
                continue;
            }
            (b"ALPH", _) => {
                alpha = Some(data);
                continue;
            }
            (b"VP8L", _) => {
                let (width, height, has_alpha) = lossless::head(data)?;
                (width, height, has_alpha, Picture::Lossless(data))
            }
            (b"VP8 ", _) => {
                let (width, height) = lossy::size(data)?;
                (width, height, false, Picture::Lossy(data, alpha))
            }
            _ => continue,
        };
        let has_alpha = told.map_or(has_alpha, |(.., has_alpha)| has_alpha);
        if told.is_some_and(|(w, h, _)| (w, h) != (width, height)) {
            return Err("it is not as large as it says");
        }
        image_len(width, height)?;
        return Ok(File {
            width,
            height,
            has_alpha,
            picture,
        });
    }
    Err("it holds no picture")
}

pub fn dimensions(data: &[u8]) -> Result<(u32, u32)> {
    let file = open(data)?;
    Ok((file.width, file.height))
}

pub fn decode(data: &[u8]) -> Result<Pixels> {
    let File {
        width,
        height,
        has_alpha,
        picture,
    } = open(data)?;
    let (across, down) = (width as usize, height as usize);
    let pixels = match picture {
        Picture::Lossless(data) => {
            let mut pixels = lossless::read(&data[lossless::HEAD..], across, down)?;
            if !has_alpha {
                pixels.iter_mut().for_each(|[.., alpha]| *alpha = 255);
            }
            pixels
        }
        Picture::Lossy(data, alpha) => {
            let mut pixels = lossy::read(data)?;
            if let Some(alpha) = alpha.filter(|_| has_alpha) {
                read_alpha(alpha, &mut pixels, across)?;
            }
            pixels
        }
    };
    Ok(Pixels {
        has_alpha,
        image: DecodedTexture {
            width,
            height,
            rgba: pixels.into_flattened(),
        },
    })
}

/// Reads the alpha of a lossy picture into its pixels, rows of `width`.
fn read_alpha(data: &[u8], pixels: &mut [Pixel], width: usize) -> Result<()> {
    let (how, data) = data.split_first().ok_or(CUT_SHORT)?;
    let count = pixels.len();
    let set = |([.., alpha], new): (&mut Pixel, &u8)| *alpha = *new;
    match how & 3 {
        0 => pixels
            .iter_mut()
            .zip(data.get(..count).ok_or(CUT_SHORT)?)
            .for_each(set),
        1 => {
            let alphas = lossless::read(data, width, count / width)?;
            pixels
                .iter_mut()
                .zip(alphas.iter().map(|[_, green, ..]| green))
                .for_each(set);
        }
        _ => return Err("its alpha is packed in an unknown way"),
    }
    // Each is how far it is from what those before it suggest.
    let guess = how >> 2 & 3;
    if guess == 0 {
        return Ok(());
    }
    for at in 1..count {
        let is_first = at % width == 0;
        let left = i32::from(pixels[at - 1][3]);
        let guess = match at.checked_sub(width) {
            Some(up) if guess != 1 || is_first => {
                let above = i32::from(pixels[up][3]);
                if guess == 3 && !is_first {
                    (left + above - i32::from(pixels[up - 1][3])).clamp(0, 255)
                } else {
                    above
                }
            }
            _ => left,
        };
        pixels[at][3] = pixels[at][3].wrapping_add(guess as u8);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers without a pattern, the same every time.
    struct Random(u64);

    impl Random {
        fn below(&mut self, most: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % most
        }

        /// A picture of a few colors, of a slope with some noise, or of noise.
        fn picture(&mut self, width: usize, height: usize) -> Vec<u8> {
            let kind = self.below(3);
            let colors: Vec<_> = (0..1 + self.below(40))
                .map(|_| [0; 4].map(|_| self.below(256) as u8))
                .collect();
            let [across, down, noise] = [0; 3].map(|_| 1 + self.below(6));
            let mut pixels = Vec::new();
            let mut color = colors[0];
            for at in 0..width * height {
                match kind {
                    0 if self.below(5) == 0 => color = colors[self.below(colors.len())],
                    0 => {}
                    1 => {
                        let slope = across * (at % width) + down * (at / width);
                        color = [40, 60, 80, 200]
                            .map(|start| (start + slope + self.below(noise)).min(255) as u8);
                    }
                    _ => color = color.map(|_| self.below(256) as u8),
                }
                pixels.extend(color);
            }
            pixels
        }

        /// How a picture is written: any way that libwebp has.
        fn config(&mut self) -> ::webp::WebPConfig {
            let mut config = ::webp::WebPConfig::new().unwrap();
            let mut below = |most| self.below(most) as i32;
            config.lossless = below(2);
            config.quality = below(101) as f32;
            config.method = below(7);
            config.exact = below(2);
            config.segments = 1 + below(4);
            config.filter_strength = below(101);
            config.filter_sharpness = below(8);
            config.filter_type = below(2);
            config.autofilter = below(2);
            config.alpha_compression = below(2);
            config.alpha_filtering = below(3);
            config.partitions = below(4);
            config
        }
    }

    #[test]
    fn a_picture_is_read_as_libwebp_reads_it() {
        let mut random = Random(7);
        for round in 0..400 {
            let [width, height] = [0; 2].map(|_| 1 + random.below(1 + round / 6));
            let picture = random.picture(width, height);
            let file = ::webp::Encoder::from_rgba(&picture, width as u32, height as u32)
                .encode_advanced(&random.config())
                .unwrap();
            let theirs = ::webp::Decoder::new(&file).decode().unwrap();

            let ours = decode(&file).unwrap();
            let size = (ours.image.width as usize, ours.image.height as usize);
            assert_eq!(size, (width, height), "round {round}");
            assert_eq!(ours.has_alpha, theirs.is_alpha(), "round {round}");
            let theirs: Vec<_> = if theirs.is_alpha() {
                theirs.to_vec()
            } else {
                let opaque = theirs.as_chunks().0.iter();
                opaque.flat_map(|&[r, g, b]| [r, g, b, 255]).collect()
            };
            assert!(ours.image.rgba == theirs, "round {round}");
        }
    }

    #[test]
    fn a_broken_file_is_refused_or_read_as_something_else() {
        let mut random = Random(9);
        for _ in 0..60 {
            let [width, height] = [0; 2].map(|_| 1 + random.below(40));
            let picture = random.picture(width, height);
            let file = ::webp::Encoder::from_rgba(&picture, width as u32, height as u32)
                .encode_advanced(&random.config())
                .unwrap();
            for _ in 0..20 {
                let mut broken = file.to_vec();
                for _ in 0..1 + random.below(4) {
                    let at = random.below(broken.len());
                    broken[at] = random.below(256) as u8;
                }
                broken.truncate(random.below(4 * broken.len()));
                if let Ok(read) = decode(&broken) {
                    let (width, height) = dimensions(&broken).unwrap();
                    assert_eq!((read.image.width, read.image.height), (width, height));
                    assert_eq!(read.image.rgba.len() as u64, 4 * u64::from(width * height));
                }
            }
            assert!(decode(&file[..file.len() / 2]).is_err());
        }
    }
}
