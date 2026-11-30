use crate::grid::{Grid, Mask, Rgba8};
use crate::layers::{Blend, Layers, Part};
use crate::ops::color::{delta_e, luma, srgb_to_lab};
use crate::ops::filter::Edge;
use crate::ops::label::runs;
use crate::ops::math::{median, smoothstep};
use crate::ops::sample::{at_rgb, inset, nearest};

struct Join {
    chest: Rgba8,
    backing: Grid<[f64; 4]>,
    boundary: Vec<usize>,
    supported: Vec<usize>,
    radius: usize,
    crop_margin: usize,
    neck_width: f64,
    column_width: f64,
}

const fn rgb<T: Copy>([r, g, b, _]: [T; 4]) -> [T; 3] {
    [r, g, b]
}

impl Join {
    fn painted(&self, y: usize, x: usize) -> [f32; 3] {
        rgb(self.chest[(y, x)]).map(f32::from)
    }

    fn under(&self, y: usize, x: usize) -> [f32; 3] {
        rgb(self.backing[(y, x)]).map(|v| v as f32)
    }

    fn safe(&self, y: usize, x: usize) -> bool {
        self.backing[(y, x)][3] > 250.0
    }

    fn solid(&self, x: usize) -> bool {
        (0..self.chest.h()).any(|y| self.chest[(y, x)][3] > 128)
    }

    fn feather(&self, source: &Grid<[u8; 3]>, part: &Part, blended: &[bool]) -> Option<Rgba8> {
        let (h, w) = self.chest.shape();
        let radius = self.radius;
        let below: Vec<usize> = self
            .boundary
            .iter()
            .map(|&edge| (edge + (radius / 3).max(2)).min(h - 1))
            .collect();
        let mut overlap: Vec<bool> = (0..w)
            .map(|x| {
                let edge = self.boundary[x];
                self.solid(x)
                    && edge <= self.crop_margin * 2
                    && self.supported[x] as f64 >= radius as f64 * 0.8
                    && self.safe(edge, x)
                    && self.chest[(below[x], x)][3] > 250
            })
            .collect();
        let width = |count: usize| count as f64 * self.column_width;
        let set = |flags: &[bool]| flags.iter().filter(|&&flag| flag).count();
        if width(set(&overlap)) < 0.5 * self.neck_width {
            return None;
        }
        let step = (radius / 4).max(2);
        let row_height = part.place[3] / part.image.h() as f64;
        let reference = Grid::from_fn(h + step, w, |row, x| {
            let y = part.place[1] + (row as f64 - step as f64 + 0.5) * row_height;
            at_rgb(source, y - 0.5, part.texel_x(x) - 0.5, Edge::Nearest).map(|v| v as f32)
        });
        let drawn = |y: usize, x: usize| reference[(y + step, x)];
        let light = reference.map(|&pixel| luma(pixel));
        let mut dark_cut = vec![false; w];
        for x in 0..w {
            let edge = self.boundary[x];
            let drawn_edge = srgb_to_lab(drawn(edge, x));
            dark_cut[x] = drawn_edge[0] - srgb_to_lab(self.painted(edge, x))[0] > 7.0;
            if !overlap[x] {
                continue;
            }
            let drawn_below = srgb_to_lab(drawn(below[x], x));
            let paint = srgb_to_lab(self.painted(below[x], x));
            let [_, ua, ub] = srgb_to_lab(self.under(edge, x));
            let [_, pa, pb] = paint;
            let gain = ((pa * ua + pb * ub) / (ua * ua + ub * ub).max(1.0)).clamp(0.4, 3.0);
            let stroke = (edge..(edge + radius).min(h)).any(|y| {
                let beneath = light[((y + step).min(h - 1) + step, x)];
                let here = light[(y + step, x)];
                light[(y, x)].min(beneath) - here > 14.0 && luma(self.painted(y, x)) <= here + 10.0
            });
            overlap[x] = delta_e(paint, drawn_below) < 24.0
                && (pa - gain * ua).hypot(pb - gain * ub) < 16.0
                && delta_e(drawn_edge, drawn_below) < 34.0
                && !stroke;
        }
        let mut repair = vec![false; w];
        for strip in runs(&overlap) {
            let cut = set(&dark_cut[strip.clone()]);
            let fresh = strip.clone().filter(|&x| dark_cut[x] && !blended[x]);
            if width(fresh.count()) >= 0.20 * self.neck_width
                && width(strip.len()) >= 0.50 * self.neck_width
                && cut as f64 / strip.len() as f64 >= 0.55
            {
                repair[strip].fill(true);
            }
        }
        let mut out = part.image.clone();
        let mut changed = false;
        let (start, reach) = ((radius / 5).max(1), (radius as f64 * 0.8).max(1.0));
        for x in (0..w).filter(|&x| repair[x]) {
            for y in (0..h).filter(|&y| self.safe(y, x)) {
                let depth = y as f64 - self.boundary[x] as f64;
                let fade = smoothstep((depth - start as f64) / reach);
                let ceiling = (255.0 * fade).round_ties_even() as u8;
                let alpha = &mut out[(y, x)][3];
                changed |= ceiling < *alpha;
                *alpha = ceiling.min(*alpha);
            }
        }
        changed.then_some(out)
    }

    fn joinable(&self, neck: &Part, part: &Part, neck_height: f64) -> Vec<bool> {
        let (h, w) = self.chest.shape();
        let [nx, ny, nw, nh] = neck.place;
        let (rows, columns) = (neck.image.h() as f64, neck.image.w() as f64);
        let band = (0.03 * neck_height).round_ties_even().max(3.0) as usize;
        let mut dark_edge = vec![false; w];
        let mut valid = vec![false; w];
        for x in 0..w {
            let edge = self.boundary[x];
            let inside = (edge + self.radius).min(h - 1);
            let inner = luma(self.painted(inside, x));
            let backed = luma(self.under(edge, x)).min(inner);
            dark_edge[x] = backed - luma(self.painted(edge, x)) > 5.0;
            let sx = (part.texel_x(x) - nx) / nw * columns - 0.5;
            let sy = (part.texel_y(edge) - ny) / nh * rows - 0.5;
            if !self.solid(x)
                || edge > self.crop_margin
                || edge + self.radius >= h
                || self.supported[x] == 0
                || self.chest[(inside, x)][3] <= 250
                || !(0.0..=columns - 1.0).contains(&sx)
                || !(0.0..=rows - 1.0).contains(&sy)
            {
                continue;
            }
            let skin = srgb_to_lab(self.painted(inside, x));
            let donor = srgb_to_lab(self.under(inside, x));
            valid[x] = (skin[1] - donor[1]).hypot(skin[2] - donor[2]) < 9.0
                && (skin[0] - donor[0]).abs() < 22.0
                && !(edge + band..(edge + self.radius).min(h))
                    .any(|y| luma(self.painted(y, x)) < luma(self.under(y, x)).min(inner) - 12.0);
        }
        for strip in runs(&valid) {
            let support: Vec<f64> = self.supported[strip.clone()]
                .iter()
                .map(|&count| count as f64)
                .collect();
            let dark = strip.clone().filter(|&x| dark_edge[x]).count();
            if strip.len() as f64 * self.column_width < 0.25 * self.neck_width
                || median(&support) < 0.5 * self.radius as f64
                || (dark as f64 / strip.len() as f64) < 0.6
            {
                valid[strip].fill(false);
            }
        }
        valid
    }

    fn blend(&self, out: &mut Rgba8, valid: &[bool]) {
        let h = self.chest.h();
        for x in (0..valid.len()).filter(|&x| valid[x]) {
            let edge = self.boundary[x];
            let missing = (edge..(edge + self.radius + 1).min(h)).find(|&y| !self.safe(y, x));
            let reach = missing.map_or(self.radius, |y| (y - edge).max(2) - 1) as f64;
            let clean = self.painted((edge + 3).min(h - 1), x);
            for y in 0..(edge + self.radius).min(h) {
                let blended = self.safe(edge, x) && self.safe(y, x);
                let mix = if blended {
                    1.0 - smoothstep((y as f64 - edge as f64) / reach)
                } else {
                    0.0
                };
                if mix <= 0.0 && y >= edge + 3 {
                    continue;
                }
                let paint = if y < edge + 3 {
                    clean
                } else {
                    self.painted(y, x)
                };
                for c in 0..3 {
                    let value = self.backing[(y, x)][c] * mix + f64::from(paint[c]) * (1.0 - mix);
                    out[(y, x)][c] = value.clamp(0.0, 255.0).round_ties_even() as u8;
                }
            }
        }
    }
}

fn with_trusted_colour(neck: &Rgba8) -> Option<Grid<[f64; 4]>> {
    let limit = (0.025 * neck.w() as f64).max(2.0);
    let untrusted: Mask = inset(&neck.map(|pixel| pixel[3] > 250)).map(|&depth| depth <= limit);
    if untrusted.count() == untrusted.data().len() {
        return None;
    }
    let (_, from) = nearest(&untrusted);
    Some(neck.zip(&from, |pixel, &from| {
        let [r, g, b] = rgb(neck[from]);
        [r, g, b, pixel[3]].map(f64::from)
    }))
}

pub fn neck_join_clean(layers: &mut Layers) {
    let (Some(neck_index), Some(chest_index)) =
        (layers.position("neck"), layers.position("topwear"))
    else {
        return;
    };
    let (neck, part) = (&layers.parts[neck_index], &layers.parts[chest_index]);
    let plain =
        |part: &Part| part.masks.is_empty() && part.blend == Blend::Normal && part.opacity == 1.0;
    if neck_index >= chest_index || !plain(neck) || !plain(part) {
        return;
    }
    let [nx, ny, nw, nh] = neck.place;
    let (full_h, w) = part.image.shape();
    let neck_height = nh * full_h as f64 / part.place[3];
    let radius = (0.12 * neck_height).round_ties_even().max(4.0) as usize;
    let crop_margin = (0.04 * neck_height).round_ties_even().max(2.0) as usize;
    let h = (crop_margin + radius + 4).min(full_h);
    let chest = part.image.crop_rows(0..h);
    let Some(donor) = with_trusted_colour(&neck.image) else {
        return;
    };
    let (rows, columns) = (donor.h() as f64, donor.w() as f64);
    let backing = Grid::from_fn(h, w, |y, x| {
        let sy = (part.texel_y(y) - ny) / nh * rows - 0.5;
        let sx = (part.texel_x(x) - nx) / nw * columns - 0.5;
        at_rgb(&donor, sy, sx, Edge::Constant)
    });
    let boundary: Vec<usize> = (0..w)
        .map(|x| (0..h).find(|&y| chest[(y, x)][3] > 128).unwrap_or(0))
        .collect();
    let supported = (0..w)
        .map(|x| {
            (boundary[x]..=(boundary[x] + radius).min(h - 1))
                .filter(|&y| backing[(y, x)][3] > 250.0)
                .count()
        })
        .collect();
    let join = Join {
        chest,
        backing,
        boundary,
        supported,
        radius,
        crop_margin,
        neck_width: nw,
        column_width: part.place[2] / w as f64,
    };
    let valid = join.joinable(neck, part, neck_height);
    let feathered = layers
        .source
        .as_ref()
        .and_then(|source| join.feather(source, part, &valid));
    let image = &mut layers.parts[chest_index].image;
    if let Some(feathered) = feathered {
        *image = feathered;
    } else if valid.contains(&true) {
        join.blend(image, &valid);
    }
}
