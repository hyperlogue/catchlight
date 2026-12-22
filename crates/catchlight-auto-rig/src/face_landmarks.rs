//! Anime-face landmarks: HRNetV2-W18 heatmaps, cropped and decoded as
//! mmpose's top-down pipeline does, with weights read from safetensors.

mod hrnet;

use glam::{DVec2, dvec2};

use crate::error::Result;
use crate::grid::Rgb8;
use crate::ops::par;
use crate::rig::layers::Rect;
use hrnet::{CHANNELS, HEAT, Hrnet, INPUT, Map};

pub const POINTS: usize = CHANNELS;

/// Points mirrored into each other when the face is flipped left to right.
pub const PAIRS: [(usize, usize); 12] = [
    (0, 4),
    (1, 3),
    (5, 10),
    (6, 9),
    (7, 8),
    (11, 19),
    (12, 18),
    (13, 17),
    (14, 22),
    (15, 21),
    (16, 20),
    (24, 26),
];

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
const CROP_MARGIN: f64 = 1.25;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landmark {
    /// Picture pixels.
    pub at: DVec2,
    /// The heatmap's peak, about 1 on a confident point.
    pub score: f64,
}

/// Indexed as the viewer sees the face: 0-4 the outline (left cheek, jaw,
/// chin at 2, jaw, right cheek); 5-7 and 8-10 the brows; 11-16 and 17-22 the
/// eyes, each upper lid outer to inner then the lower lid (11, 12, 13 then
/// 14, 15, 16, mirrored for the right eye); 23 the nose; 24-27 the mouth (left
/// corner, top, right corner, bottom). [`PAIRS`] gives the mirror.
pub type Landmarks = [Landmark; POINTS];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Framing {
    Unknown,
    HeadAndShoulders,
    Head,
}

pub struct FaceLandmarker {
    net: Hrnet,
}

impl std::fmt::Debug for FaceLandmarker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FaceLandmarker").finish_non_exhaustive()
    }
}

impl FaceLandmarker {
    /// The anime-face `HRNetV2` checkpoint's tensors as safetensors.
    pub fn from_safetensors(bytes: &[u8]) -> Result<Self> {
        Ok(Self {
            net: Hrnet::load(bytes)?,
        })
    }

    /// The landmarks of the face in `face`, averaged with the mirrored picture's.
    #[must_use]
    pub fn landmarks(&self, picture: &Rgb8, face: &Rect) -> Landmarks {
        self.marks(picture, face, true)
    }

    /// Finds the face in `region`, roughly a head's bounds, and its landmarks.
    #[must_use]
    pub fn locate(&self, picture: &Rgb8, region: &Rect) -> Landmarks {
        self.locate_framed(picture, region, Framing::Unknown)
    }

    pub(crate) fn locate_framed(
        &self,
        picture: &Rgb8,
        region: &Rect,
        framing: Framing,
    ) -> Landmarks {
        let mut best = initial(region, framing, |face| self.marks(picture, face, false));
        for _ in 0..2 {
            let points = best.map(|m| m.at);
            best = self.landmarks(picture, &Rect::of(&points).pad(0.1, 0.0));
        }
        best
    }

    fn marks(&self, picture: &Rgb8, face: &Rect, flip: bool) -> Landmarks {
        let crop = Crop::around(face);
        let input = crop.sample(picture);
        let heat = if flip {
            let (heat, flipped) =
                par::join(|| self.net.run(&input), || self.net.run(&mirrored(&input)));
            averaged(heat, &flipped)
        } else {
            self.net.run(&input)
        };
        std::array::from_fn(|c| {
            let (at, score) = decode(heat.plane(c));
            Landmark {
                at: crop.picture_point(at),
                score,
            }
        })
    }
}

fn initial(
    region: &Rect,
    framing: Framing,
    detect: impl Fn(&Rect) -> Landmarks + Sync,
) -> Landmarks {
    let square = |down: f64, across: f64| {
        let half = across * region.w() / 2.0;
        let centre = dvec2(region.cx(), region.y0 + down * region.h());
        Rect::new(
            centre.x - half,
            centre.y - half,
            centre.x + half,
            centre.y + half,
        )
    };
    let boxes = [
        square(0.35, 0.45),
        square(0.35, 0.65),
        square(0.55, 0.45),
        square(0.55, 0.65),
    ];
    // The source frame includes the shoulders. Each graph cell fills the
    // same space with just a head. Both leave room for the forehead above.
    let preferred = match framing {
        Framing::Unknown => None,
        Framing::HeadAndShoulders => Some(2),
        Framing::Head => Some(3),
    };
    let total = |marks: &Landmarks| marks.iter().map(|m| m.score).sum::<f64>();
    let first = preferred.map(|i| (i, detect(&boxes[i])));
    if let Some((i, marks)) = first
        && total(&marks) >= 0.75 * POINTS as f64
        && fits(&boxes[i], &marks)
    {
        return marks;
    }

    // Keep the original order for equal scores, even when we tried a later box first.
    let found = par::map(&[0, 1, 2, 3], |&i| match first {
        Some((j, marks)) if i == j => marks,
        _ => detect(&boxes[i]),
    });
    let mut best = found[0];
    for marks in &found[1..] {
        if total(marks) > total(&best) {
            best = *marks;
        }
    }
    best
}

// A strong peak can still be a partial face. Require a face-sized spread
// in both axes with room to spare inside the network's padded crop.
fn fits(face: &Rect, marks: &Landmarks) -> bool {
    let bounds = Rect::of(&marks.map(|m| m.at));
    let inside = face.pad(0.1, 0.0);
    bounds.w() >= 0.6 * face.w()
        && bounds.h() >= 0.6 * face.h()
        && bounds.x0 >= inside.x0
        && bounds.x1 <= inside.x1
        && bounds.y0 >= inside.y0
        && bounds.y1 <= inside.y1
}

/// A square around a face, scaled to the network's input.
#[derive(Debug, Clone, Copy)]
struct Crop {
    centre: DVec2,
    side: f64,
}

impl Crop {
    fn around(face: &Rect) -> Self {
        Self {
            centre: dvec2(face.cx(), face.cy()),
            side: CROP_MARGIN * face.w().max(face.h()),
        }
    }

    /// Bilinear into 8-bit like `cv2.warpAffine`, black outside the picture,
    /// then normalised with `ImageNet`'s statistics.
    fn sample(&self, picture: &Rgb8) -> Map {
        let n = INPUT * INPUT;
        let mut data = vec![0.0; 3 * n];
        let scale = self.side / INPUT as f64;
        let origin = self.centre - self.side / 2.0;
        let (h, w) = picture.shape();
        let at = |y: isize, x: isize| -> [f64; 3] {
            if (0..h as isize).contains(&y) && (0..w as isize).contains(&x) {
                picture[(y as usize, x as usize)].map(f64::from)
            } else {
                [0.0; 3]
            }
        };
        for y in 0..INPUT {
            for x in 0..INPUT {
                let p = origin + dvec2(x as f64, y as f64) * scale;
                let (left, top) = (p.x.floor(), p.y.floor());
                let (fx, fy) = (p.x - left, p.y - top);
                let (x0, y0) = (left as isize, top as isize);
                let [a, b, c, d] = [
                    at(y0, x0),
                    at(y0, x0 + 1),
                    at(y0 + 1, x0),
                    at(y0 + 1, x0 + 1),
                ];
                for k in 0..3 {
                    let upper = a[k] + (b[k] - a[k]) * fx;
                    let lower = c[k] + (d[k] - c[k]) * fx;
                    let value = (upper + (lower - upper) * fy).round() as f32;
                    data[k * n + y * INPUT + x] = (value / 255.0 - MEAN[k]) / STD[k];
                }
            }
        }
        Map {
            c: 3,
            h: INPUT,
            w: INPUT,
            data,
        }
    }

    fn picture_point(&self, heat: DVec2) -> DVec2 {
        heat * self.side / HEAT as f64 + self.centre - self.side / 2.0
    }
}

fn mirrored(x: &Map) -> Map {
    let data = x
        .data
        .chunks_exact(x.w)
        .flat_map(|row| row.iter().rev().copied())
        .collect();
    Map { data, ..*x }
}

/// The mean of the heatmaps and the mirrored picture's, mirrored back with
/// left and right points swapped and moved one pixel right, as mmpose does.
fn averaged(mut heat: Map, flipped: &Map) -> Map {
    let partner = |c: usize| {
        PAIRS
            .iter()
            .find_map(|&(a, b)| {
                if a == c {
                    Some(b)
                } else if b == c {
                    Some(a)
                } else {
                    None
                }
            })
            .unwrap_or(c)
    };
    let (h, w) = (heat.h, heat.w);
    for c in 0..heat.c {
        let source = flipped.plane(partner(c));
        let plane = &mut heat.data[c * h * w..(c + 1) * h * w];
        for y in 0..h {
            for x in 0..w {
                let from = w - 1 - x.saturating_sub(1);
                let v = &mut plane[y * w + x];
                *v = (*v + source[y * w + from]) / 2.0;
            }
        }
    }
    heat
}

/// The peak of a 64x64 heatmap, refined to sub-pixel by one Newton step on the
/// log of the Gaussian-blurred map (mmpose's "unbiased" decoding); heatmap
/// pixels and the peak's value.
fn decode(heat: &[f32]) -> (DVec2, f64) {
    let mut peak = 0;
    for (i, &v) in heat.iter().enumerate() {
        if v > heat[peak] {
            peak = i;
        }
    }
    let score = f64::from(heat[peak]);
    let (px, py) = (peak % HEAT, peak / HEAT);
    let at = dvec2(px as f64, py as f64);
    let blurred = blur(heat);
    let top = blurred.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if top.is_nan() || top <= 0.0 || !(2..HEAT - 2).contains(&px) || !(2..HEAT - 2).contains(&py) {
        return (at, score);
    }
    let b = |dx: isize, dy: isize| {
        let i = (py as isize + dy) as usize * HEAT + (px as isize + dx) as usize;
        (blurred[i] * score / top).max(1e-10).ln()
    };
    let dx = 0.5 * (b(1, 0) - b(-1, 0));
    let dy = 0.5 * (b(0, 1) - b(0, -1));
    let dxx = 0.25 * (b(2, 0) - 2.0 * b(0, 0) + b(-2, 0));
    let dxy = 0.25 * (b(1, 1) - b(1, -1) - b(-1, 1) + b(-1, -1));
    let dyy = 0.25 * (b(0, 2) - 2.0 * b(0, 0) + b(0, -2));
    let det = dxx * dyy - dxy * dxy;
    if det == 0.0 {
        return (at, score);
    }
    let step = dvec2(dyy * dx - dxy * dy, dxx * dy - dxy * dx) / det;
    (at - step, score)
}

/// `cv2.GaussianBlur` with an 11x11 kernel (sigma 2) over a zero border.
fn blur(heat: &[f32]) -> Vec<f64> {
    const REACH: usize = 5;
    let weights: Vec<f64> = (0..=2 * REACH)
        .map(|i| (-((i as f64 - REACH as f64) / 2.0).powi(2) / 2.0).exp())
        .collect();
    let total: f64 = weights.iter().sum();
    let pass = |source: &[f64], step: usize, along: fn(usize) -> usize| -> Vec<f64> {
        (0..HEAT * HEAT)
            .map(|i| {
                let at = along(i);
                weights
                    .iter()
                    .enumerate()
                    .filter_map(|(k, w)| {
                        let to = (at + k).checked_sub(REACH).filter(|&t| t < HEAT)?;
                        Some(w * source[i + to * step - at * step])
                    })
                    .sum::<f64>()
                    / total
            })
            .collect()
    };
    let source: Vec<f64> = heat.iter().map(|&v| f64::from(v)).collect();
    let across = pass(&source, 1, |i| i % HEAT);
    pass(&across, HEAT, |i| i / HEAT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn prediction(face: &Rect, score: f64) -> Landmarks {
        let corners = face.corners();
        std::array::from_fn(|i| Landmark {
            at: corners[i % 4],
            score,
        })
    }

    #[test]
    fn a_confident_face_uses_one_crop_with_the_expected_framing() {
        let region = Rect::new(20.0, 10.0, 220.0, 210.0);
        for (framing, side) in [(Framing::HeadAndShoulders, 90.0), (Framing::Head, 130.0)] {
            let calls = AtomicUsize::new(0);
            initial(&region, framing, |face| {
                calls.fetch_add(1, Ordering::Relaxed);
                assert!((face.w() - side).abs() < 1e-8);
                assert!((face.cy() - 120.0).abs() < 1e-8);
                prediction(face, 0.9)
            });
            assert_eq!(calls.into_inner(), 1);
        }
    }

    #[test]
    fn uncertain_framing_searches_all_crops_once_in_the_original_tie_order() {
        let region = Rect::new(0.0, 0.0, 200.0, 200.0);
        let first = Rect::new(55.0, 25.0, 145.0, 115.0);
        for (framing, score, offset) in [
            (Framing::Unknown, 0.9, 0.0),
            (Framing::HeadAndShoulders, 0.5, 0.0),
            (Framing::Head, 0.9, 28.0),
        ] {
            let calls = AtomicUsize::new(0);
            let best = initial(&region, framing, |face| {
                calls.fetch_add(1, Ordering::Relaxed);
                let mut marks = prediction(face, score);
                if face.cy() > 100.0 {
                    marks[0].at.x -= offset;
                }
                marks
            });
            assert_eq!(calls.into_inner(), 4);
            assert_eq!(best, prediction(&first, score));
        }
    }

    #[test]
    fn decoding_finds_a_gaussians_subpixel_centre() {
        let centre = dvec2(30.3, 20.7);
        let heat: Vec<f32> = (0..HEAT * HEAT)
            .map(|i| {
                let d = dvec2((i % HEAT) as f64, (i / HEAT) as f64) - centre;
                (-d.length_squared() / 8.0).exp() as f32
            })
            .collect();
        let (at, score) = decode(&heat);
        assert!(at.distance(centre) < 0.01, "{at}");
        assert!((score - (-0.0225f64).exp()).abs() < 1e-6, "{score}");
    }

    #[test]
    fn a_crop_maps_its_heatmap_back_onto_the_picture() {
        let dot = (131, 76);
        let picture = Grid::from_fn(
            200,
            300,
            |y, x| {
                if (y, x) == dot { [255; 3] } else { [0; 3] }
            },
        );
        let crop = Crop {
            centre: dvec2(110.0, 95.0),
            side: 512.0,
        };
        let input = crop.sample(&picture);
        let brightest = (0..INPUT * INPUT)
            .max_by(|&a, &b| input.data[a].total_cmp(&input.data[b]))
            .unwrap_or_default();
        let heat = dvec2((brightest % INPUT) as f64, (brightest / INPUT) as f64) / 4.0;
        assert_eq!(crop.picture_point(heat), dvec2(dot.1 as f64, dot.0 as f64));
    }

    #[test]
    fn the_flip_average_swaps_mirrored_points_and_shifts_right() {
        let plane = |c: usize| (0..4).map(move |x| (10 * c + x) as f32);
        let heat = Map {
            c: CHANNELS,
            h: 1,
            w: 4,
            data: vec![0.0; CHANNELS * 4],
        };
        let flipped = Map {
            data: (0..CHANNELS).flat_map(plane).collect(),
            ..heat
        };
        let averaged = averaged(heat, &flipped);
        assert_eq!(averaged.plane(0), [21.5, 21.5, 21.0, 20.5]);
        assert_eq!(averaged.plane(2), [11.5, 11.5, 11.0, 10.5]);
    }

    fn landmarker() -> FaceLandmarker {
        let path = std::env::var("CATCHLIGHT_HRNETV2").expect("CATCHLIGHT_HRNETV2");
        FaceLandmarker::from_safetensors(&std::fs::read(path).expect("weights"))
            .expect("weights load")
    }

    #[test]
    #[ignore = "needs the HRNetV2 weights; set CATCHLIGHT_HRNETV2 to model.safetensors"]
    fn the_network_matches_the_pytorch_reference() {
        const ARGMAX: [usize; CHANNELS] = [
            3655, 1024, 768, 768, 1792, 3132, 3316, 3198, 3608, 3718, 2776, 2480, 2862, 2796, 2544,
            2605, 2604, 2542, 3606, 2763, 2543, 2906, 2698, 3259, 3444, 3066, 3445, 2908,
        ];
        const MAX: [f32; CHANNELS] = [
            0.059289, 0.018825, 0.028864, 0.176241, 0.162327, 0.120383, 0.103603, 0.077221,
            0.049751, 0.060749, 0.064632, 0.160507, 0.07047, 0.046562, 0.288103, 0.097659,
            0.176865, 0.057507, 0.106739, 0.132068, 0.046794, 0.04414, 0.181286, 0.005714,
            0.013918, 0.004371, 0.008159, 0.02801,
        ];
        const MEAN_ABS: f32 = 0.00440335;
        const SAMPLES: [(usize, usize, usize, f32); 5] = [
            (0, 0, 0, 8.7e-05),
            (5, 10, 20, 0.003678),
            (13, 32, 32, 0.002011),
            (27, 63, 63, 4.3e-05),
            (20, 47, 3, 0.001128),
        ];
        let n = INPUT * INPUT;
        let input = Map {
            c: 3,
            h: INPUT,
            w: INPUT,
            data: (0..3 * n)
                .map(|i| {
                    let (c, y, x) = ((i / n) as f64, (i % n / INPUT) as f64, (i % INPUT) as f64);
                    ((0.05 * x * (c + 1.0) + 0.031 * y).sin()
                        * (0.017 * y * (c + 2.0) - 0.011 * x).cos()) as f32
                })
                .collect(),
        };
        let heat = landmarker().net.run(&input);
        assert_eq!((heat.c, heat.h, heat.w), (CHANNELS, HEAT, HEAT));
        let mut worst = 0.0f32;
        for c in 0..CHANNELS {
            let plane = heat.plane(c);
            let peak = (0..plane.len())
                .max_by(|&a, &b| plane[a].total_cmp(&plane[b]))
                .unwrap_or_default();
            assert_eq!(peak, ARGMAX[c], "channel {c}");
            worst = worst.max((plane[peak] - MAX[c]).abs());
        }
        let mean_abs = heat.data.iter().map(|v| v.abs()).sum::<f32>() / heat.data.len() as f32;
        worst = worst.max((mean_abs - MEAN_ABS).abs());
        for (c, y, x, v) in SAMPLES {
            worst = worst.max((heat.plane(c)[y * HEAT + x] - v).abs());
        }
        println!("worst deviation {worst:e}");
        assert!(worst < 1e-4, "{worst}");
    }

    #[test]
    #[ignore = "needs the HRNetV2 weights; set CATCHLIGHT_HRNETV2 to model.safetensors"]
    fn lans_landmarks_match_the_reference_and_are_found_in_her_head() {
        const EXPECTED: [[f64; 3]; POINTS] = [
            [328.0, 404.37, 0.94],
            [379.42, 530.42, 1.02],
            [511.58, 615.83, 1.0],
            [644.63, 532.02, 1.02],
            [695.78, 411.64, 0.99],
            [358.94, 321.49, 0.88],
            [413.75, 307.21, 0.95],
            [469.17, 313.57, 0.96],
            [576.97, 306.97, 0.92],
            [629.31, 321.64, 0.84],
            [682.6, 344.0, 0.7],
            [357.23, 396.93, 0.94],
            [402.63, 375.26, 0.97],
            [455.68, 394.57, 0.94],
            [384.94, 432.95, 0.92],
            [414.1, 435.41, 0.96],
            [441.9, 430.86, 0.97],
            [570.83, 392.99, 0.96],
            [627.25, 375.77, 0.97],
            [668.59, 396.94, 0.96],
            [583.82, 430.47, 0.92],
            [611.69, 435.91, 0.96],
            [640.76, 433.4, 0.95],
            [510.71, 475.57, 1.0],
            [479.83, 537.28, 1.01],
            [511.24, 537.43, 0.99],
            [542.04, 537.66, 1.0],
            [511.26, 539.38, 1.01],
        ];
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/characters/lan/src_img.png"
        );
        let art = image::open(path).expect("lan's art").into_rgba8();
        let picture = Grid::from_fn(art.height() as usize, art.width() as usize, |y, x| {
            let [r, g, b, a] = art.get_pixel(x as u32, y as u32).0;
            let a = u32::from(a);
            [r, g, b].map(|v| ((u32::from(v) * a + 255 * (255 - a) + 127) / 255) as u8)
        });
        let face = Rect::new(291.26, 275.61, 732.44, 646.61);
        let landmarker = landmarker();
        let marks = landmarker.landmarks(&picture, &face);
        let head = Rect::new(180.0, 80.0, 840.0, 760.0);
        let found = landmarker.locate(&picture, &head);
        assert_eq!(
            landmarker.locate_framed(&picture, &head, Framing::Head),
            found
        );
        let drift = found
            .iter()
            .zip(&marks)
            .map(|(a, b)| a.at.distance(b.at))
            .fold(0.0, f64::max);
        println!("locate drift {drift:.2} px");
        assert!(drift < 5.0, "locate drifts {drift} px");
        let (mut far, mut off) = (0.0f64, 0.0f64);
        for (mark, [x, y, score]) in marks.iter().zip(EXPECTED) {
            far = far.max(mark.at.distance(dvec2(x, y)));
            off = off.max((mark.score - score).abs());
        }
        println!("worst {far:.3} px, {off:.3} in score");
        assert!(far < 1.0 && off < 0.03, "{far} px, {off}");
    }

    #[test]
    #[ignore = "timing; needs the HRNetV2 weights (CATCHLIGHT_HRNETV2) and a release build"]
    fn a_forward_pass_takes_a_quarter_second() {
        let net = landmarker().net;
        let input = Map {
            c: 3,
            h: INPUT,
            w: INPUT,
            data: vec![0.1; 3 * INPUT * INPUT],
        };
        net.run(&input);
        let start = std::time::Instant::now();
        for _ in 0..5 {
            net.run(&input);
        }
        let each = start.elapsed().as_secs_f64() / 5.0;
        println!("{each:.3} s per forward pass");
        assert!(each < 0.25, "{each} s");
    }
}
