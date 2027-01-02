//! The lids of an eye, and all that moves with them.

use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::eyes::{brow_inner, cheek_raise, param};
use super::turn::aligned;
use super::{Builder, ENDS, Rig, UNIT};
use crate::ops::math::{Polynomial, linspace, smoothstep};
use crate::rig::expr::{self, Profile};
use crate::rig::frame::{Anchors, Eye, Roll};
use crate::rig::lash::{Closure, FOLDS, Smiling, Stroke};
use crate::rig::lash_paint::{self, FINS, SHUT};
use crate::rig::layers::{Layer, Rect, Stack};
use crate::rig::lid_paint::{self, Fold};
use crate::rig::parts::{Detail, band_mesh, row_mesh};
use crate::rig::response::Trail;
use crate::rig::tree::{Axis, Deform, Fade, Param, Part};

/// What shuts to the line along with the lash, how much of its height is left
/// then, and whether it fades out by then.
const ALONG: [(&str, f64, bool); 3] = [
    ("eye-aperture", 0.0, false),
    ("eyelash-shadow", 0.88, true),
    ("eye-corner", 0.88, true),
];
/// The `eye_*_open` value of the widest eye; 1 is the drawing.
pub(super) const WIDE: f64 = 1.2;
/// How far the upper and lower lids part past the drawing at the widest,
/// at the eye's middle, as shares of the opening's height.
const WIDE_PART: [f64; 2] = [0.22, 0.08];
/// How much of the opening a full squint closes, and how far above the shut line
/// the lids come together then, as both of them move.
const SQUINT: f64 = 0.45;
const SQUEEZE: f64 = 0.24;
/// How far a raised cheek pushes the lower lid of an open eye up, as a share of
/// the opening's height.
const CHEEK: f64 = 0.13;
/// How far a smile lets the outer corner of an open eye down, in the same.
const SMILE: f64 = 0.05;
/// How far sadness lets the outer corner of an open eye down, and the upper lid
/// beside it.
const SAD: [f64; 2] = [0.12, 0.24];
/// The share of its way to closing that the upper lid's inner end travels
/// with a full inner brow raise or frown.
const BROW: f64 = 0.21;
/// How the crease goes along with the lid: the share it goes of the way to an arch
/// over the shut line, the height of that arch in heights of the opening, and the
/// shares it takes of how a mood bends the shut line and the open lid.
const CREASE: [f64; 4] = [0.65, 0.1, 0.5, 0.8];
/// How far it lies above the lash of an eye that smiles as it is shut, in widths of
/// that and in heights of the opening, and from where to where along it at least.
const CLEAR: [f64; 2] = [0.04, 0.14];
const COVERS: [f64; 2] = [0.2, 0.93];
/// How far the eye is open when the lash of the shut one starts to show.
const HANDOVER: f64 = 0.34;
/// The openings at which the lash of the shut eye is posed on the way to that.
const MEETS: [f64; 5] = [0.0, 0.1, 0.2, HANDOVER, 1.0];
/// How far a lid that shuts takes the brow down and the cheek up, in heights of
/// the opening: at once, by and by, and more if it is squeezed shut.
const BROW_DOWN: [f64; 3] = [0.03, 0.05, 0.09];
const CHEEK_UP: [f64; 3] = [0.04, 0.0, 0.06];
/// How much higher an iris lies in an eye that was shut for long, in the same.
const IRIS_UP: f64 = 0.06;
/// The period in seconds and the damping of what follows by and by. Half of it is
/// there after a fifth of a second and all after one.
const SLOW: [f64; 2] = [6.0, 1.4];

/// The crease of a lid: from where to where it goes, and how low it lies at each x, but
/// for the bumps that it is drawn with.
struct Crease {
    ends: [f64; 2],
    y: Arc<dyn Fn(f64) -> f64 + Send + Sync>,
}

impl Crease {
    fn painted(fold: Fold) -> Self {
        Self {
            ends: fold.ends,
            y: Arc::new(move |x| fold.y(x)),
        }
    }

    fn drawn(line: &Profile) -> Self {
        let even = Polynomial::fit(&line.xs, &line.centre, 3);
        Self {
            ends: [line.xs[0], line.xs[line.xs.len() - 1]],
            y: Arc::new(move |x| even.at(x)),
        }
    }
}

/// How much of what only a shut eye has is there with it that far open.
fn shutness(open: f64) -> f64 {
    smoothstep((HANDOVER - open) / HANDOVER)
}

pub(super) fn smile(side: &str) -> Param {
    param(["eye", side, "smile"], [-1.0, 1.0], 0.0)
}

fn open(side: &str) -> Param {
    param(["eye", side, "open"], [0.0, WIDE], 1.0)
}

fn squint(side: &str) -> Param {
    param(["eye", side, "squint"], [0.0, 1.0], 0.0)
}

/// How one eye opens and shuts.
pub(super) struct Lids<'a> {
    pub(super) roll: Roll,
    pub(super) opening: Rect,
    pub(super) closure: Closure,
    stroke: Option<Arc<Stroke>>,
    stack: &'a Stack,
    pub(super) side: &'static str,
    pub(super) open: Param,
    squint: Param,
}

impl<'a> Lids<'a> {
    pub(super) fn of(stack: &'a Stack, a: &Anchors, eye: &Eye, side: &'static str) -> Self {
        let (closure, stroke) = lash_paint::shutting(stack, eye, side, &a.roll);
        Self {
            roll: a.roll,
            opening: eye.opening,
            closure,
            stroke: stroke.map(Arc::new),
            stack,
            side,
            open: open(side),
            squint: squint(side),
        }
    }

    pub(super) fn get(&self, kind: &str) -> Option<&'a Layer> {
        self.stack.get(&format!("{kind}-{}", self.side))
    }

    fn axis(&self, keys: &[f64]) -> [Axis; 1] {
        [Axis::new(&self.open, keys)]
    }

    /// For what is gone well before the lids meet.
    pub(super) fn fade(&self) -> Fade<'a> {
        let axis = self.axis(&[0.0, 0.15, 0.3, 0.45, 0.6, 1.0]);
        Fade::new(axis, |v| smoothstep((v[0] - 0.15) / 0.45))
    }

    /// `closing`, partly closed by the squint. Past the drawing the lids part
    /// wider, holding the corners where the lash meets the white's edge.
    fn squinted(&self, closing: Deform<'a>) -> Deform<'a> {
        let open = closing.axes.into_iter().next();
        let mut keys = open.map_or_else(|| UNIT.to_vec(), |axis| axis.keys);
        keys.push(WIDE);
        let axes = [
            Axis::new(&self.open, keys),
            Axis::new(&self.squint, [0.0, 0.5, 1.0]),
        ];
        let field = closing.field;
        let (roll, opening, closure) = (self.roll, self.opening, self.closure.clone());
        Deform::new(axes, move |points, v| {
            let open = v[0].min(1.0);
            let posed = field(points, &[open * (1.0 - SQUINT * v[1])]);
            let wide = ((v[0] - 1.0) / (WIDE - 1.0)).max(0.0);
            let squeezed = SQUEEZE * SQUINT * v[1] * open;
            if wide == 0.0 && squeezed == 0.0 {
                return posed;
            }
            let h = opening.h();
            points
                .iter()
                .zip(posed)
                .map(|(&p, q)| {
                    let a = roll.to_aligned(p);
                    let u = (a.x - opening.x0) / opening.w();
                    let middle = (4.0 * u * (1.0 - u)).clamp(0.0, 1.0);
                    let upper = smoothstep((closure.y(a.x) - a.y) / (0.3 * h) + 0.5);
                    let part = WIDE_PART[0] * upper - WIDE_PART[1] * (1.0 - upper);
                    let up = part * wide + squeezed;
                    let lifted = dvec2(a.x, a.y - up * h * middle);
                    q + roll.to_canvas(lifted) - p
                })
                .collect()
        })
    }

    fn profile(&self, layer: &Layer) -> Option<Profile> {
        let most = layer.alpha.data().iter().copied().fold(0.0, f32::max);
        let threshold = (f64::from(most) / 2.0).min(0.2);
        if threshold <= 0.01 {
            return None;
        }
        let bounds = self.roll.box_to_aligned(&layer.bbox(threshold.min(0.05))?);
        let step = (self.opening.w() / 90.0).max(0.2);
        expr::profile(layer, &self.roll, &bounds, step, threshold)
    }

    /// Takes a layer that looks as `drawn` onto the shut line, with `height` of its
    /// own left.
    fn closing(&self, drawn: Option<Profile>, height: f64) -> Deform<'a> {
        let closure = self.closure.clone();
        let shuts = Deform::aligned(self.roll, self.axis(&UNIT), move |points, v| {
            let mean = points.iter().map(|p| p.y).sum::<f64>() / points.len() as f64;
            let to = |p: &DVec2| {
                let middle = drawn.as_ref().map_or(mean, |drawn| drawn.centre_at(p.x));
                let shut = closure.y(p.x) + (p.y - middle) * height;
                dvec2(p.x, shut + (p.y - shut) * v[0])
            };
            points.iter().map(to).collect()
        });
        self.squinted(shuts)
    }

    /// Lets the crease of the lid follow it a part of the way.
    fn folding(&self, crease: &Crease) -> [Deform<'a>; 2] {
        let [from, to] = crease.ends;
        let (closure, y) = (self.closure.clone(), Arc::clone(&crease.y));
        let by = move |x: f64| {
            let x = x.clamp(from, to);
            CREASE[0] * (closure.over(x, CREASE[1]) - y(x))
        };
        let goes = by.clone();
        let shuts = aligned(self.roll, self.axis(&UNIT), move |p, v| {
            dvec2(p.x, p.y + goes(p.x) * (1.0 - v[0]))
        });

        // In a smile it goes along the lash, as far above it from end to end.
        let (closure, y) = (self.closure.clone(), Arc::clone(&crease.y));
        // That is from the line in its middle: its edges are not as smooth.
        let clear = CLEAR[0] * closure.width() + CLEAR[1] * self.opening.h();
        let clear = clear + closure.half(0.3, true);
        let covers = {
            let [a, b] = [from, to].map(|x| closure.inward(x));
            let [outer, inner] = [a.min(b).min(COVERS[0]), a.max(b).max(COVERS[1])];
            let ends = if a < b {
                [outer, inner]
            } else {
                [inner, outer]
            };
            ends.map(|inward| closure.line(true).at(inward))
        };
        let smiles = move |x: f64| {
            let x = x.clamp(from, to);
            let to = covers[0] + (x - from) / (to - from).max(1e-6) * (covers[1] - covers[0]);
            let shut = y(x) + by(x) + CREASE[2] * closure.mood(x, 1.0);
            dvec2(to - x, closure.line(true).y(to) - clear - shut)
        };
        let mood = self.mood([CREASE[2], CREASE[3]]);
        let bends = Deform::new(self.moods(), {
            let roll = self.roll;
            move |points, v| {
                let up = v[0].max(0.0) * (1.0 - v[1]);
                let moved = (mood.field)(points, v).into_iter().zip(points);
                moved
                    .map(|(to, &p)| {
                        let p = roll.to_aligned(p);
                        to + roll.to_canvas(p + up * smiles(p.x)) - roll.to_canvas(p)
                    })
                    .collect()
            }
        });
        [self.squinted(shuts), bends]
    }

    /// Lays a lash on a mesh that bends where its `stroke` does, and shuts it.
    fn shut(&self, part: &mut Part<'a>, stroke: &Arc<Stroke>) {
        let (xs, ys) = stroke.rows(&part.bounds(&self.roll));
        part.mesh = row_mesh(part.layer, &self.roll, &xs, &ys);
        let (stroke, closure) = (Arc::clone(stroke), self.closure.clone());
        let axis = self.axis(&FOLDS);
        let shuts = aligned(self.roll, axis, move |p, v| stroke.shuts(p, &closure, v[0]));
        part.deforms.push(self.squinted(shuts));
        if self.get(SHUT).is_some() {
            // The one painted over it is solid by then.
            let axis = self.axis(&[0.0, 0.04, 0.07, 0.1, 1.0]);
            let shows = |v: &[f64]| smoothstep((v[0] - 0.04) / 0.06);
            part.fades.push(Fade::new(axis, shows));
        }
    }

    /// Opens the lash that was painted for the shut eye, along with the one it
    /// was made from, and lets it take over while both still look alike. `rides`
    /// is what else moves the open one by then: the cheek, the mood and the brow.
    fn opens(&self, part: &mut Part<'a>, stroke: &Arc<Stroke>, rides: &[Deform<'a>; 3]) {
        let bounds = part.bounds(&self.roll);
        let xs = linspace(bounds.x0, bounds.x1, 97);
        let rows = |x| {
            let [top, bottom] = self.closure.room(x);
            [bounds.y0, top, bottom, bounds.y1].map(|y| y.clamp(bounds.y0, bounds.y1))
        };
        let ys: Vec<Vec<f64>> = (0..4)
            .map(|row| xs.iter().map(|&x| rows(x)[row]).collect())
            .collect();
        part.mesh = row_mesh(part.layer, &self.roll, &xs, &ys);

        let (roll, place) = (self.roll, self.opened(stroke));
        let drawn = place.clone();
        part.deforms
            .push(self.squinted(aligned(roll, self.axis(&MEETS), move |p, v| place(p, v[0]))));
        let from = move |p: DVec2| roll.to_canvas(drawn(roll.to_aligned(p), 1.0));
        let [raised, mood, frown] = rides
            .each_ref()
            .map(|ride| Self::riding(ride, from.clone()));
        // It lies thicker in a smile.
        let closure = self.closure.clone();
        let axes = [
            Axis::new(&smile(self.side), ENDS),
            Axis::new(&self.open, MEETS),
        ];
        let mood = Deform::new(axes, move |points, v| {
            let moved = (mood.field)(points, v).into_iter().zip(points);
            let by = v[0].max(0.0) * shutness(v[1]);
            moved
                .map(|(to, &p)| {
                    let p = roll.to_aligned(p);
                    let down = by * closure.swells(p);
                    to + roll.to_canvas(p + down * DVec2::Y) - roll.to_canvas(p)
                })
                .collect()
        });
        part.deforms.extend([raised, mood, frown]);

        let axis = self.axis(&[0.0, 0.1, 0.18, 0.26, HANDOVER, 1.0]);
        let shows = |v: &[f64]| smoothstep((HANDOVER - v[0]) / (HANDOVER - 0.1));
        part.fades.push(Fade::new(axis, shows));
    }

    /// Where a place of the shut lash goes with the eye that far open.
    fn opened(
        &self,
        stroke: &Arc<Stroke>,
    ) -> impl Fn(DVec2, f64) -> DVec2 + Clone + Send + Sync + use<> {
        let (closure, stroke) = (self.closure.clone(), Arc::clone(stroke));
        move |p, open| {
            let [top, bottom] = closure.room(p.x);
            let [crest, lid, _] = stroke.at(p.x);
            let [up, down] = [(top, crest), (bottom, lid)].map(|(a, b)| a + (b - a) * open);
            // Strands stand off it as far as before.
            let on = p.y.clamp(top, bottom);
            let t = (on - top) / (bottom - top).max(1e-6);
            dvec2(p.x, up + (down - up) * t + p.y - on)
        }
    }

    /// Lets the fins of the shut lash come out as the lids meet. Those of the shut
    /// line fold away as it starts to smile, and then those of a `smile` stand up,
    /// which their layer has where they are then.
    fn fins(
        &self,
        part: &mut Part<'a>,
        smiling: bool,
        stroke: &Arc<Stroke>,
        rides: &[Deform<'a>; 3],
    ) {
        let bounds = part.bounds(&self.roll);
        let xs = linspace(bounds.x0, bounds.x1, 65);
        let rows = |x| {
            let [top, bottom] = if smiling {
                self.closure.smile_edges(x)
            } else {
                self.closure.edges(x)
            };
            let up = f64::midpoint(bounds.y0, top);
            let down = f64::midpoint(bottom, bounds.y1);
            let rows = [bounds.y0, up, top, bottom, down, bounds.y1];
            rows.map(|y| y.clamp(bounds.y0, bounds.y1))
        };
        let ys: Vec<Vec<f64>> = (0..6)
            .map(|row| xs.iter().map(|&x| rows(x)[row]).collect())
            .collect();
        part.mesh = row_mesh(part.layer, &self.roll, &xs, &ys);

        // How far they are out, and what is left of that in a smile.
        let stand = move |smile: f64| {
            if smiling {
                (2.0 * smile - 1.0).clamp(0.0, 1.0)
            } else {
                (1.0 - 2.0 * smile).clamp(0.0, 1.0)
            }
        };
        let (roll, place) = (self.roll, self.opened(stroke));
        let off = {
            let closure = self.closure.clone();
            move |p: DVec2| lash_paint::off(&closure, p, smiling)
        };
        let root = {
            let closure = self.closure.clone();
            move |p: DVec2| lash_paint::root(&closure, p, smiling)
        };
        // The place on the edge of the shut stroke that it stands on.
        let foot = {
            let (closure, off, root) = (self.closure.clone(), off.clone(), root.clone());
            move |p: DVec2| {
                if smiling {
                    let x = root(p);
                    dvec2(x, closure.edges(x)[0])
                } else {
                    dvec2(p.x, p.y - off(p))
                }
            }
        };
        let opens = {
            let (closure, place, off, foot) = (
                self.closure.clone(),
                place.clone(),
                off.clone(),
                foot.clone(),
            );
            aligned(roll, self.axis(&MEETS), move |p, v| {
                let on = foot(p);
                let drawn = if smiling { closure.smiled(on) } else { on };
                let down = place(on, v[0]).y - drawn.y;
                let folded = 1.0 - shutness(v[0]) * stand(0.0);
                dvec2(p.x, p.y + down - folded * off(p))
            })
        };
        part.deforms.push(self.squinted(opens));

        let from = {
            let foot = foot.clone();
            move |p: DVec2| {
                let p = roll.to_aligned(p);
                roll.to_canvas(dvec2(root(p), place(foot(p), 1.0).y))
            }
        };
        let [raised, mood, frown] = rides
            .each_ref()
            .map(|ride| Self::riding(ride, from.clone()));
        let axes = [
            Axis::new(&smile(self.side), [-1.0, 0.0, 0.5, 1.0]),
            Axis::new(&self.open, MEETS),
        ];
        let closure = self.closure.clone();
        let turns = Deform::new(axes, move |points, v| {
            let moved = (mood.field)(points, v).into_iter().zip(points);
            let out = shutness(v[1]) * (stand(v[0]) - stand(0.0));
            let thick = shutness(v[1]) * v[0].max(0.0);
            moved
                .map(|(to, &p)| {
                    let p = roll.to_aligned(p);
                    let down = out * off(p) + thick * closure.swells(foot(p));
                    to + roll.to_canvas(p + down * DVec2::Y) - roll.to_canvas(p)
                })
                .collect()
        });
        part.deforms.extend([turns, raised, frown]);

        // Folded they are gone, or they would roughen the edge of the lash.
        let turning = if smiling {
            [-1.0, 0.0, 0.5, 0.55, 0.6, 0.65, 1.0]
        } else {
            [-1.0, 0.0, 0.35, 0.4, 0.45, 0.5, 1.0]
        };
        let axes = [
            Axis::new(&smile(self.side), turning),
            Axis::new(&self.open, [0.0, 0.1, 0.18, 0.26, HANDOVER, 1.0]),
        ];
        let shows =
            move |v: &[f64]| smoothstep(stand(v[0]) / 0.3) * smoothstep(shutness(v[1]) / 0.5);
        part.fades.push(Fade::new(axes, shows));
    }

    /// The edges of the upper and the lower lid of the open eye at `x`.
    fn edges(&self) -> impl Fn(f64) -> [f64; 2] + Clone + Send + Sync + use<> {
        let (stroke, opening) = (self.stroke.clone(), self.opening);
        move |x| {
            if let Some(stroke) = &stroke {
                let [_, upper, lower] = stroke.at(x);
                return [upper, lower];
            }
            let n = (2.0 * (x - opening.cx()) / opening.w()).clamp(-1.0, 1.0);
            let round = 0.3 * opening.h() * n * n;
            [opening.y0 + round, opening.y1 - round]
        }
    }

    /// How a raised cheek pushes the lower lid of the open eye up: its middle in
    /// full, and nothing of the upper lid.
    fn raised(&self) -> Deform<'a> {
        let (edges, opening) = (self.edges(), self.opening);
        let axes = [
            Axis::new(&cheek_raise(self.side), UNIT),
            Axis::new(&self.open, UNIT),
        ];
        aligned(self.roll, axes, move |p, v| {
            let h = opening.h();
            let n = 2.0 * (p.x - opening.cx()) / opening.w();
            let [upper, lower] = edges(p.x);
            let below = smoothstep((p.y - f64::midpoint(upper, lower)) / (0.5 * h) + 0.5);
            let up = CHEEK * h * below * (0.3 + 0.7 * (1.0 - n * n).max(0.0));
            dvec2(p.x, p.y - up * v[0] * v[1])
        })
    }

    fn moods(&self) -> [Axis; 2] {
        [
            Axis::new(&smile(self.side), ENDS),
            Axis::new(&self.open, UNIT),
        ]
    }

    /// How the lids bend as the eye smiles or is sad: `shares` of what the shut
    /// line does and of what the open lids do.
    fn mood(&self, shares: [f64; 2]) -> Deform<'a> {
        let (closure, smiling, edges) = (self.closure.clone(), self.smiling(), self.edges());
        let h = self.opening.h();
        aligned(self.roll, self.moods(), move |p, v| {
            let [upper, lower] = edges(p.x);
            let below = smoothstep((p.y - f64::midpoint(upper, lower)) / (0.5 * h) + 0.5);
            let inward = closure.inward(p.x);
            let corner = smoothstep((0.35 - inward) / 0.35);
            let open = if v[0] > 0.0 {
                SMILE * h * corner - smiling.up(p.x) * below
            } else {
                let lid = smoothstep(inward / 0.3) * smoothstep((1.0 - inward) / 0.6);
                h * (SAD[0] * corner + SAD[1] * lid * (1.0 - below))
            };
            let open = shares[1] * v[0].abs() * open;
            let shut = shares[0] * closure.mood(p.x, v[0]);
            dvec2(p.x, p.y + shut + (open - shut) * v[1])
        })
    }

    /// Where the lower lid of the open eye goes in a smile.
    fn smiling(&self) -> Smiling {
        let edges = self.edges();
        Smiling::of(|x| edges(x)[1], &self.opening)
    }

    /// Moves a piece as `ride` moves the places that `from` gives for its own.
    fn riding(ride: &Deform<'a>, from: impl Fn(DVec2) -> DVec2 + Send + Sync + 'a) -> Deform<'a> {
        let field = Arc::clone(&ride.field);
        Deform::new(ride.axes.clone(), move |points, v| {
            let from: Vec<DVec2> = points.iter().map(|&p| from(p)).collect();
            let moved = field(&from, v).into_iter().zip(from).zip(points);
            moved.map(|((to, from), &p)| p + (to - from)).collect()
        })
    }

    /// Lays the edge of the lower lid along that as the lid moves with `rides`,
    /// and shows it once they push it up.
    fn under(&self, part: &mut Part<'a>, rides: &[Deform<'a>]) {
        let (roll, closure, smiling) = (self.roll, self.closure.clone(), self.smiling());
        let lid = {
            let smiling = smiling.clone();
            move |p: DVec2| {
                let p = roll.to_aligned(p);
                roll.to_canvas(dvec2(p.x, p.y + smiling.up(p.x)))
            }
        };
        let shuts = aligned(roll, self.axis(&UNIT), move |p, v| {
            let shut = closure.y(p.x);
            dvec2(p.x, shut + (p.y + smiling.up(p.x) - shut) * v[0])
        });
        part.deforms.push(self.squinted(shuts));
        let rides = rides.iter().map(|ride| Self::riding(ride, lid.clone()));
        part.deforms.extend(rides);

        let axes = [
            Axis::new(&smile(self.side), [-1.0, 0.0, 0.3, 0.5, 0.7, 0.9, 1.0]),
            Axis::new(&cheek_raise(self.side), [0.0, 0.3, 0.5, 0.7, 0.9, 1.0]),
        ];
        let pushed = |v: &[f64]| smoothstep((v[0].max(v[1]) - 0.3) / 0.6);
        part.fades.push(Fade::new(axes, pushed));
        let axis = self.axis(&[0.0, 0.1, 0.18, 0.26, HANDOVER, 1.0]);
        let parted = |v: &[f64]| smoothstep((v[0] - 0.1) / (HANDOVER - 0.1));
        part.fades.push(Fade::new(axis, parted));
    }

    /// How the upper lid follows the inner brow, lowering under a frown and
    /// lifting with a worried brow, so the eyes carry the brow's mood even where
    /// the fringe hides the brow.
    fn frown(&self) -> Deform<'a> {
        let (closure, opening) = (self.closure.clone(), self.opening);
        let inward = if self.side == "r" { 1.0 } else { -1.0 };
        let axes = [
            Axis::new(&brow_inner(self.side), ENDS),
            Axis::new(&self.open, UNIT),
        ];
        aligned(self.roll, axes, move |p, v| {
            let across = ((p.x - opening.cx()) / (opening.w() / 2.0) * inward).clamp(-1.0, 1.0);
            let inner = if v[0] < 0.0 {
                0.65 + 0.35 * across
            } else {
                smoothstep((across + 0.2) / 1.2)
            };
            let shut = closure.y(p.x) - p.y;
            let above = smoothstep(shut / (0.25 * opening.h()));
            dvec2(p.x, p.y - shut * BROW * v[0] * inner * above * v[1])
        })
    }
}

impl Rig {
    /// What the brows, the cheeks and the irises follow the lids by.
    pub(super) fn trails(&self) -> Vec<Trail> {
        let sides = self.anchors.eyes.keys();
        let sides = sides.filter(|_| self.tuning.lid_pull > 0.0);
        let [period, damping] = SLOW;
        let trail = |&side: &&'static str| Trail {
            of: open(side),
            period,
            damping,
        };
        sides.map(trail).collect()
    }
}

impl<'a> Builder<'a> {
    /// How the lids of an eye take what is `beside` them along, which gives the way
    /// that a place goes in a pull by one. The squeeze goes by another way.
    fn pulled(
        &self,
        side: &str,
        shares: [f64; 3],
        beside: impl Fn(DVec2) -> [DVec2; 2] + Clone + Send + Sync + 'a,
    ) -> Vec<Deform<'a>> {
        let Some(eye) = self.a.eyes.get(side) else {
            return Vec::new();
        };
        let pull = self.tuning.lid_pull * eye.opening.h();
        if pull <= 0.0 {
            return Vec::new();
        }
        let [once, slowly, squeezed] = shares.map(|share| pull * share);
        let roll = self.a.roll;
        let by = beside.clone();
        let axes = [Axis::new(&open(side), UNIT), Axis::new(&squint(side), UNIT)];
        let now = aligned(roll, axes, move |p, v| {
            let [way, squeeze] = by(p);
            let shut = 1.0 - v[0];
            let lid = 1.0 - v[0] * (1.0 - SQUINT * v[1]);
            p + (once * lid + slowly * shut) * way + squeezed * shut * v[1] * squeeze
        });
        // The slow part of it is not there yet.
        let lag = Trail::lag(&open(side));
        let late = aligned(roll, [Axis::new(&lag, ENDS)], move |p, v| {
            p - slowly * v[0] * beside(p)[0]
        });
        let late = (slowly > 0.0).then_some(late);
        std::iter::once(now).chain(late).collect()
    }

    /// How a brow within `bounds` comes down with the lid below it, and most at its
    /// inner end if the eye is squeezed shut.
    pub(super) fn brow_pulled(&self, side: &str, bounds: Rect) -> Vec<Deform<'a>> {
        let outer_left = side == "r";
        self.pulled(side, BROW_DOWN, move |p| {
            let along = ((p.x - bounds.x0) / bounds.w().max(1e-6)).clamp(0.0, 1.0);
            let inner = if outer_left { along } else { 1.0 - along };
            [DVec2::Y, (0.5 + inner) * DVec2::Y]
        })
    }

    /// How the cheek below an eye goes up as that shuts.
    pub(super) fn cheek_pulled(&self, side: &str) -> Vec<Deform<'a>> {
        let Some(eye) = self.a.eyes.get(side) else {
            return Vec::new();
        };
        let Rect { y1: lid, .. } = eye.opening;
        let (middle, half) = (eye.opening.cx(), 0.5 * eye.opening.w());
        self.pulled(side, CHEEK_UP, move |p| {
            let across = (p.x - middle) / (1.5 * half);
            let down = (p.y - lid - 0.5 * half) / (1.5 * half);
            let share = (1.0 - across * across - down * down).max(0.0).powi(2);
            [-share * DVec2::Y; 2]
        })
    }

    /// How an iris comes down to its place again after the eye was shut for long.
    pub(super) fn iris_settles(&self, side: &str) -> Vec<Deform<'a>> {
        let up = self.a.eyes.get(side).map_or(0.0, |eye| eye.opening.h());
        let up = IRIS_UP * self.tuning.lid_pull * up;
        if up <= 0.0 {
            return Vec::new();
        }
        let open = open(side);
        let [open, lag] = [Axis::new(&open, UNIT), Axis::new(&Trail::lag(&open), ENDS)];
        let way = self.a.roll.to_canvas(DVec2::NEG_Y) - self.a.roll.to_canvas(DVec2::ZERO);
        let raised = Deform::each([open], move |p, v| p + up * (1.0 - v[0]) * way);
        // It is up only once the eye has been shut for a while.
        let late = Deform::each([lag], move |p, v| p - up * v[0] * way);
        vec![raised, late]
    }

    /// The parts of an eye that its lids take along, with their mask.
    pub(super) fn lids(&mut self, lids: &Lids<'a>) -> Vec<Part<'a>> {
        let side = lids.side;
        let along = [lids.raised(), lids.mood([1.0; 2]), lids.frown()];
        let mut out = Vec::new();
        for (kind, height, fades) in ALONG {
            for mut part in self.take_side(Detail::Feature, &[kind], side) {
                let drawn = lids.profile(part.layer);
                if let Some(drawn) = drawn.as_ref().filter(|_| kind == "eye-aperture") {
                    let bounds = part.bounds(&lids.roll);
                    let xs = linspace(bounds.x0, bounds.x1, 65);
                    let edges = |x| (drawn.top_at(x), drawn.bottom_at(x));
                    let rows = [1, 3, 1];
                    part.mesh = band_mesh(part.layer, &lids.roll, &bounds, &xs, edges, rows);
                }
                part.deforms.push(lids.closing(drawn, height));
                part.fades.extend(fades.then(|| lids.fade()));
                part.deforms.extend(along.clone());
                out.push(part);
            }
        }
        let painted = lids.get(lid_paint::CREASE).is_some();
        let clean = lids.get("eyelid-crease").filter(|_| painted);
        let clean = clean.and_then(|layer| Fold::of(layer, &lids.closure, &lids.roll));
        let clean = clean.map(Crease::painted);
        for mut part in self.take_side(Detail::Feature, &["eyelid-crease", lid_paint::CREASE], side)
        {
            let drawn = || lids.profile(part.layer).map(|line| Crease::drawn(&line));
            let own = clean.is_none().then(drawn).flatten();
            if let Some(line) = clean.as_ref().or(own.as_ref()) {
                if part.layer.tag.starts_with(lid_paint::CREASE) {
                    let bounds = part.bounds(&lids.roll);
                    let xs = linspace(bounds.x0, bounds.x1, 65);
                    let ys = [bounds.y0, bounds.y1].map(|y| vec![y; xs.len()]);
                    part.mesh = row_mesh(part.layer, &lids.roll, &xs, &ys);
                }
                part.deforms.extend(lids.folding(line));
            }
            part.deforms.push(lids.frown());
            if clean.is_some() {
                // The clean one is there before the other goes.
                let own = part.layer.tag.starts_with(lid_paint::CREASE);
                let axis = lids.axis(&[0.0, 0.35, 0.45, 0.55, 0.65, 0.75, 0.85, 1.0]);
                part.fades.push(Fade::new(axis, move |v| {
                    if own {
                        smoothstep((0.85 - v[0]) / 0.3)
                    } else {
                        smoothstep((v[0] - 0.35) / 0.3)
                    }
                }));
            }
            out.push(part);
        }
        for mut part in self.take_side(Detail::Feature, &["eyelash", "eyelash-bottom"], side) {
            if let Some(stroke) = &lids.stroke {
                lids.shut(&mut part, stroke);
            } else {
                let drawn = lids.profile(part.layer);
                part.deforms.push(lids.closing(drawn, 0.88));
            }
            part.deforms.extend(along.clone());
            out.push(part);
        }
        if let Some(stroke) = &lids.stroke {
            for (i, kind) in FINS.into_iter().enumerate() {
                for mut part in self.take_side(Detail::Feature, &[kind], side) {
                    lids.fins(&mut part, i == 1, stroke, &along);
                    out.push(part);
                }
            }
            for mut part in self.take_side(Detail::Feature, &[SHUT], side) {
                lids.opens(&mut part, stroke, &along);
                out.push(part);
            }
        }
        for mut part in self.take_side(Detail::Feature, &[lid_paint::UNDER], side) {
            lids.under(&mut part, &along);
            out.push(part);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};

    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::build::tests::{Posed, character, solid};
    use crate::rig::build::{Rig, document};
    use crate::rig::fields::Tuning;

    fn lids(rig: &Rig) -> Lids<'_> {
        Lids::of(&rig.stack, &rig.anchors, &rig.anchors.eyes["r"], "r")
    }

    const OPEN: &str = "eye_right_open";
    const SMILE_AT: &str = "eye_right_smile";

    /// Where a pose takes the upper and the lower edge that the opening of the right
    /// eye has at `x`.
    fn opening(posed: &Posed, pose: &[(&str, f64)], x: f64) -> [DVec2; 2] {
        let half = 6.0 * (1.0 - ((x - 124.0) / 12.0).powi(2)).sqrt() - 0.4;
        [96.0 - half, 96.0 + half].map(|y| posed.place(pose, "eye-aperture-r", dvec2(x, y)))
    }

    /// The opacity of parts of the right eye, for each opening of it and smile.
    fn opacities<const N: usize>(
        rig: &Rig,
        parts: [&str; N],
    ) -> impl FnMut(&[(&str, f32)]) -> [f32; N] {
        let model = Loaded::from_clm_file(&document(rig).unwrap()).unwrap();
        let nodes = parts.map(|name| NodeId::new(name).unwrap());
        move |pose| {
            let mut puppet = Puppet::new(&model);
            for (name, value) in pose {
                puppet.set_param_value(&ParamId::new(*name).unwrap(), *value);
            }
            puppet.tick(&model, 0.0);
            nodes
                .each_ref()
                .map(|node| puppet.opacity(puppet.node_idx(node).unwrap()).unwrap())
        }
    }

    #[test]
    fn one_of_the_two_lashes_is_solid_all_the_way_down() {
        let rig = Rig::new(&character(), None).unwrap();
        let mut shown = opacities(&rig, ["eyelash-r", "eyelash-shut-r"]);
        for step in 0..=60 {
            let open = step as f32 / 50.0;
            let [drawn, shut] = shown(&[(OPEN, open)]);
            assert!(drawn.max(shut) > 0.999, "{open}: {drawn} {shut}");
            if open >= HANDOVER as f32 {
                assert_eq!([drawn, shut], [1.0, 0.0], "{open}");
            }
        }
        assert_eq!(shown(&[(OPEN, 0.0)]), [0.0, 1.0]);
    }

    #[test]
    fn both_lashes_lie_alike_while_one_takes_over() {
        let rig = Rig::new(&character(), None).unwrap();
        let posed = Posed::of(&rig);
        let stroke = lids(&rig).stroke.unwrap();
        let brow = "brow_right_inner_height";
        for (open, bend, by) in [
            (0.3, SMILE_AT, 0.0),
            (0.1, SMILE_AT, 0.0),
            (0.2, "eye_right_squint", 1.0),
            (0.2, SMILE_AT, 1.0),
            (0.2, SMILE_AT, -1.0),
            (0.2, brow, -1.0),
            (0.2, "cheek_right_raise", 1.0),
        ] {
            let pose = [(OPEN, open), (bend, by)];
            for x in [118.0, 124.0, 134.0] {
                let [crest, lid, _] = stroke.at(x);
                let at = dvec2(x, f64::midpoint(crest, lid));
                let [drawn, shut] =
                    ["eyelash-r", "eyelash-shut-r"].map(|part| posed.place(&pose, part, at));
                assert!(drawn.distance(shut) < 0.12, "{pose:?} {x}: {drawn} {shut}");
            }
        }
    }

    #[test]
    fn a_shut_eye_smiles_and_droops_by_its_own_param_alone() {
        let rig = Rig::new(&character(), None).unwrap();
        let posed = Posed::of(&rig);
        let shut = "eyelash-shut-r";
        let line = |x: f64, pose: &[(&str, f64)]| {
            let pose = [&[(OPEN, 0.0)], pose].concat();
            posed.place(&pose, shut, dvec2(x, 89.4)).y
        };
        let [outer, middle, inner] = [111.0, 124.0, 137.0];
        let smiling = [(SMILE_AT, 1.0)];
        assert!(line(middle, &smiling) < line(outer, &smiling) - 1.5);
        assert!(line(middle, &smiling) < line(inner, &smiling) - 1.0);
        let sad = [(SMILE_AT, -1.0)];
        let falls = line(outer, &sad) - line(outer, &[]);
        assert!(falls > 0.5, "{falls}");
        assert!(line(middle, &sad) > line(outer, &sad) + 1.0);
        for part in [shut, "eye-aperture-r"] {
            let rest = posed.shape(part, &[(OPEN, 0.0)]).1;
            for other in ["cheek_right_raise", "mouth_smile", "eye_left_smile"] {
                let moved = posed.shape(part, &[(OPEN, 0.0), (other, 1.0)]).1;
                let far = rest.iter().zip(&moved).map(|(a, b)| a.distance(*b));
                assert!(far.fold(0.0, f64::max) < 0.01, "{part} {other}");
            }
        }
        // The slit between the lids stays behind the lash, whatever they do.
        for smile in [-1.0, 0.0, 1.0] {
            let pose = [(OPEN, 0.0), (SMILE_AT, smile)];
            for x in [118.0, 124.0, 134.0] {
                let [top, bottom] = opening(&posed, &pose, x);
                assert!((top.y - bottom.y).abs() < 0.05, "{smile} {x}");
                assert!((top.y - line(x, &pose[1..])).abs() < 0.3, "{smile} {x}");
            }
        }
    }

    #[test]
    fn fins_hang_from_a_shut_eye_and_stand_on_one_that_smiles() {
        let mut layers = character().layers;
        for (side, x, way) in [("r", 118.0, -1.0), ("l", 182.0, 1.0)] {
            let lash = layers.iter_mut();
            let lash = lash.filter(|layer| layer.tag == format!("eyelash-{side}"));
            for lash in lash {
                *lash = with_hair(lash, dvec2(x, 89.0), dvec2(x + 3.0 * way, 85.0));
            }
        }
        // Drawn so large that its hairs count in a smile.
        for layer in &mut layers {
            layer.place = layer.place.map(|v| 2.0 * v);
        }
        let rig = Rig::new(&Stack::new(2.0 * character().world, layers), None).unwrap();
        let posed = Posed::of(&rig);
        let closure = lids(&rig).closure;
        let kinds = FINS.map(|kind| format!("{kind}-r"));
        let mut shown = opacities(&rig, kinds.each_ref().map(|kind| &**kind));
        for (smile, [below, above]) in [(-1.0, [1.0, 0.0]), (0.0, [1.0, 0.0]), (1.0, [0.0, 1.0])] {
            assert_eq!(shown(&[(OPEN, 0.0), (SMILE_AT, smile)]), [below, above]);
        }
        assert_eq!(shown(&[(OPEN, 0.0), (SMILE_AT, 0.5)]), [0.0; 2]);
        assert_eq!(shown(&[(OPEN, HANDOVER as f32)]), [0.0; 2]);

        // How far the fins go below and above the stroke.
        let far = |part: &str, smile: f64| {
            let verts = posed.shape(part, &[(OPEN, 0.0), (SMILE_AT, smile)]).1;
            let off = verts.iter().map(|p| {
                let (shut, smiling) = (closure.edges(p.x), closure.smile_edges(p.x));
                let [top, bottom] = [0, 1].map(|i| shut[i] + smile * (smiling[i] - shut[i]));
                [p.y - bottom, top - p.y]
            });
            off.fold([0.0; 2], |[a, b], [c, d]| [f64::max(a, c), f64::max(b, d)])
        };
        let [below, above] = &kinds;
        let [hangs, _] = far(below, 0.0);
        let [_, stands] = far(above, 1.0);
        assert!(hangs > 0.6 && stands > 0.6, "{hangs} {stands}");
        assert!(far(below, 0.5)[0] < 0.3 * hangs);
        assert!(far(above, 0.5)[1] < 0.3 * stands);
        // Those of the smile stand on its edge, and so does the row of their mesh there.
        let verts = posed.shape(above, &[(OPEN, 0.0), (SMILE_AT, 1.0)]).1;
        let on = |p: &&DVec2| (p.y - closure.smile_edges(p.x)[0]).abs() < 0.02;
        assert!(verts.iter().filter(on).count() > 30);
    }

    /// The lash with one more hair on it.
    fn with_hair(lash: &Layer, root: DVec2, tip: DVec2) -> Layer {
        let [x, y, w, h] = lash.place;
        let place = [x - 8.0, y - 8.0, w + 16.0, h + 16.0];
        let size = |side: f64| (6.0 * side) as usize;
        let image = Rgba8::from_fn(size(place[3]), size(place[2]), |row, column| {
            let p = dvec2(place[0], place[1]) + dvec2(column as f64 + 0.5, row as f64 + 0.5) / 6.0;
            let t = ((p - root).dot(tip - root) / (tip - root).length_squared()).clamp(0.0, 1.0);
            let hair = p.distance(root.lerp(tip, t)) < 0.6 * (1.0 - 0.8 * t);
            let own = lash.pixel(p).filter(|pixel| pixel[3] > 0);
            own.unwrap_or(if hair { [60, 40, 40, 255] } else { [0; 4] })
        });
        Layer::new(&*lash.name, place, image)
    }

    #[test]
    fn a_line_shows_along_the_lower_lid_as_a_smile_or_a_cheek_pushes_it_up() {
        let rig = Rig::new(&character(), None).unwrap();
        let posed = Posed::of(&rig);
        let line = format!("{}-r", lid_paint::UNDER);
        let mut shown = opacities(&rig, [&*line]);
        for (pose, shows) in [
            (&[][..], 0.0),
            (&[(SMILE_AT, 0.3)], 0.0),
            (&[(SMILE_AT, 1.0)], 1.0),
            (&[(SMILE_AT, -1.0)], 0.0),
            (&[("cheek_right_raise", 1.0)], 1.0),
            (&[(SMILE_AT, 1.0), (OPEN, 0.1)], 0.0),
            (&[(SMILE_AT, 1.0), (OPEN, 0.5)], 1.0),
        ] {
            assert_eq!(shown(pose), [shows], "{pose:?}");
        }
        // It lies on the edge of the opening wherever that goes.
        for pose in [
            &[(SMILE_AT, 1.0)][..],
            &[(SMILE_AT, 0.6)],
            &[("cheek_right_raise", 1.0)],
            &[(SMILE_AT, 1.0), (OPEN, 0.5)],
            &[(SMILE_AT, 1.0), ("eye_right_squint", 1.0)],
        ] {
            for x in [118.0, 124.0, 130.0] {
                let edge = |pose: &[(&str, f64)]| opening(&posed, pose, x)[1] + dvec2(0.0, 0.5);
                let on = posed.place(pose, &line, edge(&[]));
                assert!(
                    on.distance(edge(pose)) < 0.3,
                    "{pose:?} {x}: {on} {}",
                    edge(pose)
                );
            }
        }
    }

    #[test]
    fn a_clean_crease_takes_over_as_the_eye_shuts_and_goes_along_a_smile() {
        let mut layers = character().layers;
        let at = layers.iter().position(|l| l.tag == "eyelash-r").unwrap();
        layers.insert(at, solid("eyelid-crease-r", [112.0, 86.0, 24.0, 1.0]));
        let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
        let clean = format!("{}-r", lid_paint::CREASE);
        let mut shown = opacities(&rig, ["eyelid-crease-r", &*clean]);
        assert_eq!(shown(&[]), [1.0, 0.0]);
        assert_eq!(shown(&[(OPEN, 0.3)]), [0.0, 1.0]);
        for step in 0..=20 {
            let [drawn, clean] = shown(&[(OPEN, step as f32 / 20.0)]);
            assert!(drawn.max(clean) > 0.85, "{step}: {drawn} {clean}");
        }
        let (posed, closure) = (Posed::of(&rig), lids(&rig).closure);
        let height = rig.anchors.eyes["r"].opening.h();
        let clear = CLEAR[0] * closure.width() + CLEAR[1] * height;
        let clear = clear + closure.half(0.3, true);
        for part in ["eyelid-crease-r", &*clean] {
            let ends = [112.5, 116.0, 124.0, 132.0, 135.5].map(|x| {
                let p = posed.place(&[(OPEN, 0.0), (SMILE_AT, 1.0)], part, dvec2(x, 86.5));
                let up = closure.line(true).y(p.x) - p.y;
                assert!((up - clear).abs() < 0.15, "{part} {x}: {up} {clear}");
                closure.inward(p.x)
            });
            assert!(ends[0] < 0.25 && ends[4] > 0.9, "{part}: {ends:?}");
        }
    }

    #[test]
    fn a_crease_goes_along_a_smile_to_its_very_ends_though_those_were_not_drawn() {
        let low = |x: f64| 83.0 + 3.0 * ((x - 124.0) / 12.0).powi(2);
        let image = Rgba8::from_fn(64, 224, |y, x| {
            let p = dvec2(110.0, 80.0) + dvec2(x as f64 + 0.5, y as f64 + 0.5) / 8.0;
            let on = (122.0..131.0).contains(&p.x) && (p.y - low(p.x)).abs() < 0.5;
            [90, 50, 50, if on { 255 } else { 0 }]
        });
        let drawn = Layer::new("eyelid-crease-r", [110.0, 80.0, 28.0, 8.0], image);
        let mut layers = character().layers;
        let at = layers.iter().position(|l| l.tag == "eyelash-r").unwrap();
        layers.insert(at, drawn.clone());
        let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
        let (posed, closure) = (Posed::of(&rig), lids(&rig).closure);
        let fold = Fold::of(&drawn, &closure, &rig.anchors.roll).unwrap();
        let [from, to] = fold.ends;
        assert!(from < 120.0 && to > 134.0, "{from} {to}");
        let clean = format!("{}-r", lid_paint::CREASE);
        let pose = [(OPEN, 0.0), (SMILE_AT, 1.0)];
        let up = linspace(from, to, 41).into_iter().map(|x| {
            let p = posed.place(&pose, &clean, dvec2(x, fold.y(x)));
            closure.line(true).y(p.x) - p.y
        });
        let up: Vec<f64> = up.collect();
        let [least, most] = [f64::min, f64::max].map(|of| up.iter().copied().reduce(of).unwrap());
        assert!(most - least < 0.04, "{least} {most}");
    }

    #[test]
    fn a_squint_brings_both_lids_together_but_a_blink_mostly_the_upper_one() {
        let rig = Rig::new(&character(), None).unwrap();
        let posed = Posed::of(&rig);
        let went = |pose: &[(&str, f64)]| {
            let [top, bottom] = opening(&posed, pose, 124.0);
            let [from, to] = opening(&posed, &[], 124.0);
            [top.y - from.y, to.y - bottom.y]
        };
        let [down, up] = went(&[("eye_right_squint", 1.0)]);
        assert!(up > 0.5 * down && up < down, "{down} {up}");
        let [down, up] = went(&[(OPEN, 0.0)]);
        assert!(up < 0.25 * down, "{down} {up}");
    }

    #[test]
    fn a_smile_and_a_raised_cheek_push_up_the_lower_lid_of_their_own_eye() {
        let rig = Rig::new(&character(), None).unwrap();
        let posed = Posed::of(&rig);
        let lids = |pose: &[(&str, f64)], x: f64| opening(&posed, pose, x).map(|p| p.y);
        let [top, bottom] = lids(&[], 124.0);
        let h = 12.0;
        let least = Smiling::RISE[0];
        for (param, [least, most]) in [
            (SMILE_AT, [least - 0.03, least + 0.12]),
            ("cheek_right_raise", [CHEEK - 0.03, CHEEK + 0.03]),
        ] {
            let [up, low] = lids(&[(param, 1.0)], 124.0);
            assert!((up - top).abs() < 0.02 * h, "{param}: {}", up - top);
            let by = (bottom - low) / h;
            assert!(by > least && by < most, "{param}: {by}");
            let other = |pose: &[(&str, f64)]| posed.shape("eye-aperture-l", pose).1;
            assert_eq!(other(&[]), other(&[(param, 1.0)]));
        }
        // A smile leaves a lower lid that hangs down less.
        let hangs = |pose: &[(&str, f64)]| {
            let [a, b, c] = [118.0, 124.0, 130.0].map(|x| lids(pose, x)[1]);
            b - f64::midpoint(a, c)
        };
        let [drawn, smiling] = [0.0, 1.0].map(|smile| hangs(&[(SMILE_AT, smile)]));
        assert!(smiling > 0.0 && smiling < 0.6 * drawn, "{drawn} {smiling}");
    }

    #[test]
    fn the_upper_lid_of_a_sad_eye_slopes_down_to_its_outer_corner() {
        let rig = Rig::new(&character(), None).unwrap();
        let lids = lids(&rig);
        let (h, bends) = (lids.opening.h(), lids.mood([1.0; 2]));
        let stroke = lids.stroke.unwrap();
        let [a, b] = stroke.ends.map(|end| end.x);
        // How far it brings a point down, in heights of the opening.
        let down = |x: f64, y: f64| {
            let p = dvec2(x, y);
            ((bends.field)(&[p], &[-1.0, 1.0])[0] - p).y / h
        };
        let [corner, beside, middle, inner] = [0.0, 0.3, 0.5, 0.95].map(|share| {
            let x = a + (b - a) * share;
            down(x, stroke.at(x)[0])
        });
        assert!((corner - SAD[0]).abs() < 0.02, "{corner}");
        assert!((beside - SAD[1]).abs() < 0.03, "{beside}");
        assert!(middle > 0.7 * SAD[1] && middle < beside, "{middle}");
        assert!(inner.abs() < 0.02, "{inner}");
        assert!(down(124.0, stroke.at(124.0)[2]).abs() < 0.02);
        // Nothing folds over on the way to the lower lid, which stays.
        for step in 0..=20 {
            let x = a + (b - a) * f64::from(step) / 20.0;
            let [crest, _, under] = stroke.at(x);
            let rows = linspace(crest - 2.0, under + 2.0, 40);
            let rows: Vec<f64> = rows.iter().map(|&y| y + h * down(x, y)).collect();
            assert!(rows.is_sorted(), "{x}: {rows:?}");
        }
    }

    const LAG: &str = "eye_right_open_lag";

    #[test]
    fn a_brow_comes_down_and_a_cheek_goes_up_with_the_lid_between_them() {
        let rig = Rig::new(&character(), None).unwrap();
        let posed = Posed::of(&rig);
        let h = rig.anchors.eyes["r"].opening.h();
        let down =
            |part: &str, at: DVec2, pose: &[(&str, f64)]| (posed.place(pose, part, at) - at).y / h;
        let near = |a: f64, b: f64| assert!((a - b).abs() < 0.01, "{a} for {b}");
        let [now, late, squeezed] = BROW_DOWN;
        let just = [(OPEN, 0.0), (LAG, 1.0)];
        let long = [(OPEN, 0.0)];
        let tight = [(OPEN, 0.0), ("eye_right_squint", 1.0)];
        for (x, inner) in [(116.0, 1.0 / 6.0), (132.0, 5.0 / 6.0)] {
            let brow = |pose: &[(&str, f64)]| down("eyebrow-r", dvec2(x, 79.5), pose);
            near(brow(&just), now);
            near(brow(&long), now + late);
            near(brow(&tight), now + late + squeezed * (0.5 + inner));
            // It is still down for a moment after the eye was shut for long.
            near(brow(&[(LAG, -1.0)]), late);
            near(brow(&[(OPEN, WIDE)]), 0.0);
        }
        let cheek = dvec2(124.0, 108.0);
        near(down("face", cheek, &long), -CHEEK_UP[0]);
        near(down("face", cheek, &tight), -CHEEK_UP[0] - CHEEK_UP[2]);
        for (part, at) in [
            ("eyebrow-l", dvec2(176.0, 79.5)),
            ("face", dvec2(176.0, 108.0)),
        ] {
            assert_eq!(down(part, at, &tight), down(part, at, &[]));
        }
    }

    #[test]
    fn an_iris_comes_down_to_its_place_after_the_eye_was_shut_for_long() {
        let rig = Rig::new(&character(), None).unwrap();
        let posed = Posed::of(&rig);
        let h = rig.anchors.eyes["r"].opening.h();
        let middle = dvec2(124.0, 96.0);
        let up = |pose: &[(&str, f64)]| (middle - posed.place(pose, "irides-r", middle)).y / h;
        for (open, lag, share) in [
            (1.0, 0.0, 0.0),
            (0.0, 1.0, 0.0),
            (0.0, 0.0, 1.0),
            (0.5, -0.5, 1.0),
            (1.0, -1.0, 1.0),
            (1.0, -0.3, 0.3),
        ] {
            let found = up(&[(OPEN, open), (LAG, lag)]);
            assert!(
                (found - share * IRIS_UP).abs() < 0.003,
                "{open} {lag}: {found}"
            );
        }
    }

    #[test]
    fn what_trails_a_lid_catches_up_with_it_and_can_be_turned_off() {
        let still = [crate::Override::of("lid_pull", 0.0).unwrap()];
        for (tuning, trails) in [(&[][..], 2), (&still[..], 0)] {
            let rig = Rig::tuned(&character(), None, tuning).unwrap();
            assert_eq!(rig.motion().unwrap().trails.len(), trails);
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let mut puppet = Puppet::new(&model);
            let mut lag = |open: f32, ticks: usize| {
                puppet.set_param_value(&ParamId::new(OPEN).unwrap(), open);
                for _ in 0..ticks {
                    puppet.tick(&model, 1.0 / 60.0);
                }
                puppet.param_value(&ParamId::new(LAG).unwrap())
            };
            if trails == 0 {
                assert_eq!(lag(0.0, 60), None);
                continue;
            }
            let mut lag = |open, ticks| lag(open, ticks).unwrap();
            assert_eq!(lag(1.0, 1), 0.0);
            assert!(lag(0.0, 1) > 0.9);
            assert!((0.2..0.6).contains(&lag(0.0, 15)));
            assert!(lag(0.0, 45).abs() < 0.1);
            assert!(lag(1.0, 1) < -0.9);
            assert!(lag(1.0, 60).abs() < 0.1);
        }
    }

    #[test]
    fn a_crease_follows_the_lid_a_part_of_the_way_and_keeps_its_shape() {
        let mut layers = character().layers;
        let at = layers.iter().position(|l| l.tag == "eyelash-r").unwrap();
        layers.insert(at, solid("eyelid-crease-r", [112.0, 83.0, 24.0, 2.0]));
        let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
        let (posed, closure) = (Posed::of(&rig), lids(&rig).closure);
        let down = |x: f64| {
            let [top, bottom] = [83.2, 84.8].map(|y| {
                let to = posed.place(&[(OPEN, 0.0)], "eyelid-crease-r", dvec2(x, y));
                to.y - y
            });
            assert!((top - bottom).abs() < 0.05, "{top} {bottom}");
            top
        };
        for x in [116.0, 124.0, 132.0] {
            let whole = closure.over(x, CREASE[1]) - 84.0;
            assert!(
                (down(x) - CREASE[0] * whole).abs() < 0.4,
                "{} of {whole}",
                down(x)
            );
        }
    }

    #[test]
    fn an_eye_without_an_outline_of_its_lash_still_shuts() {
        // Its paint is too faint to follow.
        let mut layers = character().layers;
        for layer in layers.iter_mut().filter(|l| l.tag == "eyelash-r") {
            layer.repaint(layer.image.map(|_| [60, 50, 50, 1]));
        }
        let stack = Stack::new(character().world, layers);
        let anchors = character();
        let anchors = crate::rig::frame::measure(&anchors).unwrap();
        let rig = Rig::measured(&stack, anchors, Tuning::default(), &Default::default()).unwrap();
        assert!(rig.stack.get("eyelash-shut-r").is_none());
        assert!(rig.stack.get("eyelash-shut-l").is_some());
        let mut shown = opacities(&rig, ["eyelash-r"]);
        assert_eq!(shown(&[(OPEN, 0.0)]), [1.0]);
        let posed = Posed::of(&rig);
        let [top, bottom] = opening(&posed, &[(OPEN, 0.0)], 124.0);
        assert!((bottom - top).length() < 0.05, "{top} {bottom}");
    }

    #[test]
    fn the_lashes_of_an_eye_drawn_all_but_shut_still_meet() {
        let mut layers = character().layers;
        layers.retain(|layer| !layer.tag.starts_with("eyelash"));
        for x in [110.0, 162.0] {
            let side = if x < 150.0 { "r" } else { "l" };
            layers.push(solid(&format!("eyelash-{side}"), [x, 86.0, 28.0, 15.0]));
        }
        let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
        let posed = Posed::of(&rig);
        let closure = lids(&rig).closure;
        let off = |open: f64| {
            let verts = posed.shape("eyelash-r", &[("eye_right_open", open)]).1;
            let far = verts.iter().map(|p| (p.y - closure.y(p.x)).abs());
            far.fold(0.0, f64::max)
        };
        assert!(off(0.0) < 0.8 * off(1.0), "{} {}", off(0.0), off(1.0));
    }

    #[test]
    fn the_lid_opens_wide_squints_and_follows_a_frowning_brow() {
        let rig = Rig::new(&character(), None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let id = |name: &str| ParamId::new(name).unwrap();
        let (open, squint, frown) = (
            id("eye_right_open"),
            id("eye_right_squint"),
            id("brow_right_inner_height"),
        );
        let parts = ["eyelash-r", "eyelash-l"].map(|name| NodeId::new(name).unwrap());
        let [lash, other] = &parts;
        let pose = |values: &[(&ParamId, f64)]| {
            crate::rigmeasure::geometry(&model, values, &parts).unwrap()
        };
        let rest = pose(&[]);
        // Model space points up: a positive rise lifts the lash.
        let rise = |posed: &crate::rigmeasure::Geometry| -> Vec<f64> {
            posed[lash]
                .iter()
                .zip(&rest[lash])
                .map(|(a, b)| a.y - b.y)
                .collect()
        };
        let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len() as f64;

        let xs: Vec<f64> = rest[lash].iter().map(|p| p.x).collect();
        let (lo, hi) = xs
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
        let wide = rise(&pose(&[(&open, WIDE)]));
        let band = |from: f64, to: f64| -> Vec<f64> {
            let span = from * (hi - lo) + lo..to * (hi - lo) + lo;
            xs.iter()
                .zip(&wide)
                .filter(|(x, _)| span.contains(x))
                .map(|(_, r)| *r)
                .collect()
        };
        let middle = mean(&band(0.4, 0.6));
        assert!(middle > 1.0, "{middle}");
        for corner in [band(0.0, 0.03), band(0.97, 1.01)] {
            assert!(mean(&corner).abs() < 0.2 * middle);
        }

        let blink = mean(&rise(&pose(&[(&open, 0.0)])));
        let squinted = mean(&rise(&pose(&[(&squint, 1.0)])));
        assert!(
            squinted < 0.0 && squinted > 0.7 * blink,
            "{squinted} of {blink}"
        );

        let frowned = pose(&[(&frown, -1.0)]);
        assert_eq!(frowned[other], rest[other]);
        let centre = mean(&rest[other].iter().map(|p| p.x).collect::<Vec<_>>());
        let inner_end = |p: &DVec2| (p.x - centre).abs() < (f64::midpoint(lo, hi) - centre).abs();
        let (inner, outer): (Vec<_>, Vec<_>) = rest[lash]
            .iter()
            .zip(rise(&frowned))
            .partition(|(p, _)| inner_end(p));
        let drop =
            |side: Vec<(&DVec2, f64)>| mean(&side.into_iter().map(|(_, r)| r).collect::<Vec<_>>());
        let (inner, outer) = (drop(inner), drop(outer));
        assert!(inner < outer && outer < 0.0, "inner {inner}, outer {outer}");
    }

    #[test]
    fn lid_paint_is_gone_once_an_eye_is_shut() {
        let mut layers = character().layers;
        layers.push(solid("eyelid-top-r", [110.0, 84.0, 28.0, 4.0]));
        layers.push(solid("eyelid-bottom-r", [110.0, 100.0, 28.0, 4.0]));
        let rig = Rig::new(&Stack::new(character().world, layers), None).unwrap();
        let mut shown = opacities(&rig, ["eyelid-top-r", "eyelid-bottom-r"]);
        assert_eq!(shown(&[]), [1.0, 1.0]);
        // The lower one would be a second outline over a lid that comes up.
        for push in [SMILE_AT, "cheek_right_raise"] {
            assert_eq!(shown(&[(push, 1.0)]), [1.0, 0.0]);
        }
        assert_eq!(shown(&[(SMILE_AT, -1.0)]), [1.0, 1.0]);
        assert_eq!(shown(&[(OPEN, 0.0)]), [0.0, 0.0]);
    }
}
