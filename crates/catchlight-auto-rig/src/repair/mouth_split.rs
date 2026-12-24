use crate::grid::{Grid, Mask, Real, Rgb, Rgba8, Window};
use crate::layers::{Layers, Order};
use crate::ops::color::{delta_e, srgb_to_lab_grid};
use crate::ops::filter::{gaussian, grey_closing, grey_closing_1d};
use crate::ops::label::{label, largest, touching};
use crate::ops::math::{interp, median_rgb, pad_odd, percentile};
use crate::ops::morph::{close, dilate, dilate_1d, disk, erode, fill_holes, rect};
use crate::ops::sample::distance;
use crate::paint::{column_span, corner_line, nc_fill};

type Span = Option<(usize, usize)>;

const APERTURE_DE: f32 = 22.0;
const LINE_DARK: f32 = 4.0;
const LINE_REACH: f64 = 0.03;
const LINE_GAP: f64 = 0.2;
const LINE_JOIN: f64 = 0.25;
const LINE_THIN: f64 = 4.0;
const APERTURE_MIN_AREA: f64 = 0.05;
const APERTURE_MIN_WIDTH: f64 = 1.0 / 3.0;
const TEETH_SAT: f32 = 0.30;
const LINE_GAP_L: f64 = 12.0;
const LINE_GAP_PAD: usize = 2;
const TEETH_WIDTH: f64 = 0.686;
const TEETH_RISE: f64 = 0.5;
const TEETH_FADE: f64 = 0.2;
const RIM_BAND: f64 = 0.035;
const RIM_DE: f32 = 10.0;
const LIP_LINE_CAP: f64 = 0.35;
const LIP_SEAM: f64 = 0.02;
const LIP_PAD_PINK: f32 = 1.5;
const LIP_PAD_LIT: f32 = 4.0;
const LIP_PAD_DARK: f32 = 8.0;
const LIP_PAD_GROW: f64 = 0.03;
const LIP_PAD_MIN: f64 = 0.0005;
const LIP_PAD_SIGMA: f64 = 0.10;
const LIP_GLOSS_DEPTH: f64 = 0.26;
const LIP_GLOSS: f64 = 1.0;
const LIP_GLOSS_FEATHER: f64 = 0.12;
const LIP_SHEEN_ALPHA: f64 = 0.30;
const CAVITY_MARGIN: f64 = 0.30;
const CAVITY_SEAM: f64 = 0.22;
const CAVITY_SEAM_X: usize = 3;
const CAVITY_SIGMA: f64 = 0.15;
const TEETH_SIGMA: f64 = 0.06;
const TONGUE_SIGMA: f64 = 0.10;
const TONGUE_SLACK: f64 = 0.45;

fn texels(share: f64, size: f64) -> usize {
    (share * size).round_ties_even().max(1.0) as usize
}

fn ellipse(ry: usize, rx: usize) -> Mask {
    Mask::from_fn(2 * ry + 1, 2 * rx + 1, |y, x| {
        let v = y.abs_diff(ry) as f64 / ry as f64;
        let u = x.abs_diff(rx) as f64 / rx as f64;
        u.powi(2) + v.powi(2) <= 1.0
    })
}

fn down_to_line(aperture: &Mask, ink: &Mask, lightness: &Grid<f32>) -> Mask {
    let (h, w) = aperture.shape();
    let reach = texels(LINE_REACH, h.max(w) as f64).max(2);
    let closed = grey_closing(lightness, &disk(reach));
    let joined = Mask::from_fn(h, w, |y, x| {
        let i = (y, x);
        aperture[i] || (ink[i] && closed[i] - lightness[i] > LINE_DARK)
    });
    let joined = close(&joined, &disk(1), 1).or(aperture);
    let line = column_span(&touching(&joined, aperture));
    let spans = column_span(aperture);
    let floor: Vec<f64> = spans
        .iter()
        .zip(&line)
        .filter_map(|(span, line)| span.as_ref().map(|span| line.unwrap_or(*span).1 as f64))
        .collect();
    let k = texels(LINE_GAP, floor.len() as f64).max(3);
    let floor = grey_closing_1d(&pad_odd(&floor, k), k);
    let mut floor = floor.into_iter().skip(k);
    let spans: Vec<Option<(usize, f64)>> = spans
        .into_iter()
        .map(|span| {
            let (top, bottom) = span?;
            Some((top, floor.next()?.max(bottom as f64)))
        })
        .collect();
    Mask::from_fn(h, w, |y, x| {
        let within = |(top, bottom)| y >= top && y as f64 <= bottom;
        aperture[(y, x)] || (ink[(y, x)] && spans[x].is_some_and(within))
    })
}

fn pieces_over(mask: &Mask, smallest: f64) -> Mask {
    let labels = label(mask, false);
    let areas = labels.areas();
    labels.mask_where(|label| areas[label - 1] as f64 >= smallest)
}

fn feathered<T: Real>(cover: &Grid<T>) -> Grid<u8> {
    cover.zip(&gaussian(cover, 0.8), |cover, soft| {
        let cover = T::from_f64(cover.to_f64().max(soft.to_f64()) * 255.0);
        cover.to_f64().clamp(0.0, 255.0) as u8
    })
}

fn filled(rgb: &Rgb, source: &Mask, sigma: f64) -> Rgba8 {
    let mut out = Rgba8::new(rgb.h(), rgb.w(), [0; 4]);
    out.set_rgb(&nc_fill(rgb, source, sigma));
    out
}

fn band_part(rgb: &Rgb, band: &Grid<f32>, source: &Mask, sigma: f64) -> Rgba8 {
    let mut out = filled(rgb, source, sigma);
    out.set_alpha(&feathered(band));
    out
}

/// An open mouth as it was drawn.
struct Drawn {
    image: Rgba8,
    rgb: Rgb,
    lab: Rgb,
    lightness: Grid<f32>,
    ink: Mask,
    skin: [f32; 3],
    aperture: Mask,
    window: Window,
    /// The aperture's first and last row in each column.
    spans: Vec<Span>,
    /// How deep in the aperture each pixel lies, and up to where that is its
    /// rim.
    depth: Grid<f64>,
    band: f64,
}

impl Drawn {
    fn read(image: Rgba8) -> Option<Self> {
        let (h, w) = image.shape();
        let rgb = image.rgb();
        let ink = image.map(|p| p[3] > 128);
        let inked = ink.bounds()?;
        let lab = srgb_to_lab_grid(&rgb);
        let lightness = lab.channel(0);
        let rim = (0.04 * h.max(w) as f64).max(2.0);
        let surround = ink.zip(&distance(&ink), |&ink, &depth| ink && depth <= rim);
        let skin = median_rgb(&lab.select(&surround));
        let dark = ink.zip(&lab, |&ink, &lab| ink && delta_e(lab, skin) > APERTURE_DE);
        let pieces = fill_holes(&dark);
        let mut found = largest(&pieces);
        // A closed mouth's line often pales in the middle where the lips meet;
        // its pieces on the same rows are one line, not a piece and a gap.
        let thin = |piece: Window| piece.w() as f64 >= LINE_THIN * piece.h() as f64;
        if found.bounds().is_some_and(thin) {
            let across = 2 * (texels(LINE_JOIN, inked.w() as f64) / 2) + 1;
            found = touching(&pieces, &largest(&close(&pieces, &rect(1, across), 1)));
        }
        if !found.any() {
            return None;
        }
        let aperture = down_to_line(&found, &ink, &lightness);
        let window = aperture.bounds()?;
        let small = (aperture.count() as f64) < APERTURE_MIN_AREA * ink.count() as f64
            || (window.w() as f64) < APERTURE_MIN_WIDTH * inked.w() as f64;
        if small || window.y0 == 0 || window.x0 == 0 || window.y1 == h || window.x1 == w {
            return None;
        }
        Some(Self {
            spans: column_span(&aperture),
            depth: distance(&aperture),
            band: texels(RIM_BAND, window.h() as f64) as f64,
            image,
            rgb,
            lab,
            lightness,
            ink,
            skin,
            aperture,
            window,
        })
    }

    fn mask(&self, fits: impl Fn((usize, usize)) -> bool) -> Mask {
        Mask::from_fn(self.ink.h(), self.ink.w(), |y, x| fits((y, x)))
    }

    /// The pale paint in the upper half of the aperture.
    fn teeth(&self) -> Mask {
        let teeth = largest(&self.aperture.zip(&self.rgb, |&inside, &[r, g, b]| {
            let (high, low) = (r.max(g).max(b), r.min(g).min(b));
            inside && (high - low) / high.max(1.0) < TEETH_SAT
        }));
        let rows: usize = teeth.points().iter().map(|&(y, _)| y).sum();
        let middle = (self.window.y0 + self.window.y1 - 1) as f64 / 2.0;
        if rows as f64 > middle * teeth.count() as f64 {
            return self.mask(|_| false);
        }
        teeth
    }

    fn inside(&self) -> Inside {
        let window = self.window;
        let teeth = self.teeth();
        let rest = self.aperture.and_not(&teeth);
        let from = bright_from(self.lightness.select(&rest));
        let bright = self
            .lightness
            .zip(&rest, |&l, &inside| inside && f64::from(l) >= from);
        let low = (window.y1 - 1 - window.h() / 4).max(window.y0);
        let floor = self.mask(|at| at.0 >= low && self.aperture[at]);
        let tongue = touching(&bright, &floor);
        let dark = rest.and_not(&bright);
        let rim = if dark.any() {
            let inner = median_rgb(&self.lab.select(&dark));
            self.mask(|at| {
                self.aperture[at]
                    && self.depth[at] <= self.band
                    && delta_e(self.lab[at], inner) > RIM_DE
            })
        } else {
            self.mask(|_| false)
        };
        Inside {
            teeth: teeth.and_not(&rim),
            tongue: tongue.and_not(&rim),
            dark,
            rim,
        }
    }

    /// How much of each pixel `below` the aperture is paint of the lower lip,
    /// if any is. `skin` is the colour beside it.
    fn lip_paint(&self, below: &Mask, skin: [f32; 3]) -> Option<Grid<f32>> {
        let height = self.window.h() as f64;
        let (h, w) = below.shape();
        let lab = &self.lab;
        let dark = |i| -> bool { lab[i][0] <= skin[0] - LIP_PAD_DARK };
        let pads = self.mask(|i| {
            let pink = lab[i][1] - skin[1] > LIP_PAD_PINK;
            below[i] && (lab[i][0] > skin[0] + LIP_PAD_LIT || (!dark(i) && pink))
        });
        let core = pieces_over(&pads, LIP_PAD_MIN * height * height);
        if !core.any() {
            return None;
        }
        let grow = (LIP_PAD_GROW * height).max(1.0);
        let near = dilate(&core, &disk(grow as usize), 1);
        let cover = Grid::from_fn(h, w, |y, x| {
            let i = (y, x);
            if !near[i] || !below[i] {
                return 0.0;
            }
            let pink = ((lab[i][1] - skin[1]) / LIP_PAD_PINK).clamp(0.0, 1.0);
            let lit = ((lab[i][0] - skin[0]) / LIP_PAD_LIT).clamp(0.0, 1.0);
            if dark(i) { lit } else { pink.max(lit) }
        });
        let soft = gaussian(&cover, grow);
        Some(Grid::from_fn(h, w, |y, x| {
            let i = (y, x);
            if below[i] { cover[i].max(soft[i]) } else { 0.0 }
        }))
    }

    /// The drawing with the paint of the lower lip spread out evenly from the
    /// aperture down, and a sheen on it.
    fn glossed(&self) -> Rgba8 {
        let mut image = self.image.clone();
        let (rgb, ink, spans) = (&self.rgb, &self.ink, &self.spans);
        let below =
            self.mask(|(y, x)| ink[(y, x)] && spans[x].is_some_and(|(_, bottom)| y > bottom));
        if !below.any() {
            return image;
        }
        let skin = ink.and_not(&below).and_not(&self.aperture);
        let base = median_rgb(&self.lab.select(&skin));
        let Some(cover) = self.lip_paint(&below, base) else {
            return image;
        };
        let pad = rgb.select(&cover.map(|&cover| cover > 0.5));
        let plain = median_rgb(&rgb.select(&skin));
        let lift = [0, 1, 2].map(|c| {
            let sum: f64 = pad.iter().map(|p| f64::from(p[c])).sum();
            f64::from((sum / pad.len() as f64) as f32 - plain[c])
        });
        let (width, height) = (self.window.w() as f64, self.window.h() as f64);
        let bare = self.mask(|i| {
            let light = self.lab[i][0] > base[0] - LIP_PAD_DARK;
            ink[i] && !self.aperture[i] && cover[i] < 0.02 && light
        });
        let fill = nc_fill(rgb, &bare, LIP_PAD_SIGMA * height);

        let edges: f64 = spans.iter().flatten().map(|span| span.1 as f64 + 1.0).sum();
        let columns = spans.iter().flatten().count() as f64;
        let (left, right) = (self.window.x0 as f64, self.window.x1 as f64 - 1.0);
        let (cx, cy) = (f64::midpoint(left, right), edges / columns);
        let fade = (LIP_GLOSS_FEATHER * width).max(1.0);
        let rx = 0.2 * width;
        let ry = 0.25 * LIP_GLOSS_DEPTH * height;
        for (y, x, &cover) in cover.cells() {
            let i = (y, x);
            let mut colour = [0, 1, 2]
                .map(|c| rgb[i][c] * (1.0 - cover) + fill[i][c] * cover)
                .map(f64::from);
            if let Some((top, bottom)) = spans[x].filter(|&(_, bottom)| ink[i] && y > bottom) {
                let (row, column) = (y as f64, x as f64);
                let taper = ((bottom - top + 1) as f64 / height).clamp(0.0, 1.0).sqrt();
                let depth = (LIP_GLOSS_DEPTH * height * taper).max(1e-6);
                let under = (y - bottom - 1) as f64;
                let profile = (1.0 - under / depth).clamp(0.0, 1.0);
                let ends = ((column - left).min(right - column) / fade).clamp(0.0, 1.0);
                let weight = profile * ends * LIP_GLOSS;
                let r2 = ((column - cx) / rx).powi(2) + ((row - cy - ry) / ry).powi(2);
                let sheen = (-2.0 * r2).exp() * LIP_SHEEN_ALPHA;
                for c in 0..3 {
                    let lit = colour[c] + weight * lift[c];
                    colour[c] = lit * (1.0 - sheen) + 255.0 * sheen;
                }
            }
            for c in 0..3 {
                image[i][c] = colour[c].clamp(0.0, 255.0) as u8;
            }
        }
        image
    }

    /// The lips with their line drawn across its gaps, and what opens between
    /// them.
    fn lips(&self) -> (Rgba8, Mask) {
        let keep = |span: &Span| {
            let height = span.map_or(0.0, |(top, bottom)| (bottom - top + 1) as f64);
            (LIP_LINE_CAP * height).min(self.band + 1.0)
        };
        let keep: Vec<f64> = self.spans.iter().map(keep).collect();
        let mut lined = self.image.clone();
        line_across_gaps(
            &mut lined,
            &self.lightness,
            self.skin[0],
            &self.spans,
            &keep,
        );
        let opens = self.mask(|(y, x)| {
            let (row, keep) = (y as f64, keep[x]);
            let within = |(top, bottom)| row >= top as f64 + keep && row <= bottom as f64 - keep;
            self.spans[x].is_some_and(within) && self.aperture[(y, x)]
        });
        let mut lips = self.glossed();
        for (y, x, pixel) in lips.cells_mut() {
            let at = (y, x);
            if lined[at] != self.image[at] {
                *pixel = lined[at];
            }
            if opens[at] {
                pixel[3] = 0;
            }
        }
        (lips, opens)
    }

    fn cavity(&self, source: &Mask) -> Rgba8 {
        let height = self.window.h() as f64;
        let mut cavity = filled(&self.rgb, source, CAVITY_SIGMA * height);
        let grown = dilate(&self.aperture, &disk(texels(CAVITY_MARGIN, height)), 1);
        let seam = ellipse(texels(CAVITY_SEAM, height), CAVITY_SEAM_X);
        let held = self.aperture.or(&erode(&self.ink, &seam, 1)).and(&grown);
        cavity.set_alpha(&held.map(|&held| if held { 255 } else { 0 }));
        cavity
    }

    fn rim(&self, rim: &Mask) -> Rgba8 {
        let fade = rim.zip(&self.depth, |&rim, depth| {
            if rim {
                ((self.band + 1.0 - depth) / self.band).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        let mut part = self.image.clone();
        part.set_alpha(&feathered(&fade));
        part
    }

    /// The `tongue` with some more of it below the lip.
    fn tongue(&self, tongue: &Mask) -> Rgba8 {
        let height = self.window.h() as f64;
        let slack = texels(TONGUE_SLACK, height);
        let tops = column_span(tongue);
        let band = self.mask(|(y, x)| {
            let ends = |span: (usize, usize)| y > span.1 + slack;
            tops[x].is_some_and(|(top, _)| y >= top) && !self.spans[x].is_some_and(ends)
        });
        band_part(&self.rgb, &band.to_gray(), tongue, TONGUE_SIGMA * height)
    }

    /// The `teeth`, seen from row `y0` to `y1`, in a row that ends in a curve.
    fn row_of_teeth(&self, teeth: &Mask, Window { y0, y1, .. }: Window) -> Rgba8 {
        let (width, height) = (self.window.w() as f64, self.window.h() as f64);
        let middle = (self.window.x0 + self.window.x1 - 1) as f64 / 2.0;
        let band = Grid::from_fn(self.ink.h(), self.ink.w(), |y, x| {
            let u = (x as f64 - middle) / (TEETH_WIDTH / 2.0 * width);
            let lower = (y1 - 1) as f64 - TEETH_RISE * (y1 - y0) as f64 * u * u;
            if self.spans[x].is_some() && y >= y0 && y as f64 <= lower {
                ((1.0 - u.abs()) / TEETH_FADE).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        });
        band_part(&self.rgb, &band, teeth, TEETH_SIGMA * height)
    }
}

/// What shows in an open mouth.
struct Inside {
    teeth: Mask,
    tongue: Mask,
    dark: Mask,
    /// Another colour along the edge of the aperture.
    rim: Mask,
}

pub fn mouth_split(layers: &mut Layers) {
    let Some(index) = layers.position("mouth") else {
        return;
    };
    let place = layers.parts[index].place;
    let Some(mouth) = Drawn::read(layers.parts[index].image.clone()) else {
        return;
    };
    let inside = mouth.inside();
    let (lips, opens) = mouth.lips();
    let rim = inside.rim.and(&opens);
    let dark = inside.dark.and_not(&rim);
    let dark = if dark.any() { &dark } else { &mouth.aperture };

    let before = Order::Before("mouth");
    layers.mint("mouth-cavity", mouth.cavity(dark), place, before, &[]);
    if rim.any() {
        layers.mint("mouth-rim", mouth.rim(&rim), place, before, &[]);
    }
    let masks = &["mouth-cavity"];
    if inside.tongue.any() {
        let tongue = mouth.tongue(&inside.tongue);
        layers.mint("mouth-tongue", tongue, place, before, masks);
    }
    if let Some(span) = inside.teeth.bounds() {
        let teeth = mouth.row_of_teeth(&inside.teeth, span);
        layers.mint("mouth-teeth", teeth, place, before, masks);
    }

    let Some(cut) = corner_line(&mouth.aperture) else {
        return;
    };
    let seam = texels(LIP_SEAM, mouth.window.h() as f64) as f64;
    for (name, lower) in [("mouth-lower", true), ("mouth-upper", false)] {
        let mut lip = lips.clone();
        for (y, x, pixel) in lip.cells_mut() {
            let gap = y as f64 - cut[x];
            let shared = gap.abs() <= seam && pixel[3] == 255;
            if (gap >= 0.0) != lower && !shared {
                pixel[3] = 0;
            }
        }
        layers.mint(name, lip, place, Order::After("mouth"), &[]);
    }
    // A closed source is the painted rest key. The separated layers above
    // carry the working cut and gloss used to construct the aperture.
    if crate::paint::contact::trace(&layers.parts[index].image).is_none() {
        layers.parts[index].image = lips;
    }
    layers.parts[index].opacity = 0.0;
}

fn line_across_gaps(
    image: &mut Rgba8,
    lightness: &Grid<f32>,
    skin: f32,
    spans: &[Span],
    keep: &[f64],
) {
    let tops: Vec<(usize, usize)> = spans
        .iter()
        .enumerate()
        .filter_map(|(x, span)| Some((x, span.as_ref()?.0)))
        .collect();
    let depth = keep.iter().copied().fold(0.0, f64::max) as usize;
    if depth == 0 {
        return;
    }
    let (darkest, brightest): (Vec<f64>, Vec<f64>) = tops
        .iter()
        .map(|&(x, top)| {
            (0..depth)
                .filter(|&d| (d as f64) < keep[x])
                .map(|d| f64::from(lightness[(top + d, x)]))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        })
        .unzip();
    let dark = percentile(&darkest, 25.0) + LINE_GAP_L;
    let bright = f64::from(skin) - LINE_GAP_L;
    let mut broken = vec![false; spans.len()];
    for (&(x, _), (&low, &high)) in tops.iter().zip(darkest.iter().zip(&brightest)) {
        broken[x] = low > dark || high >= bright;
    }
    let broken = dilate_1d(&broken, LINE_GAP_PAD);
    let (gaps, sources): (Vec<_>, Vec<_>) = tops.into_iter().partition(|&(x, _)| broken[x]);
    if sources.is_empty() {
        return;
    }
    let xs: Vec<f64> = sources.iter().map(|&(x, _)| x as f64).collect();
    for d in 0..depth {
        let drawn: Vec<[u8; 4]> = sources
            .iter()
            .map(|&(x, top)| image[((top + d).min(image.h() - 1), x)])
            .collect();
        for c in 0..3 {
            let values: Vec<f64> = drawn.iter().map(|p| f64::from(p[c])).collect();
            for &(x, top) in gaps.iter().filter(|&&(x, _)| (d as f64) < keep[x]) {
                let value = interp(x as f64, &xs, &values);
                image[(top + d, x)][c] = value.round_ties_even() as u8;
            }
        }
    }
}

fn bright_from(values: Vec<f32>) -> f64 {
    let mut values: Vec<f64> = values.into_iter().map(f64::from).collect();
    values.sort_by(f64::total_cmp);
    let total: f64 = values.iter().sum();
    let (mut dark, mut best, mut from) = (0.0, f64::NEG_INFINITY, f64::INFINITY);
    for (i, pair) in values.windows(2).enumerate() {
        dark += pair[0];
        let (below, above) = ((i + 1) as f64, (values.len() - i - 1) as f64);
        let spread = dark * dark / below + (total - dark).powi(2) / above;
        if pair[0] < pair[1] && spread > best {
            (best, from) = (spread, pair[1]);
        }
    }
    from
}

#[cfg(test)]
mod tests {
    use crate::repair::drawn::{SKIN, assert_sums, layers, oval, paint};

    #[test]
    fn splits_an_open_mouth() {
        let mouth = paint(90, 140, |y, x| {
            let within = |cy, ry, rx| oval((y, x), (cy, 70.0), (ry, rx));
            let colour = if within(40.0, 20.0, 40.0) {
                if y < 30 && (45..95).contains(&x) {
                    [245, 243, 240]
                } else if within(60.0, 18.0, 20.0) {
                    [225, 110, 115]
                } else {
                    [130, 45, 50]
                }
            } else if within(40.0, 23.0, 43.0) {
                if y < 30 && x % 20 < 3 {
                    [236, 196, 180]
                } else {
                    [90, 30, 35]
                }
            } else if within(60.0, 14.0, 35.0) {
                [246, 180, 176]
            } else {
                SKIN
            };
            (colour, within(45.0, 43.0, 66.0))
        });
        let mut layers = layers([("mouth", [10.0, 10.0, 140.0, 90.0], mouth)]);
        super::mouth_split(&mut layers);
        for (name, sums) in [
            ("mouth", [2_727_999, 2_168_762, 1_989_973, 1_687_335]),
            ("mouth-cavity", [1_367_660, 486_802, 524_575, 1_472_370]),
            ("mouth-rim", [2_731_742, 2_162_490, 1_988_043, 13_668]),
            ("mouth-tongue", [2_832_679, 1_402_976, 1_446_516, 382_225]),
            ("mouth-teeth", [3_084_412, 3_086_559, 3_021_402, 93_914]),
            ("mouth-lower", [2_727_999, 2_168_762, 1_989_973, 990_930]),
            ("mouth-upper", [2_727_999, 2_168_762, 1_989_973, 731_595]),
        ] {
            assert_sums(&layers, name, sums);
        }
    }

    #[test]
    fn a_closed_line_that_pales_in_the_middle_splits_about_its_centre() {
        let mouth = paint(30, 140, |y, x| {
            let line = (13..17).contains(&y) && (20..120).contains(&x);
            let pale = (62..78).contains(&x);
            let colour = match (line, pale) {
                (true, false) => [120, 60, 60],
                (true, true) => [240, 170, 165],
                _ => SKIN,
            };
            (colour, oval((y, x), (15.0, 70.0), (14.0, 68.0)))
        });
        let mut layers = layers([("mouth", [10.0, 10.0, 140.0, 30.0], mouth)]);
        super::mouth_split(&mut layers);
        let cavity = layers.canvas_alpha(&["mouth-cavity"]).map(|&a| a > 0.5);
        let span = cavity.bounds().unwrap();
        assert!(span.x0 <= 32 && span.x1 >= 128, "{span:?}");
    }

    #[test]
    fn a_piece_of_a_smile_line_is_not_an_open_mouth() {
        for (rx, open) in [(30.0, true), (12.0, false)] {
            let mouth = paint(60, 140, |y, x| {
                let hole = oval((y, x), (30.0, 40.0), (12.0, rx));
                let shown = oval((y, x), (30.0, 70.0), (28.0, 66.0));
                (if hole { [90, 30, 35] } else { SKIN }, shown)
            });
            let mut layers = layers([("mouth", [10.0, 10.0, 140.0, 60.0], mouth)]);
            super::mouth_split(&mut layers);
            assert_eq!(layers.has("mouth-cavity"), open, "{rx}");
        }
    }
}
