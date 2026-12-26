use glam::{DVec2, dvec2};

use crate::grid::{Rgb8, Rgba8};
use crate::layers::{Layers, Part};
use crate::ops::color::luma;
use crate::ops::filter::Edge;
use crate::ops::math::{linspace, median, median_rgb, smoothstep};
use crate::ops::resample::gaussian;
use crate::ops::{morph, sample};

struct Stroke {
    ink: [f32; 3],
    inner: f64,
    outer: f64,
    missing: f32,
}

/// Look for a narrow dark minimum with lighter material on both sides. A
/// boundary against solid black hair or a cast shadow cannot supply a width.
fn stroke(drawing: &Rgb8, at: DVec2, normal: DVec2, span: f64, painted: [u8; 4]) -> Option<Stroke> {
    let offsets = linspace(-0.085 * span, 0.085 * span, 41);
    let profile: Vec<_> = offsets
        .iter()
        .map(|&d| {
            let p = at + normal * d - 0.5;
            let rgb = sample::at_rgb(drawing, p.y, p.x, Edge::Nearest).map(|v| v as f32);
            (luma(rgb), rgb)
        })
        .collect();
    let inside = profile[34..]
        .iter()
        .map(|v| f64::from(v.0))
        .collect::<Vec<_>>();
    let outside = profile[..7]
        .iter()
        .map(|v| f64::from(v.0))
        .collect::<Vec<_>>();
    let inner = median(&inside) as f32;
    let outer = median(&outside) as f32;
    let centre = (12..=28).min_by(|&l, &r| profile[l].0.total_cmp(&profile[r].0))?;
    let dark = profile[centre].0;
    if inner - dark < 44.0 || outer - dark < 8.0 || inner < 55.0 {
        return None;
    }
    let half = f32::midpoint(inner, dark);
    let lo = (0..centre).rfind(|&i| profile[i].0 >= half)? + 1;
    let hi = centre + profile[centre..].iter().position(|v| v.0 >= half)?;
    let (inner_edge, outer_edge) = (offsets[hi], offsets[lo]);
    let width = (inner_edge - outer_edge) / span;
    if !(0.006..0.06).contains(&width) {
        return None;
    }
    let ink: Vec<_> = profile[lo..hi]
        .iter()
        .filter(|v| v.0 < dark + 0.18 * (inner - dark))
        .map(|v| v.1)
        .collect();
    if ink.is_empty() {
        return None;
    }
    let [r, g, b, _] = painted;
    Some(Stroke {
        ink: median_rgb(&ink),
        inner: inner_edge,
        outer: outer_edge,
        missing: luma([r, g, b].map(f32::from)) - dark,
    })
}

fn recover(face: &Part, source: &Rgb8, eyes: [DVec2; 2]) -> Option<(Rgba8, [f64; 4])> {
    let span = eyes[0].distance(eyes[1]);
    if span < 8.0 || face.image.is_empty() {
        return None;
    }
    let across = (eyes[1] - eyes[0]) / span;
    let down = across.perp() * across.x.signum();
    let eyes = (eyes[0] + eyes[1]) * 0.5;
    let [x, y, w, h] = face.place;
    let scale = dvec2(face.image.w() as f64 / w, face.image.h() as f64 / h);
    let pad = (0.06 * span * scale.max_element()).ceil() as usize + 2;
    let image = face.image.pad(pad, pad, pad, pad, [0; 4]);
    let origin = dvec2(x, y) - DVec2::splat(pad as f64) / scale;
    let canvas =
        |row: usize, col: usize| origin + dvec2(col as f64 + 0.5, row as f64 + 0.5) / scale;
    let solid = morph::fill_holes(&image.map(|p| p[3] >= 128));
    let inside = sample::distance(&solid);
    let outside = sample::distance(&solid.not());
    let depth = inside.zip(&outside, |&i, &o| {
        (if i > 0.0 { i - 0.5 } else { 0.5 - o }) as f32
    });
    let smooth = gaussian(&depth, (0.012 * span * scale.min_element()).clamp(0.6, 2.5));
    let mut probes = Vec::new();
    let mut seen = [0usize; 2];
    let mut hits = [0usize; 2];
    for (row, col, &d) in inside.cells() {
        if !(0.0 < d && d <= 1.5) {
            continue;
        }
        let at = canvas(row, col);
        if (at - eyes).dot(down) < 0.045 * span {
            continue;
        }
        let side = usize::from((at - eyes).dot(across) > 0.0);
        seen[side] += 1;
        let n = dvec2(
            f64::from(smooth[(row, col + 1)] - smooth[(row, col - 1)]),
            f64::from(smooth[(row + 1, col)] - smooth[(row - 1, col)]),
        );
        let normal = (n * scale).normalize_or_zero();
        let edge = at - 0.5 * normal / (normal * scale).length().max(1e-5);
        if let Some(probe) = stroke(source, edge, normal, span, image[(row, col)]) {
            hits[side] += 1;
            probes.push(probe);
        }
    }
    // Require independent evidence on both cheeks and a substantial lost
    // stroke. A coloured outline, or a deliberately uninked face, stays intact.
    if (0..2).any(|i| hits[i] < 4 || (hits[i] as f64) < 0.10 * seen[i] as f64)
        || median(
            &probes
                .iter()
                .map(|s| f64::from(s.missing))
                .collect::<Vec<_>>(),
        ) < 55.0
    {
        return None;
    }
    let ink = median_rgb(&probes.iter().map(|s| s.ink).collect::<Vec<_>>());
    let inner = median(&probes.iter().map(|s| s.inner).collect::<Vec<_>>());
    let outer = median(&probes.iter().map(|s| s.outer).collect::<Vec<_>>());
    let soft = gaussian(&depth, 0.6);
    let unit = 1.0 / scale.min_element();
    // A separated cheek may stop a few texels short of the ink. Back
    // that gap with nearby skin from beyond the pale extraction fringe.
    let fringe = (0.03 * span).max(1.5 * unit);
    let donors = inside.zip(&image, |&d, p| d * unit >= fringe && p[3] >= 240);
    if !donors.any() {
        return None;
    }
    let nearest = sample::nearest_cell(&donors.not());
    let painted = image.like(|at @ (y, x)| {
        let old = image[at];
        let d = f64::from(soft[at]) * unit;
        let fade = smoothstep(((canvas(y, x) - eyes).dot(down) / span + 0.035) / 0.12);
        let line = ((inner - d) / unit + 0.5).clamp(0.0, 1.0);
        let coverage = fade * ((d - outer) / unit + 0.5).clamp(0.0, 1.0);
        if coverage == 0.0 || (line == 0.0 && d >= fringe) {
            return old;
        }
        let a = f64::from(old[3]) / 255.0;
        let alpha = a.max(coverage);
        let skin = image[nearest[at]];
        let clean = smoothstep(2.0 * d / fringe - 1.0) * (1.0 - line);
        let keep = a / alpha * (1.0 - fade * (1.0 - clean));
        let mut result = old;
        for c in 0..3 {
            let backing = f64::from(skin[c]) * (1.0 - line) + f64::from(ink[c]) * line;
            result[c] = (f64::from(old[c]) * keep + backing * (1.0 - keep)).round() as u8;
        }
        result[3] = (alpha * 255.0).round() as u8;
        result
    });
    let window = painted.bounds_where(|pixel| pixel[3] > 0)?;
    let pos = origin + dvec2(window.x0 as f64, window.y0 as f64) / scale;
    let place = [
        pos.x,
        pos.y,
        window.w() as f64 / scale.x,
        window.h() as f64 / scale.y,
    ];
    Some((painted.crop(window), place))
}

pub fn cheek_outline(layers: &mut Layers) {
    let (Some(source), Some(index)) = (&layers.source, layers.position("face")) else {
        return;
    };
    let eye = |name| {
        layers.get(name).map(|p| {
            let [x, y, w, h] = p.place;
            dvec2(x + w * 0.5, y + h * 0.5)
        })
    };
    if let (Some(r), Some(l)) = (eye("irides-r"), eye("irides-l"))
        && let Some((image, place)) = recover(&layers.parts[index], source, [r, l])
    {
        let face = &mut layers.parts[index];
        face.image = image;
        face.place = place;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKIN: [u8; 3] = [235, 185, 147];
    const INK: [u8; 3] = [35, 22, 16];

    #[test]
    fn a_missing_cheek_stroke_is_measured_from_the_drawing() {
        let eyes = [dvec2(68.0, 80.0), dvec2(132.0, 80.0)];
        let radius = |x: f64, y: f64| ((x - 100.0) / 53.0).hypot((y - 101.0) / 63.0);
        let drawing = Rgb8::from_fn(192, 200, |y, x| {
            let r = radius(x as f64 + 0.5, y as f64 + 0.5);
            if r < 0.979 {
                SKIN
            } else if r < 1.022 {
                INK
            } else {
                [245; 3]
            }
        });
        for density in [1, 2] {
            let separated = |end| {
                let face = Rgba8::from_fn(126 * density, 106 * density, |y, x| {
                    let r = radius(
                        47.0 + (x as f64 + 0.5) / density as f64,
                        38.0 + (y as f64 + 0.5) / density as f64,
                    );
                    [SKIN[0], SKIN[1], SKIN[2], if r <= end { 255 } else { 0 }]
                });
                Part::new("face", [47.0, 38.0, 106.0, 126.0], face)
            };
            let original = separated(1.0);
            let (image, place) = recover(&original, &drawing, eyes).unwrap();
            let at = |p: DVec2| {
                let col = ((p.x - place[0]) / place[2] * image.w() as f64) as usize;
                let row = ((p.y - place[1]) / place[3] * image.h() as f64) as usize;
                image[(row, col)]
            };
            assert_eq!(at(dvec2(100.0, 112.0)), [235, 185, 147, 255]);
            assert_eq!(at(dvec2(100.0, 39.5)), [235, 185, 147, 255]);
            assert!(at(dvec2(151.8, 112.0))[0] < 90);
            assert!(at(dvec2(48.2, 112.0))[0] < 90);
            // A tight extraction can leave a white matte just inside the cut.
            let mut cut = separated(0.955);
            let inside = sample::distance(&cut.image.map(|p| p[3] > 0));
            for (y, x, &depth) in inside.cells() {
                if y >= 68 * density && depth == 1.0 {
                    cut.image[(y, x)] = [255; 4];
                }
            }
            let (patched, _) = recover(&cut, &drawing, eyes).unwrap();
            let solid = patched.map(|p| p[3] >= 128);
            assert!(!morph::fill_holes(&solid).and_not(&solid).any());
            assert!(patched.data().iter().all(|p| p[2] <= SKIN[2]));
            let recovered = Part::new("face", place, image);
            assert!(recover(&recovered, &drawing, eyes).is_none());
            let uninked = drawing.map(|&c| if c == INK { SKIN } else { c });
            assert!(recover(&original, &uninked, eyes).is_none());
        }
    }
}
