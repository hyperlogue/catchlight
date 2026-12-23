//! Cloth that hangs loose: the tails of a ribbon, an open jacket, a cape. Each
//! such piece is cut out of its garment, laid over it and swung as a strand of
//! hair is, by a grey picture that says how far along it each place lies.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::arm_front;
use super::frame::Anchors;
use super::hair::{Feel, Line, Swing, strand_mesh};
use super::layers::{Layer, Rect, Stack};
use super::parts::PartMesh;
use super::posture::{cut, map};
use crate::grid::{Gray, Grid, Mask, Rgba8};
use crate::layers::{Blend, Place};
use crate::ops::cv::{self, Border};
use crate::ops::{filter, par, sample};

/// From which grey on cloth is loose, and how bright its free end is at least.
const LOOSE: f64 = 0.1;
const FREE: f64 = 0.5;
/// How much brighter than the way between them two ends are that swing by
/// themselves.
const APART: u8 = 50;
/// The least area of a piece in square face heights, and its least length in
/// face heights.
const AREA: f64 = 0.003;
const LONG: f64 = 0.12;
/// From this width on, against its length, a piece moves as a sheet.
const SHEET: f64 = 0.45;
/// Cells of a piece's shares to a face height.
const CELLS: f64 = 32.0;
/// How far its garment holds a piece as the body leans.
const RESTS: f64 = 0.5;
/// The least that a full lean has to move a place for it to swing, in face
/// heights.
const STILL: f64 = 0.01;
/// How far a picture's borders may be from the lines they follow, in face
/// heights.
const SNAP: f64 = 0.03;
/// How far a piece goes on under what covers it, in face heights.
const UNDER: f64 = 0.06;
/// The share of a piece that a garment has at least to lose it.
const SCRAP: f64 = 0.03;
/// The most pieces that the clothes come apart into.
const MOST: usize = 24;
/// The most cells of the view to a face height.
const FINE: f64 = 260.0;

/// How loose the cloth of a layer is: black where it goes along with the body
/// and, along each piece that hangs from it, up to white at the free end.
#[derive(Debug, Clone)]
pub struct Map {
    grey: Gray,
    place: Place,
}

/// Maps by the name of the layer that each lies over.
pub type Maps = BTreeMap<String, Map>;

impl Map {
    pub fn new(layer: &Layer, rgba: &Rgba8) -> Self {
        Self {
            grey: rgba.par_map(|&[grey, _, _, a]| f32::from(grey) * f32::from(a) / 65025.0),
            place: layer.place,
        }
    }

    fn at(&self, p: DVec2) -> f64 {
        let [x, y, w, h] = self.place;
        let size = dvec2(self.grey.w() as f64, self.grey.h() as f64);
        let at = (p - dvec2(x, y)) * size / dvec2(w, h);
        if at.min_element() < 0.0 || at.x > size.x || at.y > size.y {
            return 0.0;
        }
        sample::at(&self.grey, at.y - 0.5, at.x - 0.5, filter::Edge::Nearest)
    }
}

/// A piece of cloth on layers of its own.
#[derive(Debug, Clone)]
pub struct Piece {
    /// Its layers, and the layer that each was cut from.
    pub parts: Vec<String>,
    pub sources: Vec<String>,
    pub swing: Arc<Swing>,
    /// How far each place goes along with the free end.
    shares: Gray,
    origin: DVec2,
    cell: f64,
}

impl Piece {
    pub fn share(&self, p: DVec2) -> f64 {
        let at = (p - self.origin) / self.cell - 0.5;
        sample::at(&self.shares, at.y, at.x, filter::Edge::Nearest)
    }

    /// The mesh of a narrow piece. A sheet has a garment's.
    pub fn mesh(&self, layer: &Layer) -> Option<PartMesh> {
        (!self.swing.sheet).then(|| strand_mesh(layer, &self.swing))
    }
}

/// What hangs loose.
#[derive(Debug, Clone, Default)]
pub struct Cloth {
    pub pieces: Vec<Piece>,
    /// The layers that it was cut from, as they were.
    pub whole: Vec<Layer>,
}

impl Cloth {
    /// The piece that a layer shows and the layer it was cut from.
    pub fn find(&self, part: &str) -> Option<(&Piece, &str)> {
        self.pieces.iter().find_map(|piece| {
            let at = piece.parts.iter().position(|name| name == part)?;
            Some((piece, &*piece.sources[at]))
        })
    }

    /// The layers cut from the one called `source`, and that as it was.
    pub fn cut_from(&self, source: &str) -> Option<(&Layer, Vec<&str>)> {
        let whole = self.whole.iter().find(|layer| layer.name == source)?;
        let pieces = self.pieces.iter().flat_map(|piece| {
            let pairs = piece.parts.iter().zip(&piece.sources);
            pairs
                .filter(|(_, from)| *from == source)
                .map(|(part, _)| &**part)
        });
        Some((whole, pieces.collect()))
    }
}

/// The figure as it is drawn, with the grey of the cloth that shows.
struct View<'a> {
    /// The layers under maps, by their places in the stack.
    garments: Vec<(usize, &'a Map)>,
    origin: DVec2,
    /// Cells to a drawing pixel.
    scale: f64,
    /// The garment that shows, and one past the last where none does.
    shown: Grid<u8>,
    grey: Grid<u8>,
}

impl<'a> View<'a> {
    fn of(stack: &Stack, garments: Vec<(usize, &'a Map)>, face: f64) -> Option<Self> {
        let places = garments.iter().map(|&(at, _)| {
            let [x, y, w, h] = stack.layers[at].place;
            Rect::new(x, y, x + w, y + h)
        });
        let around = places.reduce(|a, b| {
            Rect::new(
                a.x0.min(b.x0),
                a.y0.min(b.y0),
                a.x1.max(b.x1),
                a.y1.max(b.y1),
            )
        })?;
        let density = garments
            .iter()
            .map(|&(at, _)| stack.layers[at].texels_per_unit().x);
        let scale = density.fold(0.0, f64::max).min(FINE / face);
        let [h, w] = [around.h(), around.w()].map(|side| (side * scale).ceil() as usize);
        let origin = dvec2(around.x0, around.y0);
        let place = |y: usize, x: usize| origin + (dvec2(x as f64, y as f64) + 0.5) / scale;
        let layers: Vec<(usize, &Layer)> = stack.layers.iter().enumerate().collect();
        let above = garments.iter().map(|&(at, _)| at).min()?;
        let layers: Vec<_> = layers[above..]
            .iter()
            .rev()
            .filter(|(_, layer)| plain(layer) && !layer.tag.contains("hair"))
            .filter(|(_, layer)| !arm_front::reaches(&layer.name))
            .collect();
        let none = garments.len() as u8;
        let shown = Grid::par_from_fn(h, w, |y, x| {
            let p = place(y, x);
            let top = layers.iter().find(|(_, layer)| painted(layer, p));
            let own = top.and_then(|(top, _)| garments.iter().position(|(at, _)| at == top));
            own.map_or(none, |own| own as u8)
        });
        let grey = Grid::par_from_fn(h, w, |y, x| {
            let map = garments.get(usize::from(shown[(y, x)]));
            map.map_or(0.0, |(_, map)| map.at(place(y, x)) as f32)
        });
        let grey = cv::gaussian_blur(&grey, 0.8, Border::Reflect101);
        let grey = grey.zip(&shown, |&grey, &shown| {
            if shown < none {
                (grey * 255.0) as u8
            } else {
                0
            }
        });
        Some(Self {
            garments,
            origin,
            scale,
            shown,
            grey,
        })
    }

    fn place(&self, (y, x): (usize, usize)) -> DVec2 {
        self.origin + (dvec2(x as f64, y as f64) + 0.5) / self.scale
    }

    fn cell(&self, p: DVec2) -> Option<(usize, usize)> {
        let at = (p - self.origin) * self.scale;
        let inside =
            at.min_element() >= 0.0 && at.x < self.grey.w() as f64 && at.y < self.grey.h() as f64;
        inside.then_some((at.y as usize, at.x as usize))
    }
}

/// A free end found in the view, and all that leads up to it.
struct Found {
    end: u32,
    area: f64,
    most: u8,
    guide: Vec<DVec2>,
    length: f64,
}

impl Found {
    fn swing(&self, number: usize, scale: f64, a: &Anchors) -> Swing {
        let sheet = self.area / (self.length * scale).powi(2) > SHEET;
        let tips = [self.guide[0], self.guide[self.guide.len() - 1]];
        let line = if sheet { &tips[..] } else { &self.guide };
        Swing {
            key: format!("cloth_{number}"),
            number,
            line: Arc::new(Line::new(line)),
            face: a.face.w(),
            outward: DVec2::X * (a.roll.to_aligned(tips[1]).x - a.axis),
            rests: RESTS,
            tucked: false,
            trunk: None,
            caught: None,
            feel: Feel::CLOTH,
            sheet,
        }
    }
}

/// Cuts what hangs loose out of the layers that `maps` lie over. `torn` were
/// cut out of the torso before, so its map goes for them too. Nothing swings
/// where the body keeps still: `moves` says how far a lean takes a place.
pub fn cut(
    stack: &mut Stack,
    maps: &Maps,
    torn: &[&str],
    a: &Anchors,
    moves: impl Fn(DVec2) -> f64,
) -> Cloth {
    let face = a.face.h();
    let source = |layer: &Layer| {
        let torn = torn.contains(&&*layer.name);
        if torn {
            "torso".to_owned()
        } else {
            layer.name.clone()
        }
    };
    let garments = stack.layers.iter().enumerate().filter_map(|(at, layer)| {
        let map = maps.get(&source(layer)).filter(|_| plain(layer));
        Some((at, map?))
    });
    let garments: Vec<_> = garments.collect();
    let Some(view) = View::of(stack, garments, face) else {
        return Cloth::default();
    };
    let unit = face * view.scale;
    let ends = ends(&view.grey, (LOOSE * 255.0) as u8);
    let grey = inner(&view.grey, &ends, (0.008 * unit).round().max(1.0) as usize);
    let mut found = found(&view, &ends, &grey);
    found.retain(|piece| {
        let still = [0, piece.guide.len() - 1].map(|at| moves(piece.guide[at]) < STILL * face);
        piece.area > AREA * unit * unit && piece.length > LONG * face && still != [true; 2]
    });
    // A small piece lies on a large one.
    found.sort_by(|a, b| b.area.total_cmp(&a.area));
    found.truncate(MOST);

    let labels = labels(&view, &ends, &found);
    let names = |layer: &Layer| {
        let number = 1..=found.len();
        let names = number.map(|number| format!("{} loose {number}", layer.name));
        names.collect::<Vec<_>>()
    };
    let own: Vec<(u8, usize)> = (0..).zip(view.garments.iter().map(|&(at, _)| at)).collect();
    let cuts = par::map(&own, |&(own, at)| {
        let layer = &stack.layers[at];
        let unit = face * layer.texels_per_unit().x;
        let label = |cell| labels.get(&(ends[cell], own)).copied();
        let drawn = drawn(layer, &view, own, label, unit)?;
        let names = names(layer);
        let mut ranks = vec![(map::REST, &*layer.name)];
        ranks.extend((map::REST + 1..).zip(names.iter().map(|name| &**name)));
        Some((cut::cut(layer, &drawn, &ranks, &[], unit), drawn))
    });
    let rests = own.iter().zip(&cuts).map(|(&(_, at), cut)| {
        let (cut, drawn) = cut.as_ref()?;
        let below = own.iter().zip(&cuts).filter(|((_, below), _)| *below < at);
        let below = below.map(|(&(_, at), cut)| match cut {
            Some((cut, _)) => &cut[0],
            None => &stack.layers[at],
        });
        let below = below.filter(|below| source(below) != source(&cut[0]));
        Some(given_way(&cut[0], drawn, &below.collect::<Vec<_>>()))
    });
    let rests: Vec<Option<Layer>> = rests.collect();

    let mut cloth = Cloth::default();
    let mut layers: Vec<Vec<Layer>> = std::mem::take(&mut stack.layers)
        .into_iter()
        .map(|layer| vec![layer])
        .collect();
    let mut parts = vec![(Vec::new(), Vec::new()); found.len()];
    for ((&(_, at), cut), rest) in own.iter().zip(cuts).zip(rests) {
        let (Some((mut cut, _)), Some(rest)) = (cut, rest) else {
            continue;
        };
        cut[0] = rest;
        let whole = std::mem::replace(&mut layers[at], cut).remove(0);
        for (name, (parts, sources)) in names(&whole).into_iter().zip(&mut parts) {
            if layers[at].iter().any(|layer| layer.name == name) {
                parts.push(name);
                sources.push(whole.name.clone());
            }
        }
        cloth.whole.push(whole);
    }
    *stack = Stack::new(stack.world, layers.into_iter().flatten().collect());
    for (number, (piece, (parts, sources))) in (1..).zip(found.iter().zip(parts)) {
        if parts.is_empty() {
            continue;
        }
        let own = ends.map(|&end| end == piece.end);
        let cell = face / CELLS;
        let (shares, corner) = shares(&grey, &own, piece.most, cell * view.scale);
        cloth.pieces.push(Piece {
            parts,
            sources,
            swing: Arc::new(piece.swing(number, view.scale, a)),
            shares,
            origin: view.origin + corner / view.scale,
            cell,
        });
    }
    cloth
}

/// The label that a piece has on each garment, by its end and the garment.
fn labels(view: &View<'_>, ends: &Grid<u32>, found: &[Found]) -> BTreeMap<(u32, u8), u8> {
    let mut areas: BTreeMap<(u32, u8), f64> = BTreeMap::new();
    for (&end, &shown) in ends.data().iter().zip(view.shown.data()) {
        *areas.entry((end, shown)).or_default() += 1.0;
    }
    let labels = areas.into_iter().filter_map(|((end, shown), area)| {
        let number = found.iter().position(|piece| piece.end == end)?;
        // Where a piece hardly reaches onto a garment, its picture is out by a
        // little.
        let label = map::REST + 1 + number as u8;
        (area > SCRAP * found[number].area).then_some(((end, shown), label))
    });
    labels.collect()
}

/// The piece that each texel of a garment belongs to, if there is any but the
/// garment.
fn drawn(
    layer: &Layer,
    view: &View<'_>,
    own: u8,
    label: impl Fn((usize, usize)) -> Option<u8> + Sync,
    unit: f64,
) -> Option<Grid<u8>> {
    let (h, w) = layer.image.shape();
    let paint = |at| layer.image[at][3] >= 8;
    // Paint under something else has no lines to tell the pieces apart, so the
    // borders are found without it.
    let drawn = Grid::par_from_fn(h, w, |y, x| {
        let p = layer.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
        let cell = view.cell(p).filter(|_| paint((y, x)));
        let seen = cell.filter(|&cell| view.shown[cell] == own);
        seen.map_or(0, |cell| label(cell).unwrap_or(map::REST))
    });
    if drawn.data().iter().all(|&label| label <= map::REST) {
        return None;
    }
    let drawn = map::snapped(layer, drawn, SNAP, unit);
    let (away, nearest) = sample::nearest(&drawn.map(|&label| label == 0));
    Some(Grid::from_fn(h, w, |y, x| {
        let at = (y, x);
        if !paint(at) {
            0
        } else if away[at] > UNDER * unit {
            map::REST
        } else {
            drawn[nearest[at]]
        }
    }))
}

/// `rest` without the paint that was guessed under a piece where one of the
/// garments `below` it is drawn.
fn given_way(rest: &Layer, drawn: &Grid<u8>, below: &[&Layer]) -> Layer {
    let (h, w) = drawn.shape();
    let image = Rgba8::par_from_fn(h, w, |y, x| {
        let p = rest.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
        let guessed = drawn[(y, x)] > map::REST;
        let [r, g, b, a] = rest.image[(y, x)];
        let bare = guessed && below.iter().any(|below| painted(below, p));
        [r, g, b, if bare { 0 } else { a }]
    });
    Layer {
        alpha: image.alpha_unit(),
        image,
        ..rest.clone()
    }
}

/// Whether loose pieces can be cut out of `layer`: a garment that goes along
/// with the trunk.
pub fn swings(layer: &Layer) -> bool {
    let worn = matches!(layer.motion_tag(), "topwear" | "bottomwear" | "neckwear");
    worn && layer.arm_side().is_none() && plain(layer)
}

/// Whether `layer` shows paint at `p`. The copies of an arm keep the shape of
/// the whole arm in `alpha`.
fn painted(layer: &Layer, p: DVec2) -> bool {
    let at = layer.to_texel(p);
    let (h, w) = layer.image.shape();
    let inside = at.min_element() >= 0.0 && at.x < w as f64 && at.y < h as f64;
    inside && layer.image[(at.y as usize, at.x as usize)][3] > 127
}

fn plain(layer: &Layer) -> bool {
    layer.blend == Blend::Normal && layer.opacity >= 1.0 && layer.masks.is_empty()
}

/// Every free end that is bright enough, with the line that leads up to it.
fn found(view: &View<'_>, ends: &Grid<u32>, grey: &Grid<u8>) -> Vec<Found> {
    let mut sizes: BTreeMap<u32, (usize, u8)> = BTreeMap::new();
    for (&end, &grey) in ends.data().iter().zip(grey.data()) {
        if end > 0 {
            let (area, most) = sizes.entry(end).or_default();
            *area += 1;
            *most = (*most).max(grey);
        }
    }
    let bright = sizes
        .into_iter()
        .filter(|(_, (_, most))| f64::from(*most) > FREE * 255.0);
    let bright: Vec<_> = bright.collect();
    par::map(&bright, |&(end, (area, most))| {
        let own = ends.cells().filter(|(_, _, found)| **found == end);
        let guide = guide(
            own.map(|(y, x, _)| (view.place((y, x)), grey[(y, x)])),
            most,
        );
        Found {
            end,
            area: area as f64,
            most,
            length: guide.windows(2).map(|p| p[0].distance(p[1])).sum(),
            guide,
        }
    })
}

/// Gives each loose cell to the free end that it leads up to. Two ends are one
/// where the way between them is hardly darker.
fn ends(grey: &Grid<u8>, least: u8) -> Grid<u32> {
    const fn root(of: &mut [u32], mut end: u32) -> u32 {
        while of[end as usize] != end {
            of[end as usize] = of[of[end as usize] as usize];
            end = of[end as usize];
        }
        end
    }
    let (h, w) = grey.shape();
    let mut cells: Vec<usize> = (0..h * w).filter(|&i| grey.data()[i] > least).collect();
    cells.sort_by_key(|&i| std::cmp::Reverse(grey.data()[i]));
    let mut found = Grid::new(h, w, 0_u32);
    // The body of joined ends that each is part of, under its brightest, and
    // the end that each turned out to be.
    let (mut body, mut same, mut tops) = (vec![0], vec![0], vec![0]);
    for cell in cells {
        let (y, x) = (cell / w, cell % w);
        let here = grey[(y, x)];
        let around = [
            (y.wrapping_sub(1), x),
            (y + 1, x),
            (y, x.wrapping_sub(1)),
            (y, x + 1),
        ];
        let met = around.into_iter().filter(|&(y, x)| y < h && x < w);
        let met = met
            .filter(|&at| found[at] > 0)
            .map(|at| (grey[at], found[at]));
        let met: Vec<(u8, u32)> = met.collect();
        let Some(&(_, own)) = met.iter().min_by_key(|(there, _)| there.abs_diff(here)) else {
            let end = tops.len() as u32;
            body.push(end);
            same.push(end);
            tops.push(here);
            found[(y, x)] = end;
            continue;
        };
        found[(y, x)] = own;
        let mut joined = root(&mut body, own);
        let mut touched = own;
        for (_, end) in met {
            let other = root(&mut body, end);
            if other == joined {
                continue;
            }
            let (low, high, by) = if tops[other as usize] < tops[joined as usize] {
                (other, joined, touched)
            } else {
                (joined, other, end)
            };
            if tops[low as usize] - here < APART {
                let [from, to] = [low, by].map(|end| root(&mut same, end));
                same[from as usize] = to;
            }
            body[low as usize] = high;
            (joined, touched) = (high, by);
        }
    }
    found.map(|&end| root(&mut same, end))
}

/// The middle line of a piece, from where it is held to its free end.
fn guide(places: impl Iterator<Item = (DVec2, u8)>, most: u8) -> Vec<DVec2> {
    const STEPS: usize = 12;
    let least = LOOSE * 255.0;
    let mut sums = [(DVec2::ZERO, 0.0); STEPS];
    for (p, grey) in places {
        let at = (f64::from(grey) - least) / (f64::from(most) - least).max(1.0);
        let sum = &mut sums[((at * STEPS as f64).max(0.0) as usize).min(STEPS - 1)];
        *sum = (sum.0 + p, sum.1 + 1.0);
    }
    let middles = sums.into_iter().filter(|(_, count)| *count > 0.0);
    let middles: Vec<DVec2> = middles.map(|(sum, count)| sum / count).collect();
    let [Some(&first), Some(&last)] = [middles.first(), middles.last()] else {
        return vec![DVec2::ZERO; 2];
    };
    let way = (last - first).normalize_or(DVec2::Y);
    let mut line = vec![first];
    for triple in middles.windows(3) {
        let even = (triple[0] + 2.0 * triple[1] + triple[2]) / 4.0;
        let before = line[line.len() - 1];
        if (even - before).dot(way) > 0.0 && (last - even).dot(way) > 0.0 {
            line.push(even);
        }
    }
    line.push(last);
    line
}

/// Each loose cell with the brightest grey of its own piece within `reach`,
/// for the picture blurs towards a piece's edge.
fn inner(grey: &Grid<u8>, ends: &Grid<u32>, reach: usize) -> Grid<u8> {
    let (h, w) = grey.shape();
    Grid::par_from_fn(h, w, |y, x| {
        let end = ends[(y, x)];
        if end == 0 {
            return grey[(y, x)];
        }
        let rows = y.saturating_sub(reach)..(y + reach + 1).min(h);
        let cells = rows
            .flat_map(|v| (x.saturating_sub(reach)..(x + reach + 1).min(w)).map(move |u| (v, u)));
        let own = cells.filter(|&at| ends[at] == end).map(|at| grey[at]);
        own.max().unwrap_or(0)
    })
}

/// How far each place of a piece goes along with its free end, in cells `cell`
/// wide, and the corner of the first. A place around it does as the nearest of
/// its own.
fn shares(grey: &Grid<u8>, own: &Mask, most: u8, cell: f64) -> (Gray, DVec2) {
    let Some(window) = own.bounds() else {
        return (Grid::new(1, 1, 0.0), DVec2::ZERO);
    };
    let [rows, cols] = [window.h(), window.w()].map(|n| (n as f64 / cell).ceil() as usize + 2);
    let mut sums = Grid::new(rows, cols, (0.0_f32, 0.0_f32));
    for y in window.y0..window.y1 {
        for x in window.x0..window.x1 {
            if own[(y, x)] {
                let at = [y - window.y0, x - window.x0].map(|n| (n as f64 / cell) as usize + 1);
                let sum = &mut sums[(at[0], at[1])];
                *sum = (sum.0 + f32::from(grey[(y, x)]), sum.1 + 1.0);
            }
        }
    }
    let (_, nearest) = sample::nearest(&sums.map(|sum| sum.1 == 0.0));
    let least = LOOSE * 255.0;
    let shares = nearest.map(|&at| {
        let (sum, count) = sums[at];
        let grey = f64::from(sum / count.max(1.0));
        ((grey - least) / (f64::from(most) - least).max(1.0)).clamp(0.0, 1.0) as f32
    });
    let corner = dvec2(window.x0 as f64, window.y0 as f64) - cell;
    (cv::gaussian_blur(&shares, 0.8, Border::Reflect101), corner)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::rig::frame::{measure, tests::portrait};

    /// The two tails of a ribbon, from its knot to their ends.
    pub const TAILS: [[DVec2; 2]; 2] = [
        [DVec2::new(147.0, 190.0), DVec2::new(126.0, 246.0)],
        [DVec2::new(153.0, 190.0), DVec2::new(174.0, 246.0)],
    ];
    const CREAM: [u8; 4] = [240, 226, 200, 255];
    const RED: [u8; 4] = [190, 70, 60, 255];

    /// How far along the nearer tail `p` lies, and how far beside it.
    fn along(p: DVec2) -> (f64, f64) {
        let ways = TAILS.map(|[from, to]| {
            let way = to - from;
            let along = ((p - from).dot(way) / way.length_squared()).clamp(0.0, 1.0);
            (along, p.distance(from + along * way))
        });
        if ways[0].1 < ways[1].1 {
            ways[0]
        } else {
            ways[1]
        }
    }

    fn painted_by(place: Place, pixel: impl Fn(DVec2) -> [u8; 4] + Sync) -> Rgba8 {
        let [x, y, w, h] = place;
        let corner = dvec2(x, y);
        Rgba8::par_from_fn(2 * h as usize, 2 * w as usize, |y, x| {
            pixel(corner + (dvec2(x as f64, y as f64) + 0.5) / 2.0)
        })
    }

    /// A red garment with a cream ribbon tied over it.
    pub fn garment(name: &str, place: Place) -> Layer {
        let image = painted_by(place, |p| match along(p).1 {
            ..6.0 => CREAM,
            6.0..7.5 => [40, 20, 20, 255],
            _ => RED,
        });
        Layer::new(name, place, image)
    }

    /// Its map, whose tails are a little too wide.
    pub fn map(place: Place) -> Rgba8 {
        painted_by(place, |p| {
            let (along, beside) = along(p);
            let grey = if beside < 8.5 { 255.0 * along } else { 0.0 } as u8;
            [grey, grey, grey, 255]
        })
    }

    pub const TORSO: Place = [90.0, 180.0, 120.0, 100.0];

    fn figure(garments: &[Layer]) -> Stack {
        let mut stack = portrait();
        let worn = |layer: &Layer| matches!(&*layer.name, "torso" | "pelvis");
        stack.layers.retain(|layer| !worn(layer));
        stack.layers.extend_from_slice(garments);
        Stack::new(stack.world, stack.layers)
    }

    fn loose(stack: &mut Stack, garments: &[Layer], moves: f64) -> Cloth {
        let a = measure(stack).unwrap();
        let map = |layer: &Layer| (layer.name.clone(), Map::new(layer, &map(layer.place)));
        cut(stack, &garments.iter().map(map).collect(), &[], &a, |_| {
            moves
        })
    }

    fn top(stack: &Stack, names: &str, p: DVec2) -> Option<[u8; 4]> {
        let layers = stack.layers.iter().rev();
        let mut layers = layers.filter(|layer| layer.name.starts_with(names));
        let top = layers.find(|layer| painted(layer, p))?;
        let at = top.to_texel(p);
        Some(top.image[(at.y as usize, at.x as usize)])
    }

    #[test]
    fn each_tail_of_a_ribbon_swings_by_itself_over_the_garment_beneath() {
        let torso = garment("torso", TORSO);
        let mut stack = figure(std::slice::from_ref(&torso));
        let cloth = loose(&mut stack, std::slice::from_ref(&torso), 10.0);
        assert_eq!(cloth.pieces.len(), 2);
        let names: Vec<_> = stack.layers.iter().map(|layer| &*layer.name).collect();
        let at = names.iter().position(|name| *name == "torso").unwrap();
        assert_eq!(names[at + 1..], ["torso loose 1", "torso loose 2"]);
        for [knot, tip] in TAILS {
            let piece = cloth.pieces.iter();
            let piece = piece.max_by(|a, b| a.share(tip).total_cmp(&b.share(tip)));
            let piece = piece.unwrap();
            let near = piece.swing.line.at(f64::INFINITY).distance(tip);
            assert!(near < 8.0, "ends {near} away from {tip}");
            let shares = [0.05, 0.5, 0.95].map(|at| piece.share(knot.lerp(tip, at)));
            assert!(shares[0] < 0.15 && shares[2] > 0.85, "{shares:?}");
            assert!((shares[1] - 0.45).abs() < 0.12, "{shares:?}");
            // The garment goes on under it.
            let under = top(&stack, "torso", knot.lerp(tip, 0.6)).unwrap();
            assert_eq!(under, CREAM);
            let rest = stack.piece("torso").unwrap();
            let at = rest.to_texel(knot.lerp(tip, 0.6));
            let [r, g, _, a] = rest.image[(at.y as usize, at.x as usize)];
            assert!(r > 150 && g < 110 && a == 255, "{r} {g} {a}");
        }
        for (y, x, pixel) in torso.image.cells() {
            let p = torso.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            assert_eq!(top(&stack, "torso", p).as_ref(), Some(pixel), "{p}");
        }
    }

    #[test]
    fn cloth_keeps_still_where_the_body_does() {
        let torso = garment("torso", TORSO);
        let mut stack = figure(std::slice::from_ref(&torso));
        let layers = stack.layers.len();
        let cloth = loose(&mut stack, &[torso], 0.5);
        assert!(cloth.pieces.is_empty() && cloth.whole.is_empty());
        assert_eq!(stack.layers.len(), layers);
    }

    #[test]
    fn a_tail_drawn_on_two_garments_swings_as_one() {
        // The split lies across the tails, and each garment repeats a little
        // of the other.
        let [x, y, w, _] = TORSO;
        let garments = [
            garment("pelvis", [x, y + 34.0, w, 66.0]),
            garment("torso", [x, y, w, 40.0]),
        ];
        let mut stack = figure(&garments);
        let cloth = loose(&mut stack, &garments, 10.0);
        assert_eq!(cloth.pieces.len(), 2);
        for (piece, number) in cloth.pieces.iter().zip(1..) {
            let parts = ["pelvis", "torso"].map(|on| format!("{on} loose {number}"));
            assert_eq!(piece.parts, parts);
            assert_eq!(piece.sources, ["pelvis", "torso"]);
        }
        // What the torso hides of the pelvis is drawn, so nothing guessed
        // lies over it.
        let [knot, tip] = TAILS[0];
        let torso = stack.piece("torso").unwrap();
        let pelvis = stack.piece("pelvis").unwrap();
        for below in [35.0, 37.0, 39.0] {
            let seam = dvec2(knot.lerp(tip, 0.5).x, y + below);
            assert!(painted(torso, seam) != painted(pelvis, seam), "{seam}");
        }
    }

    #[test]
    fn a_copy_of_an_arm_that_does_not_show_hides_no_cloth() {
        let torso = garment("torso", TORSO);
        let copy = |name: &str, alpha: u8| {
            let mut copy = garment(name, [90.0, 225.0, 120.0, 55.0]);
            copy.tag = "topwear".into();
            for pixel in copy.image.data_mut() {
                pixel[3] = alpha;
            }
            copy
        };
        let front = copy("upper-arm-r-front", 0);
        let garments = [torso, copy("upper-arm-r-reach", 255), front];
        let mut stack = figure(&garments);
        let cloth = loose(&mut stack, &garments[..1], 10.0);
        assert_eq!(cloth.pieces.len(), 2);
        for [_, tip] in TAILS {
            let on = |layer: &&Layer| layer.name.contains("loose") && painted(layer, tip);
            assert_eq!(stack.layers.iter().filter(on).count(), 1);
        }
    }
}
