//! Reads a picture of the body's parts in flat colours, and moves the borders
//! between them onto the lines of the drawing.

use super::ends::{self, Drawn};
use super::seams::{Seams, followed};
use crate::grid::{Grid, Mask, Rgba8};
use crate::ops::color::luma;
use crate::ops::label::{claim, label};
use crate::ops::{filter, morph, par, resample, sample};
use crate::rig::layers::Layer;

/// What a texel shows. Zero is nothing at all.
pub const HEAD: u8 = 1;
pub const TORSO: u8 = 2;
pub const LEGS: u8 = 3;
pub const HELD: u8 = 4;
pub const CAPE: u8 = 5;
/// Each side's upper arm. Its forearm and its hand follow.
pub const ARMS: [u8; 2] = [6, 9];

/// The colour of each, in that order.
const PALETTE: [[u8; 3]; 11] = [
    [255, 255, 255],
    [0, 0, 255],
    [128, 128, 128],
    [0, 0, 0],
    [140, 70, 20],
    [0, 128, 0],
    [0, 255, 0],
    [0, 255, 255],
    [255, 0, 0],
    [255, 128, 0],
    [255, 255, 0],
];
/// How far a colour may be from the one it stands for.
const TOLERANCE: i32 = 70;

/// The pieces a body comes apart into: what of each arm lies under it, what
/// stays on it, each arm, a cape that lies over an arm, and each hand with what
/// it holds. A later one is drawn over the ones before it.
pub const UNDER: [u8; 2] = [1, 2];
pub const REST: u8 = 3;
pub const LIMBS: [u8; 2] = [4, 5];
pub const COVER: u8 = 6;
pub const GRIPS: [u8; 2] = [7, 8];

/// The half in front of the body that belongs to a hidden half of an arm.
pub fn front_half(piece: u8) -> Option<u8> {
    let side = UNDER.iter().position(|&under| under == piece)?;
    Some(LIMBS[side])
}

/// The least area, in square face heights, of a patch of colour that counts,
/// and of one that is not a scrap of what surrounds it.
const SPECK: f64 = 0.0005;
pub const SCRAP: f64 = 0.03;
/// How far a border may be from the line it follows, in face heights, and how
/// far where the map has a line too. That far away a line counts for so much
/// less.
pub const SNAP: f64 = 0.012;
const FAR: f64 = 0.035;
const LESS: f64 = 0.6;
/// The face height, in texels, that the filters below are made for.
const FACE: f64 = 415.0;
/// How wide a line is at most, how far from a border on it it reaches, and how
/// much darker than its surroundings it is.
const LINE: f64 = 10.0;
const HALF: f64 = 3.0;
const INK: f32 = 14.0;
/// The least length of a line that is no part of a pattern, in face heights.
const LONG: f64 = 0.12;
/// Over how much a border with no line to follow is evened out, in face
/// heights.
const EVEN: f64 = 0.02;

/// What each texel of the layer shows, from a map laid over it, with `unit`
/// texels to a face height, and the lines that the map has along the arms.
pub fn read(layer: &Layer, map: &Rgba8, unit: f64) -> (Grid<u8>, Option<Seams>) {
    let (h, w) = layer.alpha.shape();
    let (flat, seams) = flat(map, unit * map.h() as f64 / h as f64);
    let at = |y: usize, x: usize| {
        (
            (2 * y + 1) * map.h() / (2 * h),
            (2 * x + 1) * map.w() / (2 * w),
        )
    };
    let shown = Grid::par_from_fn(h, w, |y, x| {
        if layer.image[(y, x)][3] < 8 {
            0
        } else {
            flat[at(y, x)]
        }
    });
    let laid = |line: &Mask| Grid::par_from_fn(h, w, |y, x| line[at(y, x)]);
    (absorbed(shown, unit), seams.map(|seams| seams.map(laid)))
}

/// Whether what lies directly above that arm, or above its upper half where
/// that shows, is mostly a cape.
pub fn covered(labels: &Grid<u8>, arm: usize) -> bool {
    let upper = labels.data().contains(&ARMS[arm]);
    let (mut all, mut cape) = (0_usize, 0_usize);
    for x in 0..labels.w() {
        let mut above = 0;
        for y in 0..labels.h() {
            let label = labels[(y, x)];
            if label == ARMS[arm] || !upper && side(label) == Some(arm) {
                all += 1;
                cape += usize::from(above == CAPE);
                break;
            }
            above = label;
        }
    }
    2 * cape > all
}

/// The share of the map's paint over `layer` that is one of the flat colours.
pub fn known(layer: &Layer, map: &Rgba8) -> f64 {
    let (h, w) = layer.alpha.shape();
    let (mut painted, mut known) = (0_usize, 0_usize);
    for (y, x, &[r, g, b, a]) in map.cells() {
        let at = (
            (2 * y + 1) * h / (2 * map.h()),
            (2 * x + 1) * w / (2 * map.w()),
        );
        if a >= 128 && layer.alpha[at] >= 0.5 {
            painted += 1;
            known += usize::from(named([r, g, b]) > 0);
        }
    }
    known as f64 / painted.max(1) as f64
}

fn named(colour: [u8; 3]) -> u8 {
    let away = |entry: &[u8; 3]| -> i32 {
        let pairs = entry.iter().zip(colour);
        pairs
            .map(|(&a, b)| (i32::from(a) - i32::from(b)).pow(2))
            .sum()
    };
    let nearest = PALETTE.iter().map(away).zip(1..).min();
    nearest.map_or(0, |(away, name)| {
        if away < TOLERANCE * TOLERANCE {
            name
        } else {
            0
        }
    })
}

/// The map without the blends along its borders and without specks, spread
/// over all that says nothing, and the lines that it has along the arms.
fn flat(map: &Rgba8, unit: f64) -> (Grid<u8>, Option<Seams>) {
    let mut drawn = map.par_map(|&[r, g, b, a]| if a < 128 { 0 } else { named([r, g, b]) });
    let seams = Seams::taken(&mut drawn, unit);
    let steps = (unit / 240.0).round().max(1.0) as usize;
    let least = (SPECK * unit * unit) as usize;
    let names: Vec<u8> = (1..=PALETTE.len() as u8).collect();
    let sure = par::map(&names, |&name| {
        let patches = drawn.map(|&found| found == name);
        let patches = label(&morph::open(&patches, &morph::cross(), steps), false);
        let areas = patches.areas();
        patches.mask_where(|i| areas[i - 1] >= least)
    });
    let mut flat = Grid::new(map.h(), map.w(), 0);
    for (&name, mask) in names.iter().zip(&sure) {
        flat.fill_where(mask, name);
    }
    let nearest = sample::nearest_cell(&flat.map(|&name| name == 0));
    (nearest.par_map(|&at| flat[at]), seams)
}

pub fn beside(
    (y, x): (usize, usize),
    (h, w): (usize, usize),
) -> impl Iterator<Item = (usize, usize)> {
    let around = [
        (y.wrapping_sub(1), x),
        (y + 1, x),
        (y, x.wrapping_sub(1)),
        (y, x + 1),
    ];
    around.into_iter().filter(move |&(y, x)| y < h && x < w)
}

/// The side whose arm `label` is part of.
pub const fn side(label: u8) -> Option<usize> {
    match label {
        0..6 => None,
        6..9 => Some(0),
        _ => Some(1),
    }
}

/// Gives each scrap to the part it touches most. A scrap of the body joins an
/// arm only between two parts of it, as a cuff taken for the shirt does.
fn absorbed(mut labels: Grid<u8>, unit: f64) -> Grid<u8> {
    let least = (SCRAP * unit * unit) as usize;
    let shape = labels.shape();
    for name in 1..=PALETTE.len() as u8 {
        let found = label(&labels.map(|&label| label == name), false);
        let areas = found.areas();
        let largest = areas.iter().copied().max().unwrap_or(0);
        for ((window, &area), id) in found.windows().iter().zip(&areas).zip(1_u32..) {
            if area >= least || area == largest {
                continue;
            }
            let rows = window.y0..window.y1;
            let cells = rows.flat_map(|y| (window.x0..window.x1).map(move |x| (y, x)));
            let cells: Vec<_> = cells.filter(|&at| found.map[at] == id).collect();
            let mut touched = [0_usize; PALETTE.len() + 1];
            for &at in &cells {
                for next in beside(at, shape) {
                    let other = labels[next];
                    if other != 0 && other != name {
                        touched[usize::from(other)] += 1;
                    }
                }
            }
            let mut order: Vec<u8> = (1..=PALETTE.len() as u8).collect();
            order.sort_by_key(|&other| std::cmp::Reverse(touched[usize::from(other)]));
            let [first, second] = [order[0], order[1]];
            let between = touched[usize::from(second)] > 0 && side(first) == side(second);
            if touched[usize::from(first)] == 0
                || side(name).is_none() && name != HELD && !(side(first).is_some() && between)
            {
                continue;
            }
            for at in cells {
                labels[at] = first;
            }
        }
    }
    labels
}

/// The strokes that reach farther than `least`.
pub fn longer(strokes: &Mask, least: f64) -> Mask {
    let strokes = label(strokes, true);
    let windows = strokes.windows();
    strokes.mask_where(|i| {
        let window = &windows[i - 1];
        (window.h() as f64).hypot(window.w() as f64) > least
    })
}

/// All but zero that is in `cells`, in order.
pub fn present<T: Copy + Ord + Default>(cells: &Grid<T>) -> Vec<T> {
    let mut found = Vec::new();
    for &cell in cells.data() {
        if cell != T::default() && !found.contains(&cell) {
            found.push(cell);
        }
    }
    found.sort_unstable();
    found
}

/// Moves the borders between the pieces onto the lines drawn at most `band`
/// away, or farther where one of the `seams` follows a border. Each line goes
/// to the piece in front.
pub fn snapped(
    layer: &Layer,
    mut pieces: Grid<u8>,
    seams: Option<&Seams>,
    band: f64,
    unit: f64,
) -> Grid<u8> {
    let band = band * unit;
    let front = pieces.map(|&piece| piece > 0 && piece != REST).bounds();
    let Some(window) = front.map(|front| front.grown((4.0 * band) as usize, pieces.shape())) else {
        return pieces;
    };
    let halves = pieces.crop(window);
    // No line is drawn between the halves of an arm.
    let drawn = halves.map(|&piece| front_half(piece).unwrap_or(piece));
    let (h, w) = drawn.shape();
    let fine = unit / FACE;
    let light = layer.image.crop(window);
    let light = light.par_map(|&[r, g, b, _]| luma([r, g, b].map(f32::from)));
    let blurred = par::map(&[0.7, 1.0, 6.0], |sigma| {
        resample::gaussian(&light, sigma * fine)
    });
    let dark = blurred[2].zip(&blurred[0], |&around, &here| (around - here).max(0.0));
    let lines = longer(&dark.map(|&dark| dark > INK), LONG * unit);
    let away = seams.and_then(|seams| followed(&drawn, &seams.lines().crop(window), unit));
    let away = away.map(|away| away.map(|&away| away / (FAR * unit)));
    let toll = Grid::par_from_fn(h, w, |y, x| {
        let soft = &blurred[1];
        let across = soft[(y, (x + 1).min(w - 1))] - soft[(y, x.saturating_sub(1))];
        let down = soft[((y + 1).min(h - 1), x)] - soft[(y.saturating_sub(1), x)];
        let toll = 2.0 * dark[(y, x)] + 0.5 * across.hypot(down);
        let far = away
            .as_ref()
            .map_or(0.0, |away| LESS * away[(y, x)].min(1.0));
        (toll * (1.0 - far) as f32) as u32
    });

    let names = present(&drawn);
    let seeds = par::map(&names, |&name| {
        let apart = sample::distance(&drawn.map(|&piece| piece == 0 || piece == name));
        let apart = apart.zip(
            &drawn,
            |&apart, &piece| if piece == name { apart } else { 0.0 },
        );
        let deeper = |band: f64| {
            let reach = 2 * band.ceil() as usize + 1;
            // A finger is narrower than the band beside it.
            let deepest = filter::maximum(&apart, (reach, reach));
            apart.zip(&deepest, |&apart, &deepest| apart > band.min(0.5 * deepest))
        };
        let seeds = deeper(band);
        let Some(away) = &away else {
            return seeds;
        };
        let far = deeper(FAR * unit);
        seeds.like(|at| if away[at] > 1.0 { seeds[at] } else { far[at] })
    });
    let mut seeded = Grid::new(h, w, 0_u32);
    for (&name, seeds) in names.iter().zip(&seeds) {
        seeded.fill_where(seeds, u32::from(name));
    }
    let claimed = claim(&seeded, &toll, &drawn.map(|&piece| piece > 0));
    // A texel of the outline that touches its piece at a corner only is out
    // of the claim's reach.
    let claimed = claimed.zip(&drawn, |&claimed, &piece| {
        if claimed > 0 {
            claimed
        } else {
            u32::from(piece)
        }
    });
    let held = morph::dilate(&lines, &morph::square(3), (1.5 * fine).round() as usize);
    let mut claimed = evened(&claimed, &held, unit);
    let shown = layer.alpha.crop(window).map(|&alpha| alpha > 0.5);
    let outside = sample::distance(&shown);
    let lined = Drawn {
        dark: &dark,
        ink: INK,
        outside: &outside,
        unit,
    };
    ends::along_lines(&mut claimed, &lined);
    halved(&mut claimed, &halves);
    // Dark cloth beside a light hand is darker than its surroundings as well,
    // but no narrower than a line.
    let size = [(LINE * fine.max(1.0)).round() as usize + 1; 2].into();
    let closed = filter::minimum(&filter::maximum(&blurred[0], size), size);
    let stroke = closed.zip(&blurred[0], |&closed, &here| closed - here > INK);
    for name in present(&claimed).into_iter().skip(1) {
        let own: Mask = claimed.map(|&piece| piece == name);
        if !own.any() {
            continue;
        }
        let near = sample::distance(&own.not());
        // Where two lines part around a gap, the farther one is the outline of
        // the piece behind.
        let behind = |at| claimed[at] > 0 && claimed[at] < name && near[at] <= outside[at];
        let ink = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            own[at] || behind(at) && near[at] <= HALF * fine.max(1.0) && stroke[at]
        });
        let close = near.map(|&near| near <= (2.0 * fine).max(2.0));
        let lined = morph::propagate(&ink.and(&close), &ink, &morph::square(3));
        let lined = morph::dilate(&lined, &morph::square(3), 1);
        let grown = Grid::from_fn(h, w, |y, x| lined[(y, x)] && behind((y, x)));
        let grown = own.or(&grown).map(|&on| f32::from(u8::from(on)));
        let grown = resample::gaussian(&grown, 1.5);
        let grown = Grid::from_fn(h, w, |y, x| grown[(y, x)] > 0.5 && behind((y, x)));
        claimed.fill_where(&grown, name);
    }
    ends::outlined(&mut claimed, &shown, unit);
    let claimed = without_specks(&claimed, unit);
    pieces.paste(window.y0, window.x0, &claimed.map(|&piece| piece as u8));
    pieces
}

/// Parts each arm again as it was in `halves`.
fn halved(pieces: &mut Grid<u32>, halves: &Grid<u8>) {
    for (under, limb) in UNDER.into_iter().zip(LIMBS) {
        if !halves.data().contains(&under) {
            continue;
        }
        let other = halves.map(|&half| half != under && half != limb);
        let nearest = sample::nearest_cell(&other);
        pieces.zip_apply(&nearest, |piece, &at| {
            if *piece == u32::from(limb) {
                *piece = halves[at].into();
            }
        });
    }
}

/// Straightens the borders between the pieces but where `held` says that a
/// drawn line keeps them.
fn evened(pieces: &Grid<u32>, held: &Mask, unit: f64) -> Grid<u32> {
    let (h, w) = pieces.shape();
    let names = present(pieces);
    let shares = par::map(&names, |&name| {
        let own = pieces.map(|&piece| f32::from(u8::from(piece == name)));
        resample::gaussian(&own, EVEN * unit)
    });
    let evened = Grid::par_from_fn(h, w, |y, x| {
        let at = (y, x);
        if pieces[at] == 0 || held[at] {
            return pieces[at];
        }
        let shares = names.iter().zip(&shares);
        let most = shares.max_by(|(_, a), (_, b)| a[at].total_cmp(&b[at]));
        most.map_or(pieces[at], |(&name, _)| name)
    });
    without_specks(&evened, unit)
}

/// Gives each speck to the piece beside it.
fn without_specks(pieces: &Grid<u32>, unit: f64) -> Grid<u32> {
    let mut specks = pieces.map(|&piece| piece == 0);
    for name in present(pieces) {
        let patches = label(&pieces.map(|&piece| piece == name), false);
        let areas = patches.areas();
        let small = patches.mask_where(|i| (areas[i - 1] as f64) < SPECK * unit * unit);
        specks = specks.or(&small);
    }
    let nearest = sample::nearest_cell(&specks);
    pieces.zip(
        &nearest,
        |&piece, &at| {
            if piece == 0 { 0 } else { pieces[at] }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An upper arm above a forearm above a hand, in the middle of a torso.
    fn sleeve() -> Rgba8 {
        Rgba8::from_fn(300, 200, |y, x| {
            let [r, g, b] = match (y, x) {
                (20..100, 80..120) => PALETTE[5],
                (100..180, 80..120) => PALETTE[6],
                (180..220, 80..120) => PALETTE[7],
                _ => PALETTE[1],
            };
            [r, g, b, 255]
        })
    }

    fn layer(image: Rgba8) -> Layer {
        Layer::new("torso", [0.0, 0.0, 200.0, 300.0], image)
    }

    #[test]
    fn a_map_is_read_past_its_blends_specks_and_scraps() {
        let mut map = sleeve();
        for (y, x, pixel) in [(40, 40, 5), (41, 40, 5), (60, 100, 10)] {
            let [r, g, b] = PALETTE[pixel];
            map[(y, x)] = [r, g, b, 255];
        }
        for y in 20..220 {
            // The generator blends neighbouring colours along their border.
            map[(y, 80)] = [0, 90, 110, 255];
        }
        // A cuff taken for the shirt, between the forearm and the hand.
        for (y, x) in (170..180).flat_map(|y| (84..116).map(move |x| (y, x))) {
            map[(y, x)] = [0, 0, 255, 255];
        }
        let body = layer(Rgba8::new(300, 200, [90, 90, 90, 255]));
        assert!(known(&body, &map) > 0.99);
        let (labels, seams) = read(&body, &map, 200.0);
        assert!(seams.is_none());
        assert_eq!(labels[(40, 40)], TORSO);
        assert_eq!(labels[(60, 100)], ARMS[0]);
        assert_eq!(labels[(150, 100)], ARMS[0] + 1);
        assert_eq!(side(labels[(175, 100)]), Some(0));
        assert_eq!(labels[(200, 100)], ARMS[0] + 2);
        assert!((78..=82).contains(&(0..200).find(|&x| labels[(60, x)] == ARMS[0]).unwrap()));
    }

    #[test]
    fn a_ragged_border_is_straightened_but_where_a_line_holds_it() {
        // Teeth six texels deep, over the lower half along a drawn line.
        let ragged = |y: usize| if (y / 4).is_multiple_of(2) { 47 } else { 53 };
        let pieces = Grid::from_fn(200, 100, |y, x| 1 + u32::from(x >= ragged(y)));
        let held = Mask::from_fn(200, 100, |y, x| y >= 100 && (40..60).contains(&x));
        let evened = evened(&pieces, &held, 400.0);
        let border = |y: usize| (0..100).find(|&x| evened[(y, x)] == 2).unwrap();
        assert!((20..80).all(|y| border(y).abs_diff(50) <= 1));
        assert!((120..180).all(|y| border(y) == ragged(y)));
    }

    #[test]
    fn a_border_moves_to_the_line_beside_it_and_leaves_it_with_the_arm() {
        // The drawn sleeve is two texels wider than the map says.
        let image = Rgba8::from_fn(300, 200, |y, x| match (y, x) {
            (20..220, 76..78 | 122..124) => [20, 20, 20, 255],
            (20..220, 78..122) => [230, 220, 200, 255],
            _ => [180, 60, 60, 255],
        });
        let body = layer(image);
        let (labels, _) = read(&body, &sleeve(), 200.0);
        let pieces = labels.map(|&label| {
            if side(label).is_some() {
                LIMBS[0]
            } else {
                REST
            }
        });
        let snapped = snapped(&body, pieces, None, SNAP, 200.0);
        let row: Vec<u8> = (0..200).map(|x| snapped[(100, x)]).collect();
        let first = row.iter().position(|&piece| piece == LIMBS[0]).unwrap();
        let last = row.iter().rposition(|&piece| piece == LIMBS[0]).unwrap();
        assert!((74..=76).contains(&first), "{first}");
        assert!((123..=125).contains(&last), "{last}");
    }

    #[test]
    fn a_border_with_a_seam_moves_farther_and_keeps_the_halves_of_the_arm() {
        // The drawn sleeve is eight texels wider than the map says.
        let image = Rgba8::from_fn(300, 200, |y, x| match (y, x) {
            (20..220, 70..72 | 128..130) => [20, 20, 20, 255],
            (20..220, 72..128) => [230, 220, 200, 255],
            _ => [180, 60, 60, 255],
        });
        let body = layer(image);
        let pieces = Grid::from_fn(300, 200, |y, x| match (y, x) {
            (20..100, 80..120) => UNDER[0],
            (100..220, 80..120) => LIMBS[0],
            _ => REST,
        });
        let seams = Seams {
            black: Mask::from_fn(300, 200, |y, x| {
                (20..220).contains(&y) && (76..84).contains(&x)
            }),
            white: Mask::new(300, 200, false),
        };
        let first = |pieces: &Grid<u8>, y: usize| (0..200).find(|&x| pieces[(y, x)] != REST);
        let near = snapped(&body, pieces.clone(), None, SNAP, 400.0);
        assert!(first(&near, 60) > Some(74));
        let far = snapped(&body, pieces, Some(&seams), SNAP, 400.0);
        // The line goes to the body where that lies in front.
        for (y, half, at) in [(60, UNDER[0], 72..=74), (160, LIMBS[0], 68..=71)] {
            let first = first(&far, y).unwrap();
            assert!(at.contains(&first), "{first}");
            assert_eq!([far[(y, first)], far[(y, 100)]], [half; 2]);
        }
    }

    #[test]
    fn a_light_hand_takes_no_more_than_its_line_from_dark_cloth() {
        let image = Rgba8::from_fn(300, 200, |y, x| match (y, x) {
            (20..220, 78..80 | 120..122) => [10, 10, 10, 255],
            (20..220, 80..120) => [250, 220, 200, 255],
            _ => [90, 40, 30, 255],
        });
        let body = layer(image);
        let pieces = read(&body, &sleeve(), 400.0)
            .0
            .map(|&label| match side(label) {
                Some(_) => LIMBS[0],
                None => REST,
            });
        let snapped = snapped(&body, pieces, None, SNAP, 400.0);
        let first = (0..200).find(|&x| snapped[(100, x)] == LIMBS[0]).unwrap();
        assert!((75..=78).contains(&first), "{first}");
    }
}
