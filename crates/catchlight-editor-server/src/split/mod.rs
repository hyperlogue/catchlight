//! Splitting a character drawing into See-through's layers with an image
//! model that draws registered layers: the body in one request, then the
//! face from the body's head layer in a second.

use std::collections::BTreeMap;

use serde_json::json;

use catchlight_auto_rig::grid::{Rgb8, Rgba8, Window};
use catchlight_auto_rig::image_edit::{LayerSplitter, Reply};
use catchlight_auto_rig::images::{self, par_map};
use catchlight_auto_rig::{Result, RigError};
mod garments;
mod psd;
mod see_through;
mod stack;

pub use see_through::{Export, SeeThrough, attachments};
pub use stack::folder_attachments;
pub(crate) use stack::shaded;

/// Layers each request returns, its background first.
pub const LAYERS: usize = 10;
/// The canvas is enlarged at most this far by default.
pub const ENLARGE: f64 = 2.0;

/// The body is asked for at about this many pixels, inside the model's 2K.
const BODY_PIXELS: f64 = 3.9e6;
const FACE_SIDE: usize = 1024;
/// The face request's square, in head sizes.
const HEAD_MARGIN: f64 = 1.16;
const HEAD_ALPHA: u8 = 40;
/// The model leaves alpha this faint over the whole canvas.
const NOISE: u8 = 8;
const EMPTY: u8 = 16;

const HEAD: usize = 7;
const SKIN: usize = 1;
const LOWER_LASHES: &str = "eyelash-bottom";

#[derive(Clone, Copy)]
enum From {
    Body(usize),
    Face(usize),
}

/// See-through's tags from back to front, and the layer each comes from.
const ORDER: [(&str, From); 17] = [
    ("back hair", From::Body(1)),
    ("handwear", From::Body(3)),
    ("legwear", From::Body(4)),
    ("footwear", From::Body(5)),
    ("neck", From::Body(2)),
    ("topwear", From::Body(6)),
    ("ears", From::Face(2)),
    ("face", From::Face(SKIN)),
    ("eyewhite", From::Face(3)),
    ("irides", From::Face(4)),
    (LOWER_LASHES, From::Face(5)),
    ("eyelash", From::Face(6)),
    ("eyebrow", From::Face(7)),
    ("nose", From::Face(8)),
    ("mouth", From::Face(9)),
    ("front hair", From::Body(8)),
    ("headwear", From::Body(9)),
];

pub const BODY_PROMPT: &str = "\
Decompose this drawing of a standing character into 10 separate full-canvas \
registered layers for a 2.5D model, where the head turns and tilts, the arms swing \
and the hair sways, keeping every element at its EXACT original pixel coordinates \
and scale (do not re-center, enlarge, or crop any layer). Left and right are the \
character's own. The rig stacks the layers in the order listed, from back to front. \
Each part appears in exactly one layer, and every layer is complete where the layers \
in front of it covered it: inpaint those hidden parts so they continue their visible \
neighbours, with enough extra inpainted area that moving a part never opens a gap \
behind it.\n\
(1) The clean, fully inpainted background: the plain white page with the whole \
character removed.\n\
(2) The back hair, isolated at its exact original position and size on a transparent \
background: all hair that lies behind the head and the body: the back of the hairdo, \
any ponytail, bun or tail, and the mass behind the neck, the shoulders and the body, \
down to its lowest tips, as one continuous mass.\n\
(3) The neck, isolated at its exact original position and size on a transparent \
background: the bare neck down to below the collar line, and inpainted upwards \
behind the head: a full-width column of neck skin that continues up behind the jaw \
and chin to the height of the ears, so that the head can turn and tilt over it \
without showing a gap; complete where the head, hair or clothes cover it.\n\
(4) The arms, isolated at their exact original position and size on a transparent \
background: both arms, each whole from the shoulder to the fingertips, with its \
sleeve and hand and anything worn on the wrist, complete where hair or the upper \
clothing covers them.\n\
(5) The legs with the lower clothing, isolated at their exact original position and \
size on a transparent background: the trousers, skirt or shorts, complete up to the \
waistband where the upper clothing covers them, together with every bit of bare leg, \
ankle or sock that shows between the hem and the shoes, continued down into the \
shoes.\n\
(6) The shoes, isolated at their exact original position and size on a transparent \
background: both shoes, complete where the lower clothing covers them, without the \
ankles.\n\
(7) The upper clothing without sleeves, isolated at its exact original position and \
size on a transparent background: every garment worn on the torso (inner and outer \
tops together, with collar and any hood), cut off at the armholes, complete where \
hair or the arms cover it.\n\
(8) The head, isolated at its exact original position and size on a transparent \
background: the face with eyes, eyebrows, nose, mouth and ears, without hair and \
without the neck, the skull complete where the hair covered it.\n\
(9) The front hair, isolated at its exact original position and size on a \
transparent background: the fringe, the hair on top of the head as seen from the \
front, and every lock that hangs in front of the face, the shoulders or the clothes, \
each down to its tip.\n\
(10) The hair accessories, isolated at their exact original position and size on a \
transparent background: any hair tie, scrunchie, clip or band, whole. If there is \
none, this layer is fully transparent.\n\
A strand of hair belongs to one hair layer along its whole length. Keep the colours, \
line work and texture exactly as in the drawing: visible parts are copied pixel for \
pixel, not redrawn, darkened or restyled, including thin loose strands; every \
inpainted part continues its neighbours in the same colours and style.";

pub const FACE_PROMPT: &str = "\
Image 1 is the head layer of a drawn character (bald, without hair or neck), \
enlarged; image 2 is the original drawing at exactly the same framing, for reference \
only: it shows the art style. Decompose image 1 into 10 separate full-canvas \
registered layers for a 2.5D model, keeping every element at its EXACT original \
pixel coordinates and scale (do not re-center, enlarge, or crop any layer). The rig \
stacks the layers in the order listed, from back to front, so that the eyes can \
blink and look around, the brows can rise and the mouth can move: inpaint what each \
part covered so that moving it never opens a gap behind it.\n\
(1) The clean background: the plain white page with the head removed.\n\
(2) The empty face, isolated at its exact original position and size on a \
transparent background: the bald head and face as bare skin, without eyes, eyebrows, \
nose, mouth or ears: where those were, inpaint smooth skin that continues the face's \
own colour, blush and shading. Keep the outline of the skull, cheeks, jaw and chin \
exactly, with its line work all the way round.\n\
(3) The ears, isolated at their exact original position and size on a transparent \
background: both ears, whole, with outline, inner folds and shading, continued a \
little where they join the head.\n\
(4) The eye whites, isolated at their exact original position and size on a \
transparent background: the white of each eye with its soft shadow under the upper \
lid, filling the whole eye opening out to the lash lines, inpainted under the iris \
and a little under the lash lines.\n\
(5) The irises, isolated at their exact original position and size on a transparent \
background: each iris with its pupil, colours and highlights, completed to a whole \
round disc of the same width where the lids covered its top or bottom.\n\
(6) The lower lashes, isolated at their exact original position and size on a \
transparent background: each lower lash line with its lower lashes, nothing else.\n\
(7) The upper lashes, isolated at their exact original position and size on a \
transparent background: each upper lash line with its lashes and tail, and the \
eyelid crease above it, nothing else.\n\
(8) The eyebrows, isolated at their exact original position and size on a \
transparent background: both eyebrows, whole.\n\
(9) The nose, isolated at its exact original position and size on a transparent \
background: the nose's lines, shading and highlight.\n\
(10) The mouth, isolated at its exact original position and size on a transparent \
background: the lips' line, the lip colour and shading.\n\
Each part appears in exactly one layer. Keep colour, line work and texture exactly \
as in image 1: visible parts are copied pixel for pixel, crisp, not redrawn, \
recoloured or restyled; every line keeps its own thickness and colour, and every \
inpainted part continues its neighbours in the same colours and style.";
fn refused(message: impl Into<String>) -> RigError {
    RigError::Source(message.into())
}

fn counted(layers: Vec<Rgba8>, of: &str) -> Result<Vec<Rgba8>> {
    if layers.len() != LAYERS {
        let found = layers.len();
        return Err(refused(format!(
            "the image model drew {found} {of} layers, not {LAYERS}"
        )));
    }
    Ok(layers)
}

/// The body request: the drawing's ten layers, as large as the model drew
/// them. Their shape is the canvas of everything that follows.
pub fn body(splitter: &dyn LayerSplitter, drawing: &Rgb8) -> Result<Vec<Rgba8>> {
    read_body(&ask_body(splitter, drawing, BODY_PROMPT)?)
}

/// The body request's reply, as the service sent it.
pub fn ask_body(splitter: &dyn LayerSplitter, drawing: &Rgb8, prompt: &str) -> Result<Reply> {
    let (h, w) = drawing.shape();
    if h == 0 || w == 0 {
        return Err(refused("the drawing is empty"));
    }
    let scale = (BODY_PIXELS / (h * w) as f64).sqrt();
    let size = |side: usize| ((side as f64 * scale).round() as usize).max(1);
    splitter.ask_layers(&[drawing], prompt, (size(w), size(h)))
}

/// The body request's reply as its ten layers.
pub fn read_body(reply: &Reply) -> Result<Vec<Rgba8>> {
    counted(reply.layers()?, "body")
}

/// The square around the head layer the face request is framed on, as left,
/// top and side in canvas pixels; it may reach past the canvas.
fn head_box(body: &[Rgba8]) -> Result<(i64, i64, i64)> {
    let head = body.get(HEAD).ok_or_else(|| refused("no head layer"))?;
    let window = head
        .bounds_where(|pixel| pixel[3] > HEAD_ALPHA)
        .ok_or_else(|| refused("the image model drew no head"))?;
    let (h, w) = (window.y1 - window.y0, window.x1 - window.x0);
    let side = (h.max(w) as f64 * HEAD_MARGIN).round();
    let left = ((window.x0 + window.x1) as f64 / 2.0 - side / 2.0).round();
    let top = ((window.y0 + window.y1) as f64 / 2.0 - side / 2.0).round();
    Ok((left as i64, top as i64, side as i64))
}

/// The square at `left`, `top` of `picture`, white where it leaves it.
fn cut(picture: &Rgb8, (left, top, side): (i64, i64, i64)) -> Rgb8 {
    let (h, w) = (picture.h() as i64, picture.w() as i64);
    let (x0, y0) = (left.clamp(0, w), top.clamp(0, h));
    let (x1, y1) = ((left + side).clamp(0, w), (top + side).clamp(0, h));
    let mut page = Rgb8::new(side as usize, side as usize, [255; 3]);
    if x0 < x1 && y0 < y1 {
        let inside = picture.crop(Window {
            y0: y0 as usize,
            y1: y1 as usize,
            x0: x0 as usize,
            x1: x1 as usize,
        });
        page.paste((y0 - top) as usize, (x0 - left) as usize, &inside);
    }
    page
}

/// The face request: the ten layers of the body's head layer, on the square
/// `head_box` frames.
pub fn face(splitter: &dyn LayerSplitter, drawing: &Rgb8, body: &[Rgba8]) -> Result<Vec<Rgba8>> {
    read_face(&ask_face(splitter, drawing, body, FACE_PROMPT)?)
}

/// The face request's reply, as the service sent it.
pub fn ask_face(
    splitter: &dyn LayerSplitter,
    drawing: &Rgb8,
    body: &[Rgba8],
    prompt: &str,
) -> Result<Reply> {
    let at = head_box(body)?;
    let canvas = body[HEAD].shape();
    let side = (FACE_SIDE, FACE_SIDE);
    let framed = |picture: &Rgb8| images::resize(&cut(picture, at), side, images::Filter::Lanczos);
    let head = framed(&images::on_white(&body[HEAD]));
    let reference = framed(&images::resize(drawing, canvas, images::Filter::Lanczos));
    splitter.ask_layers(&[&head, &reference], prompt, side)
}

/// The face request's reply as its ten layers.
pub fn read_face(reply: &Reply) -> Result<Vec<Rgba8>> {
    counted(reply.layers()?, "face")
}

/// One part of the export: its name, box on the canvas and PNG.
type Part = (String, [i64; 4], Vec<u8>);

/// `layer`, whose corner is at `left`, `top` on the canvas, as a part, or
/// nothing when the model drew nothing in it.
fn part(name: &str, mut layer: Rgba8, (left, top): (i64, i64)) -> Result<Option<Part>> {
    for pixel in layer.data_mut() {
        if pixel[3] < NOISE {
            *pixel = [0; 4];
        }
    }
    if layer.data().iter().all(|pixel| pixel[3] < EMPTY) {
        return Ok(None);
    }
    let Some(window) = layer.bounds_where(|pixel| pixel[3] > 0) else {
        return Ok(None);
    };
    let xyxy = [
        left + window.x0 as i64,
        top + window.y0 as i64,
        left + window.x1 as i64,
        top + window.y1 as i64,
    ];
    let png = images::encode_png(&layer.crop(window))?;
    Ok(Some((name.to_owned(), xyxy, png)))
}

/// `layer` cut to the columns from `x0` to `x1`.
fn columns(layer: &Rgba8, x0: usize, x1: usize) -> Rgba8 {
    let mut cut = Rgba8::new(layer.h(), layer.w(), [0; 4]);
    for y in 0..layer.h() {
        cut.row_mut(y)[x0..x1].copy_from_slice(&layer.row(y)[x0..x1]);
    }
    cut
}

/// The layers as a See-through export. The canvas is enlarged, at most
/// `enlarge` times, toward the size at which the face layers keep the detail
/// they were drawn at.
pub fn assemble(
    drawing: &Rgb8,
    body: &[Rgba8],
    face: &[Rgba8],
    enlarge: f64,
) -> Result<SeeThrough> {
    if body.len() != LAYERS || face.len() != LAYERS {
        return Err(refused(format!(
            "a split needs {LAYERS} body and face layers"
        )));
    }
    let (left, top, side) = head_box(body)?;
    let (h, w) = body[HEAD].shape();
    let scale = (face[SKIN].w() as f64 / side as f64).clamp(1.0, enlarge.max(1.0));
    let scaled = |v: f64| (v * scale).round();
    let canvas = (scaled(h as f64) as usize, scaled(w as f64) as usize);
    let corner = (scaled(left as f64) as i64, scaled(top as f64) as i64);
    let face_side = scaled(side as f64) as usize;
    let placed =
        |layer: &Rgba8| images::resize(layer, (face_side, face_side), images::Filter::Lanczos);
    let skin = placed(&face[SKIN]);
    let columns_of_skin = skin.map(|pixel| pixel[3] > 0).any_column();
    let middle = match (
        columns_of_skin.iter().position(|&on| on),
        columns_of_skin.iter().rposition(|&on| on),
    ) {
        (Some(first), Some(last)) => (first + last) / 2,
        _ => return Err(refused("the image model drew no face")),
    };
    let found = par_map(&ORDER, |&(name, from)| -> Result<Vec<Part>> {
        let parts = match from {
            From::Body(layer) => {
                let layer = images::resize(&body[layer], canvas, images::Filter::Lanczos);
                vec![part(name, layer, (0, 0))?]
            }
            // The viewer's left is the character's right.
            From::Face(layer) if name == LOWER_LASHES => {
                let layer = placed(&face[layer]);
                let right = columns(&layer, 0, middle);
                let left = columns(&layer, middle, layer.w());
                vec![
                    part(&format!("{name}-r"), right, corner)?,
                    part(&format!("{name}-l"), left, corner)?,
                ]
            }
            From::Face(layer) => vec![part(name, placed(&face[layer]), corner)?],
        };
        Ok(parts.into_iter().flatten().collect())
    });
    let depths: BTreeMap<String, f64> = parts().into_iter().collect();
    let mut info = serde_json::Map::new();
    let mut images = BTreeMap::new();
    for parts in found {
        for (name, xyxy, png) in parts? {
            let depth = depths[&name];
            info.insert(name.clone(), json!({"xyxy": xyxy, "depth_median": depth}));
            images.insert(name, png);
        }
    }
    let info = json!({"frame_size": [canvas.0, canvas.1], "parts": info});
    let drawing = images::resize(drawing, canvas, images::Filter::Lanczos);
    Ok(SeeThrough {
        export: Export::Optimized {
            info: serde_json::to_vec_pretty(&info)?,
            images,
        },
        drawing: Some(images::encode_rgb_png(&drawing)?),
        head: None,
    })
}

/// Every part a split can make, back to front, with the depth it is given:
/// larger is farther, as See-through measures it. A part the image model
/// drew nothing in is left out of a split.
#[must_use]
pub fn parts() -> Vec<(String, f64)> {
    let last = ORDER.len() as f64;
    let depth = |index: f64| 1.0 - index / last;
    let mut parts = Vec::new();
    for (index, &(name, _)) in ORDER.iter().enumerate() {
        let index = index as f64;
        if name == LOWER_LASHES {
            for side in ["r", "l"] {
                parts.push((format!("{name}-{side}"), depth(index + 0.5)));
            }
        } else {
            parts.push((name.to_owned(), depth(index)));
        }
    }
    parts
}

/// A drawing taken apart in both requests and put together as a See-through
/// export.
pub fn split(splitter: &dyn LayerSplitter, drawing: &Rgb8) -> Result<SeeThrough> {
    let body = body(splitter, drawing)?;
    let face = face(splitter, drawing, &body)?;
    assemble(drawing, &body, &face, ENLARGE)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use catchlight_auto_rig::grid::Grid;

    const CANVAS: (usize, usize) = (300, 200);
    const HEAD_AT: Window = Window {
        y0: 40,
        y1: 90,
        x0: 80,
        x1: 120,
    };

    /// What a request was sent: its pictures' shapes, prompt and size.
    type Asked = (Vec<(usize, usize)>, String, (usize, usize));

    #[derive(Debug)]
    struct Model {
        drawn: usize,
        face_side: usize,
        asked: Mutex<Vec<Asked>>,
    }

    fn model(face_side: usize) -> Model {
        Model {
            drawn: LAYERS,
            face_side,
            asked: Mutex::new(Vec::new()),
        }
    }

    fn block(shape: (usize, usize), at: Window, pixel: [u8; 4]) -> Rgba8 {
        Grid::from_fn(shape.0, shape.1, |y, x| {
            let inside = (at.y0..at.y1).contains(&y) && (at.x0..at.x1).contains(&x);
            if inside { pixel } else { [0, 0, 0, 3] }
        })
    }

    fn window(y0: usize, y1: usize, x0: usize, x1: usize) -> Window {
        Window { y0, y1, x0, x1 }
    }

    fn body_layers() -> Vec<Rgba8> {
        (0..LAYERS)
            .map(|layer| match layer {
                0 => Rgba8::new(CANVAS.0, CANVAS.1, [255; 4]),
                HEAD => block(CANVAS, HEAD_AT, [240, 200, 180, 255]),
                // No hair accessory: only the model's faint noise.
                9 => Rgba8::new(CANVAS.0, CANVAS.1, [0, 0, 0, 12]),
                _ => block(CANVAS, window(100, 280, 50, 150), [layer as u8, 0, 0, 255]),
            })
            .collect()
    }

    fn face_layers(side: usize) -> Vec<Rgba8> {
        let unit = side / 8;
        (0..LAYERS)
            .map(|layer| {
                let at = match layer {
                    0 => window(0, side, 0, side),
                    SKIN => window(unit, 7 * unit, 2 * unit, 6 * unit),
                    // A pair of eyes, the lower lashes under each.
                    3..=6 => {
                        let row = if layer == 5 { 4 } else { 3 };
                        return Grid::from_fn(side, side, |y, x| {
                            let eye = y / unit == row && (x / unit == 2 || x / unit == 5);
                            if eye { [9, 9, 9, 255] } else { [0; 4] }
                        });
                    }
                    _ => window(3 * unit, 4 * unit, 3 * unit, 5 * unit),
                };
                block((side, side), at, [layer as u8, 0, 0, 255])
            })
            .collect()
    }

    impl LayerSplitter for Model {
        fn ask_layers(
            &self,
            pictures: &[&Rgb8],
            prompt: &str,
            size: (usize, usize),
        ) -> Result<Reply> {
            let shapes = pictures.iter().map(|picture| picture.shape()).collect();
            let mut asked = self.asked.lock().unwrap();
            asked.push((shapes, prompt.to_owned(), size));
            let mut layers = if pictures.len() == 1 {
                body_layers()
            } else {
                face_layers(self.face_side)
            };
            layers.truncate(self.drawn);
            Reply::of_layers(&layers)
        }
    }

    fn drawing() -> Rgb8 {
        Rgb8::new(600, 400, [250; 3])
    }

    fn parts(source: &SeeThrough) -> (serde_json::Value, Vec<String>) {
        let Export::Optimized { info, images } = &source.export else {
            panic!("not a layer folder");
        };
        let info: serde_json::Value = serde_json::from_slice(info).unwrap();
        let mut by_depth: Vec<(f64, String)> = info["parts"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, part)| (part["depth_median"].as_f64().unwrap(), name.clone()))
            .collect();
        by_depth.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        assert_eq!(images.len(), by_depth.len());
        (info, by_depth.into_iter().map(|(_, name)| name).collect())
    }

    #[test]
    fn a_drawing_is_split_in_two_requests_into_see_throughs_parts() {
        let model = model(160);
        let source = split(&model, &drawing()).unwrap();
        let asked = model.asked.lock().unwrap();
        let (shapes, prompt, (w, h)) = &asked[0];
        assert_eq!(
            (shapes.as_slice(), prompt.as_str()),
            (&[(600, 400)][..], BODY_PROMPT)
        );
        assert!(
            (*w as f64 * *h as f64 / BODY_PIXELS - 1.0).abs() < 0.01,
            "{w} {h}"
        );
        assert!((*w as f64 / *h as f64 - 2.0 / 3.0).abs() < 0.001, "{w} {h}");
        let (shapes, prompt, size) = &asked[1];
        assert_eq!(shapes.as_slice(), [(FACE_SIDE, FACE_SIDE); 2]);
        assert_eq!(
            (prompt.as_str(), *size),
            (FACE_PROMPT, (FACE_SIDE, FACE_SIDE))
        );

        let (info, back_to_front) = parts(&source);
        let wanted = [
            "back hair",
            "handwear",
            "legwear",
            "footwear",
            "neck",
            "topwear",
            "ears",
            "face",
            "eyewhite",
            "irides",
            "eyelash-bottom-l",
            "eyelash-bottom-r",
            "eyelash",
            "eyebrow",
            "nose",
            "mouth",
            "front hair",
        ];
        assert_eq!(back_to_front, wanted);
        // The head is 50 tall, so its square is 58 wide and drawn at 160:
        // the canvas doubles, which is as far as it is enlarged. Boxes
        // include the resampling's faint fringe.
        assert_eq!(info["frame_size"], json!([600, 400]));
        let at = |name: &str| info["parts"][name]["xyxy"].clone();
        assert_eq!(at("back hair"), json!([96, 196, 304, 564]));
        assert_eq!(at("face"), json!([170, 84, 230, 176]));
        assert_eq!(at("eyelash-bottom-r"), json!([170, 129, 186, 145]));
        assert_eq!(at("eyelash-bottom-l"), json!([214, 129, 230, 145]));
        let layers = source.layers().unwrap();
        assert_eq!((layers.width, layers.height), (400, 600));
    }

    #[test]
    fn the_canvas_stays_when_the_face_was_drawn_no_larger() {
        let body = body_layers();
        let source = assemble(&drawing(), &body, &face_layers(32), ENLARGE).unwrap();
        let (info, _) = parts(&source);
        assert_eq!(info["frame_size"], json!([300, 200]));
        assert_eq!(
            info["parts"]["back hair"]["xyxy"],
            json!([50, 100, 150, 280])
        );
        let small = assemble(&drawing(), &body, &face_layers(160), 1.0).unwrap();
        assert_eq!(parts(&small).0["frame_size"], json!([300, 200]));
    }

    #[test]
    fn a_reply_without_all_its_layers_is_refused() {
        let short = Model {
            drawn: 9,
            ..model(64)
        };
        let error = split(&short, &drawing()).unwrap_err().to_string();
        assert!(error.contains("9 body layers, not 10"), "{error}");
        let mut body = body_layers();
        body[HEAD] = Rgba8::new(CANVAS.0, CANVAS.1, [0; 4]);
        let error = face(&model(64), &drawing(), &body).unwrap_err().to_string();
        assert!(error.contains("no head"), "{error}");
    }

    #[test]
    fn a_split_is_written_as_the_folder_the_rig_reads() {
        let source = split(&model(64), &drawing()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        source.write_stack(folder.path()).unwrap();
        let rig = catchlight_auto_rig::Character::read_layer_stack(folder.path()).unwrap();
        let model = rig
            .build(&catchlight_auto_rig::ExpressionArt::default())
            .unwrap();
        assert!(model.node_ids().any(|id| id.as_str() == "torso"));
    }
}
