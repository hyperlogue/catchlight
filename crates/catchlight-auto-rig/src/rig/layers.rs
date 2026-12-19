use glam::{DVec2, dvec2};

use crate::facepaint::one_colour;
use crate::grid::{Grid, Mask, Rgb, Rgba8};
use crate::layers::{Blend, Layers, Place};
use crate::ops::cv::{self, Border, Texel};
use crate::ops::math::{self, smoothstep};
use crate::ops::{morph, sample};
use crate::tags;

use super::fields::{self, Cranium};
use super::frame;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    #[must_use]
    pub const fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0, y0, x1, y1 }
    }

    #[must_use]
    pub fn w(&self) -> f64 {
        self.x1 - self.x0
    }

    #[must_use]
    pub fn h(&self) -> f64 {
        self.y1 - self.y0
    }

    #[must_use]
    pub const fn cx(&self) -> f64 {
        f64::midpoint(self.x0, self.x1)
    }

    #[must_use]
    pub const fn cy(&self) -> f64 {
        f64::midpoint(self.y0, self.y1)
    }

    #[must_use]
    pub const fn corners(&self) -> [DVec2; 4] {
        [
            dvec2(self.x0, self.y0),
            dvec2(self.x1, self.y0),
            dvec2(self.x1, self.y1),
            dvec2(self.x0, self.y1),
        ]
    }

    #[must_use]
    pub const fn union(&self, other: &Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    #[must_use]
    pub fn pad(&self, fraction: f64, minimum: f64) -> Self {
        let dx = (self.w() * fraction).max(minimum);
        let dy = (self.h() * fraction).max(minimum);
        Self::new(self.x0 - dx, self.y0 - dy, self.x1 + dx, self.y1 + dy)
    }

    #[must_use]
    pub fn of(points: &[DVec2]) -> Self {
        assert!(!points.is_empty());
        let lo = points.iter().copied().fold(DVec2::INFINITY, DVec2::min);
        let hi = points.iter().copied().fold(DVec2::NEG_INFINITY, DVec2::max);
        Self::new(lo.x, lo.y, hi.x, hi.y)
    }

    pub fn union_all(boxes: impl IntoIterator<Item = Option<Self>>) -> Option<Self> {
        boxes.into_iter().flatten().reduce(|a, b| a.union(&b))
    }
}

pub const SOLID: f64 = 0.35;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HairPiece {
    Front,
    Fringe,
    Back,
    Ponytail,
    Left,
    Right,
}

impl HairPiece {
    pub const ALL: [Self; 6] = [
        Self::Back,
        Self::Ponytail,
        Self::Right,
        Self::Left,
        Self::Front,
        Self::Fringe,
    ];

    #[must_use]
    pub fn of(layer: &Layer) -> Option<Self> {
        match layer.name.as_str() {
            "fringe" => Some(Self::Fringe),
            "ponytail" => Some(Self::Ponytail),
            "side-hair-l" => Some(Self::Left),
            "side-hair-r" => Some(Self::Right),
            _ => match layer.tag.as_str() {
                "front hair" | "hair-shadow" => Some(Self::Front),
                "back hair" => Some(Self::Back),
                _ => None,
            },
        }
    }

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Front => "front_hair",
            Self::Back => "back_hair",
            Self::Fringe => "fringe",
            Self::Ponytail => "ponytail",
            Self::Left => "side_hair_left",
            Self::Right => "side_hair_right",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Front => "Front Hair",
            Self::Back => "Back Hair",
            Self::Fringe => "Fringe",
            Self::Ponytail => "Ponytail",
            Self::Left => "Left Side Hair",
            Self::Right => "Right Side Hair",
        }
    }

    #[must_use]
    pub const fn front(self) -> bool {
        !matches!(self, Self::Back | Self::Ponytail)
    }

    #[must_use]
    pub fn output(param: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|piece| {
            param.strip_prefix(piece.key()).is_some_and(|tail| {
                tail == "_lift" || tail.starts_with("_strand") || tail.starts_with("_chain_")
            })
        })
    }
}

/// The tag a piece named `name` takes when none is given: the garment a
/// named piece is cut from, or the name itself.
#[must_use]
pub fn default_tag(name: &str) -> &str {
    match name {
        "fringe" | "front-hair" => "front hair",
        "ponytail" | "back-hair" => "back hair",
        "side-hair-l" | "side-hair-r" => "side hair",
        "torso" | "upper-arm-r" | "upper-arm-l" | "forearm-l" | "forearm-r" => "topwear",
        "pelvis" => "bottomwear",
        "neck-shadow" => "face-shadow",
        "hand-l" => "handwear-l",
        "hand-r" => "handwear-r",
        "thigh-l" | "shin-l" => "trouser-l",
        "thigh-r" | "shin-r" => "trouser-r",
        "foot-l" => "footwear-l",
        "foot-r" => "footwear-r",
        _ => name,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    pub tag: String,
    pub rank: usize,
    /// Proximal joint in drawing pixels, when measured.
    pub pivot: Option<DVec2>,
    pub place: Place,
    pub opacity: f64,
    pub blend: Blend,
    pub masks: Vec<String>,
    pub image: Rgba8,
    pub alpha: Grid<f32>,
}

impl Layer {
    #[must_use]
    pub fn new(name: impl Into<String>, place: Place, image: Rgba8) -> Self {
        let name = name.into();
        Self {
            tag: default_tag(&name).to_owned(),
            name,
            rank: 0,
            pivot: None,
            place,
            opacity: 1.0,
            blend: Blend::Normal,
            masks: Vec::new(),
            alpha: image.alpha_unit(),
            image,
        }
    }

    #[must_use]
    pub fn motion_tag(&self) -> &str {
        tags::garment_shadow(&self.tag).unwrap_or(&self.tag)
    }

    pub(crate) fn arm_side(&self) -> Option<&str> {
        let tag = self.motion_tag();
        if tag == "topwear" {
            return self
                .name
                .strip_prefix("upper-arm-")
                .or_else(|| self.name.strip_prefix("forearm-"));
        }
        tag.strip_prefix("handwear-")
    }

    #[must_use]
    pub const fn size(&self) -> DVec2 {
        dvec2(self.alpha.w() as f64, self.alpha.h() as f64)
    }

    #[must_use]
    pub fn texels_per_unit(&self) -> DVec2 {
        self.size() / dvec2(self.place[2], self.place[3])
    }

    #[must_use]
    pub fn to_canvas(&self, texel: DVec2) -> DVec2 {
        dvec2(self.place[0], self.place[1]) + texel / self.texels_per_unit()
    }

    #[must_use]
    pub fn to_texel(&self, point: DVec2) -> DVec2 {
        (point - dvec2(self.place[0], self.place[1])) * self.texels_per_unit()
    }

    #[must_use]
    pub fn uv(&self, point: DVec2) -> DVec2 {
        self.to_texel(point) / self.size()
    }

    #[must_use]
    pub fn solid_points(&self, threshold: f64) -> Vec<DVec2> {
        let threshold = threshold as f32;
        self.alpha
            .cells()
            .filter(|&(_, _, &alpha)| alpha >= threshold)
            .map(|(y, x, _)| self.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5)))
            .collect()
    }

    #[must_use]
    pub fn bbox(&self, threshold: f64) -> Option<Rect> {
        let threshold = threshold as f32;
        let window = self.alpha.map(|&alpha| alpha >= threshold).bounds()?;
        let a = self.to_canvas(dvec2(window.x0 as f64, window.y0 as f64));
        let b = self.to_canvas(dvec2(window.x1 as f64, window.y1 as f64));
        Some(Rect::new(a.x, a.y, b.x, b.y))
    }

    #[must_use]
    pub fn sample(&self, point: DVec2) -> f64 {
        let at = self.to_texel(point) - 0.5;
        let corner = at.floor();
        let f = at - corner;
        let (h, w) = self.alpha.shape();
        let alpha = |dx: f64, dy: f64| {
            let (x, y) = (corner.x + dx, corner.y + dy);
            if x >= 0.0 && y >= 0.0 && x < w as f64 && y < h as f64 {
                f64::from(self.alpha[(y as usize, x as usize)])
            } else {
                0.0
            }
        };
        (1.0 - f.x) * (1.0 - f.y) * alpha(0.0, 0.0)
            + f.x * (1.0 - f.y) * alpha(1.0, 0.0)
            + (1.0 - f.x) * f.y * alpha(0.0, 1.0)
            + f.x * f.y * alpha(1.0, 1.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stack {
    pub world: DVec2,
    pub layers: Vec<Layer>,
}

impl Stack {
    #[must_use]
    pub fn new(world: DVec2, mut layers: Vec<Layer>) -> Self {
        for (rank, layer) in layers.iter_mut().enumerate() {
            layer.rank = rank;
        }
        Self { world, layers }
    }

    #[must_use]
    pub fn from_layers(layers: &Layers) -> Self {
        let painted = layers
            .parts
            .iter()
            .filter(|part| part.image.data().iter().any(|pixel| pixel[3] > 0))
            .map(|part| Layer {
                opacity: part.opacity,
                blend: part.blend,
                masks: part.masks.clone(),
                ..Layer::new(part.name.clone(), part.place, part.image.clone())
            })
            .collect();
        Self::new(dvec2(layers.width as f64, layers.height as f64), painted)
    }

    #[must_use]
    pub(crate) fn piece(&self, name: &str) -> Option<&Layer> {
        self.layers.iter().find(|layer| layer.name == name)
    }

    #[must_use]
    pub fn position(&self, tag: &str) -> Option<usize> {
        // A collar and both sleeves can precede the torso in paint order.
        if tag == "topwear"
            && let Some(at) = self
                .layers
                .iter()
                .position(|l| l.tag == tag && l.name == "torso")
        {
            return Some(at);
        }
        self.layers.iter().position(|layer| layer.tag == tag)
    }

    #[must_use]
    pub fn get(&self, tag: &str) -> Option<&Layer> {
        self.position(tag).map(|at| &self.layers[at])
    }

    #[must_use]
    pub fn bbox(&self, tags: &[&str]) -> Option<Rect> {
        Rect::union_all(tags.iter().map(|tag| self.get(tag)?.bbox(SOLID)))
    }
}

pub const HEADBACK: &str = "headback";
pub const FACE_LINE: &str = "face-line";
/// The moving portion of the cheek line, under its existing model part name.
pub const FACE_COVER: &str = "cover";
pub const FACE_OUT: &str = "face-out";
pub const FEATURES: [&str; 2] = ["eye", "irides-"];
pub const BLUSH_DEEP: &str = "blush-deep";
pub const REST_BLUSH: f64 = 0.2;

#[must_use]
pub fn rest_blush(tag: &str, image: &Rgba8) -> f64 {
    if tag.starts_with(BLUSH_DEEP) {
        return 0.0;
    }
    if one_colour(image) { REST_BLUSH } else { 1.0 }
}

const fn byte(value: f32) -> u8 {
    value.clamp(0.0, 255.0) as u8
}

fn faded(mut layer: Layer, fade: impl Fn(usize, usize, f32) -> f32) -> Layer {
    for y in 0..layer.image.h() {
        for x in 0..layer.image.w() {
            let pixel = &mut layer.image[(y, x)];
            let alpha = fade(y, x, f32::from(pixel[3]));
            pixel[3] = byte(alpha);
            layer.alpha[(y, x)] = alpha / 255.0;
        }
    }
    layer
}

#[must_use]
pub fn with_side_face(stack: Stack) -> Stack {
    let anchors = frame::measure(&stack).ok();
    with_head_guide(stack, anchors, None)
}

// A foreground lock can cover the entire cut edge of the rear paint.
// The two surfaces turn at different depths, exposing the crop at the ear.
// Only extend the continuous nape under opaque foreground paint. A gap in
// either silhouette, such as the centre of a curl, ends the overlap.
fn hair_overlap(stack: &Stack, a: &frame::Anchors) -> Option<(usize, Layer)> {
    let index = stack.position("back hair")?;
    let back = &stack.layers[index];
    let front = stack.get("front hair")?;
    if front.opacity < 1.
        || front.blend != Blend::Normal
        || !front.masks.is_empty()
        || front.rank <= back.rank
    {
        return None;
    }
    let (f, b) = (front.bbox(SOLID)?, back.bbox(SOLID)?);
    // A bob ends around the neck. Longer sheets fall separately beyond
    // the shoulders so their negative space can be intentional.
    if f.y1.min(b.y1) < a.chin_y || b.y1 > a.chin_y + a.ry || f.w().min(b.w()) < a.rx {
        return None;
    }
    let scale = back.texels_per_unit();
    let radius = a.rx * scale.x;
    let margin = (0.44 * radius).ceil().min(back.image.w() as f64 / 3.) as usize;
    if margin < 2 || back.image.w() + 2 * margin > crate::layers::MAX_SIDE {
        return None;
    }
    // Sample a blurred band of solid rear paint. Reflecting
    // individual strokes at the cut would turn one highlight into a zigzag.
    let size =
        |length: usize, unit: f64| (length as f64 * 24. / unit).ceil().clamp(1., 384.) as usize;
    let (h, w) = (
        size(back.image.h(), a.rx * scale.y),
        size(back.image.w(), radius),
    );
    let mut tones = Grid::new(h, w, [0.; 4]);
    for (j, i, &[r, g, b, alpha]) in back.image.cells() {
        if alpha > 180 {
            let at = &mut tones[(j * h / back.image.h(), i * w / back.image.w())];
            *at = at.add([f64::from(r), f64::from(g), f64::from(b), 1.]);
        }
    }
    let tones = crate::ops::filter::gaussian_rgb(&tones, 3.5);
    let centre = back.to_texel(dvec2(a.cx, a.cy)).x.floor() as isize;
    let mut image = back.image.pad(0, 0, margin, margin, [0; 4]);
    let mut changed = false;
    let mut ends = vec![None; image.w()];
    for row in (0..back.image.h()).rev() {
        let at = |x: isize| back.to_canvas(dvec2(x as f64 + 0.5, row as f64 + 0.5));
        let height = (at(centre).y - a.eye_y) / (a.chin_y - a.eye_y).max(1.);
        let gain = smoothstep((height + 0.44) / 0.30) * smoothstep((1.55 - height) / 0.25);
        let alpha = |x: isize| back.alpha.row(row).get(x as usize).copied().unwrap_or(0.);
        if gain == 0. || alpha(centre) < 0.8 {
            continue;
        }
        for side in [-1, 1] {
            let mut edge = centre;
            while alpha(edge + side) > 0.73 {
                edge += side;
            }
            let reach = edge.abs_diff(centre) as f64 / radius;
            if !(0.30..1.55).contains(&reach) {
                continue;
            }
            let limit = (margin as f64 * gain).ceil() as isize;
            let first = (0..limit).find(|&d| front.sample(at(edge + side * d)) > 0.97);
            let Some(first) = first.filter(|&d| d as f64 <= 0.06 * radius) else {
                continue;
            };
            let stop = (first..limit)
                .find(|&d| front.sample(at(edge + side * d)) < 0.97)
                .unwrap_or(limit);
            if ((stop - first) as f64) < 0.05 * radius {
                continue;
            }
            let x = edge as f64 - side as f64 * radius * 0.16;
            let colour = sample::at_rgb(
                &tones,
                (row as f64 + 0.5) * h as f64 / back.image.h() as f64 - 0.5,
                (x + 0.5) * w as f64 / back.image.w() as f64 - 0.5,
                crate::ops::filter::Edge::Nearest,
            );
            if colour[3] < 1e-6 {
                continue;
            }
            // Continue behind the feathered edge of the original cut so
            // its partial alpha cannot show through as a fine line.
            let mut start = first;
            while start as f64 > -0.12 * radius
                && front.sample(at(edge + side * (start - 1))) > 0.97
            {
                start -= 1;
            }
            for d in start..stop {
                let pos = (margin as isize + edge + side * d) as usize;
                let pixel = &mut image[(row, pos)];
                if pixel[3] == 255 {
                    continue;
                }
                let reach = d as f64 / radius;
                let shade = 0.82 + 0.12 * smoothstep(reach / 0.4);
                let opacity = f64::from(pixel[3]) / 255.;
                // At the tips a square cutoff across the hidden patch
                // becomes a ledge on a turn. Taper into the nape.
                let last = *ends[pos].get_or_insert(row);
                let above = (last - row) as f64 / (scale.y * a.rx);
                let taper = smoothstep((above - 0.30 * reach.max(0.)) / 0.055);
                let finish = 1. - smoothstep((height - 0.90) / 0.13) * (1. - taper);
                let fill = (1. - opacity)
                    * finish
                    * smoothstep((stop - d) as f64 / (0.045 * radius).max(1.));
                if fill == 0. {
                    continue;
                }
                for channel in 0..3 {
                    pixel[channel] = ((opacity * f64::from(pixel[channel])
                        + fill * shade * colour[channel] / colour[3])
                        / (opacity + fill))
                        .round() as u8;
                }
                pixel[3] = ((opacity + fill) * 255.).round() as u8;
                changed = true;
            }
        }
    }
    if !changed {
        return None;
    }
    let mut place = back.place;
    place[0] -= margin as f64 / scale.x;
    place[2] = image.w() as f64 / scale.x;
    Some((
        index,
        Layer {
            place,
            alpha: image.alpha_unit(),
            image,
            ..back.clone()
        },
    ))
}

pub(crate) fn with_head_guide(
    mut stack: Stack,
    mut anchors: Option<frame::Anchors>,
    guide: Option<&crate::headgraph::Front>,
) -> Stack {
    let found = stack
        .position("face")
        .and_then(|at| Some((at, stack.layers[at].bbox(SOLID)?)));
    let Some((face_at, mut bounds)) = found else {
        return stack;
    };
    if let Some(face) = anchors
        .as_ref()
        .and_then(|a| super::scalp::paint(&stack, a, guide))
    {
        bounds = face.bbox(SOLID).unwrap_or(bounds);
        stack.layers[face_at] = face;
        anchors = frame::measure(&stack).ok();
    }
    if guide.is_some()
        && stack
            .layers
            .iter()
            .any(|l| matches!(l.tag.as_str(), "ears-l" | "ears-r"))
    {
        super::ear::trim_double_line(&mut stack.layers[face_at]);
    }
    if let Some((index, hair)) = anchors.as_ref().and_then(|a| hair_overlap(&stack, a)) {
        stack.layers[index] = hair;
    }
    let face = &stack.layers[face_at];
    let sx = face.texels_per_unit().x;
    let face_alpha = face.image.alpha_unit();
    let inside = sample::distance(&morph::fill_holes(&face_alpha.map(|&a| a >= 0.5)));
    let depth = 3.2 * sx + 14.0 * sx;
    let lift = |y, x| ((depth - inside[(y, x)]) / (14.0 * sx)).clamp(0.0, 1.0);

    let mut back = stack.get(HEADBACK).cloned().unwrap_or_else(|| Layer {
        rank: 0,
        ..Layer::new(HEADBACK, face.place, Rgba8::new(0, 0, [0; 4]))
    });
    // Where each texel of the face sits on the ball, if it does, and how far
    // its edge leaves the ball's: below the crown, as soon as the face no
    // longer rides the ball whole, and above the ears' lobes, easing out
    // just above them: the jaw's line meets the lobe whole.
    let ball = anchors.as_ref().map(|a| {
        let cranium = Cranium::of(a);
        let crown = fields::crown_rows(a);
        let ease = (0.15 * (cranium.lobe - cranium.waist)).max(1.0);
        Grid::from_fn(face.image.h(), face.image.w(), |y, x| {
            let p = a
                .roll
                .to_aligned(face.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5)));
            let above = 1.0 - smoothstep((p.y - (cranium.lobe - ease)) / ease);
            let below = 1.0 - smoothstep((fields::on_ball_between(crown, p.y) - 0.95) / 0.05);
            (cranium.holds(a, p), above * below)
        })
    });
    let skin_colours = flat_skin(&face.image, &inside, depth, sx);
    back.image = side_face(&face.image, &skin_colours, &inside, depth, sx);
    // The frame keeps the whole face's outline, so the head side meshes as
    // it did before the cut and its rest pose cannot move.
    back.place = face.place;
    back.alpha = face_alpha;
    if let Some(ball) = &ball {
        let on = ball.map(|&(on, _)| on);
        back.image = cut_to_ball(&back.image, &inside, &on, depth, sx);
    }
    let ease = 0.25 * bounds.w();
    let sides = [("r", -1.0), ("l", 1.0)];
    let mut lines: Vec<_> = sides
        .iter()
        .map(|&(side, sign)| {
            let layer = Layer::new(
                format!("{FACE_LINE}-{side}"),
                face.place,
                face.image.clone(),
            );
            faded(layer, |y, x, alpha| {
                let column = face.place[0] + (x as f64 + 0.5) / sx;
                let keep = ((sign * (column - bounds.cx()) + ease) / ease).clamp(0.0, 1.0);
                (f64::from(alpha) * (lift(y, x) * 10.0).clamp(0.0, 1.0) * keep) as f32
            })
        })
        .collect();
    if let Some(ball) = &ball {
        let mut moving = Vec::new();
        for ((side, _), line) in sides.iter().zip(&mut lines) {
            let mut released = line.clone();
            released.name = format!("{FACE_LINE}-{FACE_COVER}-{side}");
            released.tag.clone_from(&released.name);
            // Shared mesh coverage keeps the two pieces registered. Solve
            // A = held + (1 - held) * moving so neutral reconstructs the ink.
            for (y, x, &alpha) in line.alpha.cells() {
                let held = alpha * (1.0 - ball[(y, x)].1 as f32);
                line.image[(y, x)][3] = byte(held * 255.0);
                let loose = if held < 1.0 {
                    (alpha - held) / (1.0 - held)
                } else {
                    0.0
                };
                released.image[(y, x)][3] = byte(loose * 255.0);
            }
            moving.push(released);
        }
        lines.extend(moving);
    }
    let mut bare = face.clone();
    for (y, x, pixel) in face.image.cells() {
        let alpha = f64::from(pixel[3]) * (1.0 - lift(y, x));
        bare.image[(y, x)][3] = byte(alpha as f32);
    }
    let reach = (0.12 * bounds.w() * sx).max(1.0);
    let cheek_fade = inside.map(|&d| smoothstep(d / reach) as f32);
    let skin: Vec<String> = std::iter::once(bare.name.clone())
        .chain(lines.iter().map(|line| line.name.clone()))
        .filter(|name| !name.contains(FACE_COVER))
        .chain([HEADBACK.to_owned()])
        .collect();
    let drawn = |layer: Layer| {
        if !layer.masks.contains(&skin[0]) {
            return layer;
        }
        let mut layer = if layer.tag.starts_with("blush-") {
            let fade = onto(&cheek_fade, bare.place, layer.place, layer.alpha.shape());
            faded(layer, |y, x, alpha| alpha * fade[(y, x)])
        } else {
            layer
        };
        let mut masks: Vec<String> = Vec::new();
        for mask in &layer.masks {
            let expanded = if *mask == skin[0] {
                &skin[..]
            } else {
                std::slice::from_ref(mask)
            };
            for mask in expanded {
                if !masks.contains(mask) {
                    masks.push(mask.clone());
                }
            }
        }
        layer.masks = masks;
        layer
    };

    let ring = outside_face(face, &bounds);
    for tag in ["ears-l", "ears-r"] {
        if let Some(at) = stack.position(tag)
            && let Some(ear) = super::ear::underlap(&stack.layers[at], &stack.layers[face_at])
        {
            stack.layers[at] = ear;
        }
    }
    let mut back = Some(back);
    let mut out = Vec::with_capacity(stack.layers.len() + 4);
    for (at, layer) in stack.layers.into_iter().enumerate() {
        if at == face_at || layer.tag.starts_with("ears-") || layer.tag.starts_with("earwear-") {
            out.extend(back.take());
        }
        if at == face_at {
            out.push(bare.clone());
            out.extend(lines.iter().chain([&ring]).cloned());
        } else if layer.tag != HEADBACK {
            out.push(drawn(layer));
        }
    }
    Stack::new(stack.world, out)
}

/// The side face cut to `ball`, its new edge drawn with the face's own
/// outline colour where it leaves the face's edge. Wherever the face shows
/// what lies behind it at rest, in its edge band, `band` deep, or where it
/// is not opaque, the side stays whole, with the band's own depth again to
/// spare for a filtered or mipmapped read across its inner edge.
fn cut_to_ball(side: &Rgba8, inside: &Grid<f64>, ball: &Mask, band: f64, sx: f64) -> Rgba8 {
    let within = Grid::from_fn(ball.h(), ball.w(), |y, x| {
        ball[(y, x)] && inside[(y, x)] > 0.0
    });
    let depth = sample::distance(&within);
    let stroke = inside.map(|&d| !(d > 0.0 && d <= 1.2 * sx));
    let (_, nearest) = sample::nearest(&stroke);
    let mut image = side.clone();
    let (h, w) = (image.h(), image.w());
    for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
        let (d, own) = (depth[(y, x)], inside[(y, x)]);
        let pixel = &mut image[(y, x)];
        if own <= 2.0 * band || pixel[3] < u8::MAX {
            continue;
        }
        if d + 0.5 < own {
            let line = ((1.2 * sx + sx - d) / sx).clamp(0.0, 1.0);
            let ink = side[nearest[(y, x)]];
            for (value, ink) in pixel.iter_mut().zip(ink).take(3) {
                *value = byte((f64::from(*value) * (1.0 - line) + f64::from(ink) * line) as f32);
            }
        }
        let cover = (d.min(own) - 0.5).clamp(0.0, 1.0) as f32;
        let keep = if d > 0.0 {
            cover.max(f32::from(u8::from(d >= own)))
        } else {
            0.0
        };
        pixel[3] = byte(f32::from(pixel[3]) * keep);
    }
    image
}

/// The face's skin colours carried out over its edge band.
fn flat_skin(face: &Rgba8, inside: &Grid<f64>, depth: f64, sx: f64) -> Rgb {
    let (_, nearest) = sample::nearest(&inside.map(|&d| d <= depth));
    let colours: Rgb = nearest.map(|&at| {
        let [r, g, b, _] = face[at];
        [r, g, b].map(f32::from)
    });
    cv::gaussian_blur(&colours, 2.0 * sx, Border::Reflect101)
}

fn side_face(face: &Rgba8, skin: &Rgb, inside: &Grid<f64>, depth: f64, sx: f64) -> Rgba8 {
    Grid::from_fn(face.h(), face.w(), |y, x| {
        let d = inside[(y, x)];
        let line = ((1.2 * sx + sx - d) / sx).clamp(0.0, 1.0);
        let mut pixel = face[(y, x)];
        let [r, g, b, _] = pixel;
        let base = crate::ops::color::luma(skin[(y, x)]).max(1.0);
        let contrast = 1.0 - crate::ops::color::luma([r, g, b].map(f32::from)) / base;
        // The same ink outlines the turning cranium. A fixed-width trim
        // breaks a broad painted stroke into a thin dotted edge.
        let rim = 1.0 - smoothstep((d - 0.32 * depth) / (0.30 * depth));
        let pigment = smoothstep(f64::from(contrast - 0.12) / 0.24) * rim;
        let flat = ((depth - d) / sx).clamp(0.0, 1.0) * (1.0 - line.max(pigment));
        for (value, &skin) in pixel.iter_mut().zip(&skin[(y, x)]) {
            *value = byte((f64::from(*value) * (1.0 - flat) + f64::from(skin) * flat) as f32);
        }
        pixel
    })
}

fn outside_face(face: &Layer, bounds: &Rect) -> Layer {
    let texels = face.texels_per_unit();
    let pad = 0.3 * bounds.w();
    let [x, y, w, h] = face.place;
    let place = [x - pad, y - pad, w + 2.0 * pad, h + 2.0 * pad];
    let size = (
        (place[3] * texels.y).round_ties_even() as usize,
        (place[2] * texels.x).round_ties_even() as usize,
    );
    let filled = morph::fill_holes(&face.alpha.map(|&alpha| alpha >= 0.5)).to_gray();
    let outside = onto(&filled, face.place, place, size).map(|&v| 1.0 - v);
    let image = outside.map(|&v| [0, 0, 0, (v * 255.0) as u8]);
    Layer {
        opacity: 0.0,
        alpha: outside,
        ..Layer::new(FACE_OUT, place, image)
    }
}

#[must_use]
pub fn onto<T: Texel>(image: &Grid<T>, from: Place, to: Place, (h, w): (usize, usize)) -> Grid<T> {
    let map = |axis: usize, texels: usize, count: usize, i: usize| {
        let canvas = to[axis] + (i as f64 + 0.5) / (count as f64 / to[axis + 2]);
        ((canvas - from[axis]) * (texels as f64 / from[axis + 2]) - 0.5) as f32
    };
    let xs = Grid::from_fn(h, w, |_, x| map(0, image.w(), w, x));
    let ys = Grid::from_fn(h, w, |y, _| map(1, image.h(), h, y));
    cv::remap(image, &xs, &ys)
}

#[must_use]
pub fn floats(image: &Rgba8) -> Grid<[f32; 4]> {
    image.map(|pixel| pixel.map(f32::from))
}

#[must_use]
pub fn with_chest_shadow_join(mut stack: Stack) -> Stack {
    if let Some((index, image)) = joined_chest(&stack) {
        let chest = &mut stack.layers[index];
        chest.alpha = image.alpha_unit();
        chest.image = image;
    }
    stack
}

fn joined_chest(stack: &Stack) -> Option<(usize, Rgba8)> {
    let index = stack.position("topwear")?;
    let chest = &stack.layers[index];
    let (neck, shadow) = (stack.get("neck")?, stack.get("face-shadow")?);
    let plain = |p: &Layer| p.opacity == 1.0 && p.masks.is_empty() && p.blend == Blend::Normal;
    if !shadow.masks.contains(&neck.name)
        || !(neck.rank < shadow.rank && shadow.rank < chest.rank)
        || !plain(neck)
        || !plain(chest)
    {
        return None;
    }
    let [_, ny, nw, nh] = neck.place;
    let [cx, cy, cw, _] = chest.place;
    if !(ny < cy && cy < ny + nh) {
        return None;
    }
    let texels = chest.texels_per_unit();
    let count = |v: f64, least: usize| (v.round_ties_even() as usize).max(least);
    let radius = count(0.16 * nh * texels.y, 2);
    let margin = count(0.05 * nh * texels.y, 1);
    let (h, w) = chest.alpha.shape();
    let rows = h.min(margin + radius + 2);
    let place = [cx, cy, cw, rows as f64 / texels.y];
    let backing = onto(&floats(&neck.image), neck.place, place, (rows, w));
    let opaque = |y, x| chest.alpha[(y, x)] >= 0.5;
    let continues = |y, x| {
        let (top, under) = (chest.image[(y, x)], backing[(y, x)]);
        let similar = (0..3).all(|c| (f32::from(top[c]) - under[c]).abs() <= 24.0);
        under[3] >= 254.0 && (!opaque(y, x) || similar)
    };
    let edges: Vec<Option<usize>> = (0..w).map(|x| (0..rows).find(|&y| opaque(y, x))).collect();
    let valid: Vec<bool> = edges
        .iter()
        .enumerate()
        .map(|(x, edge)| {
            edge.is_some_and(|edge| {
                edge <= margin
                    && edge + radius < rows
                    && (edge..=edge + radius).all(|y| continues(y, x))
            })
        })
        .collect();
    let mut valid = morph::open_1d(&valid, count(0.25 * nw * texels.x, 1));
    if !valid.contains(&true) {
        return None;
    }
    valid.insert(0, false);
    valid.push(false);
    let side = sample::distance_1d(&valid);
    let mut image = chest.image.clone();
    for (y, x, under) in backing.cells() {
        if under[3] < 254.0 {
            continue;
        }
        let depth = y as f64 - edges[x].unwrap_or(0) as f64;
        let side = (side[x + 1] / (0.07 * nw * texels.x).max(1.0)).clamp(0.0, 1.0);
        let reveal = side * (1.0 - smoothstep(depth / radius as f64));
        let alpha = &mut image[(y, x)][3];
        *alpha = ((f64::from(*alpha) * (1.0 - reveal)) as f32).round_ties_even() as u8;
    }
    Some((index, image))
}

#[must_use]
pub fn with_neck_under_face(mut stack: Stack) -> Stack {
    if let Some(index) = stack.position("neck")
        && let Some(face) = stack.get("face")
        && let Some(neck) = super::neck::fill_cut(&stack.layers[index], face)
    {
        stack.layers[index] = neck;
    }
    if let Some((index, neck)) = grown_neck(&stack) {
        stack.layers[index] = neck;
    }
    stack
}

/// How far outside a side outline's half-alpha crossing its soft edge is
/// carried, in texels.
const OUTSIDE: f64 = 2.0;

/// A drawn side outline of the neck: the line `x = at + lean·y` its
/// half-alpha crossing follows where it starts at `top`, and the pixels
/// across it, from `OUTSIDE` texels outside to `depth` inside.
struct Outline {
    at: f64,
    lean: f64,
    top: f64,
    across: Vec<[f64; 4]>,
}

impl Outline {
    fn at(&self, y: f64) -> f64 {
        self.at + self.lean * y
    }

    fn depth(&self) -> f64 {
        self.across.len() as f64 - 1.0 - OUTSIDE
    }

    fn across(&self, inward: f64) -> [f64; 4] {
        let t = (inward + OUTSIDE).clamp(0.0, self.across.len() as f64 - 1.0);
        let low = (t as usize).min(self.across.len().saturating_sub(2));
        let f = t - low as f64;
        let (a, b) = (
            self.across[low],
            self.across[(low + 1).min(self.across.len() - 1)],
        );
        std::array::from_fn(|c| a[c] * (1.0 - f) + b[c] * f)
    }
}

/// The side outline met first going `inward` (+1 from the left, −1 from the
/// right) across `reach`, over `rows`.
fn side_outline(
    image: &Grid<[f32; 4]>,
    rows: std::ops::Range<usize>,
    reach: (usize, usize),
    inward: f64,
    depth: usize,
    stretch: usize,
) -> Option<Outline> {
    let (from, to) = reach;
    let mut crossings = Vec::new();
    let mut across = Vec::new();
    for y in rows {
        let alpha = |x: isize| {
            usize::try_from(x)
                .ok()
                .filter(|&x| x < image.w())
                .map_or(0.0, |x| f64::from(image[(y, x)][3]))
        };
        let inside = if inward > 0.0 {
            (from..to).find(|&x| alpha(x as isize) >= 127.5)
        } else {
            (from..to).rev().find(|&x| alpha(x as isize) >= 127.5)
        };
        // An outline at the reach's end may lie beyond it, unless that end
        // is the image's own edge.
        let Some(x) =
            inside.filter(|&x| (x != from || from == 0) && (x + 1 != to || to == image.w()))
        else {
            continue;
        };
        let outer = x as isize - inward as isize;
        let t = (127.5 - alpha(outer)) / (alpha(x as isize) - alpha(outer));
        let crossing = outer as f64 + 0.5 + inward * t;
        crossings.push((y as f64 + 0.5, crossing));
        across.push(
            (0..=depth + OUTSIDE as usize)
                .map(|k| sample_row(image, y, crossing + inward * (k as f64 - OUTSIDE)))
                .collect::<Vec<_>>(),
        );
    }
    if crossings.len() < 2 {
        return None;
    }
    let start = &crossings[..stretch.clamp(2, crossings.len())];
    let n = start.len() as f64;
    let (my, mx) = start
        .iter()
        .fold((0.0, 0.0), |(sy, sx), (y, x)| (sy + y / n, sx + x / n));
    let (sxy, syy) = start.iter().fold((0.0, 0.0), |(sxy, syy), (y, x)| {
        (sxy + (y - my) * (x - mx), syy + (y - my).powi(2))
    });
    let lean = if syy > 0.0 { sxy / syy } else { 0.0 };
    Some(Outline {
        at: mx - lean * my,
        lean,
        top: crossings[0].0,
        across: (0..across[0].len())
            .map(|k| {
                std::array::from_fn(|c| {
                    math::median(&across.iter().map(|row| row[k][c]).collect::<Vec<_>>())
                })
            })
            .collect(),
    })
}

/// The row's pixel at a continuous `x`, where pixel `i` is centred at
/// `i + 0.5` and nothing lies beyond the image.
fn sample_row(image: &Grid<[f32; 4]>, y: usize, x: f64) -> [f64; 4] {
    let t = (x - 0.5).clamp(-1.0, image.w() as f64);
    let low = t.floor();
    let f = t - low;
    let pixel = |i: f64| {
        if i < 0.0 || i >= image.w() as f64 {
            [0.0; 4]
        } else {
            image[(y, i as usize)].map(f64::from)
        }
    };
    let (a, b) = (pixel(low), pixel(low + 1.0));
    std::array::from_fn(|c| a[c] * (1.0 - f) + b[c] * f)
}

// The short edge behind an ear is often part of the jaw or an ear
// fragment. Read both outlines farther down the throat, then carry their
// brush strokes around a rounded cap hidden inside the head.
fn neck_cap(neck: &Layer, face: &Layer, head: Rect) -> Option<Layer> {
    if neck.rank >= face.rank {
        return None;
    }
    let texels = neck.texels_per_unit();
    let height = head.h() * texels.y;
    let at = neck.to_texel(dvec2(head.cx(), head.y1));
    let extra = (2.0 + 2.0 * height / 3.0 - at.y).ceil() as usize;
    let row = |up: f64| ((at.y + extra as f64 - up * height) as usize).min(neck.image.h() + extra);
    let start = ((head.y1 - neck.place[1]) / head.h() - 0.065).clamp(0.115, 0.18);
    let (top, base, end) = (row(2.0 / 3.0), row(start), row(start - 0.05));
    if end < base + 4 || base <= top || !(0.0..neck.image.w() as f64).contains(&at.x) {
        return None;
    }
    let mut out = floats(&neck.image).pad(extra, 0, 0, 0, [0.0; 4]);
    let cx = at.x as usize;
    for inward in [1.0, -1.0] {
        let limit = if inward > 0.0 { cx + 1 } else { out.w() - cx };
        let column = |d: usize| if inward > 0.0 { cx - d } else { cx + d };
        let span = |y| {
            (0..limit)
                .take_while(|&d| out[(y, column(d))][3] >= 128.)
                .count() as f64
        };
        let widths: Vec<_> = (top..end).map(span).collect();
        let band = &widths[base - top..];
        let radius = math::median(band);
        if radius < 12.
            || radius >= 0.44 * head.w() * texels.x
            || band
                .iter()
                .any(|width| (width - radius).abs() > 0.1 * radius)
        {
            return None;
        }
        let depth = (0.075 * radius).ceil() as usize;
        let ink = side_outline(&out, base..end, (0, out.w()), inward, depth, end - base)?;
        // Use the shaded skin, inset from any ear ink. Preserve the
        // drawn cast and muscle shading as the fill meets the original.
        let inset = (0.55 * radius) as usize;
        let strip: Vec<_> = (0..=inset)
            .map(|d| {
                let from = base.saturating_sub(end - base);
                let samples: Vec<_> = (from..end)
                    .filter(|&y| out[(y, column(d))][3] >= 250.)
                    .map(|y| out[(y, column(d))])
                    .collect();
                if samples.is_empty() {
                    return None;
                }
                let mut tone = math::median_rgb(&samples);
                tone[3] = 255.;
                Some(tone)
            })
            .collect::<Option<_>>()?;
        for y in top..end {
            let amount = smoothstep((end - y) as f64 / (end - base) as f64);
            let raw = widths[y - top];
            let rise = (base.saturating_sub(y) as f64 / (base - top) as f64).clamp(0., 1.);
            let taper = radius * (1.0 - rise.powi(4)).sqrt();
            // Carry the stroke past seams in the sampled strip. Let the
            // interior blend sooner so the jaw shadow keeps its shape.
            let outline = smoothstep((end - y) as f64 / (0.4 * (end - base) as f64));
            let width = raw + (taper - raw) * outline;
            // Replace the old rim right through its antialiased fringe.
            // Clip only additions. Clipping a removal leaves a sliver.
            let to = ((raw.max(width) + OUTSIDE + ink.depth()).ceil() as usize).min(limit);
            let row = y as f64 - extra as f64 + 0.5;
            let cover = smoothstep(1.0 - row / (0.06 * height));
            for d in 0..to {
                let x = column(d);
                let inside = width - d as f64 - 0.5;
                let pixel = &mut out[(y, x)];
                if inside <= -OUTSIDE {
                    *pixel = [0.; 4];
                    continue;
                }
                if width > raw
                    && pixel[3] < 128.
                    && face.sample(neck.to_canvas(dvec2(x as f64 + 0.5, row))) < 0.95
                {
                    continue;
                }
                let stroke = ink.across(inside);
                let body = smoothstep((inside / ink.depth() - 0.35) / 0.65);
                let rim = smoothstep((d as f64 / radius - 0.60) / 0.13);
                let line = outline * (1.0 - body);
                let weight =
                    line.max(amount * rim.max(cover).max(1.0 - f64::from(pixel[3]) / 255.));
                let tone = strip[d.min(inset)];
                for i in 0..4 {
                    let paint = stroke[i] * (1.0 - body) + f64::from(tone[i]) * body;
                    pixel[i] += (paint as f32 - pixel[i]) * weight as f32;
                }
            }
        }
    }
    let [x, y, w, h] = neck.place;
    let grown = extra as f64 / texels.y;
    Some(Layer {
        place: [x, y - grown, w, h + grown],
        image: out.map(|pixel| pixel.map(|v| v as u8)),
        alpha: out.map(|pixel| pixel[3] / 255.0),
        ..neck.clone()
    })
}

fn grown_neck(stack: &Stack) -> Option<(usize, Layer)> {
    let index = stack.position("neck")?;
    let (neck, face) = (&stack.layers[index], stack.get("face")?);
    neck.bbox(SOLID)?;
    let bounds = face.bbox(SOLID)?;
    if let Some(neck) = neck_cap(neck, face, bounds) {
        return Some((index, neck));
    }
    // A small or interrupted layer may lack a reliable throat section.
    // Follow only the outlines that are present in that case.
    let target = bounds.y0 + 0.55 * bounds.h();
    let texels = neck.texels_per_unit();
    let extra = (((neck.place[1] - target) * texels.y).ceil() + 2.0).max(0.0) as usize;
    let mut out = floats(&neck.image).pad(extra, 0, 0, 0, [0.0; 4]);
    let h = out.h();
    // The neck's tone is read a little inside its drawn edges: its top may
    // be ink, a soft edge or the jaw's shadow line, and its sides are
    // outlined, none of which should be carried up as lines.
    let inside = ((0.02 * bounds.h() * texels.y).round() as usize).max(3);

    let found: Vec<Option<(usize, [f32; 4], bool)>> = (0..out.w())
        .map(|x| {
            let column = out.column(x);
            let most = column.iter().map(|pixel| pixel[3]).fold(0.0, f32::max);
            let top = column.iter().position(|pixel| pixel[3] >= 0.5 * most)?;
            if most == 0.0 {
                return None;
            }
            let from = (top + inside).min(h - 1);
            let band = &column[from..(from + inside).min(h)];
            Some((top, math::median_rgb(band), most >= (SOLID * 255.0) as f32))
        })
        .collect();
    // Only the neck itself grows: the run of columns whose drawn top lies
    // near its highest, between its side outlines, not the shoulders the
    // layer widens into below.
    let (seed, highest) = found
        .iter()
        .enumerate()
        .filter_map(|(x, column)| column.filter(|c| c.2).map(|c| (x, c.0)))
        .min_by_key(|&(_, top)| top)?;
    let near = |x: usize| {
        found[x].is_some_and(|(top, ..)| top as f64 <= highest as f64 + 0.1 * bounds.h() * texels.y)
    };
    let low = (0..seed)
        .rev()
        .take_while(|&x| near(x))
        .last()
        .unwrap_or(seed);
    let high = (seed..found.len())
        .take_while(|&x| near(x))
        .last()
        .unwrap_or(seed);
    let solid_tops: Vec<f64> = (low..=high)
        .filter_map(|x| found[x].filter(|c| c.2).map(|c| c.0 as f64))
        .collect();
    let mut columns: Vec<Option<(usize, [f32; 4])>> = found
        .iter()
        .enumerate()
        .map(|(x, column)| {
            column
                .filter(|_| (low..=high).contains(&x))
                .map(|(top, colour, _)| (top, colour))
        })
        .collect();
    let first = columns.iter().position(Option::is_some)?;
    columns.drain(..first);
    while columns.last()?.is_none() {
        columns.pop();
    }
    let count = columns.len();
    let half = count as f64 / 2.0;
    let middle = first as f64 + (count - 1) as f64 / 2.0;
    let neck_top = math::median(&solid_tops) + 2.0;
    let target_row = (target - neck.place[1]) * texels.y + extra as f64;
    let own: Vec<usize> = found
        .iter()
        .map(|column| column.map_or(h, |(top, ..)| top + 2))
        .collect();
    let colour = |i: usize| columns[i].map_or([0.0; 4], |(_, colour)| colour.map(f64::from));
    let reach = (
        first.saturating_sub(inside),
        (first + count + inside).min(out.w()),
    );
    let fit = (highest + inside).min(h)..(highest + 4 * inside).min(h);
    // The grown sides leave along the drawn lines' direction where they
    // start, not their whole run's, and only begin to narrow above there.
    let left = side_outline(&out, fit.clone(), reach, 1.0, 2 * inside, inside)?;
    let right = side_outline(&out, fit, reach, -1.0, 2 * inside, inside)?;
    let neck_top = neck_top.min(left.top).min(right.top);
    let rise = (neck_top - target_row).max(1.0);

    let start = own[first..first + count].iter().copied().max()?.min(h - 1);
    for row in (target_row.max(0.0) as usize..start).rev() {
        let up = neck_top - row as f64;
        let narrowing = if up > 0.0 {
            (1.0 - (up / rise).powi(2)).max(0.0).sqrt()
        } else {
            1.0
        };
        let y = row as f64 + 0.5;
        let centre = (left.at(y) + right.at(y)) / 2.0;
        let width = (right.at(y) - left.at(y)) / 2.0 * narrowing;
        if width <= 0.0 {
            continue;
        }
        let from = (centre - width - OUTSIDE).floor().max(0.0) as usize;
        let to = ((centre + width + OUTSIDE).ceil() as usize).min(out.w());
        for x in from..to {
            let point = neck.to_canvas(dvec2(x as f64 + 0.5, row as f64 - extra as f64 + 0.5));
            let support = (x.saturating_sub(1)..(x + 2).min(out.w()))
                .any(|beside| out[(row + 1, beside)][3] > 0.0);
            if row >= own[x] || !support || face.sample(point) < 0.95 {
                continue;
            }
            let u = (x as f64 + 0.5 - centre) / width;
            let (inward, outline) = if u < 0.0 {
                (x as f64 + 0.5 - (centre - width), &left)
            } else {
                (centre + width - x as f64 - 0.5, &right)
            };
            if inward < -OUTSIDE {
                continue;
            }
            let side = inside.min(count.saturating_sub(1) / 2) as f64;
            let source = (middle + u.clamp(-1.0, 1.0) * half - 0.5 - first as f64)
                .clamp(side, (count - 1) as f64 - side);
            let low = (source as usize).min(count.saturating_sub(2));
            let f = source - low as f64;
            let (a, b) = (colour(low), colour((low + 1).min(count - 1)));
            let body: [f64; 4] = std::array::from_fn(|c| a[c] * (1.0 - f) + b[c] * f);
            let ink = outline.across(inward);
            let k = smoothstep(inward / outline.depth() * 2.0 - 1.0);
            let mut paint: [f64; 4] = std::array::from_fn(|c| ink[c] * (1.0 - k) + body[c] * k);
            let under = f64::from(out[(row, x)][3]);
            paint[3] = under.max(paint[3]);
            out[(row, x)] = paint.map(|v| v as f32);
            if row + 1 == own[x] {
                for edge in own[x]..(own[x] + 2).min(h) {
                    let alpha = &mut out[(edge, x)][3];
                    *alpha = alpha.max(paint[3] as f32);
                }
            }
        }
    }
    let [x, y, w, height] = neck.place;
    let grown = extra as f64 / texels.y;
    let neck = Layer {
        place: [x, y - grown, w, height + grown],
        image: out.map(|pixel| pixel.map(|v| v as u8)),
        alpha: out.map(|pixel| pixel[3] / 255.0),
        ..neck.clone()
    };
    Some((index, neck))
}

#[must_use]
pub fn cut_layer(layer: &Layer, keep: &Mask, name: &str) -> Option<Layer> {
    let window = keep.bounds()?;
    let mut image = layer.image.crop(window);
    image.zip_apply(&keep.crop(window), |pixel, &keep| {
        if !keep {
            pixel[3] = 0;
        }
    });
    let corner = layer.to_canvas(dvec2(window.x0 as f64, window.y0 as f64));
    let size = dvec2(window.w() as f64, window.h() as f64) / layer.texels_per_unit();
    Some(Layer {
        name: name.to_owned(),
        tag: name.to_owned(),
        place: [corner.x, corner.y, size.x, size.y],
        alpha: image.alpha_unit(),
        image,
        ..layer.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(name: &str, place: Place, (h, w): (usize, usize), colour: [u8; 4]) -> Layer {
        Layer::new(name, place, Rgba8::new(h, w, colour))
    }

    #[test]
    fn a_cropped_nape_extends_under_the_locks_without_filling_a_curl() {
        let mut layers = frame::tests::portrait().layers;
        let paint = Rgba8::from_fn(150, 78, |_, x| {
            [90, 50, 40, if (2..=75).contains(&x) { 255 } else { 210 }]
        });
        let rear = Layer::new("back hair", [111., 25., 78., 150.], paint);
        layers[0] = rear.clone();
        let curls = Rgba8::from_fn(150, 140, |y, x| {
            let open = y > 65 && ((40..100).contains(&x) || (19..23).contains(&x));
            if open { [0; 4] } else { [110, 70, 50, 255] }
        });
        let front = Layer::new("front hair", [80., 35., 140., 150.], curls);
        layers.push(front.clone());
        let stack = Stack::new(dvec2(300., 400.), layers);
        let mut multiplied = stack.clone();
        multiplied.layers.last_mut().unwrap().blend = Blend::Multiply;
        let shown = with_side_face(multiplied);
        assert_eq!(shown.get("back hair").unwrap().image, rear.image);

        let stack = with_side_face(stack);
        let extended = stack.get("back hair").unwrap();
        for x in [106., 194.] {
            let p = dvec2(x, 130.);
            assert_eq!(rear.sample(p), 0.);
            assert_eq!(extended.sample(p), 1.);
        }
        assert_eq!(extended.sample(dvec2(112.5, 130.5)), 1.);
        assert_eq!(extended.sample(dvec2(106.5, 174.5)), 0.);
        for x in [95., 101.] {
            assert_eq!(extended.sample(dvec2(x, 130.)), 0.);
        }
        for y in 25..175 {
            for x in 75..225 {
                let p = dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                if front.sample(p) == 0. {
                    assert_eq!(extended.sample(p), rear.sample(p), "{p}");
                }
            }
        }
    }

    #[test]
    fn sampling_fades_to_nothing_at_the_border() {
        let layer = layer("face", [10.0, 20.0, 4.0, 2.0], (4, 8), [0, 0, 0, 255]);
        assert_eq!(layer.sample(dvec2(12.0, 21.0)), 1.0);
        assert_eq!(layer.sample(dvec2(10.0, 21.0)), 0.5);
        assert_eq!(layer.sample(dvec2(9.7, 21.0)), 0.0);
        assert_eq!(layer.uv(dvec2(12.0, 21.0)), dvec2(0.5, 0.5));
        assert_eq!(layer.bbox(SOLID), Some(Rect::new(10.0, 20.0, 14.0, 22.0)));
    }

    #[test]
    fn the_head_side_goes_behind_the_ears_and_joins_the_face_masks() {
        let face = layer(
            "face",
            [0.0, 0.0, 60.0, 60.0],
            (60, 60),
            [200, 150, 120, 255],
        );
        let ear = layer(
            "ears-l",
            [58.0, 20.0, 8.0, 8.0],
            (8, 8),
            [200, 150, 120, 255],
        );
        let mut blush = layer(
            "blush-l",
            [30.0, 30.0, 10.0, 10.0],
            (10, 10),
            [255, 90, 90, 90],
        );
        blush.masks = vec!["face".to_owned()];
        let stack = with_side_face(Stack::new(dvec2(70.0, 70.0), vec![ear, face, blush]));
        let names: Vec<&str> = stack.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "headback",
                "ears-l",
                "face",
                "face-line-r",
                "face-line-l",
                "face-line-cover-r",
                "face-line-cover-l",
                "face-out",
                "blush-l"
            ]
        );
        assert_eq!(
            stack.layers[8].masks,
            ["face", "face-line-r", "face-line-l", "headback"]
        );
        assert_eq!(stack.layers[2].image[(30, 30)][3], 255);
        assert_eq!(stack.layers[2].image[(0, 0)][3], 0);
        assert_eq!(stack.layers[2].image[(0, 4)][3], 16);
        assert_eq!(stack.layers[2].alpha[(0, 0)], 1.0);
        assert!(stack.layers.iter().enumerate().all(|(i, l)| l.rank == i));
        let (back, face) = (&stack.layers[0], &stack.layers[2]);
        assert!(back.alpha.cells().all(|(y, x, &a)| a <= face.alpha[(y, x)]));
        let (line, moving) = (&stack.layers[3], &stack.layers[5]);
        assert_eq!(line.alpha, moving.alpha);
        assert_eq!(line.place, moving.place);
        assert!(moving.image.data().iter().any(|p| p[3] > 0));
        for (y, x, &total) in line.alpha.cells() {
            let held = f32::from(line.image[(y, x)][3]) / 255.0;
            let released = f32::from(moving.image[(y, x)][3]) / 255.0;
            assert!((held + (1.0 - held) * released - total).abs() < 2.0 / 255.0);
        }
    }

    #[test]
    fn the_neck_grows_up_behind_the_face() {
        let face = layer(
            "face",
            [0.0, 0.0, 60.0, 60.0],
            (60, 60),
            [200, 150, 120, 255],
        );
        let neck = layer(
            "neck",
            [20.0, 50.0, 20.0, 30.0],
            (30, 20),
            [180, 130, 100, 255],
        );
        let stack = with_neck_under_face(Stack::new(dvec2(60.0, 80.0), vec![neck, face]));
        let neck = &stack.layers[0];
        assert_eq!(neck.place, [20.0, 31.0, 20.0, 49.0]);
        assert_eq!(neck.image.shape(), (49, 20));
        assert_eq!(neck.image[(0, 10)][3], 0);
        assert_eq!(neck.image[(15, 10)][3], 255);
        assert!(neck.image[(12, 0)][3] < 128);
        assert!(neck.image[(13, 0)][3] > 0);
    }

    #[test]
    fn a_neck_grown_behind_a_lighter_face_keeps_the_necks_own_tone() {
        let face = layer(
            "face",
            [0.0, 0.0, 60.0, 60.0],
            (60, 60),
            [252, 242, 236, 255],
        );
        let tone = [200, 120, 100, 255];
        let ink = [60, 30, 30, 255];
        let mut image = Rgba8::new(30, 20, tone);
        for x in 0..20 {
            image[(0, x)] = ink;
        }
        for y in 0..30 {
            image[(y, 0)] = ink;
            image[(y, 19)] = ink;
        }
        let neck = Layer::new("neck", [20.0, 50.0, 20.0, 30.0], image);
        let stack = with_neck_under_face(Stack::new(dvec2(60.0, 80.0), vec![neck, face]));
        let neck = &stack.layers[0];
        let mut grown = 0;
        for y in 0..18 {
            for x in 0..20 {
                let pixel = neck.image[(y, x)];
                if pixel[3] == 255 {
                    grown += 1;
                    for c in 0..3 {
                        assert!(
                            (ink[c]..=tone[c]).contains(&pixel[c]),
                            "row {y}, column {x}: {pixel:?}"
                        );
                    }
                }
            }
        }
        assert!(grown > 100, "{grown}");
    }

    #[test]
    fn the_hidden_neck_tapers_without_carrying_ear_paint_into_the_turn() {
        let skin = [182, 121, 96, 255];
        let ink = [45, 24, 18, 255];
        let face = Layer::new(
            "face",
            [0., 0., 140., 160.],
            Rgba8::from_fn(160, 140, |y, x| {
                if y > 104 && !(32..108).contains(&x) {
                    [0; 4]
                } else {
                    [221, 193, 166, 255]
                }
            }),
        );
        let image = Rgba8::from_fn(96, 140, |y, x| {
            let edge = x.min(139 - x);
            match (edge, y) {
                (23..32, 11..15) => skin,
                (0..32, _) => [0; 4],
                (32, _) | (36..41, 0..28) => ink,
                (_, 48..55) => [113, 72, 51, 255],
                _ => skin,
            }
        });
        let neck = Layer::new("neck", [0., 96., 140., 96.], image.clone());
        let stack = with_neck_under_face(Stack::new(dvec2(140., 192.), vec![neck, face]));
        let neck = stack.get("neck").unwrap();
        let added = neck.image.h() - image.h();
        // The cap reaches one third of the way down the head, with
        // enough width behind the temples to carry the upper outline.
        let tip = neck.bbox(SOLID).unwrap().y0;
        assert!((52.0..55.0).contains(&tip), "top at {tip}");
        for y in 60..96 {
            let row = neck.image.row(added + y - 96);
            assert_eq!(row[70], skin);
            if y >= 80 {
                assert_eq!(row[40], skin);
                assert_eq!(row[99], skin);
            }
        }
        for y in 10..28 {
            let row = neck.image.row(y + added);
            assert!(row[29][3] < 32 && row[110][3] < 32);
            assert!(row[32][0] < 100 && row[107][0] < 100);
            assert_eq!(row[38], skin);
            assert_eq!(row[101], skin);
        }
        for y in 46..96 {
            assert_eq!(neck.image.row(y + added), image.row(y));
        }
    }

    #[test]
    fn the_necks_side_outlines_run_on_up_the_way_they_start() {
        let face = layer(
            "face",
            [0.0, 0.0, 80.0, 60.0],
            (60, 80),
            [252, 242, 236, 255],
        );
        let (tone, ink) = ([200, 120, 100, 255], [60, 30, 30, 255]);
        // Widening by a texel a row at the top, then upright.
        let edge = |y: usize| 12 - y.min(8);
        let mut image = Rgba8::new(30, 40, tone);
        for y in 0..30 {
            for x in 0..40 {
                let inward = x.min(39 - x);
                if inward < edge(y) {
                    image[(y, x)][3] = 0;
                } else if inward == edge(y) {
                    image[(y, x)] = ink;
                }
            }
        }
        let neck = Layer::new("neck", [20.0, 50.0, 40.0, 30.0], image);
        let stack = with_neck_under_face(Stack::new(dvec2(80.0, 80.0), vec![neck, face]));
        let neck = &stack.layers[0];
        let grown = neck.image.shape().0 - 30;
        for (above, expected) in [(2, 14), (4, 16)] {
            let y = grown - above;
            let darkest = |columns: std::ops::Range<usize>| {
                columns
                    .filter(|&x| neck.image[(y, x)][3] > 64)
                    .min_by_key(|&x| neck.image[(y, x)][0])
                    .unwrap()
            };
            let (left, right) = (darkest(8..20), darkest(20..32));
            assert!(neck.image[(y, left)][0] < 150, "row {y}");
            assert!(left.abs_diff(expected) <= 1, "row {y}: {left}");
            assert_eq!(left + right, 39, "row {y}");
            assert_eq!(neck.image[(y, 20)], tone, "row {y}");
        }
    }

    #[test]
    fn nothing_grows_above_the_shoulders_the_neck_layer_widens_into() {
        let face = layer(
            "face",
            [0.0, 0.0, 80.0, 60.0],
            (60, 80),
            [252, 242, 236, 255],
        );
        let mut image = Rgba8::new(30, 40, [200, 120, 100, 255]);
        for y in 0..20 {
            for x in (0..10).chain(30..40) {
                image[(y, x)][3] = 0;
            }
        }
        let neck = Layer::new("neck", [20.0, 50.0, 40.0, 30.0], image);
        let stack = with_neck_under_face(Stack::new(dvec2(80.0, 80.0), vec![neck, face]));
        let neck = &stack.layers[0];
        let grown = neck.image.shape().0 - 30;
        assert!(grown > 10, "{grown}");
        for y in 0..grown + 20 {
            for x in (0..9).chain(31..40) {
                assert_eq!(neck.image[(y, x)][3], 0, "row {y}, column {x}");
            }
        }
        assert_eq!(neck.image[(grown - 2, 20)][3], 255);
    }

    #[test]
    fn a_neck_grown_from_a_soft_edge_is_opaque() {
        let face = layer(
            "face",
            [0.0, 0.0, 60.0, 60.0],
            (60, 60),
            [200, 150, 120, 255],
        );
        let mut image = Rgba8::new(30, 20, [180, 130, 100, 255]);
        for x in 0..20 {
            for (y, alpha) in [100, 140, 160, [150, 220, 190, 240][x % 4]]
                .into_iter()
                .enumerate()
            {
                image[(y, x)][3] = alpha;
            }
        }
        let neck = Layer::new("neck", [20.0, 50.0, 20.0, 30.0], image);
        let stack = with_neck_under_face(Stack::new(dvec2(60.0, 80.0), vec![neck, face]));
        let neck = &stack.layers[0];
        for x in 4..16 {
            for y in 15..23 {
                assert_eq!(neck.image[(y, x)][3], 255, "row {y}, column {x}");
            }
        }
    }

    #[test]
    fn a_blush_is_at_rest_by_how_it_is_painted() {
        let mut image = Rgba8::new(1, 3, [255, 90, 90, 10]);
        assert_eq!(rest_blush("blush-l", &image), REST_BLUSH);
        assert_eq!(rest_blush("blush-deep-l", &image), 0.0);
        image[(0, 1)] = [1, 2, 3, 0];
        assert_eq!(rest_blush("blush-l", &image), REST_BLUSH);
        image[(0, 1)] = [1, 2, 3, 4];
        assert_eq!(rest_blush("blush-l", &image), 1.0);
    }

    #[test]
    fn a_cut_layer_keeps_its_place() {
        let layer = layer("legwear", [10.0, 20.0, 4.0, 2.0], (4, 8), [9, 9, 9, 255]);
        let keep = Grid::from_fn(4, 8, |y, x| y >= 1 && x >= 2 && (y, x) != (1, 2));
        let cut = cut_layer(&layer, &keep, "legwear-l").unwrap();
        assert_eq!(cut.place, [11.0, 20.5, 3.0, 1.5]);
        assert_eq!(cut.image.shape(), (3, 6));
        assert_eq!(cut.image[(0, 0)], [9, 9, 9, 0]);
        assert_eq!(cut.tag, "legwear-l");
    }
}
