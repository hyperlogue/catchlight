//! Images the app supplies as RGBA pixels.

use std::sync::Arc;

use gpui_kit::{
    App, ImageSource, IntoElement, ObjectFit, ParentElement as _, Pixels, RenderImage, RenderOnce,
    Styled as _, StyledImage as _, Window, div, img, px,
};

use crate::common::into_element;
use crate::theme::TOKENS;

into_element!(Image);

/// Pixels ready to draw. Clones share them; make one per picture and keep
/// it, since each is uploaded once.
#[derive(Clone)]
pub struct ImageData(Arc<RenderImage>);

impl ImageData {
    /// An image from straight-alpha RGBA rows, top row first. `None` if
    /// `rgba` is not `width × height × 4` bytes.
    #[must_use]
    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<Self> {
        let expected = usize::try_from(u64::from(width) * u64::from(height) * 4).ok()?;
        if rgba.len() != expected || expected == 0 {
            return None;
        }
        // gpui draws BGRA.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let buffer = image::RgbaImage::from_raw(width, height, rgba)?;
        let frames = vec![image::Frame::new(buffer)];
        Some(Self(Arc::new(RenderImage::new(frames))))
    }

    /// Frees what drawing it uploaded, once no element shows it any more.
    pub fn release(&self, cx: &mut App) {
        cx.drop_image(Arc::clone(&self.0), None);
    }
}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = self.0.size(0);
        f.debug_struct("ImageData")
            .field("width", &size.width.0)
            .field("height", &size.height.0)
            .finish()
    }
}

/// An [`ImageData`] drawn whole inside its box, keeping its aspect.
#[must_use]
#[derive(Debug)]
pub struct Image {
    data: ImageData,
    /// The framed well's side, for a thumbnail.
    thumbnail: Option<Pixels>,
}

impl Image {
    /// Fills its container, as the web's review images.
    pub fn new(data: &ImageData) -> Self {
        Self {
            data: data.clone(),
            thumbnail: None,
        }
    }

    /// The web's 46 px artwork thumbnail, in a framed well;
    /// [`Image::size`] sets another size.
    pub fn thumbnail(data: &ImageData) -> Self {
        Self {
            data: data.clone(),
            thumbnail: Some(px(46.0)),
        }
    }

    /// Makes it a thumbnail `size` square, in the framed well.
    pub const fn size(mut self, size: Pixels) -> Self {
        self.thumbnail = Some(size);
        self
    }
}

impl RenderOnce for Image {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        // Insets rather than a full size: gpui gives an image its aspect
        // ratio, which a percentage size would let it grow out of its box.
        let picture = img(ImageSource::Render(self.data.0))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .object_fit(ObjectFit::Contain);
        if let Some(size) = self.thumbnail {
            div()
                .relative()
                .flex_none()
                .size(size)
                .rounded(px(7.0))
                .border_1()
                .border_color(t.border)
                .bg(t.surface)
                .overflow_hidden()
                .child(picture)
        } else {
            div()
                .relative()
                .size_full()
                .overflow_hidden()
                .child(picture)
        }
    }
}
