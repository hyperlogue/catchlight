use std::collections::BTreeMap;

use crate::garmentshadow;
use crate::grid::{Gray, Grid, Mask, Rgb, Rgb8};
use crate::layers::{Blend, Layers, Part, Place};
use crate::ops::filter::{Edge, gaussian_1d, maximum, median_1d};
use crate::ops::label::label;
use crate::ops::math::{interp, interp_or, median, median_f32, median_rgb, quantile, quantile_f32};
use crate::ops::morph::{cross, dilate};
use crate::ops::pil;
use crate::ops::resample::gaussian;
use crate::ops::sample::distance_1d;
use crate::tags;

fn register<P: pil::Pixel>(
    image: &Grid<P>,
    [x, y, w, h]: Place,
    [tx, ty, tw, th]: Place,
    size: (usize, usize),
) -> Grid<P> {
    let (sx, sy) = (image.w() as f64 / w, image.h() as f64 / h);
    let window = [
        (tx - x) * sx,
        (ty - y) * sy,
        (tx + tw - x) * sx,
        (ty + th - y) * sy,
    ];
    pil::extent(image, window, size)
}

fn level([r, g, b]: [f32; 3]) -> f32 {
    r * 0.2126 + g * 0.7152 + b * 0.0722
}

fn level_f64([r, g, b]: [f64; 3]) -> f64 {
    r * 0.2126 + g * 0.7152 + b * 0.0722
}

fn log_ratio(light: [f32; 3], dark: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| ((light[c] + 12.0) / (dark[c] + 12.0)).ln())
}

const fn rounded(value: f64) -> usize {
    value.round_ties_even() as usize
}

fn highest(values: impl IntoIterator<Item = f32>) -> f32 {
    values.into_iter().fold(f32::NEG_INFINITY, f32::max)
}

fn lowest(values: impl IntoIterator<Item = f32>) -> f32 {
    values.into_iter().fold(f32::INFINITY, f32::min)
}

struct Step {
    y: usize,
    x: usize,
    end: usize,
    delta: [f32; 3],
    light: [f32; 3],
    depth: f32,
}

impl Step {
    fn read(samples: &[[f32; 3]], (y, x): (usize, usize), radius: f64) -> Option<Self> {
        let inner = (radius * 0.55).max(2.0) as usize;
        let outer = (radius * 2.8).ceil() as usize - 1;
        let dark = median_rgb(&samples[..inner.min(samples.len())]);
        let light = median_rgb(&samples[outer..]);
        let delta = log_ratio(light, dark);
        let depth = level(delta);
        let profile: Vec<f32> = samples
            .iter()
            .map(|&sample| level(log_ratio(light, sample)))
            .collect();
        let flat: Vec<f32> = profile[outer..].iter().map(|v| v.abs()).collect();
        let end = profile
            .iter()
            .position(|&v| v < 0.25 * depth)
            .unwrap_or_default();
        let found = (0.075..=0.48).contains(&depth)
            && lowest(delta) >= -0.005
            && highest(delta) - lowest(delta) <= 0.32
            && quantile_f32(&flat, 0.8) < (0.3 * depth).min(0.045)
            && lowest(profile[..inner.min(samples.len())].iter().copied()) >= 0.55 * depth
            && level(dark) >= 35.0
            && end as f64 >= (0.35 * radius).max(2.0)
            && end as f64 <= 2.6 * radius
            && !profile.iter().skip(end + 2).any(|&v| v > 0.6 * depth);
        found.then_some(Self {
            y,
            x,
            end,
            delta,
            light,
            depth,
        })
    }
}

fn steps(rgb: &Rgb8, blocker: &Gray, visible: &Gray, radius: f64) -> Vec<Step> {
    let (h, w) = rgb.shape();
    let reach = (4.0 * radius).ceil() as usize;
    let mut found = Vec::new();
    for y in 0..h.saturating_sub(reach) {
        for x in 0..w {
            let open = blocker[(y, x)] >= 0.5
                && (y + 1..=y + reach)
                    .all(|row| blocker[(row, x)] < 0.5 && visible[(row, x)] > 0.85);
            if open {
                let samples: Vec<[f32; 3]> = (y + 1..=y + reach)
                    .map(|row| rgb[(row, x)].map(f32::from))
                    .collect();
                found.extend(Step::read(&samples, (y, x), radius));
            }
        }
    }
    found
}

fn steady(members: &[&Step], width: usize, radius: f64) -> bool {
    let ends: Vec<f64> = members.iter().map(|step| step.end as f64).collect();
    let depths: Vec<f32> = members.iter().map(|step| step.depth).collect();
    let middle = median_f32(&depths);
    let spread: Vec<f32> = depths.iter().map(|depth| (depth - middle).abs()).collect();
    members.len() as f64 >= (0.45 * width as f64).max(6.0)
        && quantile(&ends, 0.85) - quantile(&ends, 0.15) <= (1.4 * radius).max(2.0)
        && median_f32(&spread) < 0.065
}

fn cast_edges(steps: Vec<Step>, (h, w): (usize, usize), radius: f64) -> Vec<Step> {
    let mut bands = Mask::new(h, w, false);
    for step in &steps {
        for y in step.y + 1..=step.y + step.end {
            bands[(y, step.x)] = true;
        }
    }
    let linked = dilate(&bands, &cross(), rounded(0.2 * radius).max(1));
    let labels = label(&linked, true);
    let group = |step: &Step| labels.map[(step.y + 1, step.x)] as usize;
    let mut members: Vec<Vec<&Step>> = vec![Vec::new(); labels.count];
    for step in &steps {
        members[group(step) - 1].push(step);
    }
    let kept: Vec<bool> = labels
        .windows()
        .iter()
        .zip(&members)
        .map(|(window, members)| {
            window.w() as f64 >= (1.6 * radius).max(6.0) && steady(members, window.w(), radius)
        })
        .collect();
    let kept: Vec<bool> = steps.iter().map(|step| kept[group(step) - 1]).collect();
    let steps = steps.into_iter().zip(kept);
    steps
        .filter(|(_, kept)| *kept)
        .map(|(step, _)| step)
        .collect()
}

fn gain(rgb: &Rgb8, blocker: &Gray, visible: &Gray, receiver: &Gray, throw: f64) -> Option<Rgb> {
    let radius = throw.max(2.0);
    let (h, w) = rgb.shape();
    let steps = cast_edges(steps(rgb, blocker, visible, radius), (h, w), radius);
    if steps.is_empty() {
        return None;
    }
    let mut seam = Mask::new(h, w, false);
    for step in &steps {
        seam[(step.y + step.end, step.x)] = true;
    }
    let size = (rounded(3.0 * radius), rounded(4.0 * radius));
    let islands = label(&maximum(&seam, size), false).map;
    let mut groups: BTreeMap<u32, BTreeMap<usize, Step>> = BTreeMap::new();
    for step in steps {
        let island = islands[(step.y + step.end, step.x)];
        let columns = groups.entry(island).or_default();
        columns.entry(step.x).or_insert(step);
    }
    let solid = blocker.map(|&alpha| alpha >= 0.5);
    let mut out = Rgb::new(h, w, [0.0; 3]);
    for columns in groups.into_values().filter(|columns| columns.len() >= 6) {
        let band = Band {
            rgb,
            receiver,
            blocker: &solid,
            steps: columns.into_values().collect(),
            radius,
        };
        band.lift(&mut out);
    }
    Some(out)
}

struct Band<'a> {
    rgb: &'a Rgb8,
    receiver: &'a Gray,
    blocker: &'a Mask,
    steps: Vec<Step>,
    radius: f64,
}

impl Band<'_> {
    fn across(&self, value: impl Fn(&Step) -> f64) -> Vec<f64> {
        let xs: Vec<f64> = self.steps.iter().map(|step| step.x as f64).collect();
        let values: Vec<f64> = self.steps.iter().map(value).collect();
        (0..self.rgb.w())
            .map(|x| interp(x as f64, &xs, &values))
            .collect()
    }

    fn edge(&self) -> Vec<f64> {
        let (h, w) = self.rgb.shape();
        let radius = self.radius;
        let mut curve = self.across(|step| (step.y + step.end) as f64);
        let reach = rounded(0.35 * radius).max(1);
        let strengths: Vec<f32> = self.steps.iter().map(|step| level(step.delta)).collect();
        let least = 0.5 * f64::from(median_f32(&strengths));
        let mut best = vec![(0, f64::NEG_INFINITY); w];
        for y in 0..h {
            let above = self.rgb.row(y.saturating_sub(reach));
            let below = self.rgb.row((y + reach).min(h - 1));
            for (x, best) in best.iter_mut().enumerate() {
                let away = (y as f64 - curve[x]).abs();
                let score = if away < 2.8 * radius && self.receiver[(y, x)] > 0.5 {
                    let contrast =
                        level(log_ratio(below[x].map(f32::from), above[x].map(f32::from)));
                    f64::from(contrast) * (-0.5 * (away / radius).powi(2)).exp()
                } else {
                    -1.0
                };
                if score > best.1 {
                    *best = (y, score);
                }
            }
        }
        for (edge, (y, score)) in curve.iter_mut().zip(best) {
            if score > least {
                *edge = y as f64;
            }
        }
        let size = (rounded(0.45 * radius) | 1).max(3);
        let mut curve = median_1d(&curve, size, Edge::Reflect);
        for step in &self.steps {
            curve[step.x] = (step.y + step.end) as f64;
        }
        curve
    }

    fn profile(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        let last = self.rgb.h() as i64 - 1;
        let before = rounded(2.5 * self.radius) as i64;
        let after = rounded(1.5 * self.radius) as i64;
        let (known, values): (Vec<f64>, Vec<f64>) = (-before..=after)
            .filter_map(|offset| {
                let shares: Vec<f64> = self
                    .steps
                    .iter()
                    .filter_map(|step| {
                        let y = ((step.y + step.end) as i64 + offset).clamp(0, last) as usize;
                        let seen = self.rgb[(y, step.x)];
                        let dark = std::array::from_fn(|c| {
                            let light = f64::from(step.light[c]) + 12.0;
                            (light / (f64::from(seen[c]) + 12.0)).ln()
                        });
                        let share = level_f64(dark) / f64::from(level(step.delta));
                        (self.receiver[(y, step.x)] >= 0.7).then(|| share.clamp(0.0, 1.0))
                    })
                    .collect();
                (!shares.is_empty()).then(|| (offset as f64, median(&shares)))
            })
            .unzip();
        if known.is_empty() {
            return None;
        }
        let offsets: Vec<f64> = (-before..=after).map(|offset| offset as f64).collect();
        let profile = offsets
            .iter()
            .map(|&offset| match interp(offset, &known, &values) {
                v if v < 0.07 => 0.0,
                v if v > 0.93 => 1.0,
                v => v,
            })
            .collect();
        Some((offsets, profile))
    }

    fn lift(&self, out: &mut Rgb) {
        let (h, w) = self.rgb.shape();
        let radius = self.radius;
        let curve = self.edge();
        let Some((offsets, profile)) = self.profile() else {
            return;
        };
        let mut away = vec![true; w];
        for step in &self.steps {
            away[step.x] = false;
        }
        let width: Vec<f64> = distance_1d(&away)
            .into_iter()
            .map(|away| ((13.0 * radius - away) / (8.0 * radius)).clamp(0.0, 1.0))
            .collect();
        let size = (rounded(6.0 * radius) | 1).max(3);
        let shaded = maximum(self.blocker, (size, 1)).to_gray();
        let coverage = gaussian(&shaded, (radius * 0.55).max(1.0));
        let gain = [0, 1, 2].map(|c: usize| {
            let gain = self.across(|step| f64::from(step.delta[c]));
            gaussian_1d(&gain, (0.9 * radius).max(1.0), Edge::Reflect)
        });
        let gain = |x: usize| gain.each_ref().map(|gain| gain[x].max(0.0));
        let light = [0, 1, 2].map(|c: usize| {
            let mut light = self.across(|step| f64::from(step.light[c]));
            for value in &mut light {
                *value = (*value + 12.0).ln();
            }
            light
        });
        let logs: Vec<f64> = (0..256).map(|v| (f64::from(v) + 12.0).ln()).collect();

        let mut fraction = Grid::new(h, w, 0.0_f64);
        let mut agreement = fraction.clone();
        for x in 0..w {
            let gain = gain(x);
            let strength = level_f64(gain);
            for y in 0..h {
                let seen = self.rgb[(y, x)].map(usize::from);
                let residual = [0, 1, 2].map(|c: usize| light[c][x] - logs[seen[c]]);
                let shade = level_f64(residual);
                let share = (shade / strength.max(0.04)).clamp(0.0, 1.0);
                let error = (0..3)
                    .map(|c| (residual[c] - shade - share * (gain[c] - strength)).abs())
                    .fold(0.0, f64::max);
                fraction[(y, x)] = share;
                agreement[(y, x)] = ((0.26 - error) / 0.15).clamp(0.0, 1.0);
            }
        }
        let mask = agreement.zip(self.receiver, |agreement, &receiver| {
            agreement * f64::from(receiver)
        });
        let sigma = (0.6 * radius).max(1.0);
        let seen = fraction.zip(&mask, |&share, &mask| {
            [share * mask, mask].map(|v| v as f32)
        });
        let smooth = gaussian(&seen, sigma).map(|&[share, mask]| f64::from(share / mask.max(1e-6)));
        for y in 0..h {
            for x in 0..w {
                let at = (y, x);
                let past = y as f64 - curve[x];
                let mut share = fraction[at];
                if share > 0.05 {
                    let interior = ((-past - radius * 0.6) / radius).clamp(0.0, 1.0);
                    share += 0.85 * interior * (smooth[at] - share);
                }
                if share > 0.92 {
                    share = 1.0;
                }
                let fade = interp_or(past, &offsets, &profile, profile[0], 0.0);
                let cover = width[x] * (f64::from(coverage[at]) / 0.80).min(1.0);
                let field = (fade * cover * f64::from(self.receiver[at])).min(share);
                let lifted = gain(x).map(|gain| (field * agreement[at] * gain) as f32);
                for (value, lifted) in out[at].iter_mut().zip(lifted) {
                    *value = value.max(lifted);
                }
            }
        }
    }
}

pub fn clothing_shadows(layers: &mut Layers) -> super::Clothing {
    let length = garmentshadow::throw(layers);
    let mut gains: BTreeMap<usize, Rgb> = BTreeMap::new();
    let mut targets: Vec<Vec<String>> = vec![Vec::new(); layers.parts.len()];
    garmentshadow::contacts(layers, |contact| {
        let receiver = &layers.parts[contact.receiver];
        if receiver.masks.is_empty() {
            targets[contact.blocker].push(receiver.name.clone());
        }
        let shape = contact.visible.shape();
        let registered = register(&receiver.image, receiver.place, contact.place, shape);
        let found = gain(
            &registered.rgb8(),
            &contact.blocker_alpha,
            &contact.visible,
            &contact.receiver_alpha,
            length,
        );
        let Some(found) = found.filter(|gain| gain.data().iter().any(|&v| highest(v) > 0.0)) else {
            return;
        };
        let (h, w) = receiver.image.shape();
        let held = gains
            .entry(contact.receiver)
            .or_insert_with(|| Rgb::new(h, w, [0.0; 3]));
        for c in 0..3 {
            let native = register(&found.channel(c), contact.place, receiver.place, (h, w));
            held.zip_apply(&native, |held, &value| held[c] = held[c].max(value));
        }
    });
    let mut clothing = BTreeMap::new();
    for (index, gain) in gains {
        let drawn = layers.parts[index].image.clone();
        layers.parts[index].image.zip_apply(&gain, |pixel, &gain| {
            if pixel[3] > 128 && highest(gain) > 0.0 {
                for c in 0..3 {
                    let lifted = (f32::from(pixel[c]) + 12.0) * gain[c].exp() - 12.0;
                    pixel[c] = lifted.round_ties_even().clamp(0.0, 255.0) as u8;
                }
            }
        });
        let part = &layers.parts[index];
        if drawn != part.image {
            clothing.insert(part.name.clone(), (drawn, part.image.clone()));
        }
    }
    let shadows: Vec<Option<Part>> = layers
        .parts
        .iter()
        .zip(targets)
        .map(|(part, targets)| {
            (!targets.is_empty()).then(|| {
                let masks = part.masks.iter().filter_map(|name| layers.get(name));
                let masks: Vec<(Grid<u8>, Place)> =
                    masks.map(|mask| (mask.image.alpha(), mask.place)).collect();
                let (pixels, place) =
                    garmentshadow::texture(&part.image.alpha(), part.place, length, &masks);
                let mut shadow = Part::new(format!("{}-cast-shadow", part.name), place, pixels);
                shadow.opacity = part.opacity;
                shadow.blend = Blend::Multiply;
                shadow.masks = targets;
                shadow
            })
        })
        .collect();
    layers.parts = std::mem::take(&mut layers.parts)
        .into_iter()
        .zip(shadows)
        .filter(|(part, _)| {
            part.name != "bottomwear-shadow" && tags::garment_shadow(&part.name).is_none()
        })
        .flat_map(|(part, shadow)| shadow.into_iter().chain([part]))
        .collect();
    clothing
}
