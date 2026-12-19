use std::collections::BTreeMap;
use std::ops::{Index, IndexMut};

use glam::{DVec2, dvec2};

use super::expr::{Curve, Hole, Lip, mouth_expression_strength};
use super::frame::SIDES;
use crate::error::{Result, RigError};
use crate::grid::Rgba8;
use crate::ops::math::{interp, smoothstep};

pub type Contour = [f64; 33];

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

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExpressionGuides {
    pub mouth: Option<MouthGuide>,
    pub closed_eyes: Option<BTreeMap<&'static str, ClosedEye>>,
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
    pub fn check(&self) -> Result<()> {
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
        if form == 0.0 || opening >= 1.0 {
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
        let weight =
            1.3 * smoothstep(form.abs()) * mouth_expression_strength(opening) * (1.0 - width.abs());
        blend(&shaped, &change, [1.0, weight])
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
        let closed = Curve::new(&self[MouthName::Closed].upper);
        let pose = |p: &DVec2| {
            let u = (p.x - hole.x0) / span;
            let (top, bottom, seam) = hole.edges(p.x);
            let side = smoothstep(((2.0 * u - 1.0).abs() - 0.92) / 0.1);
            let open = opening * (1.0 - (1.0 - opening) * side);
            let source = (seam + (top - seam) * open, seam + (bottom - seam) * open);
            let closed = closed.at(u);
            let top = seam + span * (upper.at(u) - closed);
            let target = (top, (seam + span * (lower.at(u) - closed)).max(top));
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
pub(crate) mod tests {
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
        close(guide.mouth_bounds(1.0, 0.0, 1.0).0, 1.0);
        close(guide.tooth_fraction(0.75, 0.0), 0.25);
        close(guide.tooth_fraction(0.75, 0.5), 0.325);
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
