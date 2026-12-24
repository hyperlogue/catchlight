#[cfg(all(feature = "gemini", not(target_arch = "wasm32")))]
mod gemini;
#[cfg(all(feature = "gpt", not(target_arch = "wasm32")))]
mod gpt;
#[cfg(all(any(feature = "gpt", feature = "gemini"), not(target_arch = "wasm32")))]
mod service;

#[cfg(all(feature = "gemini", not(target_arch = "wasm32")))]
pub use gemini::GeminiEditor;
#[cfg(all(feature = "gpt", not(target_arch = "wasm32")))]
pub use gpt::GptEditor;

use serde::{Deserialize, Serialize};

use crate::error::{Result, RigError};
use crate::grid::{Rgb8, Rgba8, Window};
use crate::images;
use crate::ops::pil;

pub const DEFAULT_MODEL: &str = "gpt-image-2.6-sunburst";
pub const GEMINI_DEFAULT_MODEL: &str = "gemini-nano-banana-3";

const MAX_EDGE: f64 = 3840.0;
const BUDGET: f64 = 3840.0 * 2160.0;
const MIN_BUDGET: f64 = 655_360.0;
const MAX_ASPECT: f64 = 3.0;

/// How the images of a [`Reply`] are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    /// Each image is the picture as drawn.
    AsDrawn,
    /// Each image is a page of `canvas` (width and height) drawn at the
    /// model's own size, with the picture asked for, `width` by `height`,
    /// in its middle.
    OnPage {
        width: usize,
        height: usize,
        canvas: (usize, usize),
    },
}

/// A request's reply exactly as the service sent it: its images' bytes,
/// only decoded from the base64 they travelled in, and how to read them.
/// An image that was not even base64 is kept as its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub images: Vec<Vec<u8>>,
    pub reading: Reading,
    /// The whole body of a reply the service accepted but no image could
    /// be taken from, and why.
    pub unread: Option<Unread>,
}

/// A paid reply without an image to take: its body as it came, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    pub body: Vec<u8>,
    /// Such as what the service said instead of drawing.
    pub why: String,
}

fn unusable(message: impl Into<String>) -> RigError {
    RigError::Source(message.into())
}

impl Reply {
    /// `layers` as a reply that drew them, as stand-ins for a service do.
    pub fn of_layers(layers: &[Rgba8]) -> Result<Self> {
        Ok(Self {
            images: layers.iter().map(pil::encode_png).collect::<Result<_>>()?,
            reading: Reading::AsDrawn,
            unread: None,
        })
    }

    /// `picture` as a reply that drew it.
    pub fn of_picture(picture: &Rgb8) -> Result<Self> {
        Ok(Self {
            images: vec![pil::encode_rgb_png(picture)?],
            reading: Reading::AsDrawn,
            unread: None,
        })
    }

    /// A reply whose `body` holds no image to take, for `why`.
    #[must_use]
    pub fn unread(body: Vec<u8>, why: impl Into<String>, reading: Reading) -> Self {
        Self {
            images: Vec::new(),
            reading,
            unread: Some(Unread {
                body,
                why: why.into(),
            }),
        }
    }

    fn check(&self) -> Result<()> {
        match &self.unread {
            Some(unread) => Err(unusable(unread.why.clone())),
            None if self.images.is_empty() => Err(unusable("the reply has no image")),
            None => Ok(()),
        }
    }

    fn image(&self, index: usize) -> Result<Rgba8> {
        let bytes = &self.images[index];
        images::read(bytes, "reply's image")
            .map_err(|e| unusable(format!("image {} of the reply: {e}", index + 1)))
    }

    /// The reply's first image as the picture asked for, on white.
    pub fn picture(&self) -> Result<Rgb8> {
        self.check()?;
        let picture = pil::on_white(&self.image(0)?);
        Ok(match self.reading {
            Reading::AsDrawn => picture,
            Reading::OnPage {
                width,
                height,
                canvas: (canvas_w, canvas_h),
            } => {
                let page = pil::resize(&picture, (canvas_h, canvas_w), pil::Filter::Lanczos);
                let (top, left) = ((canvas_h - height) / 2, (canvas_w - width) / 2);
                page.crop(Window {
                    y0: top,
                    y1: top + height,
                    x0: left,
                    x1: left + width,
                })
            }
        })
    }

    /// [`Self::picture`] as the PNG the rig reads.
    pub fn png(&self) -> Result<Vec<u8>> {
        pil::encode_rgb_png(&self.picture()?)
    }

    /// Every image as a layer of the picture asked for, at the size the
    /// model drew it; refused unless they are all one size.
    pub fn layers(&self) -> Result<Vec<Rgba8>> {
        self.check()?;
        let mut layers: Vec<Rgba8> = Vec::with_capacity(self.images.len());
        for index in 0..self.images.len() {
            let layer = self.image(index)?;
            let layer = match self.reading {
                Reading::AsDrawn => layer,
                // The page's margins are cut off at the size it was drawn.
                Reading::OnPage {
                    width,
                    height,
                    canvas: (canvas_w, canvas_h),
                } => {
                    let (h, w) = layer.shape();
                    let across = |at: usize, of: usize, drawn: usize| (at * drawn + of / 2) / of;
                    layer.crop(Window {
                        y0: across((canvas_h - height) / 2, canvas_h, h),
                        y1: across((canvas_h - height) / 2 + height, canvas_h, h),
                        x0: across((canvas_w - width) / 2, canvas_w, w),
                        x1: across((canvas_w - width) / 2 + width, canvas_w, w),
                    })
                }
            };
            if let Some(first) = layers.first()
                && first.shape() != layer.shape()
            {
                let ((h0, w0), (h, w)) = (first.shape(), layer.shape());
                return Err(unusable(format!(
                    "the reply's layers are not all one size: {w0}×{h0} and {w}×{h}"
                )));
            }
            layers.push(layer);
        }
        Ok(layers)
    }
}

/// An image model that draws a picture from a reference.
pub trait ImageEditor: std::fmt::Debug {
    /// Asks for the picture `prompt` describes of `reference`, `size` wide
    /// and high, and returns the reply as sent. Every call may cost money.
    fn ask(&self, reference: &Rgb8, prompt: &str, size: (usize, usize)) -> Result<Reply>;

    /// [`Self::ask`], read as the picture.
    fn edit(&self, reference: &Rgb8, prompt: &str, size: (usize, usize)) -> Result<Rgb8> {
        self.ask(reference, prompt, size)?.picture()
    }
}

/// An image model that takes a picture apart into registered layers.
pub trait LayerSplitter: std::fmt::Debug {
    /// Asks for the layers `prompt` lists of `pictures[0]`, in its order;
    /// later pictures are references in the same framing. `size` is the
    /// width and height the pictures are sent at. Returns the reply as sent;
    /// every call may cost money.
    fn ask_layers(&self, pictures: &[&Rgb8], prompt: &str, size: (usize, usize)) -> Result<Reply>;

    /// [`Self::ask_layers`], read as layers: all one shape, as large as the
    /// model drew them, covering what was sent.
    fn layers(&self, pictures: &[&Rgb8], prompt: &str, size: (usize, usize)) -> Result<Vec<Rgba8>> {
        self.ask_layers(pictures, prompt, size)?.layers()
    }
}

#[must_use]
pub fn legal_size(w: f64, h: f64) -> (usize, usize) {
    let (w, h) = (w.max(h / MAX_ASPECT), h.max(w / MAX_ASPECT));
    let s = (MAX_EDGE / w.max(h)).min(1.0);
    let (w, h) = (w * s, h * s);
    let s = (BUDGET / (w * h)).sqrt().min(1.0);
    let step = |v: f64| ((v / 16.0).floor() * 16.0).max(16.0);
    let (w, h) = (step(w * s), step(h * s));
    let (w, h) = (w.min(h * MAX_ASPECT), h.min(w * MAX_ASPECT));
    if w * h >= MIN_BUDGET {
        return (w as usize, h as usize);
    }
    let scale = (MIN_BUDGET / (w * h)).sqrt();
    let grow = |v: f64| (v * scale / 16.0).ceil() as usize * 16;
    (grow(w), grow(h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn on_page(images: Vec<Vec<u8>>) -> Reply {
        Reply {
            images,
            reading: Reading::OnPage {
                width: 4,
                height: 2,
                canvas: (8, 4),
            },
            unread: None,
        }
    }

    #[test]
    fn a_reply_is_read_from_its_page() {
        // Drawn at twice the page's size: the middle 8 by 4 is the picture.
        let drawn = Grid::from_fn(8, 16, |y, x| {
            let inside = (2..6).contains(&y) && (4..12).contains(&x);
            if inside { [0, 0, 0, 255] } else { [9, 9, 9, 0] }
        });
        let png = pil::encode_png(&drawn).unwrap();
        let reply = on_page(vec![png.clone(), png]);
        let layers = reply.layers().unwrap();
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].shape(), (4, 8));
        assert!(layers[0].data().iter().all(|pixel| pixel[3] == 255));
        let picture = reply.picture().unwrap();
        assert_eq!(picture.shape(), (2, 4));
    }

    #[test]
    fn a_reply_that_cannot_be_read_says_why() {
        let small = pil::encode_png(&Rgba8::new(2, 2, [0; 4])).unwrap();
        let large = pil::encode_png(&Rgba8::new(3, 2, [0; 4])).unwrap();
        let mixed = Reply {
            images: vec![small.clone(), large],
            reading: Reading::AsDrawn,
            unread: None,
        };
        let error = mixed.layers().unwrap_err().to_string();
        assert!(error.contains("2×2 and 2×3"), "{error}");
        let broken = Reply {
            images: vec![small, b"text".to_vec()],
            reading: Reading::AsDrawn,
            unread: None,
        };
        let error = broken.layers().unwrap_err().to_string();
        assert!(error.contains("image 2 of the reply"), "{error}");
        let empty = Reply {
            images: Vec::new(),
            reading: Reading::AsDrawn,
            unread: None,
        };
        assert!(empty.picture().is_err());
    }

    #[test]
    fn sizes_are_ones_the_service_takes() {
        for ((w, h), wanted) in [
            ((1232.0, 816.5), (1232, 816)),
            ((5000.0, 5000.0), (2880, 2880)),
            ((9000.0, 1000.0), (3840, 1280)),
            ((100.0, 1000.0), (480, 1408)),
            ((20.0, 20.0), (816, 816)),
        ] {
            assert_eq!(legal_size(w, h), wanted, "{w} {h}");
        }
    }
}
