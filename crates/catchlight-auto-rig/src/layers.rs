//! A drawing as it was split into layers, before it is rigged.

use std::collections::BTreeMap;

use crate::grid::{Gray, Grid, Mask, Rgb, Rgb8, Rgba8, Window};
use crate::ops::color::{linear, srgb};
use crate::ops::filter::Edge;
use crate::ops::pil::{self, Pixel};
use crate::ops::resample::{Taps, Texel, resample, resize_lanczos};
use crate::{Result, RigError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Blend {
    Normal,
    Multiply,
    ColorBurn,
    Add,
}

impl Blend {
    /// What the renderer makes of `under` where `paint` goes over it with
    /// `alpha`. Both are linear light, and `paint` is already times its alpha.
    #[must_use]
    pub fn over(self, paint: f32, alpha: f32, under: f32) -> f32 {
        match self {
            Self::Normal => under * (1.0 - alpha) + paint,
            Self::Multiply => under * (1.0 - alpha + paint),
            Self::ColorBurn => {
                let burnt = 1.0 - (1.0 - under) * alpha / paint.max(1e-4 * alpha);
                under * (1.0 - alpha) + burnt.max(0.0) * alpha
            }
            Self::Add => under + paint,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Head,
    Ears,
    Hair,
    Body,
}

pub const MAX_SIDE: usize = 16384;
pub const MAX_PIXELS: usize = 1 << 28;

pub type Place = [f64; 4];

/// Refuses a layer that no drawing can hold there.
pub(crate) fn check_place(name: &str, [x, y, w, h]: Place, opacity: f64) -> Result<()> {
    let limit = MAX_SIDE as f64;
    let lies = x.abs() <= limit && y.abs() <= limit;
    let shows = [w, h].iter().all(|&side| side > 0.0 && side <= limit);
    if lies && shows && (0.0..=1.0).contains(&opacity) {
        return Ok(());
    }
    Err(RigError::Source(format!(
        "invalid placement or opacity for {name}"
    )))
}

#[derive(Debug, Clone)]
pub struct Part {
    pub name: String,
    pub place: Place,
    pub image: Rgba8,
    pub opacity: f64,
    pub blend: Blend,
    pub masks: Vec<String>,
    pub region: Option<Region>,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Part {
    #[must_use]
    pub fn new(name: impl Into<String>, place: Place, image: Rgba8) -> Self {
        Self {
            name: name.into(),
            place,
            image,
            opacity: 1.0,
            blend: Blend::Normal,
            masks: Vec::new(),
            region: None,
            before: None,
            after: None,
        }
    }

    #[must_use]
    pub fn texel_y(&self, row: usize) -> f64 {
        self.place[1] + (row as f64 + 0.5) / self.image.h() as f64 * self.place[3]
    }

    #[must_use]
    pub fn texel_x(&self, column: usize) -> f64 {
        self.place[0] + (column as f64 + 0.5) / self.image.w() as f64 * self.place[2]
    }

    #[must_use]
    pub fn texels_per_unit(&self) -> (f64, f64) {
        (
            self.image.w() as f64 / self.place[2],
            self.image.h() as f64 / self.place[3],
        )
    }

    pub fn widen(&mut self, [bx, by, bw, bh]: Place) {
        let [x, y, w, h] = self.place;
        let (dx, dy) = self.texels_per_unit();
        let count = |v: f64| v.round_ties_even().max(0.0) as usize;
        let (left, top) = (count((x - bx) * dx), count((y - by) * dy));
        let right = count((bx + bw - x - w) * dx);
        let bottom = count((by + bh - y - h) * dy);
        if left + top + right + bottom == 0 {
            return;
        }
        self.image = self.image.pad(top, bottom, left, right, [0; 4]);
        self.place = [
            x - left as f64 / dx,
            y - top as f64 / dy,
            self.image.w() as f64 / dx,
            self.image.h() as f64 / dy,
        ];
    }

    /// What a field over the whole canvas is at each texel.
    #[must_use]
    pub fn sample_canvas<T: Texel>(&self, field: &Grid<T>) -> Grid<T> {
        let canvas = [0.0, 0.0, field.w() as f64, field.h() as f64];
        laid(
            field,
            canvas,
            self.place,
            self.image.shape(),
            (&[1.0], Edge::Nearest),
        )
    }

    #[must_use]
    pub(crate) fn sample_grid<T: Texel>(&self, place: Place, field: &Grid<T>) -> Grid<T> {
        onto(field, place, self.place, self.image.shape())
    }

    #[must_use]
    pub fn sample_alpha(&self, other: &Self) -> Gray {
        self.sample_grid(other.place, &other.image.alpha_unit())
    }
}

/// What `image`, which lies at `from`, shows on a grid of `shape` over `to`
/// after `kernel` has smoothed it. `edge` tells what there is past its own ends.
#[must_use]
pub(crate) fn laid<T: Texel>(
    image: &Grid<T>,
    from: Place,
    to: Place,
    (h, w): (usize, usize),
    (kernel, edge): (&[f32], Edge),
) -> Grid<T> {
    let taps = |axis: usize, texels: usize, count: usize| {
        let places = (0..count).map(|i| {
            let canvas = to[axis] + (i as f64 + 0.5) * to[axis + 2] / count as f64;
            (canvas - from[axis]) * texels as f64 / from[axis + 2] - 0.5
        });
        Taps::at(texels, edge, kernel, places)
    };
    resample(image, &taps(1, image.h(), h), &taps(0, image.w(), w))
}

/// The same of an image that is clear past its ends.
#[must_use]
pub(crate) fn onto<T: Texel>(
    image: &Grid<T>,
    from: Place,
    to: Place,
    shape: (usize, usize),
) -> Grid<T> {
    laid(image, from, to, shape, (&[1.0], Edge::Constant))
}

/// The same of a picture in bytes.
#[must_use]
pub(crate) fn cut<P: Pixel>(
    image: &Grid<P>,
    from: Place,
    to: Place,
    shape: (usize, usize),
) -> Grid<P> {
    onto(&image.map(|pixel| pixel.paint()), from, to, shape).map(|&paint| P::of(paint))
}

/// A canvas-sized alpha that stores only the window outside which it is zero.
#[derive(Debug, Clone)]
pub struct Cover {
    window: Window,
    alpha: Gray,
}

impl Cover {
    #[must_use]
    pub fn new(canvas: &Gray) -> Self {
        let window = canvas.bounds_where(|&alpha| alpha != 0.0);
        let window = window.unwrap_or(Window {
            y0: 0,
            y1: 0,
            x0: 0,
            x1: 0,
        });
        Self {
            window,
            alpha: canvas.crop(window),
        }
    }

    #[must_use]
    pub fn faded(mut self, opacity: f32) -> Self {
        for alpha in self.alpha.data_mut() {
            *alpha *= opacity;
        }
        self
    }

    pub fn cells(&self) -> impl Iterator<Item = ((usize, usize), f32)> {
        let Window { y0, x0, .. } = self.window;
        let cells = self.alpha.cells();
        cells.map(move |(y, x, &alpha)| ((y0 + y, x0 + x), alpha))
    }

    #[must_use]
    pub fn crop(&self, window: Window) -> Gray {
        let mut out = Gray::new(window.h(), window.w(), 0.0);
        let held = self.window;
        let (x0, x1) = (window.x0.max(held.x0), window.x1.min(held.x1));
        if x0 < x1 {
            for y in window.y0.max(held.y0)..window.y1.min(held.y1) {
                out.row_mut(y - window.y0)[x0 - window.x0..x1 - window.x0]
                    .copy_from_slice(&self.alpha.row(y - held.y0)[x0 - held.x0..x1 - held.x0]);
            }
        }
        out
    }

    #[must_use]
    pub fn on_canvas(&self, (h, w): (usize, usize)) -> Gray {
        let mut out = Gray::new(h, w, 0.0);
        out.paste(self.window.y0, self.window.x0, &self.alpha);
        out
    }
}

#[derive(Debug, Clone)]
pub struct Layers {
    pub width: usize,
    pub height: usize,
    pub parts: Vec<Part>,
    pub source: Option<Rgb8>,
    pub mattes: BTreeMap<String, Cover>,
    pub head: Option<Rgba8>,
}

impl Layers {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|part| part.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Part> {
        self.parts.iter_mut().find(|part| part.name == name)
    }

    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    #[must_use]
    pub fn position(&self, name: &str) -> Option<usize> {
        self.parts.iter().position(|part| part.name == name)
    }

    pub fn mint(
        &mut self,
        name: &str,
        image: Rgba8,
        place: Place,
        order: Order<'_>,
        masks: &[&str],
    ) {
        let masks = masks.iter().map(|&mask| mask.to_owned()).collect();
        let index = self.position(name).unwrap_or_else(|| {
            self.parts
                .push(Part::new(name, place, Rgba8::new(0, 0, [0; 4])));
            self.parts.len() - 1
        });
        let part = &mut self.parts[index];
        part.image = image;
        part.place = place;
        part.opacity = 1.0;
        part.masks = masks;
        match order {
            Order::Before(other) => part.before = Some(other.to_owned()),
            Order::After(other) => part.after = Some(other.to_owned()),
            Order::Last => part.before = None,
        }
    }

    pub fn place_additions(&mut self, original: usize) {
        let additions = self.parts.split_off(original);
        if additions.is_empty() {
            return;
        }
        type Waiting = Vec<(Option<String>, Vec<Part>)>;
        let mut behind: Waiting = Vec::new();
        let mut ahead: Waiting = Vec::new();
        for part in additions {
            let (groups, anchor) = match part.before.as_deref() {
                Some(anchor) if !anchor.is_empty() => (&mut behind, part.before.clone()),
                _ => (&mut ahead, part.after.clone()),
            };
            match groups.iter_mut().find(|(key, _)| *key == anchor) {
                Some((_, parts)) => parts.push(part),
                None => groups.push((anchor, vec![part])),
            }
        }
        let take = |groups: &mut Waiting, name: &str| {
            groups
                .iter()
                .position(|(key, _)| key.as_deref() == Some(name))
                .map_or_default(|index| groups.remove(index).1)
        };
        for part in std::mem::take(&mut self.parts) {
            let name = part.name.clone();
            self.parts.extend(take(&mut behind, &name));
            self.parts.push(part);
            self.parts.extend(take(&mut ahead, &name));
        }
        self.parts
            .extend(behind.into_iter().chain(ahead).flat_map(|(_, parts)| parts));
    }

    #[must_use]
    pub fn canvas_alpha(&self, names: &[&str]) -> Gray {
        let mut out = Gray::new(self.height, self.width, 0.0);
        for part in names.iter().filter_map(|name| self.get(name)) {
            let (h, w) = canvas_size(part.place);
            let alpha = resize_lanczos(&part.image.alpha_unit(), (h, w));
            self.over_canvas(part.place, (h, w), |canvas, tile| {
                out[canvas] = out[canvas].max(alpha[tile].min(1.0));
            });
        }
        out
    }

    #[must_use]
    pub fn own_canvas_alpha(&self, part: &Part) -> Gray {
        let mut out = self.canvas_alpha(&[&part.name]);
        if !part.masks.is_empty() {
            let receivers: Vec<&str> = part.masks.iter().map(String::as_str).collect();
            out.zip_apply(&self.canvas_alpha(&receivers), |alpha, &receiver| {
                if receiver <= 0.5 {
                    *alpha = 0.0;
                }
            });
        }
        out
    }

    #[must_use]
    pub fn canvas_rgb(&self, part: &Part) -> Rgb {
        let (h, w) = canvas_size(part.place);
        let resized = pil::resize(&part.image, (h, w));
        let mut out = Rgb::new(self.height, self.width, [0.0; 3]);
        self.over_canvas(part.place, (h, w), |canvas, tile| {
            let [r, g, b, _] = resized[tile].map(|v| f32::from(v) / 255.0);
            out[canvas] = [r, g, b];
        });
        out
    }

    fn over_canvas(
        &self,
        place: Place,
        (h, w): (usize, usize),
        mut visit: impl FnMut((usize, usize), (usize, usize)),
    ) {
        let x0 = place[0].round_ties_even() as i64;
        let y0 = place[1].round_ties_even() as i64;
        for row in 0..h {
            let Some(y) = canvas_index(y0, row, self.height) else {
                continue;
            };
            for column in 0..w {
                if let Some(x) = canvas_index(x0, column, self.width) {
                    visit((y, x), (row, column));
                }
            }
        }
    }

    /// The drawing they were split from, or else what they show on white.
    #[must_use]
    pub fn drawing(&self) -> Rgb8 {
        if let Some(source) = &self.source {
            return source.clone();
        }
        let mut page = Rgba8::new(self.height, self.width, [255; 4]);
        for part in &self.parts {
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

    #[must_use]
    pub fn rest_composite(&self) -> (Rgb, Gray) {
        self.composite(self.parts.iter(), [1.0; 3])
    }

    #[must_use]
    pub fn composite<'a>(
        &self,
        parts: impl IntoIterator<Item = &'a Part>,
        page: [f32; 3],
    ) -> (Rgb, Gray) {
        let mut out = Rgb::new(self.height, self.width, page);
        let mut cover = Gray::new(self.height, self.width, 0.0);
        for part in parts {
            let alpha = self.own_canvas_alpha(part);
            let colour = self.canvas_rgb(part);
            let opacity = part.opacity as f32;
            self.over_canvas(part.place, canvas_size(part.place), |at, _| {
                let a = alpha[at] * opacity;
                if a == 0.0 {
                    return;
                }
                cover[at] = cover[at].max(a);
                let (rgb, pixel) = (colour[at], &mut out[at]);
                for c in 0..3 {
                    let under = pixel[c];
                    pixel[c] = match part.blend {
                        Blend::Multiply => srgb(linear(under) * (1.0 - a + a * linear(rgb[c]))),
                        Blend::ColorBurn => {
                            let burnt =
                                (1.0 - (1.0 - under) / rgb[c].max(1.0 / 255.0)).clamp(0.0, 1.0);
                            burnt * a + under * (1.0 - a)
                        }
                        Blend::Normal => rgb[c] * a + under * (1.0 - a),
                        Blend::Add => srgb((linear(under) + a * linear(rgb[c])).min(1.0)),
                    };
                }
            });
        }
        (out, cover)
    }

    #[must_use]
    pub fn sample_source(&self, part: &Part) -> Option<Rgb> {
        let source = self.source.as_ref().filter(|source| !source.is_empty())?;
        // Only what lies around the part, down to the pixels beside it.
        let ends = |axis: usize, count: usize| {
            let [low, high] = [
                part.place[axis] - 1.0,
                part.place[axis] + part.place[axis + 2] + 2.0,
            ];
            let low = (low.max(0.0) as usize).min(count - 1);
            (low, (high.max(0.0) as usize).clamp(low + 1, count))
        };
        let ((x0, x1), (y0, y1)) = (ends(0, source.w()), ends(1, source.h()));
        let window = Window { y0, y1, x0, x1 };
        let near = source.crop(window).to_rgb();
        let place = [x0, y0, x1 - x0, y1 - y0].map(|v| v as f64);
        let edge = (&[1.0][..], Edge::Nearest);
        Some(laid(&near, place, part.place, part.image.shape(), edge))
    }

    #[must_use]
    pub fn blank_mask(&self) -> Mask {
        Mask::new(self.height, self.width, false)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Order<'a> {
    Before(&'a str),
    After(&'a str),
    Last,
}

fn canvas_size(place: Place) -> (usize, usize) {
    let side = |v: f64| v.round_ties_even().max(1.0) as usize;
    (side(place[3]), side(place[2]))
}

fn canvas_index(origin: i64, offset: usize, size: usize) -> Option<usize> {
    usize::try_from(origin + offset as i64)
        .ok()
        .filter(|&index| index < size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    #[test]
    fn a_missing_source_is_composed_from_its_parts_and_cropped() {
        let part = |x: f64, y: f64, value: u8| {
            let image = Rgba8::new(2, 2, [value, 0, 0, 255]);
            Part::new("part", [x, y, 2.0, 2.0], image)
        };
        let mut layers = Layers {
            width: 3,
            height: 2,
            parts: vec![part(-1.0, 0.0, 10), part(2.0, 1.0, 20), part(-5.0, 9.0, 30)],
            source: None,
            mattes: BTreeMap::new(),
            head: None,
        };
        let (a, b, white) = ([10, 0, 0], [20, 0, 0], [255; 3]);
        assert_eq!(layers.drawing().data(), [a, white, white, a, white, b]);
        layers.source = Some(Rgb8::new(1, 1, [4; 3]));
        assert_eq!(layers.drawing().data(), [[4; 3]]);
    }

    #[test]
    fn a_cover_is_its_canvas() {
        let window = |y0, y1, x0, x1| Window { y0, y1, x0, x1 };
        let filled = Grid::from_fn(9, 12, |y, x| {
            let inside = (2..6).contains(&y) && (3..8).contains(&x) && (y, x) != (3, 4);
            if inside { (y * 12 + x) as f32 } else { 0.0 }
        });
        for canvas in [filled, Gray::new(9, 12, 0.0)] {
            let cover = Cover::new(&canvas);
            assert_eq!(cover.on_canvas(canvas.shape()), canvas);
            assert!(cover.cells().all(|(at, alpha)| canvas[at] == alpha));
            assert!(cover.cells().count() <= 20);
            for window in [
                window(0, 9, 0, 12),
                window(3, 5, 4, 6),
                window(0, 4, 5, 12),
                window(4, 9, 0, 5),
                window(7, 9, 9, 12),
                window(0, 1, 0, 2),
            ] {
                assert_eq!(cover.crop(window), canvas.crop(window), "{window:?}");
            }
        }
        let faded = Cover::new(&Gray::new(1, 1, 0.5)).faded(0.5);
        assert_eq!(faded.on_canvas((1, 1)).data(), [0.25]);
    }
}
