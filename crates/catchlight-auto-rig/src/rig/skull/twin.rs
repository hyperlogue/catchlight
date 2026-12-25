//! Where an ear lies that the drawing hides, for it to mirror the other one once
//! the head faces the viewer.

use glam::{DVec2, dvec2};

use super::{EAR, Look, On, Rect, Skull};

/// How the drawing shows the ear it hides behind the cheek.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HiddenEar {
    /// How far a turn to the front brings it out, where 1 is as far as an ear
    /// that is drawn.
    pub tuck: f64,
    /// How far it lies below the mirror image of the other ear, in half face
    /// widths.
    pub down: f64,
}

impl HiddenEar {
    /// Like the ears that are drawn.
    pub const DRAWN: Self = Self {
        tuck: 1.0,
        down: 0.0,
    };
}

pub struct Twin<'a> {
    head: &'a Skull,
    side: f64,
    /// Where the other ear and this one stand out from the head, in the drawing
    /// and from the front, and how much wider they get on the way.
    roots: [[DVec2; 2]; 2],
    wider: [f64; 2],
    /// Where the other one's root would be on this side, from the front.
    across: DVec2,
}

impl<'a> Twin<'a> {
    /// The twin of the ear in `own`, which goes along with what `near` bounds.
    pub fn of(head: &'a Skull, near: &Rect, own: &Rect) -> Self {
        let front = Look::default();
        let seen = |root| [head.rest, front].map(|look| head.seen_at(root, look, On::Skin));
        let row = |of: &Rect| (of.cy() - head.origin.y) / head.unit;
        let side = head.rest.yaw.signum();
        let root = seen(head.root(-side, row(near)));
        let mut high = row(near);
        for _ in 0..4 {
            high += root[1].y - seen(head.root(side, high))[1].y;
        }
        let mut twin = Self {
            head,
            side,
            roots: [root, seen(head.root(side, high))],
            wider: [head.ear_width(near, 0.0), 1.5],
            across: seen(head.root(side, high))[1],
        };
        for _ in 0..4 {
            let bounds = twin.bounds(own, HiddenEar::DRAWN);
            twin.roots[1] = seen(head.root(side, row(&bounds)));
            twin.wider[1] = head.ear_width(&bounds, 0.0);
        }
        twin
    }

    /// How far a turn to the front brings it out from behind the cheek.
    fn out(&self, set: HiddenEar) -> f64 {
        self.side * set.tuck * EAR * self.head.rest.yaw.abs().sin()
    }

    /// The box of the aligned frame it fills for the other one to fill `own`.
    pub fn bounds(&self, own: &Rect, set: HiddenEar) -> Rect {
        let [[from, to], [low, high]] = self.roots;
        let corners = own.corners().map(|p| {
            let off = (p - self.head.origin) / self.head.unit - from;
            let x = self.across.x - off.x * self.wider[0];
            let x = low.x + (x - high.x - self.out(set)) / self.wider[1];
            let y = off.y + to.y - high.y + low.y + set.down;
            self.head.origin + dvec2(x, y) * self.head.unit
        });
        Rect::of(&corners)
    }

    /// The place of the other ear that `p` mirrors, both in the aligned frame.
    pub fn mirrors(&self, p: DVec2, set: HiddenEar) -> DVec2 {
        let [[from, to], [low, high]] = self.roots;
        let p = (p - self.head.origin) / self.head.unit;
        let x = high.x + (p.x - low.x) * self.wider[1] + self.out(set);
        let y = p.y - set.down + high.y - low.y;
        let off = dvec2((self.across.x - x) / self.wider[0], y - to.y);
        self.head.origin + (from + off) * self.head.unit
    }

    /// How much finer its columns have to be to show as much as the other's.
    pub fn finer(&self) -> f64 {
        self.wider[1] / self.wider[0]
    }
}
