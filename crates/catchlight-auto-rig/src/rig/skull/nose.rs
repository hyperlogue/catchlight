//! The nose from the front. A nose is drawn as a stroke of its bridge and marks
//! at its nostrils, which a turn would squeeze, each by the depth at its place.
//! As far as the two sides of a face get alike, each keeps its shape instead and
//! lies about the middle line.

use glam::{DVec2, dvec2};

use super::{Look, On, Skull};
use crate::grid::Mask;
use crate::ops::label::label;
use crate::ops::math::interp;
use crate::rig::frame::mean;
use crate::rig::layers::{Layer, Rect};

/// How far off the skin the colour of a mark is at least, in levels.
const OFF: f32 = 14.0;
/// The share of the largest mark below which one is a speck.
const SPECK: usize = 30;
/// How much taller than wide the stroke of a bridge is at least.
const TALL: f64 = 1.5;

/// Marks that lie side by side, by their upper and their lower end.
#[derive(Debug, Clone)]
struct Piece {
    /// The rows of the ends in the aligned frame.
    rows: [f64; 2],
    /// Where they lie on the straight head, and how far to the right of its
    /// middle line.
    at: [DVec2; 2],
    off: [f64; 2],
}

/// From top to bottom.
#[derive(Debug, Clone)]
pub(super) struct Nose(Vec<Piece>);

/// The places of each mark on `nose` that stands out from `skin`.
fn marks(nose: &Layer, skin: &Layer) -> Vec<Vec<DVec2>> {
    let on = Mask::from_fn(nose.alpha.h(), nose.alpha.w(), |y, x| {
        let at = skin.to_texel(nose.centre(y, x)).floor();
        let (h, w) = skin.image.shape();
        let within = at.min_element() >= 0.0 && at.x < w as f64 && at.y < h as f64;
        let under = if within {
            skin.image[(at.y as usize, at.x as usize)]
        } else {
            [0; 4]
        };
        let own = nose.image[(y, x)];
        let off = (0..3).map(|c| own[c].abs_diff(under[c])).max();
        nose.alpha[(y, x)] * f32::from(off.unwrap_or(0)) > OFF
    });
    let found = label(&on, true);
    let mut marks = vec![Vec::new(); found.count];
    for (y, x) in on.points() {
        marks[found.map[(y, x)] as usize - 1].push(nose.centre(y, x));
    }
    let most = marks.iter().map(Vec::len).max().unwrap_or(0);
    marks.retain(|mark| SPECK * mark.len() > most);
    marks
}

impl Nose {
    /// Missing where the head stays as it is drawn, or nothing stands out.
    pub fn read(head: &Skull, nose: &Layer, skin: &Layer) -> Option<Self> {
        let even = head.even.as_ref()?;
        let straight = |p: DVec2| head.straight_at(head.seen(p), On::Nose);
        // Each with the rows it takes in the drawing.
        let mut found: Vec<(Rect, Vec<DVec2>)> = marks(nose, skin)
            .into_iter()
            .map(|mark| {
                let drawn: Vec<_> = mark.iter().map(|&p| head.roll.to_aligned(p)).collect();
                let on = mark
                    .iter()
                    .map(|&p| even.place(head, straight(p), On::Nose));
                (Rect::of(&drawn), on.collect())
            })
            .collect();
        found.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0));
        let mut pieces: Vec<(Rect, Vec<DVec2>)> = Vec::new();
        for (drawn, on) in found {
            match pieces.last_mut() {
                Some(last) if drawn.y0 <= last.0.y1 => {
                    last.0 = last.0.union(&drawn);
                    last.1.extend(on);
                }
                _ => pieces.push((drawn, on)),
            }
        }
        let piece = |(drawn, on): (Rect, Vec<DVec2>)| {
            let bounds = Rect::of(&on);
            // The bridge runs straight down. A mark at a nostril has a slant of
            // its own.
            let slant = if bounds.h() > TALL * bounds.w() {
                let middle = mean(on.iter().copied());
                let off = on.iter().map(|&p| p - middle);
                let [along, across] =
                    off.fold([0.0; 2], |[a, b], p| [a + p.y * p.y, b + p.x * p.y]);
                across / along.max(1e-9)
            } else {
                0.0
            };
            let middle = bounds.cx() - even.middle();
            let half = 0.5 * slant * bounds.h();
            let rows = [drawn.y0, drawn.y1];
            Piece {
                rows,
                at: rows.map(|y| straight(head.roll.to_canvas(dvec2(drawn.cx(), y)))),
                off: [middle - half, middle + half],
            }
        };
        let pieces: Vec<_> = pieces.into_iter().map(piece).collect();
        (!pieces.is_empty()).then_some(Self(pieces))
    }
}

impl Skull {
    /// The rows between which each piece of the nose keeps its shape, in the
    /// aligned frame.
    pub fn nose_rows(&self) -> Vec<f64> {
        let pieces = self.nose_drawn.iter().flat_map(|nose| &nose.0);
        pieces.flat_map(|piece| piece.rows).collect()
    }

    /// Where a place of the nose goes.
    pub fn nose(&self, p: DVec2, look: Look) -> DVec2 {
        let turned = self.turned(p, look, On::Nose);
        let share = self.evened(look.yaw);
        let Some(nose) = self.nose_drawn.as_ref().filter(|_| share > 0.0) else {
            return turned;
        };
        let by = nose.0.iter().flat_map(|piece| {
            [0, 1].map(|end| {
                let at = piece.at[end];
                let to = at - dvec2(piece.off[end] * share, 0.0);
                let from = self.seen_at(at, self.rest, On::Nose);
                self.step(self.seen_at(to, look, On::Nose) - from)
            })
        });
        let (x, y): (Vec<_>, Vec<_>) = by.map(|by| (by.x, by.y)).unzip();
        let (row, rows) = (self.roll.to_aligned(p).y, self.nose_rows());
        let whole = p + dvec2(interp(row, &rows, &x), interp(row, &rows, &y));
        turned.lerp(whole, share)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::head;
    use super::*;
    use crate::grid::Rgba8;

    /// A nose on a head drawn turned: a stroke that leans and lies off the middle
    /// line, and a nostril below it.
    fn drawn(head: &Skull) -> (Layer, Layer) {
        let place = [120.0, 90.0, 60.0, 60.0];
        let sheet = |on: &dyn Fn(DVec2) -> bool| {
            let image = Rgba8::from_fn(240, 240, |y, x| {
                let p = dvec2(place[0], place[1]) + (dvec2(x as f64, y as f64) + 0.5) / 4.0;
                if on(head.straight_at(head.seen(p), On::Nose)) {
                    [90, 50, 40, 255]
                } else {
                    [230, 190, 170, 255]
                }
            });
            Layer::new("nose", place, image)
        };
        let nose = sheet(&|p| {
            let stroke = (0.12..0.4).contains(&p.y) && (p.x - 0.05 - 0.2 * p.y).abs() < 0.015;
            stroke || (p - dvec2(0.1, 0.5)).length() < 0.03
        });
        (nose, sheet(&|_| false))
    }

    #[test]
    fn from_the_front_the_bridge_runs_down_the_middle_and_keeps_its_width() {
        for yaw in [-20.0, 20.0] {
            let mut head = head(yaw).0;
            let (nose, skin) = drawn(&head);
            // The middle and the width of the paint in some rows of the drawing.
            let shown = |head: &Skull, look: Look| {
                [105.0, 109.0, 113.0, 121.0].map(|y| {
                    let row = (0..600).map(|i| dvec2(120.0 + 0.1 * f64::from(i), y));
                    let on = row.filter(|&p| {
                        let at = nose.to_texel(p);
                        nose.image[(at.y as usize, at.x as usize)][0] < 100
                    });
                    let to: Vec<_> = on.map(|p| head.seen(head.nose(p, look)).x).collect();
                    let ends = [to[0], to[to.len() - 1]];
                    (f64::midpoint(ends[0], ends[1]), ends[1] - ends[0])
                })
            };
            let (rest, front) = (head.rest, Look::default());
            head.nose_drawn = None;
            let (still, own) = (shown(&head, rest), shown(&head, front));
            head.nose_drawn = Nose::read(&head, &nose, &skin);
            assert_eq!(head.nose_rows().len(), 4);
            assert_eq!(shown(&head, rest), still);
            let middle = head.even.as_ref().unwrap().middle();
            for (((x, wide), (_, drawn)), (off, _)) in
                shown(&head, front).into_iter().zip(still).zip(own)
            {
                assert!((x - middle).abs() < 0.015, "{yaw} {x}");
                assert!((wide / drawn - 1.0).abs() < 1e-6, "{yaw} {wide} {drawn}");
                assert!((off - middle).abs() > 0.03, "{yaw} {off}");
            }
        }
    }
}
