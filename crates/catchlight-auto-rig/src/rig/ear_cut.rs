//! Ears that the parts leave on the face. An ear has to be a layer of its own
//! to slip behind the cheek as the head turns. The drawing shows where the two
//! part: along the line of the cheek, which is drawn in front of the ear.

use std::ops::Range;

use glam::dvec2;

use super::ear_pieces::{LINE, Paint, lines, over};
use super::layers::{Layer, Rect, SOLID, onto, premultiplied};
use crate::grid::{Grid, Rgba8};
use crate::ops::filter::{Edge, gaussian_1d, median_1d};
use crate::ops::label::runs;
use crate::ops::math::{argmax, smoothstep};

/// How far above and below the eyes the line is followed, in face heights.
const ROWS: [f64; 2] = [0.30, 0.45];
/// The rest are in face widths. How far in from the edge of the paint the line
/// can lie, and how far an ear can reach out past the sheet of the face.
const REACH: f64 = 0.24;
const BESIDE: f64 = 0.16;
/// The farthest it lies off a smooth curve.
const BEND: f64 = 0.022;
/// How far the skin of an ear goes on beneath the cheek.
const UNDER: f64 = 0.06;
/// How much darker than the skin beside it a line is at least, and in full.
const DARK: [f64; 2] = [0.1, 0.25];
/// How far beside the line a drawing is lighter for its sake, in halves of its
/// width.
const GLOW: f64 = 1.8;
/// How much lighter than its skin an ear is there at most, and how far what
/// shines through the rim of the line may be off the colour beside it.
const STRAY: f32 = 0.05;

/// Gives what the face has of an ear to that ear, as a new layer if it has
/// none.
pub fn cut(layers: &mut Vec<Layer>) {
    let eyes = |l: &&Layer| l.tag.starts_with("eyewhite-") || l.tag.starts_with("irides-");
    let eyes = Rect::union_all(layers.iter().filter(eyes).map(|l| l.bbox(SOLID)));
    let Some(eyes) = eyes.map(|eyes| eyes.cy()) else {
        return;
    };
    for (tag, on_right) in [("ears-r", false), ("ears-l", true)] {
        let find = |tag: &str| layers.iter().position(|l| l.tag == tag);
        let Some(at) = find("face").filter(|&at| layers[at].plain()) else {
            return;
        };
        let ear = find(tag);
        if ear.is_some_and(|ear| ear > at || !layers[ear].plain()) {
            continue;
        }
        let turned = |layer: &Layer| {
            if on_right {
                mirrored(layer)
            } else {
                layer.clone()
            }
        };
        let given = ear.map(|ear| turned(&layers[ear]));
        if let Some((face, piece)) = part(&turned(&layers[at]), given.as_ref(), eyes) {
            layers[at] = turned(&face);
            let piece = turned(&piece);
            match ear {
                Some(ear) => layers[ear] = piece,
                None => layers.insert(at, Layer::new(tag, piece.place, piece.image)),
            }
        }
    }
}

fn mirrored(layer: &Layer) -> Layer {
    let (h, w) = layer.image.shape();
    let [x, y, width, height] = layer.place;
    let image = Rgba8::from_fn(h, w, |y, x| layer.image[(y, w - 1 - x)]);
    layer.showing([-x - width, y, width, height], image)
}

/// `face` without the ear on its left, and all there is of that ear. `given` is
/// the layer it has already.
fn part(face: &Layer, given: Option<&Layer>, eyes: f64) -> Option<(Layer, Layer)> {
    let bounds = face.solid().bounds()?;
    let (wide, high) = (bounds.w() as f64, bounds.h() as f64);
    let line = (LINE * wide).round() as usize;
    let eyes = face.to_texel(dvec2(0.0, eyes)).y;
    let top = (eyes - ROWS[0] * high).max(0.0) as usize;
    let end = ((eyes + ROWS[1] * high).max(0.0) as usize).min(face.image.h());
    if line == 0 || end < top + 8 {
        return None;
    }
    let pad = (BESIDE * wide) as usize;
    let (h, w) = (end - top, pad + bounds.x1);
    let corner = face.to_canvas(dvec2(-(pad as f64), top as f64));
    let size = dvec2(w as f64, h as f64) / face.texels_per_unit();
    let cells = Layer::new("", [corner.x, corner.y, size.x, size.y], clear(h, w));
    let mut own = onto(&premultiplied(&face.image), face.place, cells.place, (h, w));
    let mut whole = own.clone();
    if let Some(ear) = given {
        let below = onto(&premultiplied(&ear.image), ear.place, cells.place, (h, w));
        // The sheet of the face can end in the midst of an ear.
        for y in (0..h).filter(|&y| pad > 0 && below[(y, pad - 1)][3] > 0.5) {
            own[(y, pad - 1)] = own[(y, pad)];
        }
        whole = own.zip(&below, |&own, &below| over(own, below));
    }
    let ink = lines(&whole, line.max(2));
    let cheek = Cheek::follow(&whole, &ink, wide);
    let rows = cheek.ear(&own, &ink, wide, high)?;
    let edge = cheek.outside(&ink, high);
    let skin = skin(&whole, &ink, &edge, high);

    let mut face = face.clone();
    let mut beside = Paint::new(h, w, [0.0; 4]);
    let mut beneath = beside.clone();
    let more = ((0.01 * high) as usize).max(2);
    for y in rows.start.saturating_sub(more)..(rows.end + more).min(h) {
        let [glow, edge] = edge[y];
        let stroke = own[(y, (edge as usize + 1).min(w - 1))];
        let there = whole[(y, (glow as usize).saturating_sub(1))][3];
        let skin = skin[y].map(|v| v * there);
        let end = (y as f64 - rows.start as f64).min(rows.end as f64 - 1.0 - y as f64);
        let under = UNDER * wide * smoothstep(end / (0.1 * rows.len() as f64));
        for x in 0..w {
            // How much of the texel the line and the cheek have.
            let inside = (x as f64 + 1.0 - edge).clamp(0.0, 1.0) as f32;
            if inside > 0.0 {
                let on = 1.0 - smoothstep((x as f64 - edge - 1.0) / under.max(1.0));
                beneath[(y, x)] = skin.map(|v| v * on as f32);
            }
            if inside == 1.0 {
                continue;
            }
            let was = own[(y, x)];
            let kept = stroke.map(|v| v / stroke[3].max(1e-3) * inside * was[3]);
            beside[(y, x)] = std::array::from_fn(|c| {
                let left = (was[c] - kept[c]) / (1.0 - inside);
                if x as f64 + 1.0 < glow || there < 0.95 {
                    left.clamp(0.0, 1.0)
                } else if inside == 0.0 {
                    // The light beside the line would stay behind as a trace.
                    left.min(skin[c] + STRAY)
                } else {
                    left.clamp(skin[c] - STRAY, skin[c] + STRAY).min(1.0)
                }
            });
            if let Some(x) = x.checked_sub(pad) {
                face.image[(top + y, x)] = bytes(kept);
            }
        }
    }
    face.alpha = face.image.alpha_unit();

    let held = beside.zip(&beneath, |a, b| a[3] > 0.0 || b[3] > 0.0);
    let held = held.bounds()?;
    let mut ear = given.map_or_else(
        || cells.showing(cells.place_of(held), clear(held.h(), held.w())),
        |ear| ear.covering(cells.place_of(held)),
    );
    let on = |paint: &Paint| onto(paint, cells.place, ear.place, ear.image.shape());
    let (beside, beneath) = (on(&beside), on(&beneath));
    let given = premultiplied(&ear.image);
    ear.repaint(given.like(|at| bytes(over(beside[at], over(given[at], beneath[at])))));
    Some((face, ear))
}

fn clear(h: usize, w: usize) -> Rgba8 {
    Rgba8::new(h, w, [0; 4])
}

fn bytes([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    let full = a.max(1e-4);
    [r / full, g / full, b / full, a].map(|v| (255.0 * v + 0.5).clamp(0.0, 255.0) as u8)
}

/// The line of the cheek on the left of a head: in each row how far in it lies,
/// and the edge of the paint.
struct Cheek {
    line: Vec<usize>,
    edge: Vec<usize>,
}

fn first(paint: &Paint, y: usize) -> usize {
    let row = paint.row(y).iter();
    row.take_while(|pixel| pixel[3] <= 0.5).count() % paint.w()
}

impl Cheek {
    /// The way down along the darkest line there is, the farthest in if there
    /// are more.
    fn follow(paint: &Paint, ink: &Grid<f64>, wide: f64) -> Self {
        /// What a column aside costs, and the most there are from row to row.
        const ASIDE: f64 = 0.06;
        const STEP: usize = 2;
        let (h, w) = paint.shape();
        let edge: Vec<_> = (0..h).map(|y| first(paint, y)).collect();
        let gain = |y: usize, x: usize| {
            let deep = x as f64 - edge[y] as f64;
            let dark = ink[(y, x)];
            if deep < -1.0 || deep >= REACH * wide {
                return -9.0;
            }
            let farther = if dark > 0.08 { 0.35 } else { 0.0 };
            (dark / DARK[1]).min(1.0) + farther * smoothstep(deep / (0.05 * wide))
        };
        let mut best: Vec<_> = (0..w).map(|x| gain(0, x)).collect();
        let mut came: Vec<Vec<usize>> = Vec::with_capacity(h);
        for y in 1..h {
            let from = |x: usize| {
                let near = x.saturating_sub(STEP)..=(x + STEP).min(w - 1);
                let worth = |at: usize| best[at] - ASIDE * at.abs_diff(x) as f64;
                near.fold(x, |a, b| if worth(b) > worth(a) { b } else { a })
            };
            let from: Vec<_> = (0..w).map(from).collect();
            let next = from.iter().enumerate();
            let next = next.map(|(x, &at)| best[at] - ASIDE * at.abs_diff(x) as f64 + gain(y, x));
            best = next.collect();
            came.push(from);
        }
        let mut line = vec![argmax(&best)];
        for from in came.iter().rev() {
            line.push(from[line[line.len() - 1]]);
        }
        line.reverse();
        Self { line, edge }
    }

    /// The rows where an ear shows past the line, if the face has a good part of
    /// it and the line is drawn all along.
    fn ear(&self, own: &Paint, ink: &Grid<f64>, wide: f64, high: f64) -> Option<Range<usize>> {
        let past = |edge: usize, y: usize| self.line[y] as f64 - edge as f64;
        let shows: Vec<_> = (0..self.line.len())
            .map(|y| past(self.edge[y], y) > LINE * wide)
            .collect();
        let area = |rows: &Range<usize>| -> f64 {
            let rows = rows.clone();
            rows.map(|y| past(self.edge[y], y)).sum()
        };
        let rows = runs(&shows).into_iter();
        let rows = rows.max_by(|a, b| area(a).total_cmp(&area(b)))?;
        let share = |test: &dyn Fn(usize) -> bool| {
            rows.clone().filter(|&y| test(y)).count() as f64 / rows.len() as f64
        };
        let drawn = share(&|y| ink[(y, self.line[y])] > DARK[0]);
        let held = share(&|y| past(first(own, y), y) > LINE * wide);
        let line: Vec<_> = rows.clone().map(|y| self.line[y] as f64).collect();
        let smooth = gaussian_1d(&line, 0.03 * high, Edge::Nearest);
        let bend = line
            .iter()
            .zip(smooth)
            .map(|(x, smooth)| (x - smooth).abs());
        let bend = bend.fold(0.0, f64::max);
        (drawn > 0.95 && held > 0.15 && bend < BEND * wide).then_some(rows)
    }

    /// Where the light beside the line and where the line itself starts in each
    /// row. Where a line of the ear runs into it, it goes on straight.
    fn outside(&self, ink: &Grid<f64>, high: f64) -> Vec<[f64; 2]> {
        let ends = |(y, &x): (usize, &usize)| {
            let near = x.saturating_sub(1)..=(x + 1).min(ink.w() - 1);
            let x = near.fold(x, |a, b| if ink[(y, b)] > ink[(y, a)] { b } else { a });
            let half = 0.5 * ink[(y, x)];
            let mut at = x;
            while at > 0 && ink[(y, at - 1)] > half && x - at < 8 {
                at -= 1;
            }
            let (here, beyond) = (ink[(y, at)], ink[(y, at.saturating_sub(1))]);
            let part = (here - half) / (here - beyond).max(1e-3);
            (x as f64, at as f64 + 0.5 - part.clamp(0.0, 1.0))
        };
        let (line, edge): (Vec<_>, Vec<_>) = self.line.iter().enumerate().map(ends).unzip();
        let line = gaussian_1d(&line, 1.5, Edge::Nearest);
        let wide: Vec<_> = line.iter().zip(edge).map(|(x, edge)| x - edge).collect();
        let wide = median_1d(&wide, (0.05 * high) as usize | 1, Edge::Nearest);
        let wide = gaussian_1d(&wide, 1.5, Edge::Nearest);
        let edges = line.iter().zip(wide);
        let edges = edges.map(|(x, wide)| [x - (1.0 + GLOW) * wide.max(1.0), x - wide]);
        edges.collect()
    }
}

/// The colour of the skin beside the line in each row, which changes evenly.
fn skin(paint: &Paint, ink: &Grid<f64>, edge: &[[f64; 2]], high: f64) -> Vec<[f32; 4]> {
    let mut sums = vec![[0.0; 4]; edge.len()];
    for (y, &[glow, _]) in edge.iter().enumerate() {
        let glow = glow as usize;
        for x in glow.saturating_sub(5)..glow {
            if paint[(y, x)][3] > 0.95 && ink[(y, x)] < 0.5 * DARK[0] {
                for c in 0..4 {
                    sums[y][c] += f64::from(paint[(y, x)][c]);
                }
            }
        }
    }
    let smooth = [0, 1, 2, 3].map(|c| {
        let line: Vec<_> = sums.iter().map(|sum| sum[c]).collect();
        gaussian_1d(&line, 0.02 * high, Edge::Nearest)
    });
    let full = |y: usize| smooth[3][y].max(1e-6);
    let rows = 0..edge.len();
    rows.map(|y| std::array::from_fn(|c| (smooth[c][y] / full(y)) as f32))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKIN: [u8; 4] = [240, 205, 185, 255];
    const EAR: [u8; 4] = [225, 160, 140, 255];
    const INK: [u8; 4] = [60, 30, 25, 255];

    /// A face with an ear beside the line of its cheek, or without a line there.
    fn head(line: bool, on_right: bool) -> Vec<Layer> {
        let layer = |name: &str, paint: &dyn Fn(usize, usize) -> Option<[u8; 4]>| {
            let image = Rgba8::from_fn(200, 240, |y, x| {
                let x = if on_right { 239 - x } else { x };
                paint(y, x).unwrap_or([0; 4])
            });
            Layer::new(name, [0.0, 0.0, 240.0, 200.0], image)
        };
        let ear = |y: usize, x: usize| {
            let off = dvec2(x as f64 - 60.0, y as f64 - 90.0) / dvec2(24.0, 26.0);
            off.length() < 1.0
        };
        let face = |y: usize, x: usize| match x {
            60..200 if !(20..180).contains(&y) => None,
            58..60 if line && (20..180).contains(&y) => Some(INK),
            60..200 => Some(SKIN),
            0..60 if ear(y, x) => Some(EAR),
            _ => None,
        };
        let eye =
            |y: usize, x: usize| ((76..88).contains(&y) && (90..110).contains(&x)).then_some(INK);
        vec![layer("face", &face), layer("eyewhite-l", &eye)]
    }

    fn at(layer: &Layer, [x, y]: [usize; 2], on_right: bool) -> [u8; 4] {
        let x = if on_right { 239 - x } else { x };
        let at = layer
            .to_texel(dvec2(x as f64 + 0.5, y as f64 + 0.5))
            .floor();
        let (h, w) = layer.image.shape();
        let within = at.min_element() >= 0.0 && at.y < h as f64 && at.x < w as f64;
        if within {
            layer.image[(at.y as usize, at.x as usize)]
        } else {
            [0; 4]
        }
    }

    #[test]
    fn an_ear_on_the_face_comes_off_along_the_line_of_the_cheek() {
        for on_right in [false, true] {
            let before = head(true, on_right);
            let mut after = before.clone();
            cut(&mut after);
            let [ear, face, _] = &after[..] else {
                panic!("{on_right}");
            };
            assert_eq!(ear.tag, if on_right { "ears-l" } else { "ears-r" });
            // The drawing stays as it is.
            for (y, x) in (0..200)
                .flat_map(|y| (0..220).map(move |x| [x, y]))
                .map(|[x, y]| (y, x))
            {
                let was = at(&before[0], [x, y], on_right);
                let [top, below] = [face, ear].map(|l| at(l, [x, y], on_right).map(f64::from));
                let through = 1.0 - top[3] / 255.0;
                let alpha = top[3] + through * below[3];
                assert!((alpha - f64::from(was[3])).abs() < 4.0, "{x} {y}");
                for c in 0..3 {
                    let now = top[c] * top[3] / 255.0 + through * below[c] * below[3] / 255.0;
                    let was = f64::from(was[c]) * f64::from(was[3]) / 255.0;
                    assert!((now - was).abs() < 9.0, "{x} {y} {now} {was}");
                }
            }
            // It goes on beneath the cheek for a bit, without the line.
            assert_eq!(at(face, [48, 90], on_right)[3], 0);
            assert_eq!(at(face, [80, 90], on_right), SKIN);
            for x in 45..62 {
                let [r, g, b, alpha] = at(ear, [x, 90], on_right);
                let off = [r, g, b].into_iter().zip(EAR);
                let off = off.map(|(a, b)| a.abs_diff(b)).max().unwrap();
                assert!(
                    alpha > 200 && off < 12,
                    "{on_right} {x} {r} {g} {b} {alpha}"
                );
            }
            assert_eq!(at(ear, [75, 90], on_right)[3], 0);
        }
    }

    #[test]
    fn a_face_stays_whole_where_no_line_parts_it_from_an_ear() {
        let mut without = head(false, false);
        let before = without.clone();
        cut(&mut without);
        assert!(without == before);
        let mut no_ear = head(true, false);
        no_ear[0] = {
            let face = &no_ear[0];
            let image = Rgba8::from_fn(
                200,
                240,
                |y, x| if x < 58 { [0; 4] } else { face.image[(y, x)] },
            );
            face.showing(face.place, image)
        };
        let before = no_ear.clone();
        cut(&mut no_ear);
        assert!(no_ear == before);
    }
}
