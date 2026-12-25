use std::collections::BTreeMap;
use std::ops::{Index, IndexMut};

use glam::{DVec2, dvec2};

use super::expr::{Curve, Hole, Lip, mouth_expression_strength};
use super::frame::SIDES;
use crate::error::{Result, RigError};
use crate::grid::Rgba8;
use crate::ops::math::{interp, smoothstep};

pub type Contour = [f64; 33];

/// By this opening the lips keep nothing of the closed line.
const PARTED: f64 = 0.3;
/// How far a full smile or frown goes past the drawn one.
const EXPRESSED: f64 = 1.3;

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
    pub teeth_fraction: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MouthArtwork {
    pub open_image: Rgba8,
    pub smile_image: Option<Rgba8>,
    pub closed_image: Rgba8,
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

#[derive(Debug, Clone, PartialEq)]
pub struct ClosedEye {
    pub samples: Contour,
    pub lash_image: Rgba8,
    pub fold_image: Option<Rgba8>,
    pub corners: [DVec2; 2],
    pub reference_height: f64,
}

/// What a character's mouth and lids look like in its expressions, as
/// [`Character::guides`](crate::Character::guides) reads them from drawings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExpressionGuides {
    pub(crate) mouth: Option<MouthGuide>,
    pub(crate) closed_eyes: Option<BTreeMap<&'static str, ClosedEye>>,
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

impl ExpressionGuides {
    pub(crate) fn check(&self) -> Result<()> {
        if let Some(mouth) = &self.mouth {
            mouth.check()?;
        }
        if let Some(eyes) = &self.closed_eyes {
            require(
                !eyes.is_empty() && eyes.keys().all(|side| SIDES.contains(side)),
                "closed-eye guidance needs an eye",
            )?;
            for eye in eyes.values() {
                eye.check()?;
            }
        }
        Ok(())
    }
}

impl ClosedEye {
    fn check(&self) -> Result<()> {
        require(
            left_to_right(&self.corners),
            "artwork corners must run left to right",
        )?;
        require(
            positive(self.reference_height),
            "closed-eye artwork needs a height",
        )?;
        require(
            self.samples.iter().all(|v| v.abs() <= 2.0),
            "closed-eye curves must stay within two eye heights",
        )?;
        require(
            self.samples[0].abs() <= 1e-6 && self.samples[32].abs() <= 1e-6,
            "closed-eye curves must meet the original corners",
        )
    }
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

/// An open mouth's smile: it hangs from the line that the closed lips smile
/// along, and its upper lip loses its arch.
#[must_use]
pub fn open_smile(open: &MouthShape, closed: &MouthShape, happy: &MouthShape) -> MouthShape {
    let line = |i: usize| closed.upper[i] + EXPRESSED * (happy.upper[i] - closed.upper[i]);
    let shift = |i: usize| (line(i) - open.upper[i]) / EXPRESSED;
    MouthShape {
        width: open.width * (happy.width / closed.width).clamp(1.0, 1.25),
        upper: std::array::from_fn(|i| open.upper[i] + shift(i)),
        lower: std::array::from_fn(|i| open.lower[i] + shift(i)),
        teeth_fraction: open.teeth_fraction,
    }
}

type Bounds = (f64, Contour, Contour);

fn blend(a: &Bounds, b: &Bounds, weights: [f64; 2]) -> Bounds {
    let mix = |a: f64, b: f64| a * weights[0] + b * weights[1];
    (
        mix(a.0, b.0),
        std::array::from_fn(|i| mix(a.1[i], b.1[i])),
        std::array::from_fn(|i| mix(a.2[i], b.2[i])),
    )
}

impl MouthGuide {
    fn check(&self) -> Result<()> {
        require(
            left_to_right(&self.art.open_corners) && left_to_right(&self.art.closed_corners),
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
                (0.0..=1.0).contains(&shape.teeth_fraction),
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
        let bounds = |name| {
            let shape = &self[name];
            (shape.width, shape.upper, shape.lower)
        };
        blend(&bounds(a), &bounds(b), [1.0 - t, t])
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
            self.mix(Closed, Wide, (opening / 0.2).min(1.0))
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
        let bend = f64::midpoint(change.1[16], change.2[16]);
        for y in change.1.iter_mut().chain(&mut change.2) {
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
        (
            HUNG * (hung.width - open.width),
            std::array::from_fn(|i| HUNG * (hung.upper[i] - open.upper[i])),
            std::array::from_fn(|i| 0.5 * HUNG * (hung.lower[i] - open.lower[i])),
        )
    }

    /// Where the drawn contours' own level stands at each `x`. The seam is the
    /// character's own closed line. What sets it apart from the drawn closed
    /// one is gone once the lips have parted.
    pub fn level<'a>(&self, hole: &'a Hole, opening: f64) -> impl Fn(f64) -> f64 + use<'a> {
        let closed = Curve::new(&self[MouthName::Closed].upper);
        let apart = 1.0 - smoothstep(opening / PARTED);
        move |x| {
            let chord = hole.chord_y(x);
            let own = hole.seam_y(x) - hole.span() * closed.at((x - hole.x0) / hole.span());
            chord + (own - chord) * apart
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
        let span = hole.span();
        let (scale, upper, lower) = self.mouth_bounds(opening, width, form);
        let (upper, lower) = (Curve::new(&upper), Curve::new(&lower));
        let level = self.level(hole, opening);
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
                Some(Lip::Lower) => p.y + (target.1 - source.1),
            };
            dvec2(hole.centre() + (u - 0.5) * span * scale, y)
        };
        points.iter().map(pose).collect()
    }

    #[must_use]
    pub fn tooth_fraction(&self, opening: f64, width: f64) -> f64 {
        use MouthName::{Closed, Half, Open, Round, Wide};
        let teeth = |name| self[name].teeth_fraction;
        let neutral = interp(opening, &[0.0, 0.5, 1.0], &[Closed, Half, Open].map(teeth));
        let target = teeth(if width < 0.0 { Round } else { Wide });
        neutral * (1.0 - width.abs()) + target * width.abs()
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
            let (width, rise, drop, bend, teeth_fraction) = match name {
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
            MouthShape {
                width,
                upper: curve(-rise),
                lower: curve(drop),
                teeth_fraction,
            }
        };
        MouthGuide {
            shapes: MouthName::ALL.map(shape),
            art: MouthArtwork {
                open_image: Rgba8::new(1, 1, [0; 4]),
                smile_image: None,
                closed_image: Rgba8::new(1, 1, [0; 4]),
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
            (0.4, 1.0, MouthName::Wide),
        ] {
            let (scale, upper, lower) = guide.mouth_bounds(opening, width, 0.0);
            close(scale, guide[name].width);
            close(upper[16], guide[name].upper[16]);
            close(lower[16], guide[name].lower[16]);
        }
        close(guide.mouth_bounds(0.0, 0.0, 1.0).0, 1.13);
        close(guide.mouth_bounds(1.0, 0.0, 1.0).0, 1.091);
        close(guide.mouth_bounds(1.0, 0.0, -1.0).0, 1.0);
        close(guide.tooth_fraction(0.75, 0.0), 0.25);
        close(guide.tooth_fraction(0.75, 0.5), 0.325);
    }

    #[test]
    fn an_open_smile_hangs_from_the_line_of_the_closed_one() {
        let mut guide = guide();
        let [closed, happy, half] =
            [MouthName::Closed, MouthName::ClosedHappy, MouthName::Half].map(|name| &guide[name]);
        guide[MouthName::HalfHappy] = open_smile(half, closed, happy);
        let (_, line, _) = guide.mouth_bounds(0.0, 0.0, 1.0);
        for opening in [0.2, 0.5] {
            let (_, upper, lower) = guide.mouth_bounds(opening, 0.0, 1.0);
            let (_, above, below) = guide.mouth_bounds(opening, 0.0, 0.0);
            for i in 0..33 {
                close(upper[i] - upper[0], line[i] - line[0]);
                close(lower[i] - upper[i], below[i] - above[i]);
            }
        }
        let bow = |form| {
            let (_, upper, _) = guide.mouth_bounds(1.0, 0.0, form);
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
            ExpressionGuides {
                mouth: Some(mouth),
                closed_eyes: None,
            }
            .check()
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

        let eye = ClosedEye {
            samples: [0.0; 33],
            lash_image: Rgba8::new(1, 1, [0; 4]),
            fold_image: None,
            corners: [DVec2::ZERO, DVec2::X],
            reference_height: 1.0,
        };
        let eyes = |eyes: &[&'static str], eye: &ClosedEye| {
            ExpressionGuides {
                mouth: None,
                closed_eyes: Some(eyes.iter().map(|&side| (side, eye.clone())).collect()),
            }
            .check()
        };
        assert!(eyes(&["r", "l"], &eye).is_ok());
        assert!(eyes(&["r"], &eye).is_ok());
        assert!(eyes(&[], &eye).is_err());
        let closed_eyes = Some(["r", "l"].map(|side| (side, eye.clone())).into());
        let both = ExpressionGuides {
            mouth: Some(guide()),
            closed_eyes,
        };
        assert!(both.check().is_ok());
        let none = ExpressionGuides {
            mouth: None,
            closed_eyes: None,
        };
        assert!(none.check().is_ok());
        let mut lifted = eye;
        lifted.samples[0] = 0.1;
        assert!(eyes(&["r", "l"], &lifted).is_err());
    }
}
