use crate::error::{Result, RigError};
use crate::grid::{Grid, Rgb8, Window};
use crate::image_edit::{ImageEditor, Reply};
use crate::images;
use crate::layers::MAX_SIDE;
use crate::mouthsheet;
use crate::ops::pil;
use crate::rig::expression_guides::ExpressionGuides;
use crate::rig::frame::Anchors;
use crate::rig::layers::Rect;

const MAX_PIXELS: usize = 1 << 24;
const PORTRAIT: usize = 1024;

fn refused(message: impl Into<String>) -> RigError {
    RigError::Expression(message.into())
}

fn portrait(reference: &Rgb8, anchors: &Anchors) -> Result<Rgb8> {
    let face = Rect::of(&anchors.face.corners().map(|p| anchors.roll.to_canvas(p)));
    let margin = 0.2 * anchors.face.w();
    let window = Window {
        y0: (face.y0 - margin) as usize,
        y1: ((face.y1 + margin).ceil() as usize).min(reference.h()),
        x0: (face.x0 - margin) as usize,
        x1: ((face.x1 + margin).ceil() as usize).min(reference.w()),
    };
    if window.x0 >= window.x1 || window.y0 >= window.y1 {
        return Err(refused("the face lies outside the drawing"));
    }
    let bound = (PORTRAIT, PORTRAIT);
    let face = reference.crop(window);
    Ok(pil::thumbnail(&face, bound))
}

pub fn small_enough((h, w): (usize, usize), name: &str) -> Result<()> {
    if h > MAX_SIDE || w > MAX_SIDE || h * w > MAX_PIXELS {
        return Err(refused(format!("the {name} is too large ({w} by {h})")));
    }
    Ok(())
}

pub fn decode<T>(
    bytes: &[u8],
    name: &str,
    check: impl Fn((usize, usize), &str) -> Result<()>,
    decode: impl Fn(&[u8]) -> Result<Grid<T>>,
) -> Result<Grid<T>> {
    let unreadable = |error| refused(format!("the {name} is not a readable PNG or JPEG: {error}"));
    check(pil::shape(bytes).map_err(unreadable)?, name)?;
    decode(bytes).map_err(unreadable)
}

/// A sheet of expressions that an image model can draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawing {
    MouthSheet,
}

impl Drawing {
    /// The prompt an [`ArtRequest`] for this drawing carries.
    #[must_use]
    pub const fn prompt(self) -> &'static str {
        match self {
            Self::MouthSheet => mouthsheet::PROMPT,
        }
    }
}

/// What to send an image model for a [`Drawing`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtRequest {
    pub picture: Rgb8,
    pub prompt: &'static str,
    pub size: (usize, usize),
}

impl ArtRequest {
    /// Its picture as a PNG file.
    pub fn png(&self) -> Result<Vec<u8>> {
        pil::encode_rgb_png(&self.picture)
    }

    /// Asks `editor` for the picture; the reply is as the service sent it.
    pub fn ask(&self, editor: &dyn ImageEditor) -> Result<Reply> {
        self.ask_with(editor, self.prompt)
    }

    /// Asks `editor` for the picture with `prompt` in place of the default.
    pub fn ask_with(&self, editor: &dyn ImageEditor, prompt: &str) -> Result<Reply> {
        editor.ask(&self.picture, prompt, self.size)
    }

    /// Asks `editor` for the picture and gives it as a PNG file.
    pub fn draw(&self, editor: &dyn ImageEditor) -> Result<Vec<u8>> {
        self.ask(editor)?.png()
    }
}

pub fn request(
    drawing: Drawing,
    reference: &Rgb8,
    anchors: &Anchors,
) -> Result<Option<ArtRequest>> {
    Ok(match drawing {
        Drawing::MouthSheet if anchors.mouth.is_some() => Some(ArtRequest {
            picture: portrait(reference, anchors)?,
            prompt: mouthsheet::PROMPT,
            size: mouthsheet::SIZE,
        }),
        Drawing::MouthSheet => None,
    })
}

pub fn on_white(bytes: &[u8]) -> Result<Rgb8> {
    Ok(pil::on_white(&pil::decode_rgba(bytes)?))
}

pub fn enhance(anchors: &Anchors, mouth_sheet: Option<&[u8]>) -> Result<ExpressionGuides> {
    let mut guides = ExpressionGuides::default();
    if let Some(file) = mouth_sheet {
        if anchors.mouth.is_none() {
            return Err(refused("a mouth sheet needs a measured mouth"));
        }
        let read = mouthsheet::read(&images::read_on_white(file, "mouth sheet")?)?;
        if !read.doubts.is_empty() {
            let doubts = read.doubts.join(", ");
            return Err(refused(format!("unreadable mouth sheet: {doubts}")));
        }
        guides.mouth = Some(read.mouth);
    }
    Ok(guides)
}

#[cfg(test)]
pub mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::grid::Rgba8;
    use crate::layers::{Layers, Part};
    use crate::mouthsheet::tests::atlas;
    use crate::rig::frame::{self, tests::portrait};
    use crate::rig::layers::{Layer, Stack};

    pub fn character() -> Stack {
        let mut layers = portrait().layers;
        for (side, x) in [("r", 111.0), ("l", 163.0)] {
            for (tag, y, h, colour) in [
                ("eye-aperture", 90, 12, [240; 3]),
                ("eyelash-bottom", 100, 4, [60, 40, 40]),
                ("eyelash", 86, 6, [60, 40, 40]),
            ] {
                let [r, g, b] = colour;
                let image = Rgba8::new(h, 26, [r, g, b, 255]);
                let place = [x, f64::from(y), 26.0, h as f64];
                layers.push(Layer::new(format!("{tag}-{side}"), place, image));
            }
        }
        let strand = Rgba8::new(50, 2, [90, 60, 120, 255]);
        layers.push(Layer::new("front hair", [184.0, 60.0, 2.0, 50.0], strand));
        Stack::new(portrait().world, layers)
    }

    pub fn layers(stack: &Stack) -> Layers {
        let part = |layer: &Layer| Part::new(&layer.name, layer.place, layer.image.clone());
        Layers {
            width: stack.world.x as usize,
            height: stack.world.y as usize,
            parts: stack.layers.iter().map(part).collect(),
            source: None,
            mattes: BTreeMap::new(),
            head: None,
        }
    }

    #[derive(Debug)]
    struct Page(Rgb8);

    impl ImageEditor for Page {
        fn ask(&self, _: &Rgb8, prompt: &str, size: (usize, usize)) -> Result<Reply> {
            assert_eq!((prompt, size), (mouthsheet::PROMPT, mouthsheet::SIZE));
            Reply::of_picture(&self.0)
        }
    }

    fn setting() -> (Anchors, Rgb8) {
        let stack = character();
        let anchors = frame::measure(&stack).unwrap();
        (anchors, layers(&stack).drawing())
    }

    fn message<T>(result: Result<T>) -> String {
        match result {
            Err(RigError::Expression(message)) => message,
            Err(error) => format!("{error:?}"),
            Ok(_) => String::new(),
        }
    }

    #[test]
    fn a_drawn_page_becomes_a_guide() {
        let (anchors, picture) = setting();
        let request = request(Drawing::MouthSheet, &picture, &anchors);
        let sheet = request.unwrap().unwrap().draw(&Page(atlas())).unwrap();
        assert!(enhance(&anchors, Some(&sheet)).unwrap().mouth.is_some());
        let nothing = enhance(&anchors, None).unwrap();
        assert_eq!(nothing, ExpressionGuides::default());
    }

    #[test]
    fn bad_pages_are_refused() {
        let (anchors, picture) = setting();
        let read = |sheet: &[u8]| message(enhance(&anchors, Some(sheet)));
        let blank = pil::encode_rgb_png(&Rgb8::new(90, 90, [255; 3])).unwrap();
        assert_eq!(read(&blank), "a cell of the mouth sheet has no skin patch");
        for bad in [&b""[..], b"text", &blank[..30], &blank[..blank.len() / 2]] {
            let wanted = "mouth sheet is not a readable PNG or JPEG";
            assert!(read(bad).contains(wanted));
        }
        let mut no_mouth = anchors.clone();
        no_mouth.mouth = None;
        let missing = request(Drawing::MouthSheet, &picture, &no_mouth).unwrap();
        assert_eq!(missing, None);
        let found = enhance(&no_mouth, Some(&blank));
        assert_eq!(message(found), "a mouth sheet needs a measured mouth");
    }

    #[test]
    fn a_huge_page_is_refused_before_it_is_decoded() {
        let mut png = pil::encode_rgb_png(&Rgb8::new(1, 1, [0; 3])).unwrap();
        png[16..20].copy_from_slice(&5000_u32.to_be_bytes());
        png[20..24].copy_from_slice(&5001_u32.to_be_bytes());
        let mut crc = !0_u32;
        for byte in &png[12..29] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        let never = |_: &[u8]| -> Result<Rgb8> { panic!("decoded") };
        assert_eq!(
            message(decode(&png, "mouth sheet", small_enough, never)),
            "the mouth sheet is too large (5000 by 5001)"
        );
        assert!(small_enough((4096, 4096), "page").is_ok());
        assert!(small_enough((1, MAX_SIDE + 1), "page").is_err());
    }
}
