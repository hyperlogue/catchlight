//! Reading the face detector's output: one box per anchor, of which the
//! best-scored cluster is the face.

use glam::Vec2;

use crate::roi::Roi;

/// The detector's square input, in pixels; its regressions are in this unit.
pub const INPUT: usize = 128;
/// Each anchor regresses a box and six keypoints.
const VALUES: usize = 16;
/// `(cells per side, anchors per cell)`, in output order.
const LAYERS: [(usize, usize); 2] = [(16, 2), (8, 6)];
pub const ANCHORS: usize = 16 * 16 * 2 + 8 * 8 * 6;

const MIN_SCORE: f32 = 0.5;
/// Boxes overlapping the best one by more than this are the same face.
const SAME_FACE_IOU: f32 = 0.3;

/// A face in letterbox coordinates, 0..1 across the detector's input.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Candidate {
    min: Vec2,
    max: Vec2,
    right_eye: Vec2,
    left_eye: Vec2,
    score: f32,
}

impl Candidate {
    fn area(&self) -> f32 {
        let size = (self.max - self.min).max(Vec2::ZERO);
        size.x * size.y
    }

    fn iou(&self, other: &Self) -> f32 {
        let overlap = (self.max.min(other.max) - self.min.max(other.min)).max(Vec2::ZERO);
        let shared = overlap.x * overlap.y;
        let union = self.area() + other.area() - shared;
        if union > 0.0 { shared / union } else { 0.0 }
    }
}

fn anchor_centers() -> impl Iterator<Item = Vec2> {
    LAYERS.into_iter().flat_map(|(cells, per_cell)| {
        (0..cells * cells).flat_map(move |cell| {
            let center =
                (Vec2::new((cell % cells) as f32, (cell / cells) as f32) + 0.5) / cells as f32;
            std::iter::repeat_n(center, per_cell)
        })
    })
}

/// The face the detector saw in a letterboxed `frame`, as the rectangle the
/// landmark model wants: half again as large as the detected box and turned
/// to level the eyes. `None` when no anchor is confident.
pub fn face(regressors: &[f32], logits: &[f32], letterbox: Roi) -> Option<Roi> {
    if regressors.len() != ANCHORS * VALUES || logits.len() != ANCHORS {
        return None;
    }
    let unit = INPUT as f32;
    let candidates: Vec<Candidate> = anchor_centers()
        .zip(regressors.as_chunks::<VALUES>().0)
        .zip(logits)
        .filter_map(|((anchor, r), &logit)| {
            let score = 1.0 / (1.0 + (-logit.clamp(-100.0, 100.0)).exp());
            if score < MIN_SCORE {
                return None;
            }
            let center = Vec2::new(r[0], r[1]) / unit + anchor;
            let half = Vec2::new(r[2], r[3]) / unit / 2.0;
            Some(Candidate {
                min: center - half,
                max: center + half,
                right_eye: Vec2::new(r[4], r[5]) / unit + anchor,
                left_eye: Vec2::new(r[6], r[7]) / unit + anchor,
                score,
            })
        })
        .collect();
    let best = *candidates
        .iter()
        .max_by(|a, b| a.score.total_cmp(&b.score))?;

    // The boxes agreeing with the best one, averaged by their scores.
    let mut total = 0.0;
    let mut sum = [Vec2::ZERO; 4];
    for c in candidates
        .iter()
        .filter(|c| c.iou(&best) > SAME_FACE_IOU || **c == best)
    {
        total += c.score;
        for (acc, v) in sum.iter_mut().zip([c.min, c.max, c.right_eye, c.left_eye]) {
            *acc += v * c.score;
        }
    }
    let [min, max, right_eye, left_eye] = sum.map(|v| v / total);

    let to_frame = |p: Vec2| letterbox.to_frame(p - 0.5);
    let eyes = to_frame(left_eye) - to_frame(right_eye);
    Some(Roi {
        center: to_frame((min + max) / 2.0),
        size: (max - min) * letterbox.size * 1.5,
        rotation: eyes.y.atan2(eyes.x),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_anchor_grid_matches_the_model_output() {
        assert_eq!(anchor_centers().count(), ANCHORS);
    }

    #[test]
    fn a_confident_anchor_becomes_a_levelled_enlarged_box() {
        let mut regressors = vec![0.0; ANCHORS * VALUES];
        let mut logits = vec![-10.0; ANCHORS];
        // The first anchor sits at (1/32, 1/32) of the input.
        logits[0] = 10.0;
        regressors[..8].copy_from_slice(&[32.0, 32.0, 16.0, 32.0, 24.0, 28.0, 40.0, 28.0]);
        let letterbox = Roi {
            center: Vec2::new(320.0, 240.0),
            size: Vec2::splat(640.0),
            rotation: 0.0,
        };
        let roi = face(&regressors, &logits, letterbox).unwrap();
        assert!((roi.center - Vec2::new(180.0, 100.0)).length() < 1e-3);
        assert!((roi.size - Vec2::new(120.0, 240.0)).length() < 1e-3);
        assert!(roi.rotation.abs() < 1e-6);
    }
}
