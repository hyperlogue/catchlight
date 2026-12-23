//! Where the border between two pieces meets the outline of the figure.

use glam::DVec2;

use crate::grid::{Gray, Grid, Mask};
use crate::ops::label::label;
use crate::ops::{morph, sample};
use crate::rig::hair::paths::{distance, way};

/// How far at least and at most a border crosses open paint to the outline
/// where the line that it followed goes on, and how long it had followed it.
/// These and those below are in face heights.
const OPEN: [f64; 2] = [0.04, 0.25];
const FOLLOWED: f64 = 0.06;
/// How far along the outline the line may come out, and no nearer than this.
const OUT: [f64; 2] = [0.05, 1.0];
/// The most that comes to the piece behind so, in square face heights.
const WEDGE: f64 = 0.15;
/// How dark ink is that costs the least to go along, and what it saves.
const DARK: f32 = 25.0;
const SAVES: f64 = 0.93;
/// How cheap the way along the line has to be against the way across, and how
/// much of it has to be ink.
const WORTH: f64 = 0.9;
const INKED: f64 = 0.9;
/// How wide an outline is.
const OUTLINE: f64 = 0.018;
/// How wide the faint rim around solid paint is, in texels.
const RIM: f64 = 2.5;

/// What a border can follow.
pub struct Drawn<'a> {
    pub dark: &'a Gray,
    /// From how dark on it is ink.
    pub ink: f32,
    /// How far each texel is from the outside of the figure.
    pub outside: &'a Grid<f64>,
    pub unit: f64,
}

/// Moves the end of each border along the line that it follows. A map often
/// takes the wedge between a sleeve and the back behind it for the sleeve.
pub fn along_lines(pieces: &mut Grid<u32>, drawn: &Drawn<'_>) {
    let last = pieces.data().iter().copied().max().unwrap_or(0);
    let near = (drawn.unit / 415.0 * 1.5).round().max(1.0) as usize;
    let line = drawn.dark.map(|&dark| dark > drawn.ink);
    let line = morph::dilate(&line, &morph::square(3), near);
    for name in 2..=last {
        let border = border(pieces, name);
        let ends = border.zip(drawn.outside, |&on, &outside| on && outside <= 2.5);
        let ends = label(&ends, true);
        for end in 1..=ends.count {
            if let Some((wedge, behind)) = wedge(pieces, name, &ends.mask(end), &line, drawn) {
                pieces.fill_where(&wedge, behind);
            }
        }
    }
}

/// The texels of `name` next to a piece behind it.
fn border(pieces: &Grid<u32>, name: u32) -> Mask {
    let behind = pieces.map(|&piece| piece > 0 && piece < name);
    let behind = morph::dilate(&behind, &morph::square(3), 1);
    pieces.zip(&behind, |&piece, &beside| piece == name && beside)
}

/// What the piece `name` has beyond the line that its border leaves on the way
/// to `end`, and whose it is.
fn wedge(
    pieces: &Grid<u32>,
    name: u32,
    end: &Mask,
    line: &Mask,
    drawn: &Drawn<'_>,
) -> Option<(Mask, u32)> {
    let unit = drawn.unit;
    let (h, w) = pieces.shape();
    let border = border(pieces, name);
    let (along, _) = distance(&border, |_| 1.0, |at| end.data()[at].then_some(0.0));
    let most = (OPEN[1] * unit) as usize;
    let long = (FOLLOWED * unit).ceil() as usize;
    let mut counts = vec![[0_usize; 2]; most + long + 1];
    for (&along, &line) in along.data().iter().zip(line.data()) {
        if let Some(count) = counts.get_mut(along as usize).filter(|_| along.is_finite()) {
            count[0] += 1;
            count[1] += usize::from(line);
        }
    }
    let on = |from: usize| {
        let run = counts[from..from + long].iter();
        let [all, lined] = run.fold([0, 0], |sum, run| [sum[0] + run[0], sum[1] + run[1]]);
        2 * all >= long && 5 * lined >= 4 * all
    };
    let open = (0..=most).find(|&from| on(from))?;
    if (open as f64) < OPEN[0] * unit {
        return None;
    }
    let turn = (0..h * w).find(|&at| {
        let along = along.data()[at];
        along.is_finite() && along as usize == open + 1
    })?;

    let place = |at: usize| ((at / w) as f64, (at % w) as f64);
    let from = end.points().first().map(|&(y, x)| (y as f64, x as f64))?;
    let away = |at: usize| (place(at).0 - from.0).hypot(place(at).1 - from.1) / unit;
    let within = Mask::from_fn(h, w, |y, x| pieces[(y, x)] > 0 && away(y * w + x) < OUT[1]);
    let cost = |at: usize| 1.02 - SAVES * f64::from((drawn.dark.data()[at] / DARK).min(1.0));
    let (far, back) = distance(&within, cost, |at| (at == turn).then_some(0.0));
    let across = end.points().into_iter().map(|at| far[at]);
    let across = across.fold(f64::INFINITY, f64::min);
    let edge = |at: usize| {
        let (y, x) = (at / w, at % w);
        let inner = (3..h.saturating_sub(3)).contains(&y) && (3..w.saturating_sub(3)).contains(&x);
        inner && drawn.outside.data()[at] <= 1.5 && drawn.outside.data()[at] > 0.0
    };
    let out = (0..h * w).filter(|&at| edge(at) && away(at) > OUT[0]);
    let out = out.min_by(|&a, &b| far.data()[a].total_cmp(&far.data()[b]))?;
    if far.data()[out] > WORTH * across {
        return None;
    }
    let way = way(&back, out);
    let inked = way.iter().filter(|&&at| drawn.dark.data()[at] > drawn.ink);
    if (inked.count() as f64) < INKED * way.len() as f64 {
        return None;
    }

    let mut kept = pieces.map(|&piece| piece == name);
    for &at in &way {
        // Slanting steps would leave a way through.
        for (y, x) in [(at / w, at % w), (at / w, (at + 1).min(h * w - 1) % w)] {
            kept[(y, x)] = false;
        }
    }
    let parts = label(&kept, false);
    let beside = morph::dilate(end, &morph::square(3), 2).and(&kept);
    let part = parts.touched(&beside).into_iter().next()?;
    let wedge = parts.mask(part);
    if wedge.count() as f64 > WEDGE * unit * unit {
        return None;
    }
    let (_, behind) = sample::nearest(&pieces.map(|&piece| piece == 0 || piece >= name));
    let behind = behind[*end.points().first()?];
    Some((wedge, pieces[behind]))
}

/// Gives the outline of a piece behind back to it where the one before it has
/// run on along it. `shown` is where the figure is more than its faint rim.
pub fn outlined(pieces: &mut Grid<u32>, shown: &Mask, unit: f64) {
    let last = pieces.data().iter().copied().max().unwrap_or(0);
    let (h, w) = pieces.shape();
    let (outside, out) = sample::nearest(shown);
    for name in 2..=last {
        if !pieces.data().contains(&name) {
            continue;
        }
        let (away, behind) = sample::nearest(&pieces.map(|&piece| piece == 0 || piece >= name));
        // The far side of a gap is near too, but in the direction of the gap.
        let across = |at: (usize, usize)| {
            let to = |to: (usize, usize)| {
                DVec2::new(to.1 as f64 - at.1 as f64, to.0 as f64 - at.0 as f64)
            };
            let (out, behind) = (to(out[at]), to(behind[at]));
            out.dot(behind) > 0.7 * out.length() * behind.length()
        };
        *pieces = Grid::par_from_fn(h, w, |y, x| {
            let at = (y, x);
            let thin = away[at] + outside[at] <= OUTLINE * unit;
            if pieces[at] == name && shown[at] && thin && !across(at) {
                pieces[behind[at]]
            } else {
                pieces[at]
            }
        });
    }
    let (away, solid) = sample::nearest(&shown.not());
    *pieces = Grid::par_from_fn(h, w, |y, x| {
        let at = (y, x);
        let beside = pieces[solid[at]];
        let rim = pieces[at] > 0 && away[at] > 0.0 && away[at] <= RIM;
        if rim && beside > 0 {
            beside
        } else {
            pieces[at]
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIT: f64 = 400.0;

    #[test]
    fn a_sleeve_ends_along_its_own_line_and_not_where_the_map_ends_it() {
        // The line runs from the bottom up to the outline, at column 200, in
        // row 40. The map leaves it in row 100 and goes straight out.
        let line = |y: usize| 200.0 - 0.5 * (y as f64 - 40.0).max(0.0);
        let shown = Mask::from_fn(300, 260, |_, x| x < 200);
        let dark = Gray::from_fn(300, 260, |y, x| {
            let near = shown[(y, x)] && y >= 40 && (x as f64 - line(y)).abs() <= 1.5;
            if near { 60.0 } else { 0.0 }
        });
        let mut pieces = Grid::from_fn(300, 260, |y, x| {
            if !shown[(y, x)] {
                0
            } else if y < 100 || (x as f64) < line(y) {
                2
            } else {
                1
            }
        });
        let outside = sample::distance(&shown);
        let drawn = Drawn {
            dark: &dark,
            ink: 14.0,
            outside: &outside,
            unit: UNIT,
        };
        along_lines(&mut pieces, &drawn);
        assert_eq!(pieces[(90, 190)], 1);
        assert_eq!(pieces[(60, 197)], 1);
        assert_eq!(pieces[(90, 160)], 2);
        assert_eq!(pieces[(30, 190)], 2);
    }

    #[test]
    fn each_side_of_a_gap_keeps_its_own_outline() {
        // An arm to the left and a body to the right of a gap that opens
        // downwards. The arm has run on along the body's side for 30 rows.
        let gap = |y: usize| y.saturating_sub(50) / 6;
        let shown = Mask::from_fn(200, 200, |y, x| x < 100 || x >= 100 + gap(y));
        let mut pieces = Grid::from_fn(200, 200, |y, x| {
            if !shown[(y, x)] {
                0
            } else if x < 100 || y < 100 && x < 103 + gap(y) {
                2
            } else {
                1
            }
        });
        outlined(&mut pieces, &shown, UNIT);
        for y in 70..100 {
            assert_eq!(pieces[(y, 99)], 2, "row {y}");
            assert_eq!(pieces[(y, 100 + gap(y))], 1, "row {y}");
        }
        assert_eq!(pieces[(20, 101)], 2);
    }
}
