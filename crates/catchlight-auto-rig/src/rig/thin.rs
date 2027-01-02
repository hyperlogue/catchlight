//! Thins the meshes of a finished model to the vertices their motion needs.
//!
//! A mesh moves linearly between its vertices, so one can go when all paint
//! around it still lands in place at every key of every binding. The rest pose
//! draws the same picture whatever the mesh is.

mod collapse;
mod fit;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use catchlight_core::formats::clm::ClmBindingValues;
use catchlight_core::geometry::EvaluatedGeometry;
use catchlight_core::{Model, ModelBinding, ModelNodeKind, NodeId, ParamId, Pose, Puppet, SlotId};
use glam::{DAffine2, DVec2, Vec2, dvec2};

use self::collapse::{Sheet, Source, Surface, Thinned, thinned};
use self::fit::Fit;
use super::layers::Rect;
use super::mouth_lead;
use super::parts::PartMesh;
use crate::error::Result;
use crate::grid::{Mask, Rgba8};
use crate::ops::mesh::{Locator, Triangle};
use crate::ops::{morph, par, pil};
use crate::rigmeasure;

/// How far paint may land from its place at a key, in face heights: on the
/// face, and on the rest of the figure. The lids shut to thin dark lines and the
/// teeth end in one, on which a kink shows long before that, and soonest on those of
/// a shut eye, which a smile bends the most. The lips' line and what is drawn below
/// it bend as they go, and one grid carries all the lines of the mouth.
const ON_LINE: f64 = 0.000_4;
const ON_ARCH: f64 = 0.000_1;
const ON_LIPS: f64 = 0.000_8;
const ON_FACE: f64 = 0.0012;
const ELSEWHERE: f64 = 0.0028;
/// A spring passes the end of its swing in an instant.
const SPRUNG: f32 = 0.5;
/// Texels the outline keeps from the paint, for the filter to fade it out.
const MARGIN: usize = 2;
/// Alpha, of 255, too weak to be seen.
const FAINT: u8 = 8;
/// Cells along each side of the map of what a grid carries.
const CELLS: usize = 384;

struct Mesh {
    id: NodeId,
    shape: PartMesh,
    /// The grid that carries it.
    grid: Option<usize>,
    is_grid: bool,
    on_face: bool,
    /// Vertices a weld joins to another part.
    slots: BTreeMap<usize, Vec<SlotId>>,
}

impl Mesh {
    fn fit<'a>(&self, done: &'a Thinned) -> Fit<'a> {
        Fit::new(done, |vertex| self.slots.contains_key(&vertex))
    }
}

/// One corner of a binding's keys, with every other param at its default.
type Corner = Vec<(ParamId, f32)>;

/// Where each mesh goes in each pose that moves it.
struct Motion {
    poses: Vec<Corner>,
    /// How much a mistake counts in each pose.
    weights: Vec<f32>,
    /// By mesh, then the poses that move it.
    moved: Vec<Vec<(usize, Vec<DVec2>)>>,
}

fn collect(model: &Model) -> Result<Vec<Mesh>> {
    let mut meshes: Vec<Mesh> = Vec::new();
    let mut index: BTreeMap<NodeId, Option<usize>> = BTreeMap::new();
    for id in model.nodes_in_order() {
        let Some(node) = model.node(&id) else {
            continue;
        };
        let grid = node.parent().and_then(|parent| index[parent]);
        let is_grid = matches!(node.kind, ModelNodeKind::MeshGroup(_));
        if node.mesh().is_none() {
            index.insert(id, grid);
            continue;
        }
        let mut slots: BTreeMap<usize, Vec<SlotId>> = BTreeMap::new();
        for slot in model.slots(&id).unwrap_or_default() {
            if let Some(vertex) = slot.vertex() {
                let held = slots.entry(vertex as usize).or_default();
                held.push(slot.id().clone());
            }
        }
        let on_face = id.as_str() == "mg-face" || grid.is_some_and(|g| meshes[g].on_face);
        index.insert(id.clone(), if is_grid { Some(meshes.len()) } else { grid });
        meshes.push(Mesh {
            shape: rigmeasure::mesh(model, &id)?,
            id,
            grid,
            is_grid,
            on_face,
            slots,
        });
    }
    Ok(meshes)
}

fn corners(model: &Model) -> Vec<Corner> {
    let mut out: Vec<Corner> = Vec::new();
    let mut seen = BTreeSet::new();
    for binding in model.bindings() {
        if binding.values().deform_cells().is_none() {
            continue;
        }
        let axes = binding.params().iter().zip(binding.key_positions());
        let mut poses = vec![Corner::new()];
        for (id, keys) in axes {
            let Some(param) = model.param(id) else {
                continue;
            };
            let value = |key: f32| param.min + (param.max - param.min) * key;
            let step = |pose: &Corner| {
                let pose = pose.clone();
                keys.iter().map(move |&key| {
                    let mut pose = pose.clone();
                    if (value(key) - param.default).abs() > 1e-6 {
                        pose.push((id.clone(), value(key)));
                    }
                    pose
                })
            };
            poses = poses.iter().flat_map(step).collect();
        }
        for mut pose in poses {
            pose.sort_by(|a, b| a.0.cmp(&b.0));
            let name: Vec<_> = pose.iter().map(|(p, v)| (p.clone(), v.to_bits())).collect();
            if !pose.is_empty() && seen.insert(name) {
                out.push(pose);
            }
        }
    }
    out
}

impl Motion {
    fn of(model: &Model, meshes: &[Mesh]) -> Result<Self> {
        let mut params: Vec<BTreeSet<&ParamId>> = Vec::with_capacity(meshes.len());
        for mesh in meshes {
            let mut on = mesh.grid.map_or_else(BTreeSet::new, |g| params[g].clone());
            for binding in model.bindings_of_node(&mesh.id) {
                if binding.values().deform_cells().is_some() {
                    on.extend(binding.params().iter());
                }
            }
            params.push(on);
        }
        let poses = corners(model);
        let order: Vec<usize> = (0..poses.len()).collect();
        let runs: Vec<&[usize]> = order.chunks(32).collect();
        let frames = par::map(&runs, |some| -> Result<Vec<_>> {
            let mut puppet = Puppet::new(model);
            puppet.set_motion_responses_enabled(false);
            let mut out = Vec::new();
            for &pose in *some {
                for (param, value) in &poses[pose] {
                    puppet.set_param_value(param, *value);
                }
                puppet.tick(model, 0.0);
                let frame = EvaluatedGeometry::new(model, &puppet)?;
                for (i, mesh) in meshes.iter().enumerate() {
                    if poses[pose]
                        .iter()
                        .any(|(param, _)| params[i].contains(param))
                    {
                        let world = frame.mesh(&mesh.id)?;
                        let world = world.vertices().map(|v| v.world.truncate().as_dvec2());
                        out.push((i, pose, world.collect()));
                    }
                }
                for (param, _) in &poses[pose] {
                    puppet.clear_param_value(param);
                }
            }
            Ok(out)
        });
        let mut moved: Vec<Vec<(usize, Vec<DVec2>)>> = Vec::new();
        moved.resize_with(meshes.len(), Vec::new);
        for frame in frames {
            for (mesh, pose, points) in frame? {
                moved[mesh].push((pose, points));
            }
        }
        let sprung = |pose: &Corner| pose.iter().all(|(p, _)| model.response_owner(p).is_some());
        let weights = poses.iter().map(|p| if sprung(p) { SPRUNG } else { 1.0 });
        Ok(Self {
            weights: weights.collect(),
            poses,
            moved,
        })
    }
}

/// The least rectangle around each point of `mesh`, wherever its own params
/// take it before its grid does.
fn travel(model: &Model, id: &NodeId, rest: &[DVec2], fit: Option<&Fit<'_>>) -> Vec<Rect> {
    let mut out: Vec<Rect> = rest.iter().map(|p| Rect::new(p.x, p.y, p.x, p.y)).collect();
    let mut range = Vec::new();
    for binding in model.bindings_of_node(id) {
        range.clear();
        range.resize(out.len(), Rect::new(0.0, 0.0, 0.0, 0.0));
        for cell in binding.values().deform_cells().unwrap_or_default() {
            let offsets = pairs(&cell.value);
            let moved = fit.map(|fit| fit.offsets(&offsets));
            for (range, p) in range.iter_mut().zip(moved.unwrap_or(offsets)) {
                *range = range.union(&Rect::new(p.x, p.y, p.x, p.y));
            }
        }
        for (all, one) in out.iter_mut().zip(&range) {
            *all = Rect::new(
                all.x0 + one.x0,
                all.y0 + one.y0,
                all.x1 + one.x1,
                all.y1 + one.y1,
            );
        }
    }
    out
}

fn pairs(flat: &[f32]) -> Vec<DVec2> {
    let pairs = flat.as_chunks::<2>().0.iter();
    pairs.map(|&p| Vec2::from(p).as_dvec2()).collect()
}

fn mix(source: &Source, values: &[DVec2]) -> DVec2 {
    source.iter().map(|&(i, share)| values[i] * share).sum()
}

/// The cells under a triangle of a map of this shape, row by row.
fn under((h, w): (usize, usize), spots: [DVec2; 3]) -> impl Iterator<Item = (usize, Range<usize>)> {
    let cells = |low: f64, high: f64, n: usize| {
        let end = (high.floor() + 1.0).clamp(0.0, n as f64) as usize;
        (low.max(0.0) as usize).min(end)..end
    };
    let ys = spots.map(|p| p.y);
    let (low, high) = (ys[0].min(ys[1]).min(ys[2]), ys[0].max(ys[1]).max(ys[2]));
    cells(low, high, h).map(move |row| {
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        for i in 0..3 {
            let (p, q) = (spots[i], spots[(i + 1) % 3]);
            let (p, q) = if p.y <= q.y { (p, q) } else { (q, p) };
            let (top, bottom) = (p.y.max(row as f64), q.y.min(row as f64 + 1.0));
            if top > bottom {
                continue;
            }
            let ends = if q.y > p.y {
                [top, bottom].map(|y| p.lerp(q, (y - p.y) / (q.y - p.y)).x)
            } else {
                [p.x, q.x]
            };
            left = left.min(ends[0]).min(ends[1]);
            right = right.max(ends[0]).max(ends[1]);
        }
        (row, cells(left, right, w))
    })
}

/// Whether any cell under a triangle is on.
fn touches(on: &Mask, spots: [DVec2; 3]) -> bool {
    under(on.shape(), spots).any(|(row, cells)| on.row(row)[cells].contains(&true))
}

/// The cells of a map of this shape that a mesh covers.
fn shown(shape: (usize, usize), spots: &[DVec2], tris: &[Triangle]) -> Mask {
    let mut out = Mask::new(shape.0, shape.1, false);
    for t in tris {
        for (row, cells) in under(shape, t.map(|i| spots[i])) {
            out.row_mut(row)[cells].fill(true);
        }
    }
    out
}

/// How a pose carries a new vertex: the vertices' own offsets, unless only the
/// grid moves, and where the grid's vertices are.
type Carried<'a> = (Option<Vec<DVec2>>, Option<&'a [DVec2]>);

/// What a mesh must keep covered.
struct Cover<'a> {
    mesh: &'a Mesh,
    /// Paint the mesh shows, with room around it.
    near: Mask,
    /// Paint the mesh leaves out.
    hidden: Mask,
    /// Where a wrong motion can be seen.
    seen: Mask,
    carried: Vec<Carried<'a>>,
    grid: Option<(&'a PartMesh, &'a Locator)>,
    /// From a spot back to the place it is drawn at, where the drawing bends
    /// at rest.
    bent: Option<DAffine2>,
}

impl Surface for &Cover<'_> {
    fn loses(&self, spots: [DVec2; 3]) -> bool {
        touches(&self.near, spots)
    }

    fn gains(&self, spots: [DVec2; 3]) -> bool {
        touches(&self.hidden, spots)
    }

    fn carry(&self, at: DVec2, spot: DVec2, source: &Source) -> Option<Vec<Vec2>> {
        // The grid around it reaches no farther than this one does now.
        if self.mesh.is_grid && source.iter().any(|(_, share)| *share < -1e-6) {
            return None;
        }
        let still = self.grid.and_then(|(_, locator)| locator.find(at));
        let mut row = Vec::with_capacity(self.carried.len() + 1);
        for (own, grid) in &self.carried {
            let moved = own.as_ref().map_or(at, |own| at + mix(source, own));
            let there = if let Some((shape, locator)) = self.grid {
                let found = if own.is_some() {
                    locator.find(moved)
                } else {
                    still
                };
                let (t, w) = found?;
                let verts = grid.unwrap_or(&shape.verts);
                let corners = shape.tris[t].iter().zip(w);
                corners.map(|(&i, w)| verts[i] * w).sum()
            } else {
                moved
            };
            row.push((there - at).as_vec2());
        }
        if let Some(bent) = self.bent {
            row.push((bent.transform_point2(spot) - at).as_vec2());
        }
        Some(row)
    }
}

/// The affine map that takes `from` nearest to `to`, and how far it misses.
fn affine(from: &[DVec2], to: &[DVec2]) -> Option<(DAffine2, f64)> {
    let count = from.len() as f64;
    let (a, b) = (
        from.iter().sum::<DVec2>() / count,
        to.iter().sum::<DVec2>() / count,
    );
    let (mut square, mut across) = (glam::DMat2::ZERO, glam::DMat2::ZERO);
    for (&p, &q) in from.iter().zip(to) {
        let (p, q) = (p - a, q - b);
        square += glam::DMat2::from_cols(p * p.x, p * p.y);
        across += glam::DMat2::from_cols(q * p.x, q * p.y);
    }
    if square.determinant().abs() < 1e-9 {
        return None;
    }
    let turn = across * square.inverse();
    let map = DAffine2::from_mat2_translation(turn, b - turn * a);
    let miss = |(&p, &q): (&DVec2, &DVec2)| map.transform_point2(p).distance(q);
    let miss = from.iter().zip(to).map(miss).fold(0.0, f64::max);
    Some((map, miss))
}

/// Points of the mesh that show, close enough to catch any motion between.
fn probes(tris: &[Triangle], spots: &[DVec2], on: &Mask) -> Vec<(usize, [f64; 3])> {
    const ENDS: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    const HALVES: [[f64; 3]; 3] = [[0.5, 0.5, 0.0], [0.0, 0.5, 0.5], [0.5, 0.0, 0.5]];
    const WITHIN: [[f64; 3]; 7] = [
        [1.0 / 3.0; 3],
        [0.6, 0.2, 0.2],
        [0.2, 0.6, 0.2],
        [0.2, 0.2, 0.6],
        [0.8, 0.1, 0.1],
        [0.1, 0.8, 0.1],
        [0.1, 0.1, 0.8],
    ];
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (t, tri) in tris.iter().enumerate() {
        let corners = tri.map(|i| spots[i]);
        if !touches(on, corners) {
            continue;
        }
        let shows = |w: [f64; 3]| {
            let p = corners.iter().zip(w).map(|(&p, w)| p * w).sum();
            touches(on, [p; 3])
        };
        let start = out.len();
        for (side, (end, half)) in ENDS.into_iter().zip(HALVES).enumerate() {
            let (a, b) = (tri[side], tri[(side + 1) % 3]);
            for (w, name) in [(end, (a, a)), (half, (a.min(b), a.max(b)))] {
                if shows(w) && seen.insert(name) {
                    out.push((t, w));
                }
            }
        }
        let more = if out.len() == start { 7 } else { 1 };
        out.extend(
            WITHIN[..more]
                .iter()
                .filter(|w| shows(**w))
                .map(|&w| (t, w)),
        );
    }
    out
}

/// Where a picture is not of one colour with what is beside it. Nothing is
/// painted past its border.
fn edges(picture: &Rgba8) -> Mask {
    let (h, w) = picture.shape();
    let mut out = Mask::new(h, w, false);
    let blank = vec![[0; 4]; w];
    for y in 0..h {
        let (row, edges) = (picture.row(y), out.row_mut(y));
        let above = if y > 0 { picture.row(y - 1) } else { &blank };
        let below = if y + 1 < h {
            picture.row(y + 1)
        } else {
            &blank
        };
        for (edge, (pixel, (a, b))) in edges
            .iter_mut()
            .zip(row.iter().zip(above.iter().zip(below)))
        {
            *edge = pixel != a || pixel != b;
        }
        for (x, two) in row.windows(2).enumerate() {
            let differ = two[0] != two[1];
            edges[x] |= differ;
            edges[x + 1] |= differ;
        }
        for x in [0, w.saturating_sub(1)] {
            if let Some(edge) = edges.get_mut(x) {
                *edge |= row[x] != [0; 4];
            }
        }
    }
    out
}

struct Thinner<'a> {
    model: &'a Model,
    meshes: &'a [Mesh],
    motion: &'a Motion,
    locators: Vec<Option<Locator>>,
    face: f64,
}

impl Thinner<'_> {
    /// The paint of all the parts that draw on this same mesh, what can be
    /// seen of it, and where it is not all one colour.
    fn paint(&self, family: &[usize]) -> Result<Option<[Mask; 3]>> {
        let mut all: Option<[Mask; 3]> = None;
        for &i in family {
            let id = &self.meshes[i].id;
            let Some(ModelNodeKind::Part(part)) = self.model.node(id).map(|n| &n.kind) else {
                return Ok(None);
            };
            let Some(texture) = part.albedo().and_then(|id| self.model.texture(id)) else {
                return Ok(None);
            };
            let picture = pil::decode_rgba(&texture.data)?;
            let paint = picture.map(|pixel| pixel[3] > 0);
            let strong = picture.map(|pixel| pixel[3] > FAINT);
            let edges = edges(&picture);
            all = Some(match all {
                None => [paint, strong, edges],
                Some([p, s, e]) if p.shape() == paint.shape() => {
                    [p.or(&paint), s.or(&strong), e.or(&edges)]
                }
                Some(_) => return Ok(None),
            });
        }
        Ok(all)
    }

    fn part(&self, family: &[usize]) -> Result<Option<Thinned>> {
        let i = family[0];
        let mesh = &self.meshes[i];
        let Some([paint, strong, edges]) = self.paint(family)? else {
            return Ok(None);
        };
        let size = dvec2(paint.w() as f64, paint.h() as f64);
        let spots: Vec<DVec2> = mesh.shape.uvs.iter().map(|&uv| uv * size).collect();
        let Some((flat, miss)) = affine(&spots, &mesh.shape.verts) else {
            return Ok(None);
        };
        let room = morph::square(2 * MARGIN + 1);
        let shown = shown(paint.shape(), &spots, &mesh.shape.tris);
        let near = morph::dilate(&paint, &room, 1).and(&shown);
        let (carried, grid) = self.carried(i);
        let cover = Cover {
            mesh,
            seen: morph::dilate(&edges, &room, 1).and(&near),
            near,
            hidden: strong.and_not(&morph::dilate(&shown, &morph::square(3), 1)),
            carried,
            grid,
            bent: (miss > 0.02).then_some(flat),
        };
        Ok(Some(self.thin(i, spots, &cover)))
    }

    /// What carries a new vertex of a mesh in each pose.
    fn carried(&self, i: usize) -> (Vec<Carried<'_>>, Option<(&PartMesh, &Locator)>) {
        let holder = self.meshes[i].grid;
        let bindings = self.model.bindings_of_node(&self.meshes[i].id);
        let bindings = bindings.map(|binding| (binding, self.offsets(binding, &Pose::new())));
        let bindings: Vec<_> = bindings.collect();
        let carried = self.motion.moved[i].iter().map(|(pose, _)| {
            let grid = holder.and_then(|g| {
                let mut moved = self.motion.moved[g].iter();
                moved.find(|(p, _)| p == pose).map(|(_, at)| &at[..])
            });
            (self.own(*pose, &bindings), grid)
        });
        let grid = holder.and_then(|g| {
            let locator = self.locators[g].as_ref()?;
            Some((&self.meshes[g].shape, locator))
        });
        (carried.collect(), grid)
    }

    /// How far a binding moves each vertex, unless it moves none.
    fn offsets(&self, binding: &ModelBinding, at: &Pose) -> Option<Vec<DVec2>> {
        let offsets = self.model.eval_deform(binding.key(), at)?;
        let moves = offsets.iter().any(|&by| by != 0.0);
        moves.then(|| pairs(&offsets))
    }

    /// How far its own `bindings`, each with what it does at rest, move a mesh in
    /// a pose.
    fn own(
        &self,
        pose: usize,
        bindings: &[(&ModelBinding, Option<Vec<DVec2>>)],
    ) -> Option<Vec<DVec2>> {
        let pose = &self.motion.poses[pose];
        let mut at = Pose::new();
        for (param, value) in pose {
            at.set(param.clone(), *value);
        }
        let mut out: Option<Vec<DVec2>> = None;
        for (binding, rest) in bindings {
            let mut params = pose.iter().map(|(param, _)| param);
            let offsets = if params.any(|param| binding.params().contains(param)) {
                self.offsets(binding, &at)
            } else {
                rest.clone()
            };
            match (&mut out, offsets) {
                (Some(out), Some(offsets)) => {
                    out.iter_mut().zip(offsets).for_each(|(sum, by)| *sum += by);
                }
                (None, offsets) => out = offsets,
                _ => {}
            }
        }
        out
    }

    /// `carries` holds the travel and the triangles of what hangs in the grid.
    fn grid(&self, i: usize, carries: &[(&[Rect], &[Triangle])]) -> Thinned {
        let verts = &self.meshes[i].shape.verts;
        let frame = Rect::of(verts);
        let corner = dvec2(frame.x0, frame.y0);
        let scale = CELLS as f64 / dvec2(frame.w().max(1e-9), frame.h().max(1e-9));
        let mut on = Mask::new(CELLS, CELLS, false);
        let mut mark = |r: &Rect| {
            // A cell more on each side stands for rounding.
            let low = (dvec2(r.x0, r.y0) - corner) * scale - 1.0;
            let high = (dvec2(r.x1, r.y1) - corner) * scale + 1.0;
            let cell = |v: f64| v.clamp(0.0, CELLS as f64 - 1.0) as usize;
            for row in cell(low.y)..=cell(high.y) {
                on.row_mut(row)[cell(low.x)..=cell(high.x)].fill(true);
            }
        };
        for (travel, tris) in carries {
            for t in *tris {
                let [a, b, c] = t.map(|i| travel[i]);
                mark(&a.union(&b).union(&c));
            }
            travel.iter().for_each(&mut mark);
        }
        let spots: Vec<DVec2> = verts.iter().map(|&p| (p - corner) * scale).collect();
        let shown = shown(on.shape(), &spots, &self.meshes[i].shape.tris);
        let (carried, grid) = self.carried(i);
        let cover = Cover {
            mesh: &self.meshes[i],
            hidden: on.and_not(&morph::dilate(&shown, &morph::square(3), 1)),
            near: on.and(&shown),
            seen: on,
            carried,
            grid,
            bent: None,
        };
        self.thin(i, spots, &cover)
    }

    fn error(&self, i: usize) -> f64 {
        let mesh = &self.meshes[i];
        let lines = [
            "eyelash",
            "eye-aperture",
            "eyelid-crease",
            "mouth-teeth",
            "mouth-upper",
            "mg-mouth",
        ];
        let lips = ["mouth-cavity", "mouth-rim", "mouth-lower"];
        let arches = ["eyelash-shut", "eyelid-crease-shut"];
        let one = |kinds: &[&str]| kinds.iter().any(|kind| mesh.id.as_str().starts_with(kind));
        self.face
            * if one(&arches) {
                ON_ARCH
            } else if one(&lines) {
                ON_LINE
            } else if one(&lips) {
                ON_LIPS
            } else if mesh.on_face {
                ON_FACE
            } else {
                ELSEWHERE
            }
    }

    fn thin(&self, i: usize, spots: Vec<DVec2>, cover: &Cover<'_>) -> Thinned {
        let mesh = &self.meshes[i];
        let moved = &self.motion.moved[i];
        let mut weights: Vec<f32> = moved.iter().map(|(p, _)| self.motion.weights[*p]).collect();
        // The texture's place is held like one more pose.
        weights.extend(cover.bent.map(|_| 2.0));
        let mut moves = Vec::with_capacity(spots.len() * weights.len());
        for (v, &rest) in mesh.shape.verts.iter().enumerate() {
            moves.extend(moved.iter().map(|(_, at)| (at[v] - rest).as_vec2()));
            moves.extend(
                cover
                    .bent
                    .map(|bent| (bent.transform_point2(spots[v]) - rest).as_vec2()),
            );
        }
        let shows = |t: &&Triangle| {
            touches(&cover.near, t.map(|v| spots[v]))
                || t.iter().any(|v| mesh.slots.contains_key(v))
        };
        let tris: Vec<Triangle> = mesh.shape.tris.iter().filter(shows).copied().collect();
        let sheet = Sheet {
            probes: probes(&tris, &spots, &cover.seen),
            rest: mesh.shape.verts.clone(),
            tris,
            moves,
            weights,
            held: (0..spots.len())
                .map(|v| mesh.slots.contains_key(&v))
                .collect(),
            spots,
            error: self.error(i),
        };
        thinned(&sheet, cover)
    }
}

/// Parts that draw on one same mesh with one same motion, such as the copies
/// of a sleeve that fade into each other. They must stay the same.
fn families(meshes: &[Mesh], motion: &Motion) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (i, mesh) in meshes.iter().enumerate().filter(|(_, mesh)| !mesh.is_grid) {
        let same = |family: &&mut Vec<usize>| {
            let j = family[0];
            let other = &meshes[j];
            other.shape == mesh.shape
                && other.slots.keys().eq(mesh.slots.keys())
                && motion.moved[i] == motion.moved[j]
        };
        match out.iter_mut().find(same) {
            Some(family) => family.push(i),
            None => out.push(vec![i]),
        }
    }
    out
}

pub fn meshes(model: &mut Model) -> Result<()> {
    let meshes = collect(model)?;
    let Some(face) = meshes.iter().find(|mesh| mesh.id.as_str() == "face") else {
        return Ok(());
    };
    let motion = Motion::of(model, &meshes)?;
    let thinner = Thinner {
        face: Rect::of(&face.shape.verts).h(),
        locators: par::map(&meshes, |mesh| {
            let shape = &mesh.shape;
            mesh.is_grid
                .then(|| Locator::new(&shape.verts, &shape.tris, 1e-6))
        }),
        model,
        meshes: &meshes,
        motion: &motion,
    };
    let mut thin: Vec<Option<Thinned>> = Vec::new();
    thin.resize_with(meshes.len(), || None);
    let families = families(&meshes, &motion);
    for (family, done) in families
        .iter()
        .zip(par::map(&families, |f| thinner.part(f)))
    {
        let done = done?;
        for &i in family {
            thin[i].clone_from(&done);
        }
    }
    // Grids must reach the outlines as they are now.
    let order: Vec<usize> = (0..meshes.len()).collect();
    // The mouth can still be tuned to lead the turn by more.
    let lead = mouth_lead::MAX_FACE_SHARE * Rect::of(&face.shape.verts).w();
    let travels = par::map(&order, |&i| {
        let (id, rest) = (&meshes[i].id, &meshes[i].shape.verts);
        let mut out = match &thin[i] {
            None => travel(thinner.model, id, rest, None),
            Some(done) => {
                let verts: Vec<DVec2> = done.sources.iter().map(|s| mix(s, rest)).collect();
                travel(thinner.model, id, &verts, Some(&meshes[i].fit(done)))
            }
        };
        // A grid is yet to be thinned, and may stray as it is.
        let stray = if meshes[i].is_grid {
            2.0 * thinner.error(i)
        } else {
            0.0
        };
        let lead = if id.as_str() == mouth_lead::MOUTH {
            lead
        } else {
            0.0
        };
        for r in &mut out {
            *r = Rect::new(
                r.x0 - lead - stray,
                r.y0 - stray,
                r.x1 + lead + stray,
                r.y1 + stray,
            );
        }
        out
    });
    let grids = par::map(&order, |&i| {
        let carries: Vec<(&[Rect], &[Triangle])> = order
            .iter()
            .filter(|&&j| meshes[j].grid == Some(i))
            .map(|&j| {
                let tris = thin[j]
                    .as_ref()
                    .map_or(&meshes[j].shape.tris, |done| &done.tris);
                (&travels[j][..], &tris[..])
            })
            .collect();
        (meshes[i].is_grid && !carries.is_empty()).then(|| thinner.grid(i, &carries))
    });
    for (thin, grid) in thin.iter_mut().zip(grids) {
        if grid.is_some() {
            *thin = grid;
        }
    }
    drop(thinner);
    let both: Vec<_> = meshes.iter().zip(&thin).collect();
    let changes = par::map(&both, |&(mesh, done)| {
        let done = done.as_ref()?;
        Some((done, fitted(model, mesh, done)))
    });
    for (mesh, change) in meshes.iter().zip(changes) {
        if let Some((done, fitted)) = change {
            install(model, mesh, done, fitted)?;
        }
    }
    Ok(())
}

/// The keys of every binding that deforms a mesh, in their order, for its thin
/// one.
fn fitted(model: &Model, mesh: &Mesh, done: &Thinned) -> Vec<Vec<f32>> {
    let fit = mesh.fit(done);
    let keys = model
        .bindings_of_node(&mesh.id)
        .filter_map(|b| match b.values() {
            ClmBindingValues::Deform(keys) => Some(&keys.cells),
            _ => None,
        });
    let moved = keys.flatten().map(|key| fit.offsets(&pairs(&key.value)));
    moved
        .map(|moved| moved.iter().flat_map(|p| p.as_vec2().to_array()).collect())
        .collect()
}

fn install(model: &mut Model, mesh: &Mesh, done: &Thinned, fitted: Vec<Vec<f32>>) -> Result<()> {
    let all = |values: &[DVec2]| done.sources.iter().map(|s| mix(s, values)).collect();
    let shape = PartMesh {
        verts: all(&mesh.shape.verts),
        uvs: all(&mesh.shape.uvs),
        tris: done.tris.clone(),
    };
    let mut fitted = fitted.into_iter();
    model.set_node_mesh_with(&mesh.id, crate::clm::mesh(&shape), |_, _, _| {
        fitted.next().unwrap_or_default()
    })?;
    for (at, source) in done.sources.iter().enumerate() {
        let &[(old, _)] = &source[..] else { continue };
        for slot in mesh.slots.get(&old).into_iter().flatten() {
            model.slot_fill(&mesh.id, slot, at as u32)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
    use catchlight_core::{ModelError, ModelMeshGroup, ModelNode, ModelPart, ModelTexture, TexId};

    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::fixture::{add_param, add_part, bend, deform, head, node, param, sheet};
    use crate::rigmeasure::{geometry, mesh};

    fn nested() -> Result<Model> {
        let mut model = head()?;
        let mut parent = model.roots()[0].clone();
        for name in ["outer", "inner"] {
            let grid = sheet(Rect::new(-60.0, -60.0, 60.0, 60.0), 32);
            let group = ModelNodeKind::MeshGroup(ModelMeshGroup::new(grid));
            let id = node(name)?;
            model.add_node_with_id(id.clone(), &parent, ModelNode::new(name, group))?;
            parent = id;
        }
        for (name, rows) in [("lock", 24), ("copy", 6)] {
            let area = Rect::new(-20.0, -15.0, 20.0, 25.0);
            add_part(&mut model, name, &parent, area)?;
            let picture = Rgba8::from_fn(24, 24, |y, x| {
                [90, 9 * y as u8, 9 * x as u8, if y < rows { 255 } else { 0 }]
            });
            let texture = ModelTexture {
                encoding: TextureEncoding::Png,
                alpha: TextureAlpha::Straight,
                data: pil::encode_png(&picture)?.into(),
            };
            let id = TexId::new(format!("own-{name}")).map_err(ModelError::from)?;
            model.add_texture_with_id(id, &node(name)?, texture)?;
        }
        let keys = &[0.0, 0.5, 1.0];
        for name in ["swing", "turn"] {
            add_param(&mut model, name, 1.0)?;
        }
        let side = |i: usize| i as f64 - 1.0;
        for name in ["lock", "copy"] {
            bend(&mut model, &deform("swing", name)?, keys, |i, p| {
                side(i) * dvec2(0.01 * p.y * p.y, 0.0)
            })?;
        }
        bend(&mut model, &deform("turn", "inner")?, keys, |i, p| {
            side(i) * dvec2(0.0, 0.004 * p.x * p.x)
        })?;
        bend(&mut model, &deform("turn", "outer")?, keys, |i, p| {
            side(i) * dvec2(0.2 * p.y, 0.0)
        })?;
        Ok(model)
    }

    /// Where the points of a part's drawing are in a pose.
    fn drawn(model: &Model, id: &NodeId, pose: &[(&ParamId, f64)]) -> Result<Vec<DVec2>> {
        let shape = mesh(model, id)?;
        let posed = &geometry(model, pose, [id])?[id];
        let locator = Locator::new(&shape.uvs, &shape.tris, 1e-6);
        let at = (0..11).flat_map(|y| (0..11).map(move |x| dvec2(f64::from(x), f64::from(y))));
        let found = at.map(|p| {
            let (t, w) = locator.find((p + 0.05) / 10.2).unwrap();
            shape.tris[t]
                .iter()
                .zip(w)
                .map(|(&i, w)| posed[i] * w)
                .sum()
        });
        Ok(found.collect())
    }

    #[test]
    fn a_thinned_part_moves_as_before_in_its_thinned_grids() -> Result<()> {
        let full = nested()?;
        let mut model = full.clone();
        meshes(&mut model)?;
        let (swing, turn, lock) = (param("swing")?, param("turn")?, node("lock")?);
        for id in ["outer", "inner", "lock"] {
            let id = node(id)?;
            let [before, after] = [mesh(&full, &id)?, mesh(&model, &id)?].map(|m| m.verts.len());
            assert!(3 * after < 2 * before, "{id}: {before} to {after}");
        }
        for x in [-1.0, -0.4, 0.0, 0.7, 1.0] {
            for y in [-1.0, 0.0, 0.5, 1.0] {
                let pose = [(&swing, x), (&turn, y)];
                let far = drawn(&full, &lock, &pose)?
                    .iter()
                    .zip(drawn(&model, &lock, &pose)?)
                    .map(|(p, q)| p.distance(q))
                    .fold(0.0, f64::max);
                // The part and each of its grids may stray once.
                assert!(far < 3.0 * 120.0 * ELSEWHERE, "{far} at {x} {y}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_shut_lash_keeps_as_much_of_its_mesh_as_its_arch_needs() -> Result<()> {
        let mut model = head()?;
        let name = "eyelash-shut-r";
        let full = sheet(Rect::new(-20.0, -2.0, 20.0, 2.0), 48);
        pictured(
            &mut model,
            name,
            full,
            &Rgba8::new(8, 80, [60, 40, 30, 255]),
        )?;
        add_param(&mut model, "smile", 1.0)?;
        let arch = |x: f64| 6.0 * (1.0 - (x / 20.0).powi(2));
        bend(&mut model, &deform("smile", name)?, &[0.5, 1.0], |i, p| {
            dvec2(0.0, i as f64 * arch(p.x))
        })?;
        meshes(&mut model)?;
        let (id, smile) = (node(name)?, param("smile")?);
        let shape = mesh(&model, &id)?;
        let posed = &geometry(&model, &[(&smile, 1.0)], [&id])?[&id];
        let locator = Locator::new(&shape.verts, &shape.tris, 1e-6);
        for x in -38..=38 {
            let at = dvec2(0.5 * f64::from(x), 0.0);
            let (t, w) = locator.find(at).unwrap();
            let corners = shape.tris[t].iter().zip(w);
            let to: DVec2 = corners.map(|(&i, w)| posed[i] * w).sum();
            let off = to.y - arch(to.x);
            assert!(off.abs() < 0.008, "{at}: {off}");
        }
        Ok(())
    }

    #[test]
    fn copies_that_move_as_one_keep_one_mesh() -> Result<()> {
        let mut model = nested()?;
        meshes(&mut model)?;
        let (lock, copy) = (mesh(&model, &node("lock")?)?, mesh(&model, &node("copy")?)?);
        assert_eq!(lock, copy);
        assert!(lock.verts.len() > 4);
        Ok(())
    }

    /// Adds a part with that mesh and picture.
    fn pictured(model: &mut Model, name: &str, mesh: ClmMesh, picture: &Rgba8) -> Result<NodeId> {
        let (id, root) = (node(name)?, model.roots()[0].clone());
        let part = ModelNodeKind::Part(ModelPart::new(mesh));
        model.add_node_with_id(id.clone(), &root, ModelNode::new(name, part))?;
        let texture = ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: pil::encode_png(picture)?.into(),
        };
        let albedo = TexId::new(format!("tex-{name}")).map_err(ModelError::from)?;
        model.add_texture_with_id(albedo, &id, texture)?;
        Ok(id)
    }

    /// Which points of a drawing `shown` paints lie under the thinned mesh
    /// that had only the cells `kept`, and under how many of its triangles.
    fn covered(
        shown: impl Fn(usize, usize) -> bool,
        kept: impl Fn(usize, usize) -> bool,
    ) -> Result<impl Fn(f64, f64) -> usize> {
        const CELLS: usize = 20;
        let mut model = head()?;
        let mut full = sheet(Rect::new(-40.0, -40.0, 40.0, 40.0), CELLS);
        let ClmIndices::U16(indices) = &full.indices else {
            unreachable!("a small sheet")
        };
        let cells = indices.chunks(6).enumerate();
        let cells = cells.filter(|(i, _)| kept(i / CELLS, i % CELLS));
        let indices = cells.flat_map(|(_, cell)| cell).copied().collect();
        full.indices = ClmIndices::U16(indices);
        let picture = Rgba8::from_fn(80, 80, |y, x| {
            [90, 60, 40, if shown(y, x) { 255 } else { 0 }]
        });
        let id = pictured(&mut model, "hand", full, &picture)?;
        meshes(&mut model)?;
        let thin = mesh(&model, &id)?;
        Ok(move |y: f64, x: f64| {
            let p = dvec2(x, y) / 80.0;
            let holds = |t: &&Triangle| {
                let [a, b, c] = t.map(|i| thin.uvs[i] - p);
                let sides = [a.perp_dot(b), b.perp_dot(c), c.perp_dot(a)];
                sides.iter().all(|&s| s > 1e-9) || sides.iter().all(|&s| s < -1e-9)
            };
            thin.tris.iter().filter(holds).count()
        })
    }

    #[test]
    fn what_lies_in_a_dent_is_painted_once() -> Result<()> {
        let within = |v: usize, ends: Range<usize>| ends.contains(&v);
        let cup = |y, x| within(y, 6..74) && within(x, 6..74) && !(y < 60 && within(x, 20..60));
        let shown = |y, x| cup(y, x) || within(y, 30..44) && within(x, 34..46);
        let covered = covered(shown, |_, _| true)?;
        for y in 0..80 {
            for x in 0..80 {
                let count = covered(y as f64 + 0.47, x as f64 + 0.53);
                assert!(count < 2, "{count} at {y} {x}");
                assert!(count == 1 || !shown(y, x), "bare at {y} {x}");
            }
        }
        Ok(())
    }

    #[test]
    fn paint_a_mesh_leaves_out_stays_out() -> Result<()> {
        // The mesh ends in teeth across the drawing.
        let covered = covered(|_, _| true, |row, column| column < 9 + row % 2)?;
        for y in 0..80 {
            assert_eq!(covered(f64::from(y) + 0.47, 43.0), 0, "{y}");
            assert_eq!(covered(f64::from(y) + 0.47, 35.0), 1, "{y}");
        }
        Ok(())
    }
}
