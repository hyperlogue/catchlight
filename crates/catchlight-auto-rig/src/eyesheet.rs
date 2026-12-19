use std::collections::BTreeMap;

use glam::{DVec2, dvec2};

use crate::error::{Result, RigError};
use crate::grid::{Gray, Grid, Mask, Rgb, Rgb8, Rgba8, Window};
use crate::image_edit::legal_size;
use crate::mouthsheet::{stroke_centres, unmixed};
use crate::ops::color::{cv_lab, delta_e};
use crate::ops::cv::{self, Border};
use crate::ops::filter::{Edge, median_1d};
use crate::ops::label::{Labels, label};
use crate::ops::math::{
    Polynomial, argmax, interp, linspace, median, percentile_f32, round_to, smoothstep_f32,
};
use crate::ops::{morph, pil};
use crate::rig::expression_guides::{ClosedEye, Contour};
use crate::rig::layers::Rect;

pub const PROMPT: &str = "\
    Edit the supplied picture by changing ONLY the eyes: close every open eye into a natural, \
    fully shut, relaxed blink. No iris, pupil or sclera remains visible. Keep each eye's inner and outer \
    corner exactly where it is, and keep this artist's lash style: the same line weight, line \
    colour and lash tails. Each closed eye is one shallow closed-lid curve that sags gently \
    downward, not a smiling inverted-U crescent, with the lashes pointing down. Where the eye \
    was open, paint plain eyelid skin in the surrounding skin colour and shading, with the thin \
    lid crease this style would draw above the lashes. Leave each closed eye fully visible: no \
    hair strand crosses a closed eye or its lashes; part or shorten only the strands that would. \
    Preserve everything else exactly: eyebrows, nose, skin shading, the rest of the hair, ears, \
    face outline, proportions, framing and background. Do not redesign or restyle the character. \
    The result must register to the source picture pixel for pixel: no crop, zoom, shift or \
    global repaint. One picture, no labels, arrows, annotations or extra panels.";

const MARGIN: f64 = 0.32;
const FLOOR: f64 = 0.035;
const AREA: f64 = 1.0e6;
const LAST: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub struct Marks {
    pub opening: [DVec2; 4],
    pub corners: [DVec2; 2],
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub origin: DVec2,
    pub size: (usize, usize),
    pub scale: f64,
    pub offset: DVec2,
    pub eyes: BTreeMap<&'static str, Marks>,
    pub picture: Rgb8,
}

#[derive(Debug, Clone)]
pub struct Reading {
    pub eyes: BTreeMap<&'static str, ClosedEye>,
    pub doubts: Vec<String>,
}

pub fn frame(head: &Rgb8, eyes: &BTreeMap<&'static str, Marks>) -> Result<Frame> {
    let outside = || RigError::Expression("the eyes lie outside the drawing".to_owned());
    let openings: Vec<Rect> = eyes.values().map(|eye| Rect::of(&eye.opening)).collect();
    let around = Rect::union_all(openings.iter().copied().map(Some)).ok_or_else(outside)?;
    let w = openings.iter().map(Rect::w).fold(0.0, f64::max);
    let h = openings.iter().map(Rect::h).fold(0.0, f64::max);
    let (x0, x1) = (around.x0 - 0.8 * w, around.x1 + 0.8 * w);
    let cy = around.cy();
    let half = ((x1 - x0) / 2.4)
        .max(around.y1 - cy + 1.1 * h)
        .max(cy - around.y0 + 1.1 * h)
        .max((x1 - x0) / 4.8);
    let window = Window {
        y0: (cy - half) as usize,
        y1: ((cy + half) as usize).min(head.h()),
        x0: x0 as usize,
        x1: (x1 as usize).min(head.w()),
    };
    if window.x0 >= window.x1 || window.y0 >= window.y1 {
        return Err(outside());
    }
    let (band_w, band_h) = (window.w() as f64, window.h() as f64);
    let grow = (AREA / (band_w * band_h)).sqrt();
    let size = legal_size(band_w * grow, band_h * grow);
    let scale = (size.0 as f64 / band_w).min(size.1 as f64 / band_h);
    let fit = |side: f64| (side * scale).round_ties_even().max(1.0) as usize;
    let (fit_w, fit_h) = (fit(band_w), fit(band_h));
    let fitted = pil::resize(&head.crop(window), (fit_h, fit_w), pil::Filter::Lanczos);
    let (left, top) = ((size.0 - fit_w) / 2, (size.1 - fit_h) / 2);
    let mut picture = Rgb8::new(size.1, size.0, [255; 3]);
    picture.paste(top, left, &fitted);
    let origin = dvec2(window.x0 as f64, window.y0 as f64);
    let offset = dvec2(left as f64, top as f64);
    let sent = |p: DVec2| {
        let p = (p - origin) * scale + offset;
        dvec2(round_to(p.x, 2), round_to(p.y, 2))
    };
    let eyes = eyes.iter().map(|(&side, eye)| {
        let marks = Marks {
            opening: eye.opening.map(sent),
            corners: eye.corners.map(sent),
        };
        (side, marks)
    });
    Ok(Frame {
        origin,
        size,
        scale,
        offset,
        eyes: eyes.collect(),
        picture,
    })
}

#[must_use]
pub fn read(
    sheet: &Rgb8,
    source: &Rgb8,
    eyes: &BTreeMap<&'static str, Marks>,
    hair: &Mask,
) -> Reading {
    let mut doubts = Vec::new();
    let eyes = eyes
        .iter()
        .map(|(&side, marks)| {
            let (eye, found) = read_eye(sheet, source, marks, side, hair);
            doubts.extend(found);
            (side, eye)
        })
        .collect();
    Reading { eyes, doubts }
}

fn lab(image: &Rgb) -> Rgb {
    cv_lab(&image.map(|p| p.map(|v| v / 255.0)))
}

const fn count(size: f64, least: f64) -> usize {
    size.max(least) as usize
}

const fn rounded(size: f64, least: f64) -> usize {
    count(size.round_ties_even(), least)
}

fn heaviest(labels: &Labels, weight: &Grid<f64>) -> Mask {
    labels.mask(1 + argmax(&labels.sums(weight)))
}

struct Page {
    rgb: Rgb,
    ground: Rgb,
    alpha: Grid<f64>,
}

impl Page {
    fn lift(&self, part: &Mask, grow: usize) -> Rgba8 {
        let near = morph::dilate(part, &morph::cross(), grow);
        Grid::from_fn(near.h(), near.w(), |y, x| {
            let at = (y, x);
            let alpha = if near[at] { self.alpha[at] } else { 0.0 };
            unmixed(self.rgb[at], self.ground[at], alpha, 1e-6)
        })
    }
}

fn ground(sheet: &Rgb8, window: Window, width: f64) -> Rgb {
    let k = (0.45 * width) as usize | 1;
    let outer = Window {
        y0: window.y0.saturating_sub(k),
        y1: (window.y1 + k).min(sheet.h()),
        x0: window.x0.saturating_sub(k),
        x1: (window.x1 + k).min(sheet.w()),
    };
    let ground = cv::median_blur(&sheet.crop(outer), k.min(255));
    let inner = Window {
        y0: window.y0 - outer.y0,
        y1: window.y1 - outer.y0,
        x0: window.x0 - outer.x0,
        x1: window.x1 - outer.x0,
    };
    cv::gaussian_blur(
        &ground.crop(inner).to_rgb(),
        (0.03 * width).max(1.0),
        Border::Reflect101,
    )
}

fn kept_hair(rgb: &Rgb, before: &Rgb, hair: &Mask, span: &[bool], width: f64) -> Mask {
    let (h, w) = rgb.shape();
    let same = Mask::from_fn(h, w, |y, x| {
        hair[(y, x)]
            && (0..5).any(|dy| {
                (0..5).any(|dx| {
                    let before = before[((y + h * 2 + dy - 2) % h, (x + w * 2 + dx - 2) % w)];
                    let now = rgb[(y, x)];
                    (0..3).all(|c| (now[c] - before[c]).abs() < 14.0)
                })
            })
    });
    let labels = label(&same, false);
    let rim = Mask::from_fn(h, w, |y, x| y == 0 || x == 0 || y + 1 == h || x + 1 == w);
    let kept = labels.mask_of(&labels.touched(&rim));
    let cross = morph::cross();
    let near = morph::dilate(&kept, &cross, 2);
    let far = morph::dilate(&kept, &cross, rounded(0.03 * width, 2.0));
    Mask::from_fn(h, w, |y, x| {
        near[(y, x)] || hair[(y, x)] && (far[(y, x)] || !span[x])
    })
}

fn strands(alpha: &Gray, reach: f64, width: f64) -> Mask {
    let run = morph::rect(1, rounded(0.035 * width, 3.0));
    let mut out = alpha.map(|_| false);
    for floor in [0.3, 0.12] {
        let firm = alpha.map(|&a| a > floor);
        let labels = label(&firm.and_not(&morph::open(&firm, &run, 1)), false);
        let windows = labels.windows();
        let tall = |l: usize| windows[l - 1].h() as f64 > (0.28 * reach).max(4.0);
        out = out.or(&labels.mask_where(tall));
    }
    out
}

fn end_tails(alpha: &mut Grid<f64>, part: &Mask, starts: [f64; 2], limit: f64) {
    let w = alpha.w();
    let mut tall = vec![0; w];
    for (y, x, &alpha) in alpha.cells() {
        tall[x] += usize::from(part[(y, x)] && alpha > 0.3);
    }
    let [left, right] = starts.map(|start| start as usize);
    let left = (0..=left).rev().filter(|_| starts[0] > -1.0);
    for columns in [left.collect::<Vec<_>>(), (right..w).collect()] {
        let is_tall = |x: &&usize| tall.get(**x).is_some_and(|&t| t as f64 > limit);
        let Some(&edge) = columns.iter().find(is_tall) else {
            continue;
        };
        let (edge, first) = (edge as f64, columns[0] as f64);
        let inward = (first - edge - 0.5).signum();
        let outward = (edge - first + 0.5).signum();
        let fade = |x: usize| {
            let x = x as f64;
            if (x - first) * outward <= 0.0 {
                1.0
            } else if (x - edge) * inward > 0.0 {
                ((x - edge).abs() / 3.0).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        for y in 0..alpha.h() {
            for (x, alpha) in alpha.row_mut(y).iter_mut().enumerate() {
                *alpha *= fade(x);
            }
        }
    }
}

fn read_eye(
    sheet: &Rgb8,
    source: &Rgb8,
    marks: &Marks,
    side: &str,
    hair: &Mask,
) -> (ClosedEye, Vec<String>) {
    let [mut l, mut r] = marks.corners;
    if (r.x, r.y) < (l.x, l.y) {
        (l, r) = (r, l);
    }
    let width = r.x - l.x;
    let opening = Rect::of(&marks.opening);
    let height = opening.h();
    let no_lash = || format!("eye {side} has no closed lash");
    let blank = |h: usize, w: usize| {
        let eye = ClosedEye {
            samples: [0.0; LAST + 1],
            lash_image: Rgba8::new(h, w, [0; 4]),
            fold_image: None,
            corners: [DVec2::ZERO, DVec2::X],
            reference_height: height,
        };
        (eye, vec![no_lash()])
    };
    let reach = height.max(0.4 * width);
    let cy = f64::midpoint(l.y, r.y);
    let window = Window {
        y0: (cy - 0.9 * reach) as usize,
        y1: ((cy + 0.8 * reach) as usize).min(sheet.h()),
        x0: (l.x - MARGIN * width) as usize,
        x1: ((r.x + MARGIN * width) as usize).min(sheet.w()),
    };
    let sized = width > 0.0 && height > 0.0;
    if !sized || window.x0 >= window.x1 || window.y0 >= window.y1 {
        return blank(0, 0);
    }
    let origin = dvec2(window.x0 as f64, window.y0 as f64);
    let (h, w) = (window.h(), window.w());
    let (left, right) = (l.x - origin.x, r.x - origin.x);
    let in_span: Vec<bool> = (0..w)
        .map(|x| x as f64 >= left && x as f64 <= right)
        .collect();
    let rgb = sheet.crop(window).to_rgb();
    let ground = ground(sheet, window, width);
    let hair = hair.crop(window);

    let mut dark = ground.zip(&rgb, |under, over| {
        let [r, g, b]: [f32; 3] = std::array::from_fn(|c| under[c] - over[c]);
        (r + g + b) / 3.0
    });
    let level = (0.45 * f64::from(percentile_f32(dark.data(), 99.7))).max(8.0);
    let (rgb_lab, ground_lab) = (lab(&rgb), lab(&ground));
    let away = rgb_lab.zip(&ground_lab, |&a, &b| delta_e(a, b));
    let mut alpha = away.zip(&dark, |away, dark| {
        let alpha = smoothstep_f32((away - 3.5) / 9.0) * smoothstep_f32((dark + 6.0) / 4.0);
        if alpha > FLOOR as f32 { alpha } else { 0.0 }
    });
    let before = source.crop(window).to_rgb();
    let kept = kept_hair(&rgb, &before, &hair, &in_span, width);
    alpha.fill_where(&kept, 0.0);
    dark.fill_where(&kept, 0.0);

    let cross = morph::cross();
    let strands = strands(&alpha, reach, width);
    let clear = morph::dilate(&strands, &cross, rounded(0.025 * width, 2.0)).not();
    let bridge = morph::rect(3, rounded(0.03 * width, 3.0));
    let inked = morph::close(&dark.map(|&v| v > level as f32), &bridge, 1).and(&clear);
    let labels = label(&inked, false);
    if labels.count == 0 {
        return blank(h, w);
    }
    let span = Mask::from_fn(h, w, |_, x| in_span[x]);
    let reaches: Vec<usize> = labels
        .windows_within(&span)
        .into_iter()
        .map(|window| window.map_or(0, |window| window.w()))
        .collect();
    let main = labels.mask(1 + argmax(&reaches));
    let stroke = main.zip(&dark, |&on, &dark| on && dark > 0.0);
    let (columns, centres): (Vec<f64>, Vec<f64>) = stroke_centres(&dark, &stroke)
        .into_iter()
        .enumerate()
        .filter(|(x, _)| in_span[*x])
        .filter_map(|(x, y)| Some((x as f64, y?)))
        .unzip();
    let corner = |p: DVec2| {
        let p = p - origin;
        (p.x.round_ties_even() as i32, p.y.round_ties_even() as i32)
    };
    let mut inside = Mask::new(h, w, false);
    cv::fill_convex_poly(&mut inside, &marks.opening.map(corner), true, 0);
    let before = lab(&before);
    let (mut open, mut unchanged) = (0_usize, 0_usize);
    for (y, x, &inside) in inside.cells() {
        if inside {
            let was = before[(y, x)];
            let was_eye = delta_e(was, ground_lab[(y, x)]) > 12.0;
            open += 1;
            unchanged += usize::from(was_eye && delta_e(was, rgb_lab[(y, x)]) < 8.0);
        }
    }
    let remains = unchanged as f64 / open.max(1) as f64;
    let still_open = (remains > 0.2).then(|| {
        format!(
            "eye {side} does not look closed ({:.0}% of the open eye is still there)",
            remains * 100.0
        )
    });

    let elsewhere = || format!("the closed lash of eye {side} is not where the eye was");
    let mut doubts = Vec::new();
    let seen = columns.len() as f64 / width.max(1.0);
    if seen < 0.7 {
        doubts.push(format!(
            "the closed lash of eye {side} is seen over {:.0}% of its width",
            seen * 100.0
        ));
    }
    if columns.is_empty() {
        doubts.push(elsewhere());
        doubts.extend(still_open);
        doubts.push(no_lash());
        return (blank(h, w).0, doubts);
    }
    let fit = if columns.len() > 8 {
        let t: Vec<f64> = columns
            .iter()
            .map(|x| (x + origin.x - l.x) / width)
            .collect();
        Polynomial::fit_in(&t, &centres, 3, (0.0, 1.0))
    } else {
        Polynomial::new(vec![centres.iter().sum::<f64>() / centres.len() as f64])
    };
    let curve: Contour = std::array::from_fn(|i| fit.at(i as f64 / LAST as f64));
    let chord = linspace(curve[0], curve[LAST], LAST + 1);
    let samples: Contour = std::array::from_fn(|i| (curve[i] - chord[i]) / height);
    if samples.iter().sum::<f64>() < -0.08 * samples.len() as f64 {
        doubts.push(format!("eye {side} closes upward, like a smiling crescent"));
    }
    let bend = samples.iter().map(|s| s.abs()).fold(0.0, f64::max);
    if bend > 1.2 {
        doubts.push(format!(
            "the closed lid of eye {side} bends by {bend:.1} eye heights"
        ));
    }
    let middle = fit.at(0.5) + origin.y;
    if !(opening.y0 - 0.3 * height..=opening.y1 + 0.35 * height).contains(&middle) {
        doubts.push(elsewhere());
    }

    let line: Vec<f64> = (0..w)
        .map(|x| ((x as f64 + origin.x - l.x) / width).clamp(-MARGIN, 1.0 + MARGIN))
        .map(|t| fit.at(t))
        .collect();
    let (have, tops): (Vec<f64>, Vec<f64>) = (0..w)
        .filter_map(|x| {
            let top = (0..h).find(|&y| main[(y, x)] && alpha[(y, x)] > 0.5)?;
            Some((x as f64, top as f64))
        })
        .unzip();
    let upper: Vec<f64> = if have.is_empty() {
        line.clone()
    } else {
        (0..w).map(|x| interp(x as f64, &have, &tops)).collect()
    };
    let upper = median_1d(&upper, count(0.12 * width, 3.0), Edge::Nearest);
    let upper: Vec<f64> = upper.iter().zip(&line).map(|(a, b)| a.min(*b)).collect();
    let depths: Vec<f64> = (0..w)
        .filter(|&x| in_span[x])
        .map(|x| line[x] - upper[x])
        .collect();
    let thick = median(&depths);
    let rise = (0.35 * thick).max(0.012 * width).max(1.5);
    let cut: Vec<f64> = upper
        .iter()
        .zip(&line)
        .map(|(upper, line)| upper.max(line - 3.0 * thick.max(1.0)) - rise)
        .collect();

    doubts.extend(still_open);
    let mut page = Page {
        alpha: Grid::from_fn(h, w, |y, x| {
            let border = x.min(y).min(w - 1 - x).min(h - 1 - y);
            f64::from(alpha[(y, x)]) * (border as f64 / 4.0).clamp(0.0, 1.0)
        }),
        rgb,
        ground,
    };
    let below = Mask::from_fn(h, w, |y, x| y as f64 >= cut[x]);
    let shown = page.alpha.map(|&a| a > FLOOR);
    let labels = label(&shown.and(&below).and(&clear), false);
    let lash = (labels.count > 0).then(|| {
        let mut part = heaviest(&labels, &page.alpha);
        let firm = label(&part.zip(&page.alpha, |&on, &a| on && a > 0.3), false);
        if firm.count > 0 {
            let within = page.alpha.zip(&span, |&a, &on| if on { a } else { 0.0 });
            let core = morph::dilate(&heaviest(&firm, &within), &cross, 3);
            part = part.and(&span.or(&core));
        }
        end_tails(&mut page.alpha, &part, [left, right], 0.75 * reach);
        page.lift(&part, 1)
    });
    let region = Mask::from_fn(h, w, |y, x| {
        let row = y as f64;
        !below[(y, x)]
            && row >= opening.y0 - origin.y - 0.2 * height
            && row >= line[x] - 0.85 * reach
    });
    let drawn = page.alpha.map(|&a| a > 0.08);
    let labels = label(&drawn.and(&region).and(&clear), false);
    let mut best = (false, 0.0);
    let mut fold = None;
    for (window, found) in labels.windows().into_iter().zip(1..) {
        let (wide, high) = (window.w() as f64, window.h() as f64);
        let middle = (window.x0 + window.x1) as f64 / 2.0 + origin.x;
        if wide < 0.35 * width || high > 0.6 * wide || middle < l.x || middle > r.x {
            continue;
        }
        let part = labels.map.crop(window).map(|&l| l as usize == found);
        let mut rows = vec![(0.0, 0.0); part.w()];
        for (y, x, &on) in part.cells() {
            if on {
                rows[x].0 += (window.y0 + y) as f64;
                rows[x].1 += 1.0;
            }
        }
        let body = median(&rows.iter().map(|row| row.1).collect::<Vec<_>>());
        if body > (0.04 * width).max(1.5 * thick) {
            continue;
        }
        let middles: Vec<f64> = rows.iter().map(|(sum, count)| sum / count).collect();
        let middles = median_1d(&middles, count(0.1 * width, 3.0), Edge::Nearest);
        let gaps: Vec<f64> = middles
            .iter()
            .zip(&cut[window.x0..window.x1])
            .map(|(middle, cut)| cut - middle)
            .collect();
        let score = (median(&gaps) >= thick.max(2.0), wide);
        if score > best {
            let tall = (1.5 * body).max(2.5);
            let mut band = Mask::new(h, w, false);
            for (y, x, &on) in part.cells() {
                let row = (window.y0 + y) as f64;
                band[(window.y0 + y, window.x0 + x)] = on && (row - middles[x]).abs() <= tall;
            }
            let mut image = page.lift(&band, 2);
            image.fill_where(&region.not(), [0; 4]);
            (best, fold) = (score, Some(image));
        }
    }
    let lash_image = lash.unwrap_or_else(|| {
        doubts.push(no_lash());
        Rgba8::new(h, w, [0; 4])
    });
    let eye = ClosedEye {
        samples: samples.map(|s| round_to(s - samples[0], 6)),
        lash_image,
        fold_image: fold,
        corners: [dvec2(left, curve[0]), dvec2(right, curve[LAST])],
        reference_height: height,
    };
    (eye, doubts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expressions::tests::hair_of;
    use crate::mouthsheet::tests::{assert_ink, assert_near};

    fn doubts(page: &Rgb8, sent: &Frame, hair: &Mask) -> Vec<String> {
        read(page, &sent.picture, &sent.eyes, hair).doubts
    }

    #[test]
    fn the_eyes_are_framed_for_the_service() {
        let (sent, _, _) = hair_of(0.12);
        assert_eq!(
            (sent.size, sent.picture.shape()),
            ((1088, 896), (896, 1088))
        );
        assert_eq!(
            (sent.origin, sent.offset),
            (dvec2(91.0, 47.0), dvec2(3.0, 0.0))
        );
        assert!((sent.scale - 9.237_113_402_061_855).abs() < 1e-12);
        let left = &sent.eyes["l"];
        let found = [
            left.opening[0],
            left.opening[2],
            left.corners[0],
            left.corners[1],
        ];
        let found: Vec<f64> = found.iter().flat_map(DVec2::to_array).collect();
        let wanted = [
            672.69, 401.81, 903.62, 503.42, 677.31, 452.62, 899.0, 452.62,
        ];
        assert_near(&found, &wanted, 1e-9);
        let sums = sent.picture.data().iter().fold([0_u64; 3], |sum, pixel| {
            std::array::from_fn(|c| sum[c] + u64::from(pixel[c]))
        });
        assert_eq!(sums, [179_569_748, 150_985_644, 136_450_057]);
    }

    #[test]
    fn drawn_closed_eyes_are_lifted_without_the_hair() {
        let (sent, hair, page) = hair_of(0.12);
        let Reading { eyes, doubts } = read(&page, &sent.picture, &sent.eyes, &hair);
        assert_eq!(doubts, Vec::<String>::new());
        for (side, samples, corners, lash, fold) in [
            (
                "l",
                [0.195645, 0.260692, 0.088502],
                [71.31, 91.631_888, 293.0, 91.782_485],
                [153_595.0, 75616.0, 75616.0, 602_565.0],
                [49210.0, 37555.0, 33670.0, 66045.0],
            ),
            (
                "r",
                [0.196719, 0.261662, 0.088577],
                [70.98, 91.581_229, 292.67, 91.662_866],
                [191_815.0, 94432.0, 94432.0, 752_505.0],
                [57760.0, 44080.0, 39520.0, 77520.0],
            ),
        ] {
            let eye = &eyes[side];
            assert_near(&[8, 16, 29].map(|i| eye.samples[i]), &samples, 2e-6);
            let found: Vec<f64> = eye.corners.iter().flat_map(DVec2::to_array).collect();
            assert_near(&found, &corners, 5e-5);
            assert_near(&[eye.reference_height], &[101.61], 1e-9);
            assert_ink(&eye.lash_image, (172, 363), lash);
            assert_ink(eye.fold_image.as_ref().unwrap(), (172, 363), fold);
        }
    }

    #[test]
    fn pages_without_closed_eyes_are_doubted() {
        let (sent, hair, upward) = hair_of(-0.2);
        let both = |text: &str| ["l", "r"].map(|side| text.replace('#', side));
        assert_eq!(
            doubts(&upward, &sent, &hair),
            both("eye # closes upward, like a smiling crescent")
        );
        let open = " of the open eye is still there)";
        assert_eq!(
            doubts(&sent.picture, &sent, &hair),
            [
                format!("eye l does not look closed (59%{open}"),
                format!("eye r does not look closed (49%{open}")
            ]
        );
        let white = sent.picture.map(|_| [255; 3]);
        assert_eq!(
            doubts(&white, &sent, &hair),
            both("eye # has no closed lash")
        );
    }

    #[test]
    fn eyes_off_the_page_are_doubted() {
        let page = Rgb8::new(40, 60, [200; 3]);
        let hair = Mask::new(40, 60, false);
        for x in [-500.0, 500.0] {
            let at = |dx: f64, dy: f64| dvec2(x + dx, 20.0 + dy);
            let marks = Marks {
                opening: [at(0.0, 0.0), at(9.0, 0.0), at(9.0, 5.0), at(0.0, 5.0)],
                corners: [at(0.0, 2.0), at(9.0, 2.0)],
            };
            let found = read(&page, &page, &BTreeMap::from([("l", marks)]), &hair);
            assert_eq!(found.doubts, ["eye l has no closed lash"]);
        }
    }
}
