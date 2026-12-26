use glam::{DVec2, dvec2};

use super::ear_pieces::over;
use crate::facepaint::one_colour;
use crate::grid::{Gray, Grid, Mask, Rgba8, Window};
use crate::layers::{Blend, Layers, Place, check_place, laid, onto};
use crate::ops::color::{self, linear_u8};
use crate::ops::filter::{Edge, gaussian_kernel};
use crate::ops::math::smoothstep;
use crate::ops::{morph, par, resample, sample};
use crate::{Result, RigError, tags};

/// A box in pixels of the drawing, with y down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    /// From its left, top, right and bottom side.
    #[must_use]
    pub const fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// How wide it is.
    #[must_use]
    pub fn w(&self) -> f64 {
        self.x1 - self.x0
    }

    /// How high it is.
    #[must_use]
    pub fn h(&self) -> f64 {
        self.y1 - self.y0
    }

    /// Halfway between its left and right side.
    #[must_use]
    pub const fn cx(&self) -> f64 {
        f64::midpoint(self.x0, self.x1)
    }

    /// Halfway between its top and bottom.
    #[must_use]
    pub const fn cy(&self) -> f64 {
        f64::midpoint(self.y0, self.y1)
    }

    /// From the top left one on, clockwise in the drawing.
    #[must_use]
    pub const fn corners(&self) -> [DVec2; 4] {
        [
            dvec2(self.x0, self.y0),
            dvec2(self.x1, self.y0),
            dvec2(self.x1, self.y1),
            dvec2(self.x0, self.y1),
        ]
    }

    /// The box around both.
    #[must_use]
    pub const fn union(&self, other: &Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// Grown on every side by a `fraction` of its size, or by `minimum` if that is
    /// more.
    #[must_use]
    pub fn pad(&self, fraction: f64, minimum: f64) -> Self {
        let dx = (self.w() * fraction).max(minimum);
        let dy = (self.h() * fraction).max(minimum);
        Self::new(self.x0 - dx, self.y0 - dy, self.x1 + dx, self.y1 + dy)
    }

    /// The box around `points`, of which there is at least one.
    #[must_use]
    pub fn of(points: &[DVec2]) -> Self {
        assert!(!points.is_empty());
        let lo = points.iter().copied().fold(DVec2::INFINITY, DVec2::min);
        let hi = points.iter().copied().fold(DVec2::NEG_INFINITY, DVec2::max);
        Self::new(lo.x, lo.y, hi.x, hi.y)
    }

    /// The box around all that are there.
    pub fn union_all(boxes: impl IntoIterator<Item = Option<Self>>) -> Option<Self> {
        boxes.into_iter().flatten().reduce(|a, b| a.union(&b))
    }
}

pub const SOLID: f64 = 0.35;

/// Joins the name of a layer of hair and the number of a strand cut from it.
pub const STRAND: &str = " strand ";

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
    #[must_use]
    pub fn of(layer: &Layer) -> Option<Self> {
        match layer.source() {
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
    pub const fn front(self) -> bool {
        !matches!(self, Self::Back | Self::Ponytail)
    }
}

/// A layer of the drawing, or a piece that was cut from one.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// Its own among all layers. The part of the model is called after it.
    pub name: String,
    /// What it shows, such as `face` or `front hair`. The rig goes by that.
    pub tag: String,
    /// Its place in the paint order, from the back. [`Stack::new`] sets it, and
    /// so does every edit through a [`Character`](crate::Character) or a
    /// [`Rig`](crate::Rig).
    pub rank: usize,
    /// Proximal joint in drawing pixels, when measured.
    pub pivot: Option<DVec2>,
    /// Cut out of a larger piece at its joint, with little paint hidden there.
    pub cut: bool,
    /// Its left and top side, its width and its height in pixels of the
    /// drawing.
    pub place: Place,
    pub opacity: f64,
    pub blend: Blend,
    /// The names of the layers it is drawn within, if not everywhere.
    pub masks: Vec<String>,
    pub image: Rgba8,
    /// Where it counts as painted, from 0 to 1. [`repaint`](Self::repaint)
    /// keeps it with `image`.
    pub alpha: Grid<f32>,
}

impl Layer {
    /// The name of the layer of hair this one was cut from, or its own.
    #[must_use]
    pub fn source(&self) -> &str {
        let cut = self.name.split_once(STRAND);
        cut.map_or(&self.name, |(source, _)| source)
    }

    /// `image` drawn over `place`, with the standard tag that fits `name`.
    #[must_use]
    pub fn new(name: impl Into<String>, place: Place, image: Rgba8) -> Self {
        let name = name.into();
        Self {
            tag: crate::parts::default_tag(&name),
            name,
            rank: 0,
            pivot: None,
            cut: false,
            place,
            opacity: 1.0,
            blend: Blend::Normal,
            masks: Vec::new(),
            alpha: image.alpha_unit(),
            image,
        }
    }

    /// Changes its picture.
    pub fn repaint(&mut self, image: Rgba8) {
        self.alpha = image.alpha_unit();
        self.image = image;
    }

    /// The same layer with another picture.
    #[must_use]
    pub(crate) fn showing(&self, place: Place, image: Rgba8) -> Self {
        Self {
            name: self.name.clone(),
            tag: self.tag.clone(),
            masks: self.masks.clone(),
            place,
            alpha: image.alpha_unit(),
            image,
            ..*self
        }
    }

    /// The same on more texels, if it needs them to cover `place`.
    #[must_use]
    pub(crate) fn covering(&self, [x, y, w, h]: Place) -> Self {
        let from = self.to_texel(dvec2(x, y));
        let to = self.to_texel(dvec2(x + w, y + h)) - self.size();
        let more = |v: f64| if v > 0.01 { v.ceil() as usize } else { 0 };
        let [left, top, right, bottom] = [-from.x, -from.y, to.x, to.y].map(more);
        let image = self.image.pad(top, bottom, left, right, [0; 4]);
        let corner = self.to_canvas(-dvec2(left as f64, top as f64));
        let size = dvec2(image.w() as f64, image.h() as f64) / self.texels_per_unit();
        self.showing([corner.x, corner.y, size.x, size.y], image)
    }

    /// Both in one picture, this one over `lower`.
    #[must_use]
    pub(crate) fn over(&self, lower: &Self) -> Self {
        let paint = |layer: &Self| {
            floats(&layer.image).map(|pixel| {
                let [r, g, b, alpha] = pixel.map(|v| v / 255.0);
                [r * alpha, g * alpha, b * alpha, alpha]
            })
        };
        let upper = self.covering(lower.place);
        let shape = upper.image.shape();
        let below = onto(&paint(lower), lower.place, upper.place, shape);
        let image = paint(&upper).zip(&below, |&top, &below| {
            let [r, g, b, alpha] = over(top, below);
            let share = alpha.max(1e-4).recip();
            [r * share, g * share, b * share, alpha].map(|v| (255.0 * v).round_ties_even() as u8)
        });
        upper.showing(upper.place, image)
    }

    fn check(&self) -> Result<()> {
        if self.image.data().is_empty() {
            return Err(RigError::Source(format!("{} has no picture", self.name)));
        }
        check_place(&self.name, self.place, self.opacity)
    }

    /// Whether it simply covers what is below it.
    pub(crate) fn plain(&self) -> bool {
        self.opacity == 1.0 && self.masks.is_empty() && self.blend == Blend::Normal
    }

    /// Which pixels hold enough paint to count as the piece.
    #[must_use]
    pub fn solid(&self) -> Mask {
        self.alpha.map(|&alpha| alpha >= SOLID as f32)
    }

    /// What `keep` covers, as a piece of its own.
    #[must_use]
    pub fn cut_out(&self, keep: &Mask, name: &str) -> Option<Self> {
        let window = keep.bounds()?;
        let mut image = self.image.crop(window);
        image.zip_apply(&keep.crop(window), |pixel, &keep| {
            if !keep {
                pixel[3] = 0;
            }
        });
        Some(Self {
            name: name.to_owned(),
            tag: name.to_owned(),
            ..self.showing(self.place_of(window), image)
        })
    }

    /// Its tag, or that of the garment whose shade it is.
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

    /// How many texels wide and high it is.
    #[must_use]
    pub const fn size(&self) -> DVec2 {
        dvec2(self.alpha.w() as f64, self.alpha.h() as f64)
    }

    /// How many texels it has for a pixel of the drawing.
    #[must_use]
    pub fn texels_per_unit(&self) -> DVec2 {
        self.size() / dvec2(self.place[2], self.place[3])
    }

    /// Where a place on the picture, in texels, lies in the drawing.
    #[must_use]
    pub fn to_canvas(&self, texel: DVec2) -> DVec2 {
        dvec2(self.place[0], self.place[1]) + texel / self.texels_per_unit()
    }

    /// Where the middle of a texel lies on the canvas.
    pub(crate) fn centre(&self, y: usize, x: usize) -> DVec2 {
        self.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5))
    }

    pub(crate) fn place_of(&self, texels: Window) -> Place {
        let corner = self.to_canvas(dvec2(texels.x0 as f64, texels.y0 as f64));
        let size = dvec2(texels.w() as f64, texels.h() as f64) / self.texels_per_unit();
        [corner.x, corner.y, size.x, size.y]
    }

    /// Where a place in the drawing lies on the picture, in texels.
    #[must_use]
    pub fn to_texel(&self, point: DVec2) -> DVec2 {
        (point - dvec2(self.place[0], self.place[1])) * self.texels_per_unit()
    }

    /// What is painted at `point`, if that lies within the picture.
    pub(crate) fn pixel(&self, point: DVec2) -> Option<[u8; 4]> {
        let at = self.to_texel(point);
        let (h, w) = self.image.shape();
        let inside = at.min_element() >= 0.0 && at.x < w as f64 && at.y < h as f64;
        inside.then(|| self.image[(at.y as usize, at.x as usize)])
    }

    /// Where a place in the drawing lies on the picture, from 0 to 1.
    #[must_use]
    pub fn uv(&self, point: DVec2) -> DVec2 {
        self.to_texel(point) / self.size()
    }

    /// The texels that meet a frame, with one to spare around them, and the
    /// place they take up.
    #[must_use]
    pub fn window(&self, [x, y, w, h]: Place) -> Option<(Window, Place)> {
        let (rows, cols) = self.image.shape();
        let [from, to] = [dvec2(x, y), dvec2(x + w, y + h)].map(|p| self.to_texel(p));
        let start = |v: f64| (v - 1.0).floor().max(0.0) as usize;
        let end = |v: f64, n: usize| ((v + 1.0).ceil().max(0.0) as usize).min(n);
        let window = Window {
            y0: start(from.y),
            y1: end(to.y, rows),
            x0: start(from.x),
            x1: end(to.x, cols),
        };
        (window.y0 < window.y1 && window.x0 < window.x1).then(|| {
            let [from, to] = [(window.x0, window.y0), (window.x1, window.y1)]
                .map(|(x, y)| self.to_canvas(dvec2(x as f64, y as f64)));
            (window, [from.x, from.y, to.x - from.x, to.y - from.y])
        })
    }

    /// Where in the drawing its texels lie whose alpha is at least `threshold`.
    #[must_use]
    pub fn solid_points(&self, threshold: f64) -> Vec<DVec2> {
        let threshold = threshold as f32;
        let mut points = Vec::new();
        for y in 0..self.alpha.h() {
            for (x, &alpha) in self.alpha.row(y).iter().enumerate() {
                if alpha >= threshold {
                    points.push(self.centre(y, x));
                }
            }
        }
        points
    }

    /// The box around its texels whose alpha is at least `threshold`.
    #[must_use]
    pub fn bbox(&self, threshold: f64) -> Option<Rect> {
        let threshold = threshold as f32;
        let window = self.alpha.bounds_where(|&alpha| alpha >= threshold)?;
        let a = self.to_canvas(dvec2(window.x0 as f64, window.y0 as f64));
        let b = self.to_canvas(dvec2(window.x1 as f64, window.y1 as f64));
        Some(Rect::new(a.x, a.y, b.x, b.y))
    }

    /// Its paint in linear light, times its alpha, on a grid of `(h, w)` cells
    /// over `to`, and the part of that grid it reaches.
    pub(crate) fn light(
        &self,
        to: Place,
        (h, w): (usize, usize),
    ) -> Option<(Window, Grid<[f32; 4]>)> {
        let (corner, step) = (
            dvec2(to[0], to[1]),
            dvec2(to[2] / w as f64, to[3] / h as f64),
        );
        let [x, y, width, height] = self.place;
        let from = ((dvec2(x, y) - corner) / step).floor().max(DVec2::ZERO);
        let end = ((dvec2(x + width, y + height) - corner) / step).ceil();
        let end = end.min(dvec2(w as f64, h as f64));
        if !from.cmplt(end).all() {
            return None;
        }
        let window = Window {
            y0: from.y as usize,
            y1: end.y as usize,
            x0: from.x as usize,
            x1: end.x as usize,
        };
        let (corner, size) = (corner + from * step, (end - from) * step);
        let part = [corner.x, corner.y, size.x, size.y];
        let (texels, place) = self.window(part)?;
        let paint = self.image.crop(texels).par_map(|&[r, g, b, a]| {
            let alpha = f64::from(a) / 255.0;
            let [r, g, b] = [r, g, b].map(|v| (linear_u8(v) * alpha) as f32);
            [r, g, b, alpha as f32]
        });
        // A finer drawing is averaged down to the cells first.
        let cells = [place[3] / step.y, place[2] / step.x];
        let [rows, columns] = cells.map(|n| n.round().max(1.0) as usize);
        let paint = if rows < paint.h() {
            resample::shrink(&paint, (rows, columns))
        } else {
            paint
        };
        Some((window, onto(&paint, place, part, (window.h(), window.w()))))
    }

    /// Its alpha at a place in the drawing, smooth from texel to texel.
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

/// The layers of a drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct Stack {
    /// The size of the drawing in pixels.
    pub world: DVec2,
    /// From back to front.
    pub layers: Vec<Layer>,
}

impl Stack {
    /// Ranks `layers` by their order. `world` is the size of the drawing.
    #[must_use]
    pub fn new(world: DVec2, layers: Vec<Layer>) -> Self {
        let mut stack = Self { world, layers };
        stack.edit(|_| ());
        stack
    }

    /// Changes the layers and ranks them by their new order.
    pub(crate) fn edit(&mut self, edit: impl FnOnce(&mut Vec<Layer>)) {
        edit(&mut self.layers);
        for (rank, layer) in self.layers.iter_mut().enumerate() {
            layer.rank = rank;
        }
    }

    /// Refuses a layer without a picture or a place that a drawing can hold.
    pub(crate) fn check(&self) -> Result<()> {
        self.layers.iter().try_for_each(Layer::check)
    }

    /// Takes over what a drawing was split into, but for layers without paint.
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

    /// `name`, or if a layer has that already, the next one with a number.
    pub(crate) fn unused(&self, name: &str) -> String {
        let mut free = name.to_owned();
        let mut number = 1;
        while self.piece(&free).is_some() {
            number += 1;
            free = format!("{name} {number}");
        }
        free
    }

    /// The place of the first layer with `tag`. For `topwear` that is the torso
    /// and never a sleeve.
    #[must_use]
    pub fn position(&self, tag: &str) -> Option<usize> {
        // A collar and both sleeves can precede the torso in paint order,
        // and a sleeve never stands in for a torso that is not there.
        if tag == "topwear" {
            let find = |fits: fn(&Layer) -> bool| {
                let mut layers = self.layers.iter();
                layers.position(|l| l.tag == tag && fits(l))
            };
            return find(|l| l.name == "torso").or_else(|| find(|l| l.arm_side().is_none()));
        }
        self.layers.iter().position(|layer| layer.tag == tag)
    }

    /// The layer at that [position](Self::position).
    #[must_use]
    pub fn get(&self, tag: &str) -> Option<&Layer> {
        self.position(tag).map(|at| &self.layers[at])
    }

    /// The box around the solid paint of the first layer with each of `tags`.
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
/// Ends of locks on the cheek of a head drawn turned, whose other parts hang
/// behind it.
pub const HAIR_TIPS: &str = "hair-tips";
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

#[must_use]
pub fn premultiplied(image: &Rgba8) -> Grid<[f32; 4]> {
    image.par_map(|&pixel| color::premultiplied(pixel))
}

/// How opaque the pictures of `layers` are together on a grid of `shape` over
/// `place`, however faintly they are drawn.
pub fn opacity<'a>(
    layers: impl IntoIterator<Item = &'a Layer>,
    place: Place,
    (h, w): (usize, usize),
) -> Gray {
    let layers: Vec<_> = layers.into_iter().collect();
    let read = par::map(&layers, |layer| {
        let step = dvec2(place[2] / w as f64, place[3] / h as f64);
        // A finer drawing is smoothed down to the grid's own detail.
        let ratio = (layer.texels_per_unit() * step).max_element();
        let kernel = if ratio > 1.5 {
            gaussian_kernel(0.4 * ratio, 0)
        } else {
            vec![1.0]
        };
        laid(
            &layer.alpha,
            layer.place,
            place,
            (h, w),
            (&kernel, Edge::Constant),
        )
    });
    let mut out = Gray::new(h, w, 0.0);
    for alpha in read {
        out.zip_apply(&alpha, |out, &alpha| *out = out.max(alpha));
    }
    out
}

/// The canvas under a grid of `shape` from `origin`, `step` from cell to cell.
pub fn span(origin: DVec2, step: DVec2, (h, w): (usize, usize)) -> Place {
    [origin.x, origin.y, w as f64 * step.x, h as f64 * step.y]
}

#[must_use]
pub fn floats(image: &Rgba8) -> Grid<[f32; 4]> {
    image.map(|pixel| pixel.map(f32::from))
}

#[must_use]
pub fn with_chest_shadow_join(mut stack: Stack) -> Stack {
    if let Some((index, image)) = joined_chest(&stack) {
        stack.layers[index].repaint(image);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(name: &str, place: Place, (h, w): (usize, usize), colour: [u8; 4]) -> Layer {
        Layer::new(name, place, Rgba8::new(h, w, colour))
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
    fn a_new_layer_takes_no_name_that_is_there() {
        let taken = ["hair tips", "hair tips 2", "hair specks 2"];
        let taken = taken.map(|name| layer(name, [0.0, 0.0, 1.0, 1.0], (1, 1), [0; 4]));
        let stack = Stack::new(DVec2::splat(4.0), taken.into());
        assert_eq!(stack.unused("hair tips"), "hair tips 3");
        assert_eq!(stack.unused("hair specks"), "hair specks");
    }

    #[test]
    fn a_window_holds_what_a_frame_needs_of_a_layer() {
        let image = Rgba8::from_fn(40, 60, |y, x| [x as u8, y as u8, 0, 255]);
        let whole = Layer::new("neck", [5.0, 5.0, 30.0, 20.0], image);
        let to = [8.3, 9.1, 6.0, 7.0];
        let (window, place) = whole.window(to).unwrap();
        assert!(window.w() < 20 && window.h() < 20);
        let cut = onto(&floats(&whole.image.crop(window)), place, to, (30, 30));
        let full = onto(&floats(&whole.image), whole.place, to, (30, 30));
        for (a, b) in cut.data().iter().zip(full.data()) {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3));
        }
        assert!(whole.window([90.0, 5.0, 3.0, 3.0]).is_none());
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
        let cut = layer.cut_out(&keep, "legwear-l").unwrap();
        assert_eq!(cut.place, [11.0, 20.5, 3.0, 1.5]);
        assert_eq!(cut.image.shape(), (3, 6));
        assert_eq!(cut.image[(0, 0)], [9, 9, 9, 0]);
        assert_eq!(cut.tag, "legwear-l");
    }
}
