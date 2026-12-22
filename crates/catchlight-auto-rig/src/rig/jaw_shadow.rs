use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::layers::{Layer, Rect, SOLID, Stack};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace, smoothstep};

/// A cast cut to the neck's width uncovers one side of the neck once it
/// slides after the chin. Continue both sides, at their depth below the jaw.
pub fn with_wide_cast(mut stack: Stack) -> Stack {
    let wide = stack.position("face-shadow").and_then(|at| {
        let (neck, face) = (stack.get("neck")?, stack.get("face")?);
        let cast = &stack.layers[at];
        let masked = cast.masks.contains(&neck.name);
        Some((
            at,
            widened(cast, &neck.bbox(SOLID)?, face).filter(|_| masked)?,
        ))
    });
    if let Some((at, wide)) = wide {
        stack.layers[at] = wide;
    }
    stack
}

pub(super) const CHEST: &str = "face-shadow-chest";

/// The torso is drawn over the neck, so a cast clipped to the neck stops
/// where the two meet. A second copy over the torso takes the shadow on down
/// the chest as the head nods. It covers the neck too, where it can take over
/// from the first, so no light shows through the torso's soft edge.
pub fn with_chest_cast(stack: Stack) -> Stack {
    let Stack { world, mut layers } = stack;
    let stack = Stack {
        world,
        layers: Vec::new(),
    };
    let found = (|| {
        let cast = layers.iter().find(|l| l.tag == "face-shadow")?;
        let chest = layers
            .iter()
            .position(|l| l.tag == "topwear" && l.name == "torso")?;
        let plain = layers[chest].masks.is_empty() && layers[chest].opacity == 1.0;
        (plain && cast.masks == ["neck"] && layers[chest].rank > cast.rank).then(|| {
            let mut copy = cast.clone();
            copy.name = format!("{}-chest", cast.name);
            CHEST.clone_into(&mut copy.tag);
            copy.masks = vec![layers[chest].name.clone()];
            if !inked(cast) {
                copy.masks.push("neck".to_owned());
            }
            (chest, copy)
        })
    })();
    if let Some((chest, copy)) = found {
        layers.insert(chest + 1, copy);
    }
    Stack::new(stack.world, layers)
}

/// Ink this dark would turn grey halfway through a crossfade.
fn inked(cast: &Layer) -> bool {
    let ink = |&&[r, g, b, a]: &&[u8; 4]| a > 127 && r.max(g).max(b) < 110;
    let cells = cast.image.data();
    cells.iter().filter(ink).count() * 50 > cells.len()
}

fn widened(cast: &Layer, neck: &Rect, face: &Layer) -> Option<Layer> {
    let scale = cast.texels_per_unit();
    let [x, y, w, h] = cast.place;
    let reach = 0.5 * neck.w();
    let texels = |gap: f64| (gap * scale.x).ceil().max(0.0) as usize;
    let (left, right) = (
        texels(x - (neck.x0 - reach)),
        texels(neck.x1 + reach - (x + w)),
    );
    let (rows, cols) = cast.image.shape();
    let painted = |c: &usize| (0..rows).any(|r| cast.image[(r, *c)][3] > 0);
    let (first, last) = ((0..cols).find(painted)?, (0..cols).rfind(painted)?);
    // Step in from the cut, whose texels thin out.
    let inset = (cols / 20).max(1);
    let (first, last) = (first + inset, last.checked_sub(inset)?);
    if left + right == 0 || first >= last {
        return None;
    }
    let bounds = face.bbox(SOLID)?;
    let jaw = |column: f64| {
        let x = column.clamp(bounds.x0 + 1.0, bounds.x1 - 1.0);
        let step = 1.0 / face.texels_per_unit().y;
        let mut at = bounds.y1;
        while at > bounds.y0 && face.sample(dvec2(x, at)) < SOLID {
            at -= step;
        }
        at
    };
    let canvas = |column: usize| x + (column as f64 + 0.5 - left as f64) / scale.x;
    let lift =
        |column: usize, edge: usize| (jaw(canvas(left + edge)) - jaw(canvas(column))) * scale.y;
    let outside = (0..left + first).map(|c| (c, first));
    let outside = outside.chain((left + last + 1..left + cols + right).map(|c| (c, last)));
    let lifts: Vec<(usize, usize, f64)> =
        outside.map(|(c, edge)| (c, edge, lift(c, edge))).collect();
    let top = lifts
        .iter()
        .fold(0.0, |top, lift| lift.2.max(top))
        .ceil()
        .min(rows as f64) as usize;
    let mut image = cast.image.pad(top, 0, left, right, [0; 4]);
    for (column, edge, lift) in lifts {
        for row in 0..rows + top {
            let from = row as f64 - top as f64 + lift;
            let inside = from >= 0.0 && from < rows as f64;
            image[(row, column)] = if inside {
                cast.image[(from as usize, edge)]
            } else {
                [0; 4]
            };
        }
    }
    Some(Layer {
        place: [
            x - left as f64 / scale.x,
            y - top as f64 / scale.y,
            w + (left + right) as f64 / scale.x,
            h + top as f64 / scale.y,
        ],
        alpha: image.alpha_unit(),
        image,
        ..cast.clone()
    })
}

/// Lower envelope of the face in the head's aligned frame, with the shadow
/// evaluated at the neck's columns. A rotated V-shaped chin slides across the
/// receiver and changes the local cast height on either side.
pub(super) struct Jaw {
    xs: Vec<f64>,
    ys: Vec<f64>,
    chin: usize,
}

impl Jaw {
    pub(super) fn measure(face: &Layer, a: &Anchors) -> Option<Self> {
        let xs = linspace(a.face.x0, a.face.x1, 97);
        let mut low = vec![f64::NEG_INFINITY; xs.len()];
        let step = xs[1] - xs[0];
        if step <= 0.0 {
            return None;
        }
        for p in a.roll.solid_points(face) {
            if p.y < a.eye_y {
                continue;
            }
            let column = ((p.x - xs[0]) / step)
                .round()
                .clamp(0.0, (xs.len() - 1) as f64) as usize;
            low[column] = low[column].max(p.y);
        }
        let (cols, rows): (Vec<_>, Vec<_>) = xs
            .iter()
            .copied()
            .zip(low)
            .filter(|(_, y)| y.is_finite())
            .unzip();
        if cols.len() < 5 {
            return None;
        }
        let ys: Vec<_> = xs.iter().map(|&x| interp(x, &cols, &rows)).collect();
        let ys = gaussian_1d(&ys, 1.1, Edge::Nearest);
        let chin = ys.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?.0;
        Some(Self { xs, ys, chin })
    }

    pub(super) fn height(&self, x: f64) -> f64 {
        interp(x, &self.xs, &self.ys)
    }

    pub(super) fn project(
        &self,
        points: &[DVec2],
        follow: impl Fn(DVec2) -> DVec2,
        stretch: f64,
    ) -> Vec<DVec2> {
        let turned: Vec<_> = self
            .xs
            .iter()
            .zip(&self.ys)
            .map(|(&x, &y)| follow(dvec2(x, y)))
            .collect();
        // Keep the point of the painted V under the moving chin. Sliding
        // only partway leaves a second corner in the cast on sharp jaws.
        let drift = turned[self.chin].x - self.xs[self.chin];
        // At a deep turn the far jaw can overlap in projection. Only its
        // lowest point at the receiving column casts the visible edge.
        let bottom = |x: f64| {
            let mut lowest = f64::NEG_INFINITY;
            for pair in turned.windows(2) {
                let [p, q] = [pair[0], pair[1]];
                if x >= p.x.min(q.x) && x <= p.x.max(q.x) && (q.x - p.x).abs() > 1e-8 {
                    lowest = lowest.max(p.y + (q.y - p.y) * (x - p.x) / (q.x - p.x));
                }
            }
            if lowest.is_finite() {
                lowest
            } else {
                turned
                    .iter()
                    .min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs()))
                    .map_or(turned[self.chin].y, |p| p.y)
            }
        };
        // A near-vertical jaw can cross one grid column several times.
        // Sample displacement across the column so a small head-fit change
        // cannot switch the whole shadow between two distant intersections.
        // The shadow lattice is row-major, rotated into the aligned frame.
        let width = match points {
            [a, b, ..] => a.distance(*b),
            _ => 0.0,
        };
        let projected = |x: f64| {
            let edge = bottom(x);
            if width == 0.0 {
                return edge;
            }
            let slope = (bottom(x + width * 0.5) - bottom(x - width * 0.5)).abs() / width;
            let blend = smoothstep(slope - 1.0);
            if blend == 0.0 {
                return edge;
            }
            // Average only the motion. A rigid translation must leave the
            // painted depth intact even where the rest contour is steep.
            const TAPS: usize = 16;
            let mean = (0..TAPS)
                .map(|i| {
                    let sample = x + width * ((i as f64 + 0.5) / TAPS as f64 - 0.5);
                    bottom(sample) - self.height(sample - drift)
                })
                .sum::<f64>()
                / TAPS as f64
                + self.height(x - drift);
            edge + (mean - edge) * blend
        };
        points
            .iter()
            .map(|p| {
                let x = p.x + drift;
                dvec2(x, projected(x) + (p.y - self.height(p.x)) * stretch)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fold_near_a_column_does_not_pop_the_shadow() {
        let jaw = Jaw {
            xs: vec![0., 1., 2., 3., 4.],
            ys: vec![0., 1., 12., 15., 18.],
            chin: 4,
        };
        let at = [dvec2(1.0, 14.), dvec2(2.0, 14.)];
        let cast = |edge| {
            jaw.project(
                &at,
                |p| {
                    if p.x == 2.0 { dvec2(edge, p.y) } else { p }
                },
                1.0,
            )
        };
        let (a, b) = (cast(0.99), cast(1.01));
        assert!(a[0].distance(b[0]) < 0.25);
        let delta = dvec2(4., -3.);
        for (rest, moved) in at.into_iter().zip(jaw.project(&at, |p| p + delta, 1.0)) {
            assert!(moved.distance(rest + delta) < 1e-9);
        }
    }

    #[test]
    fn shadow_depth_is_measured_at_the_receiving_column() {
        let jaw = Jaw {
            xs: vec![0.0, 10.0, 20.0],
            ys: vec![10.0, 20.0, 10.0],
            chin: 1,
        };
        let at = [dvec2(6.0, 19.0), dvec2(14.0, 20.0)];
        assert_eq!(jaw.project(&at, |p| p, 1.0), at);
        let delta = dvec2(4.0, -3.0);
        let result = jaw.project(&at, |p| p + delta, 0.75);
        for (i, p) in result.iter().enumerate() {
            let x = at[i].x + delta.x;
            let home = 20.0 - (at[i].x - 10.0).abs();
            let turned = 17.0 - (x - 14.0).abs();
            let expected = dvec2(x, turned + 0.75 * (at[i].y - home));
            assert!(expected.distance(*p) < 1e-9);
        }
    }
}
