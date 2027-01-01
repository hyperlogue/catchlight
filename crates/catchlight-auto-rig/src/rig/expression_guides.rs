use std::ops::{Index, IndexMut};

use glam::{DVec2, dvec2};

use super::expr::{Curve, Hole, Lip, mouth_expression_strength};
use crate::error::{Result, RigError};
use crate::grid::{Mask, Rgba8};
use crate::ops::math::{Polynomial, linspace, median, quantile, smoothstep};

pub type Contour = [f64; 33];

/// By this opening the lips keep nothing of the closed line.
const PARTED: f64 = 0.3;
/// By this one its ink has faded out.
pub const SEAM_FADE: f64 = 0.12;
/// How far a full smile or frown goes past the drawn one.
const EXPRESSED: f64 = 1.3;
/// By this opening the lower lip is as thin as it is drawn.
pub const THINNED: f64 = 0.2;
/// How much of its depth a lower lip keeps where no picture tells.
const LIP_KEPT: f64 = 0.5;

/// The shapes of a mouth that art can be given for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouthName {
    Closed,
    ClosedHappy,
    ClosedSad,
    Half,
    HalfHappy,
    HalfSad,
    Wide,
    Round,
    Open,
}

impl MouthName {
    /// Every shape.
    pub const ALL: [Self; 9] = [
        Self::Closed,
        Self::ClosedHappy,
        Self::ClosedSad,
        Self::Half,
        Self::HalfHappy,
        Self::HalfSad,
        Self::Wide,
        Self::Round,
        Self::Open,
    ];

    /// Whether its lips meet.
    #[must_use]
    pub const fn is_closed(self) -> bool {
        matches!(self, Self::Closed | Self::ClosedHappy | Self::ClosedSad)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MouthShape {
    pub width: f64,
    pub upper: Contour,
    pub lower: Contour,
    /// How much of the gap in the middle the upper teeth take from above, and
    /// the lower ones from below.
    pub teeth: [f64; 2],
    /// The [`bow`] of the free edge of each row.
    pub bows: [f64; 2],
    /// How deep the lower lip is below its edge, by its depth in the closed
    /// mouth.
    pub lip: f64,
    /// How much darker than that lip its shadow on the chin is drawn, of 255.
    pub shadow: f64,
}

/// How much lower the middle of an edge is than a quarter of the mouth to either
/// side.
#[must_use]
pub fn bow(edge: &Contour) -> f64 {
    edge[16] - f64::midpoint(edge[8], edge[24])
}

/// How deep a lower lip is in the middle that is as deep as `below` across the
/// mouth.
#[must_use]
pub fn lip_depth(below: &Contour) -> f64 {
    quantile(&below[11..22], 0.9)
}

impl MouthShape {
    /// Its rows of teeth like those of `base`, but bent as much as its lips are
    /// from theirs.
    #[must_use]
    pub(crate) fn with_teeth(mut self, base: &Self) -> Self {
        let bent = [
            bow(&self.upper) - bow(&base.upper),
            bow(&self.lower) - bow(&base.lower),
        ];
        self.teeth = base.teeth;
        self.bows = std::array::from_fn(|i| base.bows[i] + bent[i]);
        self
    }

    /// How far the lips are apart in the middle.
    #[must_use]
    pub fn gap(&self) -> f64 {
        self.lower[16] - self.upper[16]
    }

    /// How much wider and taller it is than the same shape as `drawn`.
    pub(super) fn against(&self, drawn: &Self) -> DVec2 {
        dvec2(self.width / drawn.width, self.gap() / drawn.gap())
    }
}

/// A row of teeth from the picture that shows the most of it.
#[derive(Debug, Clone, PartialEq)]
pub struct TeethArt {
    /// The shape that the mouth has in that picture, and where its corners are.
    pub shape: MouthName,
    pub corners: [DVec2; 2],
    /// The row's colours, carried on beyond it.
    pub image: Rgba8,
    /// Its columns, and where its free edge lies in each.
    pub columns: Vec<f64>,
    pub edge: Vec<f64>,
}

/// Where the picture of the closed lips is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosedFrom {
    /// The drawing's own mouth, which is no picture for the rig.
    Drawing,
    /// A sheet of all mouths, which has them smaller and softer than pictures of
    /// their own.
    Sheet,
    Picture,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MouthArtwork {
    pub open_image: Rgba8,
    /// Where `open_image` shows the upper teeth and the lower ones.
    pub open_teeth: [Option<Mask>; 2],
    pub closed_image: Rgba8,
    pub closed_from: ClosedFrom,
    /// How deep the closed lower lip is across the mouth, in widths of that, if an
    /// open mouth keeps no more of what is drawn below the lips.
    pub lip: Option<Contour>,
    /// The upper teeth and the lower ones.
    pub teeth: [Option<TeethArt>; 2],
    pub open_corners: [DVec2; 2],
    pub closed_corners: [DVec2; 2],
    pub reference_width: f64,
    pub line_width: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MouthGuide {
    pub shapes: [MouthShape; 9],
    pub art: MouthArtwork,
}

/// What a character's mouth looks like in its expressions, as
/// [`Character::guides`](crate::Character::guides) reads it from drawings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExpressionGuides {
    pub(crate) mouth: Option<MouthGuide>,
}

fn require(fine: bool, message: &str) -> Result<()> {
    if fine {
        Ok(())
    } else {
        Err(RigError::Expression(message.to_owned()))
    }
}

fn left_to_right([left, right]: &[DVec2; 2]) -> bool {
    left.is_finite() && right.is_finite() && left.x < right.x
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

impl Index<MouthName> for MouthGuide {
    type Output = MouthShape;

    fn index(&self, name: MouthName) -> &MouthShape {
        &self.shapes[name as usize]
    }
}

impl IndexMut<MouthName> for MouthGuide {
    fn index_mut(&mut self, name: MouthName) -> &mut MouthShape {
        &mut self.shapes[name as usize]
    }
}

/// How much wider a smile makes an open mouth, by what it makes of another one.
fn widened(still: &MouthShape, smiling: &MouthShape) -> f64 {
    (smiling.width / still.width).clamp(1.0, 1.25)
}

/// An open mouth's smile: it hangs from the line that the closed lips smile
/// along, and its upper lip loses its arch.
#[must_use]
pub fn open_smile(open: &MouthShape, closed: &MouthShape, happy: &MouthShape) -> MouthShape {
    let line = |i: usize| closed.upper[i] + EXPRESSED * (happy.upper[i] - closed.upper[i]);
    let shift = |i: usize| (line(i) - open.upper[i]) / EXPRESSED;
    MouthShape {
        width: open.width * widened(closed, happy),
        upper: std::array::from_fn(|i| open.upper[i] + shift(i)),
        lower: std::array::from_fn(|i| open.lower[i] + shift(i)),
        ..open.clone()
    }
    .with_teeth(open)
}

/// A mouth between the drawn shapes, in widths of the closed one.
#[derive(Debug, Clone, PartialEq)]
pub struct Bounds {
    pub width: f64,
    pub upper: Contour,
    pub lower: Contour,
    /// How far down the upper teeth reach in the middle, and how far up the
    /// lower ones.
    pub teeth: [f64; 2],
    pub bows: [f64; 2],
}

impl Bounds {
    #[must_use]
    pub fn of(shape: &MouthShape) -> Self {
        Self {
            width: shape.width,
            upper: shape.upper,
            lower: shape.lower,
            teeth: shape.teeth.map(|share| share * shape.gap()),
            bows: shape.bows,
        }
    }

    /// How far the lips are apart in the middle.
    #[must_use]
    pub fn gap(&self) -> f64 {
        self.lower[16] - self.upper[16]
    }
}

fn blend(a: &Bounds, b: &Bounds, weights: [f64; 2]) -> Bounds {
    let mix = |a: f64, b: f64| a * weights[0] + b * weights[1];
    Bounds {
        width: mix(a.width, b.width),
        upper: std::array::from_fn(|i| mix(a.upper[i], b.upper[i])),
        lower: std::array::from_fn(|i| mix(a.lower[i], b.lower[i])),
        teeth: std::array::from_fn(|i| mix(a.teeth[i], b.teeth[i])),
        bows: std::array::from_fn(|i| mix(a.bows[i], b.bows[i])),
    }
}

impl MouthGuide {
    /// Compares how deep each picture shows the lower lip, which the shapes have
    /// in widths of the mouth, with the closed one. Pictures cut off at the line
    /// round the mouth do not tell. Where those of open mouths have a shadow on the
    /// chin, all that is drawn below the lips stays.
    pub fn compare_lips(&mut self) {
        /// The least depth that shows a lip, by the width of the mouth and by the
        /// depth of the closed one.
        const SHOWN: [f64; 2] = [0.03, 0.2];
        /// How much darker than the lip a shadow is at least, of 255.
        const SHADOW: f64 = 5.0;
        use MouthName::{Closed, Half, Open, Round, Wide};
        let closed = self[Closed].lip;
        let drawn = [Half, Wide, Round, Open].map(|name| &self[name]);
        let deepest = drawn.iter().map(|shape| shape.lip).fold(0.0, f64::max);
        let shadows = drawn.map(|shape| shape.shadow);
        let known = closed > SHOWN[0] && self.art.closed_from != ClosedFrom::Drawing;
        let told = known && deepest > SHOWN[1] * closed;
        if !known || median(&shadows) > SHADOW {
            self.art.lip = None;
        }
        for shape in &mut self.shapes {
            shape.lip = match told {
                _ if shape.gap() == 0.0 => 1.0,
                true => (shape.lip / closed).min(1.0),
                false => LIP_KEPT,
            };
        }
    }

    /// How much of its depth when closed the lower lip keeps.
    pub fn lip_kept(&self, opening: f64, width: f64) -> f64 {
        let [half, open] = [MouthName::Half, MouthName::Open].map(|name| self[name].lip);
        let neutral = half + (open - half) * (2.0 * opening - 1.0).max(0.0);
        let target = if width < 0.0 {
            MouthName::Round
        } else {
            MouthName::Wide
        };
        let opened = neutral + width.abs() * (self[target].lip - neutral);
        1.0 + smoothstep(opening / THINNED) * (opened - 1.0)
    }

    pub fn check(&self) -> Result<()> {
        require(
            [&self.art.open_corners, &self.art.closed_corners]
                .into_iter()
                .chain(self.art.teeth.iter().flatten().map(|row| &row.corners))
                .all(left_to_right),
            "artwork corners must run left to right",
        )?;
        require(
            positive(self.art.reference_width)
                && self.art.line_width.is_finite()
                && self.art.line_width >= 0.0,
            "mouth artwork needs a reference width and a line width",
        )?;
        require(
            (self[MouthName::Closed].width - 1.0).abs() <= 1e-6,
            "the closed mouth must have unit width",
        )?;
        for name in MouthName::ALL {
            let shape = &self[name];
            let gaps = || shape.lower.iter().zip(&shape.upper).map(|(b, a)| b - a);
            require(
                shape.width > 0.0 && shape.width <= 3.0,
                "a mouth must be between zero and three closed mouths wide",
            )?;
            require(
                shape.teeth.iter().all(|share| (0.0..=1.0).contains(share)),
                "teeth must fill between none and all of a mouth",
            )?;
            require(
                shape
                    .upper
                    .iter()
                    .chain(&shape.lower)
                    .all(|v| v.abs() <= 2.0),
                "a mouth contour exceeds two reference widths",
            )?;
            require(
                gaps().all(|gap| gap >= 0.0),
                "the upper mouth contour must not cross the lower one",
            )?;
            require(
                gaps().any(|gap| gap > 0.0) != name.is_closed(),
                "only a closed mouth must be a contact curve",
            )?;
        }
        Ok(())
    }

    fn mix(&self, a: MouthName, b: MouthName, t: f64) -> Bounds {
        let [a, b] = [a, b].map(|name| Bounds::of(&self[name]));
        blend(&a, &b, [1.0 - t, t])
    }

    #[must_use]
    pub fn mouth_bounds(&self, opening: f64, width: f64, form: f64) -> Bounds {
        use MouthName::{
            Closed, ClosedHappy, ClosedSad, Half, HalfHappy, HalfSad, Open, Round, Wide,
        };
        let neutral = if opening <= 0.5 {
            self.mix(Closed, Half, opening * 2.0)
        } else {
            self.mix(Half, Open, opening * 2.0 - 1.0)
        };
        let target = if width < 0.0 {
            self.mix(Closed, Round, (opening / 0.3).min(1.0))
        } else {
            let mut grin = self.mix(Closed, Wide, (opening / 0.2).min(1.0));
            // As the jaw drops, the lower teeth go down behind their lip.
            grin.teeth[1] *= 1.0 - smoothstep((opening - 0.25) / 0.35);
            grin
        };
        let shaped = blend(&neutral, &target, [1.0 - width.abs(), width.abs()]);
        if form == 0.0 {
            return shaped;
        }
        let (closed, half) = if form > 0.0 {
            (ClosedHappy, HalfHappy)
        } else {
            (ClosedSad, HalfSad)
        };
        let t = (opening * 2.0).min(1.0);
        let change = blend(
            &self.mix(closed, half, t),
            &self.mix(Closed, Half, t),
            [1.0, -1.0],
        );
        let strength = mouth_expression_strength(opening);
        let mut change = blend(&change, &change, [strength, 0.0]);
        if form > 0.0 {
            change = blend(&change, &self.laugh(), [1.0, 1.0 - strength]);
        }
        let weight = EXPRESSED * smoothstep(form.abs()) * (1.0 - width.abs());
        // The corners take half of the bend and the middle the rest.
        let bend = f64::midpoint(change.upper[16], change.lower[16]);
        for y in change.upper.iter_mut().chain(&mut change.lower) {
            *y -= 0.5 * bend;
        }
        blend(&shaped, &change, [1.0, weight])
    }

    /// What a smile changes in the fully open mouth.
    fn laugh(&self) -> Bounds {
        const HUNG: f64 = 0.7;
        let [closed, happy, open] =
            [MouthName::Closed, MouthName::ClosedHappy, MouthName::Open].map(|name| &self[name]);
        let hung = open_smile(open, closed, happy);
        // The closed lips of a small mouth smile wider than its open ones do.
        let wider = widened(&self[MouthName::Half], &self[MouthName::HalfHappy]) - 1.0;
        let upper = std::array::from_fn(|i| HUNG * (hung.upper[i] - open.upper[i]));
        let lower = std::array::from_fn(|i| 0.5 * HUNG * (hung.lower[i] - open.lower[i]));
        Bounds {
            width: HUNG * open.width * wider,
            bows: [bow(&upper), bow(&lower)],
            upper,
            lower,
            teeth: [0.0; 2],
        }
    }

    /// Where the drawn contours' own level stands at each `x`. The seam is the
    /// character's own closed line. How much more it bows than the drawn closed
    /// one is gone once the lips have parted, and its kinks go with its ink.
    pub fn level<'a>(&self, hole: &'a Hole, opening: f64) -> impl Fn(f64) -> f64 + use<'a> {
        let closed = Curve::new(&self[MouthName::Closed].upper);
        let own = move |x: f64| {
            let drawn = hole.span() * closed.at((x - hole.x0) / hole.span());
            hole.seam_y(x) - hole.chord_y(x) - drawn
        };
        let xs = linspace(hole.x0, hole.x1, 33);
        let bow = Polynomial::fit(&xs, &xs.iter().map(|&x| own(x)).collect::<Vec<_>>(), 2);
        let [bowed, kinked] = [PARTED, SEAM_FADE].map(|by| 1.0 - smoothstep(opening / by));
        move |x| {
            let bow = bow.at(x.clamp(hole.x0, hole.x1));
            hole.chord_y(x) + bow * bowed + (own(x) - bow) * kinked
        }
    }

    #[must_use]
    pub fn mouth_pose(
        &self,
        points: &[DVec2],
        hole: &Hole,
        opening: f64,
        width: f64,
        form: f64,
        lip: Option<Lip>,
    ) -> Vec<DVec2> {
        /// How deep below its edge the lower lip is taken along only by half as
        /// much as the edge when that narrows, and only by how far all of it goes
        /// down for this far to either side.
        const DEEP: f64 = 0.25;
        let span = hole.span();
        let shape = self.mouth_bounds(opening, width, form);
        let (upper, lower) = (Curve::new(&shape.upper), Curve::new(&shape.lower));
        let level = self.level(hole, opening);
        let bottom = |x: f64| {
            let u = (x - hole.x0) / span;
            level(x) + span * lower.at(u).max(upper.at(u))
        };
        let thinned = smoothstep(opening / THINNED);
        let kept = self.lip_kept(opening, width);
        let deep = |depth: f64| smoothstep(depth / (DEEP * span));
        let around = |x: f64, deep: f64, line: &dyn Fn(f64) -> f64| {
            let near = [-2.0, -1.0, 0.0, 1.0, 2.0];
            let line = near.map(|step| line(x + step * 0.5 * DEEP * span * deep));
            line.iter().sum::<f64>() / near.len() as f64
        };
        let lower_lip = |p: &DVec2, edge: f64| {
            let depth = p.y - edge;
            let from = hole.seam_y(p.x) - around(p.x, deep(depth), &|x| hole.seam_y(x));
            // The lip starts below the ink of the closed line, and on an open mouth
            // right at the line round that.
            let to = depth.min(0.0) + kept * (depth.max(0.0) + from - thinned * hole.ink(p.x));
            let deep = deep(kept * depth);
            let across = 1.0 + (shape.width - 1.0) * (1.0 - 0.5 * deep);
            dvec2(
                hole.centre() + (p.x - hole.centre()) * across,
                to + around(p.x, deep, &bottom),
            )
        };
        let pose = |p: &DVec2| {
            let u = (p.x - hole.x0) / span;
            let (top, bottom, seam) = hole.edges(p.x);
            let side = smoothstep(((2.0 * u - 1.0).abs() - 0.92) / 0.1);
            let open = opening * (1.0 - (1.0 - opening) * side);
            let source = (seam + (top - seam) * open, seam + (bottom - seam) * open);
            let level = level(p.x);
            let top = level + span * upper.at(u);
            let target = (top, (level + span * lower.at(u)).max(top));
            let y = match lip {
                None => transfer_y(p.y, source, target),
                Some(Lip::Upper) => p.y + (target.0 - source.0),
                Some(Lip::Lower) => return lower_lip(p, source.1),
            };
            dvec2(hole.centre() + (u - 0.5) * span * shape.width, y)
        };
        points.iter().map(pose).collect()
    }
}

#[must_use]
pub fn transfer_y(y: f64, source: (f64, f64), target: (f64, f64)) -> f64 {
    let v = ((y - source.0) / (source.1 - source.0).max(1e-8)).clamp(0.0, 1.0);
    let inside = target.0 * (1.0 - v) + target.1 * v;
    inside + (y - source.0).min(0.0) + (y - source.1).max(0.0)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn guide() -> MouthGuide {
        let shape = |name: MouthName| {
            let (width, rise, drop, bend, teeth) = match name {
                MouthName::Closed => (1.0, 0.0, 0.0, 0.0, 0.0),
                MouthName::ClosedHappy => (1.1, 0.0, 0.0, 0.1, 0.0),
                MouthName::ClosedSad => (1.0, 0.0, 0.0, -0.1, 0.0),
                MouthName::Half => (0.9, 0.1, 0.2, 0.0, 0.2),
                MouthName::HalfHappy => (1.0, 0.1, 0.2, 0.1, 0.2),
                MouthName::HalfSad => (0.9, 0.1, 0.2, -0.1, 0.2),
                MouthName::Wide => (1.2, 0.1, 0.1, 0.0, 0.4),
                MouthName::Round => (0.5, 0.2, 0.2, 0.0, 0.0),
                MouthName::Open => (1.0, 0.2, 0.5, 0.0, 0.3),
            };
            let curve = |depth: f64| {
                std::array::from_fn(|i| {
                    let u = i as f64 / 32.0;
                    depth * 2.0 * (u * (1.0 - u)).sqrt() + bend * 4.0 * u * (1.0 - u)
                })
            };
            let (upper, lower) = (curve(-rise), curve(drop));
            MouthShape {
                width,
                bows: [bow(&upper), bow(&lower)],
                upper,
                lower,
                teeth: [teeth, if name == MouthName::Wide { 0.6 } else { 0.0 }],
                lip: if name.is_closed() { 1.0 } else { 0.5 },
                shadow: 0.0,
            }
        };
        MouthGuide {
            shapes: MouthName::ALL.map(shape),
            art: MouthArtwork {
                open_image: Rgba8::new(1, 1, [0; 4]),
                open_teeth: [None, None],
                closed_image: Rgba8::new(1, 1, [0; 4]),
                closed_from: ClosedFrom::Picture,
                lip: None,
                teeth: [None, None],
                open_corners: [DVec2::ZERO, DVec2::X],
                closed_corners: [DVec2::ZERO, DVec2::X],
                reference_width: 1.0,
                line_width: 0.1,
            },
        }
    }

    pub fn hole() -> Hole {
        let xs: Vec<f64> = (0..=20).map(f64::from).collect();
        let edge = |sign: f64| {
            xs.iter()
                .map(|x| 50.0 + sign * 4.0 * (1.0 - ((x - 10.0) / 10.0).powi(2)).sqrt())
                .collect()
        };
        let seam = [dvec2(0.0, 50.0), dvec2(20.0, 50.0)];
        Hole::new(xs.clone(), edge(-1.0), edge(1.0), seam)
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn bounds_pass_through_the_drawn_mouths() {
        let guide = guide();
        for (opening, width, name) in [
            (0.0, 0.0, MouthName::Closed),
            (0.5, 0.0, MouthName::Half),
            (1.0, 0.0, MouthName::Open),
            (0.4, -1.0, MouthName::Round),
            (0.2, 1.0, MouthName::Wide),
        ] {
            assert_eq!(
                guide.mouth_bounds(opening, width, 0.0),
                Bounds::of(&guide[name])
            );
        }
        close(guide.mouth_bounds(0.0, 0.0, 1.0).width, 1.13);
        close(guide.mouth_bounds(1.0, 0.0, 1.0).width, 1.0 + 0.91 / 9.0);
        close(guide.mouth_bounds(1.0, 0.0, -1.0).width, 1.0);
    }

    #[test]
    fn the_upper_teeth_keep_their_length_and_the_lower_ones_sink_with_the_jaw() {
        let guide = guide();
        for (opening, width, teeth) in [
            (0.2, 1.0, [0.08, 0.12]),
            (0.425, 1.0, [0.08, 0.06]),
            (0.6, 1.0, [0.08, 0.0]),
            (1.0, 1.0, [0.08, 0.0]),
            (1.0, 0.5, [0.145, 0.0]),
            (1.0, 0.0, [0.21, 0.0]),
        ] {
            let bounds = guide.mouth_bounds(opening, width, 0.0);
            close(bounds.teeth[0], teeth[0]);
            close(bounds.teeth[1], teeth[1]);
            assert!(bounds.gap() >= teeth[0] + teeth[1] - 1e-9);
        }
    }

    /// The guide from pictures with a lower lip as deep as this when closed, and in
    /// the half open, wide, round and open mouth, with a shadow so dark below it.
    fn lipped(closed: f64, open: [f64; 4], shadow: f64) -> MouthGuide {
        let mut guide = guide();
        guide.art.lip = Some([closed; 33]);
        guide[MouthName::Closed].lip = closed;
        let names = [
            MouthName::Half,
            MouthName::Wide,
            MouthName::Round,
            MouthName::Open,
        ];
        for (name, lip) in names.into_iter().zip(open) {
            (guide[name].lip, guide[name].shadow) = (lip, shadow);
        }
        guide.compare_lips();
        guide
    }

    #[test]
    fn an_open_mouth_keeps_as_much_of_the_lower_lip_as_its_picture_shows() {
        let kept = |guide: &MouthGuide| {
            [(0.5, 0.0), (0.2, 1.0), (0.3, -1.0), (1.0, 0.0)]
                .map(|(opening, width)| guide.lip_kept(opening, width))
        };
        let told = lipped(0.2, [0.1, 0.16, 0.04, 0.12], 2.0);
        for (kept, share) in kept(&told).into_iter().zip([0.5, 0.8, 0.2, 0.6]) {
            close(kept, share);
        }
        assert_eq!(told.art.lip, Some([0.2; 33]));
        assert_eq!(
            [-1.0, 0.0, 1.0].map(|width| told.lip_kept(0.0, width)),
            [1.0; 3]
        );
        // Pictures cut off at the line round the mouth do not tell.
        let cut = lipped(0.2, [0.01; 4], 0.0);
        assert_eq!(kept(&cut), [LIP_KEPT; 4]);
        assert!(cut.art.lip.is_some());
        // A shadow below the open mouths stays, and so does the drawing's own.
        assert_eq!(lipped(0.2, [0.1; 4], 20.0).art.lip, None);
        assert_eq!(lipped(0.01, [0.0; 4], 0.0).art.lip, None);
    }

    #[test]
    fn a_lower_lip_gets_as_thin_as_drawn_and_starts_at_the_line_round_an_open_mouth() {
        let (guide, mut hole) = (guide(), hole());
        hole.seam_ink = Some([0.4; 33]);
        let below = |opening: f64, depth: f64| {
            let (_, bottom, seam) = hole.edges(10.0);
            let edge = seam + (bottom - seam) * opening;
            let p = dvec2(10.0, edge + depth);
            let moved = guide.mouth_pose(&[p], &hole, opening, 0.0, 0.0, Some(Lip::Lower))[0];
            let bounds = guide.mouth_bounds(opening, 0.0, 0.0);
            moved.y - (50.0 + hole.span() * bounds.lower[16])
        };
        for depth in [0.4, 2.4, 6.0] {
            close(below(0.0, depth), depth);
        }
        for (depth, to) in [(0.4, 0.0), (2.4, 1.0)] {
            let found = below(1.0, depth);
            assert!((found - to).abs() < 0.05, "{depth} {found}");
        }
    }

    #[test]
    fn a_line_below_the_lips_does_not_take_on_the_kinks_of_theirs() {
        let (guide, mut hole) = (guide(), hole());
        let mut chin = |dip: f64| {
            let line: Contour =
                std::array::from_fn(|i| dip * (1.0 - (i as f64 - 16.0).abs() / 3.0).max(0.0));
            hole.seam_curve = Some(Curve::new(&line));
            let at = |x: f64| {
                let (_, bottom, seam) = hole.edges(x);
                dvec2(x, 55.0 + 0.5 * (bottom - seam))
            };
            let line: Vec<DVec2> = (0..21).map(|i| at(6.0 + 0.4 * f64::from(i))).collect();
            guide.mouth_pose(&line, &hole, 0.5, 0.0, 0.0, Some(Lip::Lower))
        };
        let (kinked, plain) = (chin(0.03), chin(0.0));
        let off = kinked.iter().zip(&plain).map(|(a, b)| (a.y - b.y).abs());
        assert!(
            off.clone().fold(0.0, f64::max) < 0.2,
            "{:?}",
            off.collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_lower_lip_narrows_with_its_edge_and_less_far_below_it() {
        let (guide, hole) = (guide(), hole());
        let across = |y: f64| {
            let ends = [dvec2(5.0, y), dvec2(15.0, y)];
            let [left, right] = guide
                .mouth_pose(&ends, &hole, 0.3, -1.0, 0.0, Some(Lip::Lower))
                .try_into()
                .unwrap();
            (right.x - left.x) / 10.0
        };
        // The round mouth is half as wide as the hole.
        close(across(hole.seam_y(5.0)), 0.5);
        close(across(64.0), 0.75);
    }

    #[test]
    fn an_open_smile_hangs_from_the_line_of_the_closed_one() {
        let mut guide = guide();
        let [closed, happy, half] =
            [MouthName::Closed, MouthName::ClosedHappy, MouthName::Half].map(|name| &guide[name]);
        guide[MouthName::HalfHappy] = open_smile(half, closed, happy);
        let line = guide.mouth_bounds(0.0, 0.0, 1.0).upper;
        for opening in [0.2, 0.5] {
            let [smile, still] = [1.0, 0.0].map(|form| guide.mouth_bounds(opening, 0.0, form));
            for i in 0..33 {
                close(smile.upper[i] - smile.upper[0], line[i] - line[0]);
                close(
                    smile.lower[i] - smile.upper[i],
                    still.lower[i] - still.upper[i],
                );
            }
        }
        let bow = |form| {
            let upper = guide.mouth_bounds(1.0, 0.0, form).upper;
            (upper[0], upper[16] - upper[0])
        };
        let (still, smiling) = (bow(0.0), bow(1.0));
        assert!(still.1 < -0.1 && smiling.1 > 0.0, "{still:?} {smiling:?}");
        assert!(smiling.0 < still.0, "{still:?} {smiling:?}");
    }

    #[test]
    fn the_lips_part_along_their_own_line_and_then_take_the_drawn_shape() {
        let (mut guide, mut hole) = (guide(), hole());
        guide[MouthName::Closed].upper = std::array::from_fn(|i| 0.02 * (i as f64).sin());
        guide[MouthName::Closed].lower = guide[MouthName::Closed].upper;
        let own: Contour =
            std::array::from_fn(|i| 0.05 * (i as f64 / 32.0 * std::f64::consts::PI).sin());
        hole.seam_curve = Some(Curve::new(&own));
        for x in [2.0, 7.0, 13.0] {
            let own = dvec2(x, hole.seam_y(x));
            let shut = guide.mouth_pose(&[own], &hole, 0.0, 0.0, 0.0, Some(Lip::Upper))[0];
            assert!(shut.distance(own) < 1e-9, "{shut} {own}");
            assert!((own.y - hole.chord_y(x)).abs() > 0.1);
            close(guide.level(&hole, 0.3)(x), hole.chord_y(x));
        }
    }

    #[test]
    fn the_kinks_of_a_closed_line_go_with_its_ink_and_its_bow_later() {
        let (mut guide, mut hole) = (guide(), hole());
        guide[MouthName::Closed].upper = [0.0; 33];
        guide[MouthName::Closed].lower = [0.0; 33];
        let kinked = |size: f64| -> Contour {
            std::array::from_fn(|i| {
                let u = i as f64 / 16.0 - 1.0;
                0.1 * (1.0 - u * u) + if i == 12 { size } else { 0.0 }
            })
        };
        hole.seam_curve = Some(Curve::new(&kinked(0.03)));
        // How far the line is from level beside its kink and at it.
        let level = |opening: f64| {
            let level = guide.level(&hole, opening);
            [13, 12].map(|i| {
                let x = hole.x0 + hole.span() * f64::from(i) / 32.0;
                level(x) - hole.chord_y(x)
            })
        };
        let [beside, at] = level(0.0);
        assert!(at - beside > 0.4, "{at} {beside}");
        let [beside, at] = level(SEAM_FADE);
        assert!((at - beside).abs() < 0.1 && at > 0.8, "{at} {beside}");
    }

    #[test]
    fn a_pose_carries_the_hole_onto_the_drawn_mouth() {
        let (guide, hole) = (guide(), hole());
        let edges = [dvec2(10.0, 46.0), dvec2(10.0, 54.0)];
        let open = guide.mouth_pose(&edges, &hole, 1.0, 0.0, 0.0, None);
        close(open[0].y, 46.0);
        close(open[1].y, 60.0);
        let lip = guide.mouth_pose(&edges, &hole, 1.0, 0.0, 0.0, Some(Lip::Upper));
        close(lip[1].y, 54.0);
        let wide = guide.mouth_pose(&[dvec2(20.0, 50.0)], &hole, 1.0, 1.0, 0.0, None);
        close(wide[0].x, 22.0);
    }

    #[test]
    fn unusable_guides_are_refused() {
        let check = |change: fn(&mut MouthGuide)| {
            let mut mouth = guide();
            change(&mut mouth);
            mouth.check()
        };
        assert!(check(|_| ()).is_ok());
        assert!(check(|m| m[MouthName::Open].width = f64::NAN).is_err());
        assert!(check(|m| m[MouthName::Open].lower[3] = -1.0).is_err());
        assert!(check(|m| m[MouthName::ClosedSad].lower[3] = 1.0).is_err());
        assert!(check(|m| m[MouthName::Half] = m[MouthName::Closed].clone()).is_err());
        assert!(check(|m| m.art.open_corners.reverse()).is_err());
        assert!(check(|m| m.art.line_width = f64::INFINITY).is_err());
        assert!(check(|m| m.art.line_width = f64::NAN).is_err());
        assert!(check(|m| m.art.reference_width = f64::INFINITY).is_err());
        assert!(check(|m| m[MouthName::Open].upper[3] = f64::NAN).is_err());
    }
}
