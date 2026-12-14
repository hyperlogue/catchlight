use std::collections::BTreeMap;

use crate::error::{Result, RigError};
use crate::eyesheet::{self, Frame, Marks};
use crate::grid::{Gray, Grid, Mask, Rgb8, Rgba8, Window};
use crate::headgraph;
use crate::image_edit::{ImageEditor, Reply};
use crate::layers::Layers;
use crate::layers::MAX_SIDE;
use crate::mouthsheet;
use crate::ops::{cv, pil};
use crate::rig::expression_guides::ExpressionGuides;
use crate::rig::frame::{Anchors, SIDES};
use crate::rig::layers::{Rect, Stack};

const MAX_PIXELS: usize = 1 << 24;
const PORTRAIT: usize = 1024;

fn refused(message: impl Into<String>) -> RigError {
    RigError::Expression(message.into())
}

#[must_use]
pub fn reference(layers: &Layers) -> Rgb8 {
    if let Some(source) = &layers.source {
        return source.clone();
    }
    let mut page = Rgba8::new(layers.height, layers.width, [255; 4]);
    for part in &layers.parts {
        let start = |at: f64| (at.max(0.0) as usize, (-at).max(0.0) as usize);
        let ((x, left), (y, top)) = (start(part.place[0]), start(part.place[1]));
        let (h, w) = part.image.shape();
        if left < w && top < h {
            let visible = part.image.crop(Window {
                y0: top,
                y1: h,
                x0: left,
                x1: w,
            });
            pil::alpha_composite(&mut page, &visible, (y, x));
        }
    }
    page.rgb8()
}

fn eye_frame(reference: &Rgb8, anchors: &Anchors) -> Result<Frame> {
    let canvas = |p| anchors.roll.to_canvas(p);
    let marks = anchors.eyes.iter().map(|(&side, eye)| {
        let marks = Marks {
            opening: eye.opening.corners().map(canvas),
            corners: eye.corners.map(canvas),
        };
        (side, marks)
    });
    eyesheet::frame(reference, &marks.collect::<BTreeMap<_, _>>())
}

fn cover(stack: &Stack, sent: &Frame) -> Mask {
    let mut cover = Gray::new(sent.size.1, sent.size.0, 0.0);
    let face = stack.position("face").unwrap_or(0);
    for layer in &stack.layers[face..] {
        if !layer.tag.contains("hair") || layer.tag.contains("shadow") {
            continue;
        }
        let step = layer.texels_per_unit().recip() * sent.scale;
        let [x, y, ..] = layer.place;
        let matrix = [
            [
                step.x,
                0.0,
                (x - sent.origin.x) * sent.scale + sent.offset.x,
            ],
            [
                0.0,
                step.y,
                (y - sent.origin.y) * sent.scale + sent.offset.y,
            ],
        ];
        let matrix = matrix.map(|row| row.map(|v| f64::from(v as f32)));
        let hair = cv::warp_affine(&layer.alpha, &matrix, cover.shape());
        cover.zip_apply(&hair, |cover, &hair| *cover = cover.max(hair));
    }
    cover.map(|&alpha| alpha > 0.5)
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
    Ok(pil::thumbnail(&face, bound, pil::Filter::Lanczos))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawing {
    MouthSheet,
    ClosedEyes,
    HeadGraph,
}

impl Drawing {
    /// The prompt [`request`] sends for this drawing.
    #[must_use]
    pub const fn prompt(self) -> &'static str {
        match self {
            Self::MouthSheet => mouthsheet::PROMPT,
            Self::ClosedEyes => eyesheet::PROMPT,
            Self::HeadGraph => headgraph::PROMPT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtRequest {
    pub picture: Rgb8,
    pub prompt: &'static str,
    pub size: (usize, usize),
}

impl ArtRequest {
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

    pub fn draw(&self, editor: &dyn ImageEditor) -> Result<Vec<u8>> {
        read_drawn(&self.ask(editor)?)
    }
}

/// A picture's reply as the PNG the rig reads.
pub fn read_drawn(reply: &Reply) -> Result<Vec<u8>> {
    pil::encode_rgb_png(&reply.picture()?)
}

fn has_eyes(anchors: &Anchors) -> bool {
    anchors.eyes.keys().eq(&SIDES)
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
        Drawing::ClosedEyes if has_eyes(anchors) => {
            let sent = eye_frame(reference, anchors)?;
            Some(ArtRequest {
                picture: sent.picture,
                prompt: eyesheet::PROMPT,
                size: sent.size,
            })
        }
        Drawing::HeadGraph => Some(ArtRequest {
            picture: headgraph::frame(reference, anchors)?.picture,
            prompt: headgraph::PROMPT,
            size: headgraph::SIZE,
        }),
        _ => None,
    })
}

pub fn on_white(bytes: &[u8]) -> Result<Rgb8> {
    Ok(pil::on_white(&pil::decode_rgba(bytes)?))
}

pub fn enhance(
    stack: &Stack,
    anchors: &Anchors,
    reference: &Rgb8,
    mouth_sheet: Option<&[u8]>,
    closed_eyes: Option<&[u8]>,
) -> Result<ExpressionGuides> {
    let mut guides = ExpressionGuides::default();
    if let Some(file) = mouth_sheet {
        if anchors.mouth.is_none() {
            return Err(refused("a mouth sheet needs a measured mouth"));
        }
        let read = mouthsheet::read(&decode(file, "mouth sheet", small_enough, on_white)?)?;
        if !read.doubts.is_empty() {
            let doubts = read.doubts.join(", ");
            return Err(refused(format!("unreadable mouth sheet: {doubts}")));
        }
        guides.mouth = Some(read.mouth);
    }
    if let Some(file) = closed_eyes {
        if !has_eyes(anchors) {
            return Err(refused(
                "a closed-eye image needs two measured eye openings",
            ));
        }
        let sent = eye_frame(reference, anchors)?;
        let matches = |shape: (usize, usize), name: &str| {
            if shape == sent.picture.shape() {
                return Ok(());
            }
            let size = sent.size;
            Err(refused(format!(
                "{name} must match the framed reference at {size:?}"
            )))
        };
        let page = decode(file, "closed-eye picture", matches, on_white)?;
        let hair = cover(stack, &sent);
        let read = eyesheet::read(&page, &sent.picture, &sent.eyes, &hair);
        if !read.doubts.is_empty() {
            let doubts = read.doubts.join(", ");
            return Err(refused(format!("unreadable closed-eye picture: {doubts}")));
        }
        guides.closed_eyes = Some(read.eyes);
    }
    guides.check()?;
    Ok(guides)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::layers::Part;
    use crate::mouthsheet::tests::atlas;
    use crate::rig::frame::{self, tests::portrait};
    use crate::rig::layers::Layer;

    const SKIN: [u8; 3] = [230, 190, 170];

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

    pub fn shut(sent: &Frame, sag: f64, hidden: &Mask) -> Rgb8 {
        Grid::from_fn(sent.picture.h(), sent.picture.w(), |row, column| {
            let before = sent.picture[(row, column)];
            for eye in sent.eyes.values() {
                let [left, right] = eye.corners;
                let width = right.x - left.x;
                let t = (column as f64 - left.x) / width;
                let drop = (row as f64 - left.y) / width;
                if hidden[(row, column)] || !(-0.1..1.1).contains(&t) || drop.abs() > 0.55 {
                    continue;
                }
                let lash = drop - sag * 4.0 * t * (1.0 - t);
                let crease = drop + 0.3 - 0.05 * t;
                return if (0.0..=1.0).contains(&t) && lash.abs() < 0.03 {
                    [65, 32, 32]
                } else if (0.15..0.85).contains(&t) && crease.abs() < 0.01 {
                    [190, 145, 130]
                } else {
                    SKIN
                };
            }
            before
        })
    }

    #[derive(Debug)]
    pub struct Pages {
        pub sheet: Rgb8,
        pub shut: Rgb8,
    }

    impl ImageEditor for Pages {
        fn ask(&self, _: &Rgb8, prompt: &str, (w, h): (usize, usize)) -> Result<Reply> {
            if prompt == mouthsheet::PROMPT {
                assert_eq!((w, h), mouthsheet::SIZE);
                return Reply::of_picture(&self.sheet);
            }
            assert_eq!(prompt, eyesheet::PROMPT);
            assert_eq!((h, w), self.shut.shape());
            Reply::of_picture(&self.shut)
        }
    }

    pub fn hair_of(sag: f64) -> (Frame, Mask, Rgb8) {
        let (stack, anchors, picture, pages) = setting(sag);
        let sent = eye_frame(&picture, &anchors).unwrap();
        let hair = cover(&stack, &sent);
        (sent, hair, pages.shut)
    }

    pub fn setting(sag: f64) -> (Stack, Anchors, Rgb8, Pages) {
        let stack = character();
        let anchors = frame::measure(&stack).unwrap();
        let picture = reference(&layers(&stack));
        let sent = eye_frame(&picture, &anchors).unwrap();
        let shut = shut(&sent, sag, &cover(&stack, &sent));
        let sheet = atlas();
        (stack, anchors, picture, Pages { sheet, shut })
    }

    fn message<T>(result: Result<T>) -> String {
        match result {
            Err(RigError::Expression(message)) => message,
            Err(error) => format!("{error:?}"),
            Ok(_) => String::new(),
        }
    }

    #[test]
    fn drawn_pages_become_guides() {
        let (stack, anchors, picture, pages) = setting(0.12);
        let sent = eye_frame(&picture, &anchors).unwrap();
        assert_eq!(cover(&stack, &sent).count(), 8287);

        let read = |sheet: Option<&[u8]>, eyes: Option<&[u8]>| {
            enhance(&stack, &anchors, &picture, sheet, eyes).unwrap()
        };
        let draw = |drawing| {
            let request = request(drawing, &picture, &anchors).unwrap().unwrap();
            request.draw(&pages).unwrap()
        };
        let sheet = draw(Drawing::MouthSheet);
        let shut = draw(Drawing::ClosedEyes);
        let drawn = read(Some(&sheet), Some(&shut));
        assert!(drawn.mouth.is_some() && drawn.closed_eyes.is_some());
        assert_eq!(read(None, None), ExpressionGuides::default());
        let mouth = read(Some(&sheet), None);
        assert_eq!(
            (mouth.mouth, mouth.closed_eyes),
            (drawn.mouth.clone(), None)
        );
        let eyes = read(None, Some(&shut));
        assert_eq!((eyes.mouth, eyes.closed_eyes), (None, drawn.closed_eyes));
    }

    #[test]
    fn a_missing_source_is_composed_from_its_parts_and_cropped() {
        let part = |x: f64, y: f64, value: u8| {
            let image = Rgba8::new(2, 2, [value, 0, 0, 255]);
            Part::new("part", [x, y, 2.0, 2.0], image)
        };
        let mut layers = layers(&Stack::new(glam::dvec2(3.0, 2.0), Vec::new()));
        layers.parts = vec![part(-1.0, 0.0, 10), part(2.0, 1.0, 20), part(-5.0, 9.0, 30)];
        let (a, b, white) = ([10, 0, 0], [20, 0, 0], [255; 3]);
        assert_eq!(reference(&layers).data(), [a, white, white, a, white, b]);
        layers.source = Some(Rgb8::new(1, 1, [4; 3]));
        assert_eq!(reference(&layers).data(), [[4; 3]]);
    }

    #[test]
    fn bad_pages_are_refused() {
        let (stack, anchors, picture, _) = setting(0.12);
        let read = |sheet: Option<&[u8]>, eyes: Option<&[u8]>| {
            message(enhance(&stack, &anchors, &picture, sheet, eyes))
        };
        let blank = pil::encode_rgb_png(&Rgb8::new(90, 90, [255; 3])).unwrap();
        assert_eq!(
            read(Some(&blank), None),
            "a cell of the mouth sheet has no skin patch"
        );
        assert_eq!(
            read(None, Some(&blank)),
            "closed-eye picture must match the framed reference at (1088, 896)"
        );
        for bad in [&b""[..], b"text", &blank[..30], &blank[..blank.len() / 2]] {
            let wanted = "mouth sheet is not a readable PNG or JPEG";
            assert!(read(Some(bad), None).contains(wanted));
        }
        let mut no_mouth = anchors.clone();
        no_mouth.mouth = None;
        let missing = request(Drawing::MouthSheet, &picture, &no_mouth).unwrap();
        assert_eq!(missing, None);
        let found = enhance(&stack, &no_mouth, &picture, Some(&blank), None);
        assert_eq!(message(found), "a mouth sheet needs a measured mouth");
        let mut one_eye = anchors.clone();
        one_eye.eyes.remove("l");
        let missing = request(Drawing::ClosedEyes, &picture, &one_eye).unwrap();
        assert_eq!(missing, None);
        let found = enhance(&stack, &one_eye, &picture, None, Some(&blank));
        assert_eq!(
            message(found),
            "a closed-eye image needs two measured eye openings"
        );
        let shut = pil::encode_rgb_png(&setting(-0.2).3.shut).unwrap();
        assert_eq!(
            read(None, Some(&shut)),
            "unreadable closed-eye picture: eye l closes upward, like a smiling crescent, \
             eye r closes upward, like a smiling crescent"
        );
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
