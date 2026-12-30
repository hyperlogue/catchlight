use glam::{DVec2, dvec2};

use crate::grid::{Grid, Mask, Rgb, Rgba8, Window};
use crate::layers::{Layers, Part};
use crate::ops::color::{delta_e, linear, linear_u8, luminance, srgb, srgb_to_lab, srgb_u8};
use crate::ops::label::touching;
use crate::ops::math::{
    linspace, lstsq, median, median_f32, median_rgb, percentile, quantile, smoothstep,
};
use crate::ops::morph::{cross, dilate};
use crate::ops::resample::{gaussian, resize_linear};
use crate::ops::sample::distance;
use crate::paint::nc_fill;

pub type Light = Grid<[f64; 3]>;

const SHADE_FLOOR: f64 = 0.03;
const SHADE_SCATTER: f64 = 4.0;
const SHADE_REACH: f64 = 0.15;
const SHADE_MIN: f64 = 0.002;
const SHADE_TOUCH: f64 = 0.02;
const CAST_FEATHER: f64 = 0.01;
const SKIN_BAND: f64 = 0.08;
const SKIN_SHARE: f64 = 0.3;
const CONTOUR_BAND: f64 = 0.03;

#[must_use]
pub fn light(image: &Rgba8) -> Light {
    image.map(|&[r, g, b, _]| [r, g, b].map(linear_u8))
}

pub fn repaint(image: &mut Rgba8, mask: &Mask, rgb: &Rgb) {
    for ((pixel, colour), &set) in image.data_mut().iter_mut().zip(rgb.data()).zip(mask.data()) {
        if set {
            for c in 0..3 {
                pixel[c] = colour[c].clamp(0.0, 255.0).round_ties_even() as u8;
            }
        }
    }
}

#[must_use]
pub fn one_colour(image: &Rgba8) -> bool {
    let mut colours = image.data().iter().filter(|p| p[3] > 0).map(|p| &p[..3]);
    let first = colours.next();
    colours.all(|colour| Some(colour) == first)
}

#[must_use]
pub fn eye_opening<'a>(layers: &'a Layers, side: &str) -> Option<&'a Part> {
    let part = |name| layers.get(&format!("{name}-{side}"));
    part("eye-aperture").or_else(|| part("eyewhite"))
}

const fn brightest([r, g, b]: &[f64; 3]) -> f64 {
    r.max(*g).max(*b)
}

fn skin_core(image: &Rgba8) -> Option<(Mask, Mask, Window)> {
    let inside = image.map(|p| p[3] > 250);
    let window = inside.bounds()?;
    let contour = (CONTOUR_BAND * window.w() as f64).max(2.0);
    let core = distance(&inside).map(|&d| d > contour);
    Some((inside, core, window))
}

#[must_use]
pub fn plain_skin(image: &Rgba8, covered: &Mask) -> Option<Mask> {
    let (_, core, _) = skin_core(image)?;
    let shown = core.and_not(covered);
    let luma = light(image).map(|&p| luminance(p));
    let (h, w) = (image.h() as f64, image.w() as f64);
    let sample: Vec<f64> = shown
        .cells()
        .filter(|&(y, x, &shown)| {
            let (y, x) = (y as f64, x as f64);
            shown && y > 0.55 * h && y < 0.85 * h && (x - w / 2.0).abs() < 0.14 * w
        })
        .map(|(y, x, _)| luma[(y, x)])
        .collect();
    if sample.len() < 20 {
        return None;
    }
    let tone = percentile(&sample, 75.0);
    let plain = shown.zip(&luma, |&shown, luma| {
        shown && (luma / tone - 1.0).abs() < SKIN_BAND
    });
    let enough = (SKIN_SHARE * shown.count() as f64).max(20.0);
    (plain.count() as f64 >= enough).then_some(plain)
}

#[must_use]
pub fn split_shadow(image: &Rgba8, covered: &Mask) -> Option<(Rgba8, Option<Rgba8>)> {
    let plain = plain_skin(image, covered)?;
    let (inside, core, window) = skin_core(image)?;
    let (span_h, span_w) = (window.h() as f64, window.w() as f64);
    let (h, w) = image.shape();
    let covered = covered.and(&inside);
    let shown = core.and_not(&covered);
    let light = light(image);
    let at = |y, x| (x as f64 / w as f64, y as f64 / h as f64);
    let mut field = skin_field(&light, &plain, at, true);
    let dark = light.zip(&field, |light, field| {
        1.0 - brightest(light) / brightest(field).max(1e-6)
    });
    let mut scatter = dark.select(&plain);
    let middle = median(&scatter);
    scatter.iter_mut().for_each(|v| *v = (*v - middle).abs());
    let tolerance = SHADE_FLOOR.max(SHADE_SCATTER * median(&scatter));

    let mut cast = Mask::new(h, w, false);
    if covered.any() {
        let gap = distance(&covered.not());
        let shaded = Mask::from_fn(h, w, |y, x| {
            shown[(y, x)] && gap[(y, x)] <= SHADE_REACH * span_h && dark[(y, x)] > tolerance / 3.0
        });
        let touch = (SHADE_TOUCH * span_w).round_ties_even().max(2.0) as usize;
        let touched = touching(&shaded, &dilate(&covered, &cross(), touch));
        let found = dilate(&touched, &cross(), 1).and(&shown);
        if found.count() as f64 >= SHADE_MIN * inside.count() as f64 {
            cast = found;
        }
    }
    let strength = gaussian(&cast.or(&covered).to_gray(), CAST_FEATHER * span_w);
    let strength = strength.map(|&v| f64::from((2.0 * v).clamp(0.0, 1.0)));
    let cast = shown.zip(&strength, |&shown, &v| shown && v > 0.0);
    let near = dilate(&cast, &cross(), 2);
    let lit = Mask::from_fn(h, w, |y, x| {
        plain[(y, x)] && !near[(y, x)] && dark[(y, x)] < tolerance / 3.0
    });
    if lit.any() {
        let rest = light.zip(&field, |a, b| std::array::from_fn(|c| a[c] - b[c]));
        field.zip_apply(&fill(&rest, &lit, 0.06 * span_w), |field, rest| {
            for c in 0..3 {
                field[c] = (field[c] + f64::from(rest[c])).clamp(0.0, 1.0);
            }
        });
    }
    let mut shade = Light::from_fn(h, w, |y, x| {
        let i = (y, x);
        if !cast[i] {
            return [1.0; 3];
        }
        std::array::from_fn(|c| {
            let ratio = (light[i][c] / field[i][c].max(1e-6)).clamp(0.0, 1.0);
            1.0 - strength[i] * (1.0 - ratio)
        })
    });
    let solid = Mask::from_fn(h, w, |y, x| {
        cast[(y, x)] && dark[(y, x)] > tolerance && strength[(y, x)] > 0.99
    });
    if solid.any() {
        extend(&mut shade, &covered, &solid, 0.03 * span_w);
    }
    extend(&mut shade, &inside.and_not(&core), &core, 0.01 * span_w);

    let mut skin = image.clone();
    for (y, x, _) in inside.cells().filter(|(_, _, inside)| **inside) {
        let i = (y, x);
        for c in 0..3 {
            let bare = light[i][c] / shade[i][c].max(1e-6);
            skin[i][c] = srgb_u8(match (covered[i], core[i]) {
                (true, true) => field[i][c],
                (true, false) => bare.min(field[i][c]),
                (false, _) => bare,
            });
        }
    }
    let shadow = solid.any().then(|| {
        shade.zip(&inside, |shade, &inside| {
            let [r, g, b] = shade.map(srgb_u8);
            let seen = inside && r.min(g).min(b) < 255;
            [r, g, b, if seen { 255 } else { 0 }]
        })
    });
    Some((skin, shadow))
}

fn extend(values: &mut Light, mask: &Mask, valid: &Mask, sigma: f64) {
    let filled = fill(values, valid, sigma).map(|v| v.map(f64::from));
    for (y, x, _) in mask.cells().filter(|(_, _, set)| **set) {
        values[(y, x)] = filled[(y, x)];
    }
}

fn fill(values: &Light, valid: &Mask, sigma: f64) -> Rgb {
    let k = (sigma / 3.0) as usize;
    if k <= 1 {
        return nc_fill(&values.map(|v| v.map(|v| v as f32)), valid, sigma.max(1.0));
    }
    let (h, w) = valid.shape();
    let mut sums = Grid::new(h.div_ceil(k), w.div_ceil(k), ([0.0_f64; 3], 0_u32));
    for (y, x, value) in values.cells() {
        if valid[(y, x)] {
            let (sum, count) = &mut sums[(y / k, x / k)];
            for c in 0..3 {
                sum[c] += value[c];
            }
            *count += 1;
        }
    }
    let mean = sums.map(|&(sum, count)| sum.map(|v| (v / f64::from(count.max(1))) as f32));
    let seen = sums.map(|&(_, count)| count > 0);
    resize_linear(&nc_fill(&mean, &seen, sigma / k as f64), (h, w))
}

#[must_use]
pub fn skin_field(
    light: &Light,
    plain: &Mask,
    at: impl Fn(usize, usize) -> (f64, f64),
    hold: bool,
) -> Light {
    let terms = |y, x| {
        let (x, y) = at(y, x);
        [1.0, x, y, x * x, x * y, y * y]
    };
    let apply = |model: &[[f64; 3]; 6], terms: &[f64; 6]| -> [f64; 3] {
        std::array::from_fn(|c| model.iter().zip(terms).map(|(row, t)| row[c] * t).sum())
    };
    let points = plain.points();
    let last = points.len().saturating_sub(1) as f64;
    let seeds: Vec<_> = linspace(0.0, last, points.len().min(4096))
        .into_iter()
        .map(|pick| points[pick as usize])
        .map(|(y, x)| (terms(y, x), light[(y, x)]))
        .collect();
    let mut kept = seeds.clone();
    let mut model = [[0.0; 3]; 6];
    for _ in 0..3 {
        let (a, b): (Vec<_>, Vec<_>) = kept.iter().copied().unzip();
        model = lstsq(&a, &b);
        let errors: Vec<f64> = seeds
            .iter()
            .map(|(terms, seed)| {
                let found = apply(&model, terms);
                let squares: f64 = (0..3).map(|c| (found[c] - seed[c]).powi(2)).sum();
                squares.sqrt()
            })
            .collect();
        let limit = quantile(&errors, 0.8).max(0.006);
        kept = seeds
            .iter()
            .zip(&errors)
            .filter(|(_, error)| **error <= limit)
            .map(|(seed, _)| *seed)
            .collect();
    }
    let field = light.like(|(y, x)| apply(&model, &terms(y, x)));
    if !hold {
        return field;
    }
    let bounds: [(f64, f64); 3] = std::array::from_fn(|c| {
        let seen: Vec<f64> = kept.iter().map(|(_, seed)| seed[c]).collect();
        (percentile(&seen, 2.0), percentile(&seen, 98.0))
    });
    field.map(|v| std::array::from_fn(|c| v[c].max(bounds[c].0).min(bounds[c].1)))
}

const CHEEK_DROP: f64 = 0.45;
const CHEEK_RADIUS: DVec2 = dvec2(0.75, 0.42);
const BLUSH_TINT: [f64; 3] = [1.0, 0.45, 0.5];
const BLUSH_PEAK: f64 = 0.7;
const BLUSH_DARK: f64 = 0.4;
const BLUSH_ROSY: f64 = 0.6;
const BLUSH_FILL: f64 = 0.1;
const BLUSH_ZONE: (f64, f64) = (1.6, 2.4);
const BLUSH_RIM: (f64, f64) = (0.01, 0.03);
const BLUSH_FRINGE: (f64, f64) = (0.02, 0.07);

#[derive(Debug, Clone, Copy)]
pub struct Cheek {
    centre: DVec2,
    radius: DVec2,
}

#[must_use]
pub fn cheek([x0, _, x1, y1]: [f64; 4], outward: f64) -> Cheek {
    let w = x1 - x0;
    Cheek {
        centre: dvec2(
            f64::midpoint(x0, x1) + outward * 0.05 * w,
            y1 + CHEEK_DROP * w,
        ),
        radius: CHEEK_RADIUS * w,
    }
}

impl Cheek {
    /// How far `at` is from its middle, by its radius.
    #[must_use]
    pub fn away(&self, at: DVec2) -> f64 {
        ((at - self.centre) / self.radius).length()
    }
}

/// A blush in the tone of the skin for each of the `zones` of a face, which give
/// how [far away](Cheek::away) each texel is from one cheek.
#[must_use]
pub fn painted_blush(image: &Rgba8, zones: Vec<Grid<f64>>) -> Option<Vec<Rgba8>> {
    let face = Face::read(image, zones)?;
    let zones = face.zones.iter();
    Some(
        zones
            .map(|zone| synthesize(&face.core, zone, face.skin))
            .collect(),
    )
}

#[derive(Debug, Clone)]
pub struct Blush {
    pub overlay: Rgba8,
    pub deep: Option<Rgba8>,
}

/// A face and the light its skin gives back, by which blush is told from it.
struct Face {
    /// Inside of its outline, how deep, and where that no longer matters.
    inside: Mask,
    depth: Grid<f64>,
    core: Mask,
    light: Light,
    luma: Grid<f64>,
    /// The bare skin around the cheeks.
    skin: [f64; 3],
    skin_luma: f64,
    /// 0 for ink, 1 for skin.
    lit: Grid<f64>,
    /// How much less green each place is than the skin, and how much darker.
    excess: Grid<f64>,
    drop: Grid<f64>,
    /// How far each place is from the middle of each cheek, by its radius.
    zones: Vec<Grid<f64>>,
    sigma: f64,
}

impl Face {
    /// `zones` tell how far each place is from the middle of each cheek, by its
    /// radius.
    fn read(image: &Rgba8, zones: Vec<Grid<f64>>) -> Option<Self> {
        let (h, w) = image.shape();
        let width = w as f64;
        let inside = image.map(|p| p[3] > 250);
        let depth = distance(&inside);
        let rim = (0.012 * width).max(2.0);
        let core = depth.map(|&d| d > rim);
        let light = light(image);
        let luma = light.map(|&p| luminance(p));
        let green = light.map(|&[r, g, _]| g / r.max(1e-4));
        let mut ring = Mask::from_fn(h, w, |y, x| {
            let around = |zone: &Grid<f64>| zone[(y, x)] > 1.3 && zone[(y, x)] < 2.2;
            core[(y, x)] && zones.iter().any(around)
        });
        if ring.count() < 50 {
            ring.clone_from(&core);
        }
        let seen = light.select(&ring);
        if seen.len() < 50 {
            return None;
        }
        let skin_green = median(&green.select(&ring));
        let skin_luma = median(&luma.select(&ring));
        let lit = luma.zip(&inside, |luma, &inside| {
            if inside {
                ((luma / skin_luma - BLUSH_DARK) / 0.15).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        let sigma = (0.006 * width).max(1.0);
        let mass = gaussian(&lit.map(|&lit| lit > 0.5).to_gray(), sigma);
        let smooth = |value: &dyn Fn((usize, usize)) -> f64| {
            let held = lit.like(|at| if lit[at] > 0.5 { value(at) as f32 } else { 0.0 });
            gaussian(&held, sigma).zip(&mass, |v, mass| f64::from(v / mass.max(1e-3)))
        };
        Some(Self {
            excess: smooth(&|at| skin_green - green[at]),
            drop: smooth(&|at| 1.0 - luma[at] / skin_luma),
            skin: [0, 1, 2].map(|c| median(&seen.iter().map(|p| p[c]).collect::<Vec<_>>())),
            skin_luma,
            inside,
            depth,
            core,
            light,
            luma,
            lit,
            zones,
            sigma,
        })
    }

    /// The core of the face within a cheek.
    fn within(&self, zone: &Grid<f64>) -> Mask {
        self.core.zip(zone, |&core, &z| core && z < 1.0)
    }

    /// How strongly a cheek blushes, if it does.
    fn peak(&self, zone: &Grid<f64>) -> Option<f64> {
        let inner = self.within(zone);
        if inner.count() < 20 {
            return None;
        }
        let peak = percentile(&self.excess.select(&inner), 90.0);
        let light = median(&self.luma.select(&inner)) > 0.7 * self.skin_luma;
        (peak > 0.03 && light).then_some(peak)
    }

    /// How far a blush may be lifted, less near the outline and what is
    /// `covered`.
    fn reach(&self, covered: &Mask) -> Grid<f64> {
        let width = self.inside.w() as f64;
        let away = |d: f64, (near, far): (f64, f64)| {
            smoothstep((d - near * width) / ((far - near) * width))
        };
        let mut reach = self.depth.map(|&d| away(d, BLUSH_RIM));
        if covered.any() {
            reach.zip_apply(&distance(&covered.not()), |reach, &d| {
                *reach *= away(d, BLUSH_FRINGE);
            });
        }
        reach
    }

    /// `base` without the blush of a cheek, and that blush.
    fn lifted(
        &self,
        zone: &Grid<f64>,
        peak: f64,
        reach: &Grid<f64>,
        base: &Rgba8,
    ) -> Option<(Rgba8, Rgba8)> {
        let (h, w) = self.inside.shape();
        let support = Mask::from_fn(h, w, |y, x| {
            let z = zone[(y, x)];
            let nearest = self.zones.iter().all(|other| z <= other[(y, x)]);
            self.inside[(y, x)] && z < BLUSH_ZONE.1 && nearest
        });
        let plain = support.zip(&self.excess, |&support, &v| support && v < 0.25 * peak);
        if plain.count() < 20 {
            return None;
        }
        let weight = Grid::from_fn(h, w, |y, x| {
            let i = (y, x);
            if !support[i] {
                return 0.0;
            }
            let fall = smoothstep((BLUSH_ZONE.1 - zone[i]) / (BLUSH_ZONE.1 - BLUSH_ZONE.0));
            let rosy = self.excess[i] / self.drop[i].max(0.01);
            let rosy = ((rosy - BLUSH_ROSY) / 0.3).clamp(0.0, 1.0);
            let strong = (self.excess[i] / (0.5 * peak)).clamp(0.0, 1.0);
            smoothstep(strong * fall * reach[i] * self.lit[i] * rosy)
        });
        let inner = self.within(zone);
        let strong = inner.zip(&weight, |&inner, &v| inner && v > 0.5);
        if (strong.count() as f64) < BLUSH_FILL * inner.count() as f64 {
            return None;
        }
        let at = |y, x| ((x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64);
        let bare = skin_field(&self.light, &plain, at, false);
        let bare = bare.map(|v| v.map(|v| v.clamp(0.0, 1.0)));
        let dim = self
            .luma
            .zip(&bare, |luma, &bare| luma / luminance(bare).max(1e-6));
        let full = zone.zip(&weight, |&z, &v| z < 1.0 && v > 0.9);
        let own = if full.any() {
            percentile(&dim.select(&full), 5.0)
        } else {
            1.0
        };
        let shade = gaussian(&dim.map(|v| (v / own).clamp(0.0, 1.0) as f32), self.sigma);
        let background = bare.zip(&shade, |bare, &shade| {
            bare.map(|v| srgb(v * f64::from(shade)))
        });
        Some(lift(base, &background, &weight))
    }
}

#[must_use]
pub fn split_blush(image: &Rgba8, cheeks: &[Cheek], covered: &Mask) -> Option<(Rgba8, Vec<Blush>)> {
    let (h, w) = image.shape();
    let zone = |cheek: &Cheek| {
        Grid::from_fn(h, w, |y, x| {
            cheek.away(dvec2(x as f64 + 0.5, y as f64 + 0.5))
        })
    };
    let face = Face::read(image, cheeks.iter().map(zone).collect())?;
    let mut peaks: Vec<_> = face.zones.iter().map(|zone| face.peak(zone)).collect();
    if peaks.iter().any(Option::is_some) && plain_skin(image, covered).is_none() {
        peaks.fill(None);
    }
    let reach = face.reach(covered);
    let mut base = image.clone();
    let mut blushes = Vec::new();
    for (zone, peak) in face.zones.iter().zip(peaks) {
        let drawn = synthesize(&face.core, zone, face.skin);
        let lifted = peak.and_then(|peak| face.lifted(zone, peak, &reach, &base));
        let (overlay, deep) = if let Some((bare, overlay)) = lifted {
            base = bare;
            (overlay, Some(drawn))
        } else {
            (drawn, None)
        };
        blushes.push(Blush { overlay, deep });
    }
    Some((base, blushes))
}

fn lift(image: &Rgba8, background: &Light, weight: &Grid<f64>) -> (Rgba8, Rgba8) {
    let mut base = image.clone();
    let mut overlay = image.clone();
    for (i, over) in overlay.data_mut().iter_mut().enumerate() {
        let (under, weight) = (&mut base.data_mut()[i], weight.data()[i]);
        let (mut darken, mut brighten) = (0.0_f64, 0.0_f64);
        let mixes: [(f64, f64); 3] = std::array::from_fn(|c| {
            let source = f64::from(over[c]) / 255.0;
            let mixed = source + weight * (background.data()[i][c] - source);
            under[c] = (mixed.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
            let back = linear_u8(under[c]);
            let delta = linear_u8(over[c]) - back;
            darken = darken.max(-delta / back.max(1e-8));
            brighten = brighten.max(delta / (1.0 - back).max(1e-8));
            (back, delta)
        });
        let alpha = darken.max(brighten.min(weight)).clamp(0.0, 1.0);
        let alpha = (alpha * 255.0).ceil();
        let [r, g, b] =
            mixes.map(|(back, delta)| srgb_u8(back + delta / (alpha / 255.0).max(1e-8)));
        *over = [r, g, b, alpha as u8];
    }
    (base, overlay)
}

fn synthesize(core: &Mask, zone: &Grid<f64>, skin: [f64; 3]) -> Rgba8 {
    let peak = brightest(&skin);
    let [r, g, b] = [0, 1, 2].map(|c| srgb_u8(skin[c] * BLUSH_TINT[c] / peak));
    core.zip(zone, |&core, z| {
        let alpha = if core {
            BLUSH_PEAK * (-0.9 * z * z).exp()
        } else {
            0.0
        };
        [r, g, b, (alpha * 255.0).round_ties_even() as u8]
    })
}

const TONE_OUTLIER: f64 = 2.5;
const TONE_MIN: usize = 200;
const TONE_BOUNDS: (f32, f32) = (0.6, 1.6);
const TONE_SHADE: f32 = 6.0;
const TONE_AGREE: f32 = 0.06;

struct Tone {
    at: [f64; 2],
    paint: [f32; 3],
    drawing: [f32; 3],
    lightness: f32,
    offset: [f32; 3],
}

fn fit_gain(tones: &[&Tone]) -> Option<[f32; 3]> {
    let offsets: Vec<[f32; 3]> = tones.iter().map(|tone| tone.offset).collect();
    let middle = median_rgb(&offsets);
    let off: Vec<f32> = offsets.iter().map(|&v| delta_e(v, middle)).collect();
    let limit = (TONE_OUTLIER * f64::from(median_f32(&off))).max(1.0) as f32;
    let (mut paint, mut drawing, mut count) = ([0.0_f32; 3], [0.0_f32; 3], 0);
    for (tone, _) in tones.iter().zip(&off).filter(|(_, off)| **off <= limit) {
        for c in 0..3 {
            paint[c] += linear(tone.paint[c] / 255.0);
            drawing[c] += linear(tone.drawing[c] / 255.0);
        }
        count += 1;
    }
    (count >= TONE_MIN).then(|| std::array::from_fn(|c| drawing[c] / paint[c].max(1e-6)))
}

#[must_use]
pub fn skin_gain(paint: &Rgba8, drawing: &Rgb, bare: &Mask) -> Option<[f32; 3]> {
    let tones: Vec<Tone> = bare
        .points()
        .into_iter()
        .map(|(y, x)| {
            let [r, g, b, _] = paint[(y, x)].map(f32::from);
            let (paint, drawing) = ([r, g, b], drawing[(y, x)]);
            let (from, to) = (srgb_to_lab(paint), srgb_to_lab(drawing));
            Tone {
                at: [x as f64, y as f64],
                paint,
                drawing,
                lightness: to[0],
                offset: std::array::from_fn(|c| to[c] - from[c]),
            }
        })
        .collect();
    if tones.len() < TONE_MIN {
        return None;
    }
    let lightness: Vec<f32> = tones.iter().map(|tone| tone.lightness).collect();
    let floor = median_f32(&lightness) - TONE_SHADE;
    let lit: Vec<&Tone> = tones.iter().filter(|t| t.lightness >= floor).collect();
    let gain = fit_gain(&lit)?;
    let (low, high) = TONE_BOUNDS;
    if !gain.iter().all(|gain| (low..=high).contains(gain)) {
        return None;
    }
    for axis in 0..2 {
        let middle = median(&tones.iter().map(|tone| tone.at[axis]).collect::<Vec<_>>());
        for before in [true, false] {
            let on_side = |tone: &&Tone| (tone.at[axis] < middle) == before;
            let half: Vec<&Tone> = lit.iter().copied().filter(on_side).collect();
            let part = fit_gain(&half)?;
            if (0..3).any(|c| (part[c] - gain[c]).abs() > TONE_AGREE) {
                return None;
            }
        }
    }
    Some(gain)
}

pub fn apply_gain(image: &mut Rgba8, gain: [f32; 3]) {
    let tables: [Vec<u8>; 3] = gain.map(|gain| {
        (0..=255)
            .map(|v| srgb_u8(linear_u8(v) * f64::from(gain)))
            .collect()
    });
    for pixel in image.data_mut() {
        for c in 0..3 {
            pixel[c] = tables[c][usize::from(pixel[c])];
        }
    }
}

pub const UNDERPAINT_WINDOW: f64 = 0.012;
pub const UNDERPAINT_COVER: f32 = 0.9;
pub const REBUILD_EDGE: f64 = 3.2;
pub const REBUILD_FEATHER: f64 = 2.0;

#[must_use]
pub fn fringe_cover(layers: &Layers, face: &Part) -> Mask {
    layers.get("front hair").map_or_else(
        || Mask::new(face.image.h(), face.image.w(), false),
        |hair| face.sample_alpha(hair).map(|&a| a > UNDERPAINT_COVER),
    )
}
