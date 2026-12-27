//! The lines that a map has along the borders between the arms and the body. A
//! black one is the outline of the arm, which lies in front there, a white one
//! that of the body, which covers a strip of the arm.

use super::map::{ARMS, HEAD, HELD, LIMBS, REST, SCRAP, UNDER, beside, longer, present, side};
use crate::grid::{Grid, Mask};
use crate::ops::label::label;
use crate::ops::{morph, resample, sample};

/// The most that a line is wide and how far it is from what it follows, in face
/// heights, and in texels of the map where that is more.
const WIDE: f64 = 0.04;
const LEAST: f64 = 12.0;
/// The least length of one, in face heights: more than a gap between fingers.
const LONG: f64 = 0.3;
/// Over how much of a border its line is evened out, in face heights.
const ALONG: f64 = 0.03;

#[derive(Debug)]
pub struct Seams {
    pub black: Mask,
    pub white: Mask,
}

impl Seams {
    /// Takes the lines out of what a map shows, with `unit` of its texels to a
    /// face height: all that is long, thin and black or white beside an arm.
    pub fn taken(shown: &mut Grid<u8>, unit: f64) -> Option<Self> {
        let wide = (WIDE * unit).max(LEAST);
        let arms = around(&shown.map(|&name| side(name).is_some()), wide);
        let [black, white] = [HELD, HEAD].map(|name| {
            let own = shown.map(|&found| found == name);
            if !own.and(&arms).any() {
                return Mask::new(own.h(), own.w(), false);
            }
            let core = sample::inset(&own).map(|&inside| inside > 0.5 * wide);
            let thin = own.and(&arms).and_not(&around(&core, 0.5 * wide + 1.0));
            longer(&thin, LONG * unit)
        });
        let seams = Self { black, white };
        let lines = seams.lines();
        shown.fill_where(&lines, 0);
        lines.any().then_some(seams)
    }

    pub fn lines(&self) -> Mask {
        self.black.or(&self.white)
    }

    pub fn map(&self, laid: impl Fn(&Mask) -> Mask) -> Self {
        Self {
            black: laid(&self.black),
            white: laid(&self.white),
        }
    }
}

/// What is at most that far from `mask`.
fn around(mask: &Mask, reach: f64) -> Mask {
    if mask.any() {
        sample::distance(&mask.not()).map(|&away| away <= reach)
    } else {
        mask.clone()
    }
}

/// How far each texel is from a border between two pieces that one of the
/// `lines` follows.
pub fn followed(pieces: &Grid<u8>, lines: &Mask, unit: f64) -> Option<Grid<f64>> {
    let near = around(lines, WIDE * unit);
    let border = pieces.like(|at| {
        let other = |next| pieces[next] > 0 && pieces[next] != pieces[at];
        near[at] && pieces[at] > 0 && beside(at, pieces.shape()).any(other)
    });
    border.any().then(|| sample::distance(&border.not()))
}

/// Lays what of an arm is nearest to a border with a white line under the body.
pub fn layered(pieces: &mut Grid<u8>, labels: &Grid<u8>, white: &Mask, unit: f64) {
    if !white.any() {
        return;
    }
    // At its end a line touches the next part of the arm as well.
    let (away, line) = sample::nearest(&white.not());
    let arm = sample::nearest_cell(&labels.map(|&label| side(label).is_none()));
    let follows = |at| away[at] <= WIDE * unit && labels[arm[line[at]]] == labels[at];
    let body = pieces.map(|&piece| piece == REST);
    let body = morph::dilate(&body, &morph::square(3), 1);
    for (limb, under) in LIMBS.into_iter().zip(UNDER) {
        let own = pieces.map(|&piece| piece == limb);
        let border = own.and(&body);
        let covered = border.like(|at| border[at] && follows(at));
        if !covered.any() {
            continue;
        }
        let [all, covered] =
            [&border, &covered].map(|mask| resample::gaussian(&mask.to_gray(), ALONG * unit));
        let mut behind = Mask::new(own.h(), own.w(), false);
        for part in present(&own.zip(labels, |&own, &label| if own { label } else { 0 })) {
            let part_of = own.zip(labels, |&own, &label| own && label == part);
            let told = border.and(&part_of);
            let told = if told.any() { &told } else { &border };
            let nearest = sample::nearest_cell(&told.not());
            let nearer = part_of.zip(&nearest, |&on, &at| on && covered[at] > 0.5 * all[at]);
            if ARMS.contains(&part) {
                behind = behind.or(&nearer);
            } else if 2 * nearer.count() > part_of.count() {
                // Only an upper arm passes from under the body to over it.
                behind = behind.or(&part_of);
            }
        }
        for under in [true, false] {
            let half = own.zip(&behind, |&own, &behind| own && behind == under);
            let patches = label(&half, false);
            let areas = patches.areas();
            let scraps = patches.mask_where(|i| (areas[i - 1] as f64) < SCRAP * unit * unit);
            behind.fill_where(&scraps, !under);
        }
        pieces.fill_where(&behind, under);
    }
}

#[cfg(test)]
mod tests {
    use super::super::map::TORSO;
    use super::*;

    const UNIT: f64 = 300.0;

    /// The torso on the left of an arm, of which the lower half is the
    /// forearm.
    fn beside() -> Grid<u8> {
        Grid::from_fn(400, 300, |y, x| {
            if x < 150 {
                TORSO
            } else {
                ARMS[0] + u8::from(y >= 200)
            }
        })
    }

    #[test]
    fn only_long_thin_marks_beside_an_arm_are_lines() {
        let mut shown = beside();
        let marks = [
            (20..160, 145..155, HELD),
            (160..380, 145..155, HEAD),
            // A gap between two fingers, a thing held, the head, and a strap
            // far from the arm.
            (220..280, 200..206, HELD),
            (300..360, 200..260, HELD),
            (0..60, 60..120, HEAD),
            (100..390, 40..50, HELD),
        ];
        for (rows, columns, name) in marks {
            for at in rows.flat_map(|y| columns.clone().map(move |x| (y, x))) {
                shown[at] = name;
            }
        }
        let seams = Seams::taken(&mut shown, UNIT).unwrap();
        for (y, x, black, white) in [(90, 150, true, false), (270, 150, false, true)] {
            assert_eq!((seams.black[(y, x)], seams.white[(y, x)]), (black, white));
            assert_eq!(shown[(y, x)], 0);
        }
        let kept = [((250, 203), HELD), ((330, 230), HELD), ((30, 90), HEAD)];
        for (at, name) in kept.into_iter().chain([((200, 45), HELD)]) {
            assert!(!seams.lines()[at]);
            assert_eq!(shown[at], name);
        }
        assert!(Seams::taken(&mut beside(), UNIT).is_none());
    }

    #[test]
    fn an_upper_arm_passes_under_the_body_and_a_forearm_goes_as_a_whole() {
        let labels = beside();
        let under = |rows: std::ops::Range<usize>| {
            let mut pieces = labels.map(|&label| if label == TORSO { REST } else { LIMBS[0] });
            let white = Mask::from_fn(400, 300, |y, x| {
                rows.contains(&y) && (145..155).contains(&x)
            });
            layered(&mut pieces, &labels, &white, UNIT);
            assert!((0..400).all(|y| pieces[(y, 100)] == REST));
            [30, 170, 230, 370].map(|y| pieces[(y, 250)] == UNDER[0])
        };
        assert_eq!(under(0..0), [false; 4]);
        assert_eq!(under(0..100), [true, false, false, false]);
        assert_eq!(under(0..200), [true, true, false, false]);
        assert_eq!(under(0..280), [true, true, false, false]);
        assert_eq!(under(0..350), [true; 4]);
    }
}
