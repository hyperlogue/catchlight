//! What a posed puppet shows at each pixel of a frame: [`Coverage`].
//!
//! Drawn on the CPU over a whole frame, as [`crate::HitTester`] answers one
//! point, in the same draw order and with the same masks and blend states:
//! the alpha the picture reaches at each pixel, the part in front there, and
//! where that part's paint lay at rest. It draws no colour, and the parts of
//! an isolating composite are drawn straight into the frame, the composite's
//! opacity and masks applied to each.

use catchlight_core::components::Mask;
use catchlight_core::texture::EncodedTexture;
use catchlight_core::{MaskMode, Model, NodeIdx, NodeKind, PartData, Puppet, Vec2};

use crate::hit::{Plane, blended, cross, lowers, raises};
use crate::readout::{drawables, posed};

/// [`Coverage::owner`] where no part reaches half alpha on its own.
pub const NO_PART: u32 = u32::MAX;

/// The least alpha that counts as drawn.
const SOLID: f32 = 0.5;

/// A frame's pixels laid over the world, rows top-down as in an image:
/// pixel `(col, row)` is centred `(col + 0.5, row + 0.5)` pixels right of
/// and below `corner`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Raster {
    /// The world point at the frame's top-left corner.
    pub corner: Vec2,
    /// Pixels per world unit.
    pub scale: f32,
    pub width: usize,
    pub height: usize,
}

impl Raster {
    /// The pixels covering `min..max` in the world, at `scale` pixels per
    /// unit.
    #[must_use]
    pub fn over(min: Vec2, max: Vec2, scale: f32) -> Self {
        let size = (max - min).max(Vec2::ZERO) * scale;
        Self {
            corner: Vec2::new(min.x, max.y),
            scale,
            width: (size.x.ceil() as usize).max(1),
            height: (size.y.ceil() as usize).max(1),
        }
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.width * self.height
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The world point at the centre of pixel `(col, row)`.
    #[must_use]
    pub fn centre(&self, col: usize, row: usize) -> Vec2 {
        Vec2::new(
            self.corner.x + (col as f32 + 0.5) / self.scale,
            self.corner.y - (row as f32 + 0.5) / self.scale,
        )
    }

    /// The pixel `world` falls in; `None` outside the frame.
    #[must_use]
    pub fn pixel(&self, world: Vec2) -> Option<(usize, usize)> {
        let col = (world.x - self.corner.x) * self.scale;
        let row = (self.corner.y - world.y) * self.scale;
        let inside =
            col >= 0.0 && row >= 0.0 && (col as usize) < self.width && (row as usize) < self.height;
        inside.then_some((col as usize, row as usize))
    }

    /// The world box of pixels `cols` by `rows`, both inclusive.
    #[must_use]
    pub fn world_box(&self, cols: (usize, usize), rows: (usize, usize)) -> (Vec2, Vec2) {
        let min = Vec2::new(
            self.corner.x + cols.0 as f32 / self.scale,
            self.corner.y - (rows.1 + 1) as f32 / self.scale,
        );
        let max = Vec2::new(
            self.corner.x + (cols.1 + 1) as f32 / self.scale,
            self.corner.y - rows.0 as f32 / self.scale,
        );
        (min, max)
    }

    /// The pixel columns or rows, inclusive, whose centres lie in `lo..=hi`
    /// along an axis starting at `origin` and stepping `step` per pixel.
    fn span(lo: f32, hi: f32, count: usize) -> Option<(usize, usize)> {
        let first = (lo - 0.5).ceil().max(0.0);
        let last = (hi - 0.5).floor().min(count as f32 - 1.0);
        (first <= last && last >= 0.0).then_some((first as usize, last as usize))
    }
}

/// A model's texture alpha and where each part's vertices lie at rest: made
/// once for a model and read by every frame drawn of it.
#[derive(Debug)]
pub struct Paint {
    /// By texture index.
    planes: Vec<Option<Plane>>,
    /// By node slot: each vertex at rest, in the world; empty for no part.
    rest: Vec<Vec<Vec2>>,
    density: f32,
}

impl Paint {
    /// `detail` keeps one alpha value per `detail` by `detail` texels, as a
    /// mip level does, clamped to 1..=8. Rest is every param at its default
    /// with motion responses still.
    #[must_use]
    pub fn new(model: &Model, detail: u32) -> Self {
        let textures: Vec<_> = model
            .texture_ids()
            .iter()
            .map(|id| model.texture(id).map(EncodedTexture::from))
            .collect();
        let decode = |texture: &Option<EncodedTexture>| {
            let (width, height, alpha) = texture.as_ref()?.decode_alpha().ok()?;
            let plane = match alpha {
                None => Plane::opaque(width, height),
                Some(alpha) => Plane::reduced(width, height, &alpha, detail.clamp(1, 8)),
            };
            Some((plane, width.max(height)))
        };
        let threads = std::thread::available_parallelism()
            .map_or(1, std::num::NonZero::get)
            .clamp(1, 8);
        let chunk = textures.len().div_ceil(threads).max(1);
        let decoded: Vec<Option<(Plane, u32)>> = std::thread::scope(|scope| {
            let workers: Vec<_> = textures
                .chunks(chunk)
                .map(|some| scope.spawn(move || some.iter().map(decode).collect::<Vec<_>>()))
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap_or_default())
                .collect()
        });
        let sides: Vec<Option<u32>> = decoded.iter().map(|d| d.as_ref().map(|d| d.1)).collect();
        let planes = decoded.into_iter().map(|d| d.map(|d| d.0)).collect();
        let mut puppet = Puppet::new(model);
        puppet.set_motion_responses_enabled(false);
        puppet.tick(model, 0.0);
        let mut density = 0.0f32;
        let rest = (0..puppet.len())
            .map(|slot| {
                let idx = NodeIdx(slot as u32);
                let Some(NodeKind::Part(part)) = puppet.get(idx).map(|node| &node.kind) else {
                    return Vec::new();
                };
                let placed: Vec<Vec2> = posed(part, puppet.transforms().get(idx)).collect();
                let side = part
                    .albedo_texture
                    .and_then(|t| sides.get(t.0 as usize).copied().flatten());
                if let (Some(side), Some(&first)) = (side, placed.first()) {
                    let (lo, hi) = placed
                        .iter()
                        .fold((first, first), |(lo, hi), &p| (lo.min(p), hi.max(p)));
                    let across = (hi - lo).max_element();
                    if across > 0.0 {
                        density = density.max(side as f32 / across);
                    }
                }
                placed
            })
            .collect();
        Self {
            planes,
            rest,
            density,
        }
    }

    /// The most texels a part's texture spreads over a world unit, about:
    /// no frame shows finer detail than this.
    #[must_use]
    pub const fn density(&self) -> f32 {
        self.density
    }

    fn plane(&self, part: &PartData) -> Option<&Plane> {
        self.planes.get(part.albedo_texture?.0 as usize)?.as_ref()
    }
}

/// What a frame shows at each of its pixels.
#[derive(Debug, Clone)]
pub struct Coverage {
    pub raster: Raster,
    alpha: Vec<f32>,
    owner: Vec<u32>,
    rest: Vec<Vec2>,
}

impl Coverage {
    /// `puppet`, posed and ticked against `model`, over `raster`. `paint`
    /// must be of `model`.
    #[must_use]
    pub fn draw(model: &Model, puppet: &Puppet, paint: &Paint, raster: Raster) -> Self {
        let mut coverage = Self {
            raster,
            alpha: vec![0.0; raster.len()],
            owner: vec![NO_PART; raster.len()],
            rest: vec![Vec2::NAN; raster.len()],
        };
        let mut drawn = Vec::new();
        drawables(model, puppet, |scope, node, _| {
            drawn.push((scope.map(|s| s.0), puppet.accumulated_z(node), node));
        });
        drawn.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.0.cmp(&b.2.0))
        });
        let mut painter = Painter {
            puppet,
            paint,
            drawn: &drawn,
            masks: Vec::new(),
            reach: Vec::new(),
            world: Vec::new(),
            source: Vec::new(),
        };
        painter.scope(None, 1.0, &mut coverage);
        coverage
    }

    /// The alpha the picture reaches at each pixel, 0..=1.
    #[must_use]
    pub fn alpha(&self) -> &[f32] {
        &self.alpha
    }

    /// The node slot of the part in front at each pixel: the last drawn
    /// whose own alpha there reaches a half. [`NO_PART`] where none does.
    #[must_use]
    pub fn owner(&self) -> &[u32] {
        &self.owner
    }

    /// Where the owner's paint at each pixel lay at rest, in world units;
    /// NaN where there is no owner.
    #[must_use]
    pub fn rest(&self) -> &[Vec2] {
        &self.rest
    }

    /// Whether the picture reaches half alpha at pixel `index`.
    #[must_use]
    pub fn solid(&self, index: usize) -> bool {
        self.alpha[index] >= SOLID
    }
}

/// Where a drawn part's mesh lies in the world.
#[derive(Debug, Clone, PartialEq)]
pub struct PartPoints {
    /// The part's node slot.
    pub slot: u32,
    /// Up to the asked-for number of its vertices, spread evenly through
    /// its mesh, the same ones each frame.
    pub points: Vec<Vec2>,
    /// The box round all of them.
    pub min: Vec2,
    pub max: Vec2,
}

/// Each part `puppet`, posed and ticked against `model`, draws.
#[must_use]
pub fn part_points(model: &Model, puppet: &Puppet, most: usize) -> Vec<PartPoints> {
    let mut parts = Vec::new();
    drawables(model, puppet, |_, idx, part| {
        let Some(part) = part else {
            return;
        };
        let all: Vec<Vec2> = posed(part, puppet.transforms().get(idx)).collect();
        if all.is_empty() {
            return;
        }
        let step = all.len().div_ceil(most.max(1)).max(1);
        let (min, max) = all
            .iter()
            .fold((all[0], all[0]), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        parts.push(PartPoints {
            slot: idx.0,
            points: all.iter().step_by(step).copied().collect(),
            min,
            max,
        });
    });
    parts
}

/// A triangle's corners on the frame, in pixels, and what each carries.
struct Corners {
    at: [Vec2; 3],
    uv: [Vec2; 3],
    rest: Option<[Vec2; 3]>,
}

/// Draws a frame's drawables, keeping its buffers between parts.
struct Painter<'a> {
    puppet: &'a Puppet,
    paint: &'a Paint,
    /// Scope, z and node, sorted by scope and then back to front.
    drawn: &'a [(Option<u32>, f32, NodeIdx)],
    /// The mask lists of the composites being drawn into, outermost first.
    masks: Vec<&'a [Mask]>,
    /// By node slot, where each mask source met so far reaches its
    /// threshold this frame: worked out once, however many lists name it.
    reach: Vec<Option<Option<Reach>>>,
    world: Vec<Vec2>,
    source: Vec<Vec2>,
}

impl<'a> Painter<'a> {
    fn scope(&mut self, scope: Option<u32>, opacity: f32, coverage: &mut Coverage) {
        let from = self.drawn.partition_point(|d| d.0 < scope);
        let puppet = self.puppet;
        for &(_, _, node) in self.drawn[from..].iter().take_while(|d| d.0 == scope) {
            match puppet.get(node).map(|n| &n.kind) {
                Some(NodeKind::Part(part)) => self.part(node, part, opacity, coverage),
                Some(NodeKind::Composite(composite)) => {
                    self.masks.push(&composite.masks);
                    self.scope(Some(node.0), opacity * composite.opacity, coverage);
                    self.masks.pop();
                }
                _ => {}
            }
        }
    }

    fn part(&mut self, idx: NodeIdx, part: &'a PartData, opacity: f32, coverage: &mut Coverage) {
        let Some(plane) = self.paint.plane(part) else {
            return;
        };
        let opacity = (part.opacity * opacity).clamp(0.0, 1.0);
        if opacity <= 0.0 && part.blend_mode != catchlight_core::BlendMode::Darken {
            return;
        }
        let raster = coverage.raster;
        let to_pixel = |world: Vec2| {
            Vec2::new(
                (world.x - raster.corner.x) * raster.scale,
                (raster.corner.y - world.y) * raster.scale,
            )
        };
        self.world.clear();
        self.world
            .extend(posed(part, self.puppet.transforms().get(idx)).map(to_pixel));
        let Some(bounds) = pixel_bounds(&self.world, raster) else {
            return;
        };
        let pass = self.pass(part, bounds, raster);
        let rest = self
            .paint
            .rest
            .get(idx.0 as usize)
            .filter(|rest| rest.len() == part.mesh.vertices.len());
        let mode = part.blend_mode;
        let (cols, rows) = bounds;
        let width = cols.1 - cols.0 + 1;
        let mesh = &part.mesh;
        let uv = |i: usize| mesh.uvs.get(i).copied().unwrap_or(Vec2::ZERO);
        let mut indices = mesh.indices.iter_u32();
        while let (Some(a), Some(b), Some(c)) = (indices.next(), indices.next(), indices.next()) {
            let [a, b, c] = [a as usize, b as usize, c as usize];
            let (Some(&pa), Some(&pb), Some(&pc)) =
                (self.world.get(a), self.world.get(b), self.world.get(c))
            else {
                continue;
            };
            let corners = Corners {
                at: [pa, pb, pc],
                uv: [uv(a), uv(b), uv(c)],
                rest: rest.map(|rest| [rest[a], rest[b], rest[c]]),
            };
            cover(&corners, raster, |col, row, weights| {
                if let Some(pass) = &pass
                    && !pass[(row - rows.0) * width + (col - cols.0)]
                {
                    return;
                }
                let [ua, ub, uc] = corners.uv;
                let sum = weights[0] + weights[1] + weights[2];
                let at = (ua * weights[0] + ub * weights[1] + uc * weights[2]) / sum;
                let source = plane.sample(at) * opacity;
                if source <= 0.0 && mode != catchlight_core::BlendMode::Darken {
                    return;
                }
                let index = row * raster.width + col;
                let alpha = blended(mode, coverage.alpha[index], source);
                coverage.alpha[index] = alpha;
                if raises(mode) && source >= SOLID {
                    coverage.owner[index] = idx.0;
                    coverage.rest[index] = corners.rest.map_or(Vec2::NAN, |[ra, rb, rc]| {
                        (ra * weights[0] + rb * weights[1] + rc * weights[2]) / sum
                    });
                } else if lowers(mode) && alpha < SOLID {
                    coverage.owner[index] = NO_PART;
                    coverage.rest[index] = Vec2::NAN;
                }
            });
        }
    }

    /// Which pixels of `bounds` the part's masks, and those of the
    /// composites it is drawn into, let it draw at; `None` when nothing
    /// masks it.
    fn pass(
        &mut self,
        part: &'a PartData,
        bounds: ((usize, usize), (usize, usize)),
        raster: Raster,
    ) -> Option<Vec<bool>> {
        let lists: Vec<&'a [Mask]> = self
            .masks
            .iter()
            .copied()
            .chain(std::iter::once(part.masks.as_slice()))
            .filter(|list| !list.is_empty())
            .collect();
        if lists.is_empty() {
            return None;
        }
        let (cols, rows) = bounds;
        let width = cols.1 - cols.0 + 1;
        let size = width * (rows.1 - rows.0 + 1);
        let mut pass = vec![true; size];
        let mut list_pass = vec![false; size];
        for list in lists {
            // Sources replace: a mask writes pass, a dodge writes block,
            // and with dodges alone everything passes to begin with.
            let open = !list.iter().any(|mask| mask.mode == MaskMode::Mask);
            list_pass.fill(open);
            for mask in list {
                let value = mask.mode == MaskMode::Mask;
                let sources: Vec<NodeIdx> = match self.puppet.get(mask.source).map(|n| &n.kind) {
                    Some(NodeKind::Part(_)) => vec![mask.source],
                    Some(NodeKind::Composite(composite))
                        if composite.opacity > composite.mask_threshold =>
                    {
                        self.puppet.tree().descendants(mask.source).collect()
                    }
                    _ => Vec::new(),
                };
                for source in sources {
                    let Some(reach) = self.reach(source, raster) else {
                        continue;
                    };
                    let (c0, c1) = (cols.0.max(reach.cols.0), cols.1.min(reach.cols.1));
                    let (r0, r1) = (rows.0.max(reach.rows.0), rows.1.min(reach.rows.1));
                    if c0 > c1 || r0 > r1 {
                        continue;
                    }
                    let across = reach.cols.1 - reach.cols.0 + 1;
                    for row in r0..=r1 {
                        let from = (row - reach.rows.0) * across + (c0 - reach.cols.0);
                        let line = &reach.on[from..from + (c1 - c0 + 1)];
                        let at = (row - rows.0) * width + (c0 - cols.0);
                        for (here, on) in list_pass[at..at + line.len()].iter_mut().zip(line) {
                            if *on {
                                *here = value;
                            }
                        }
                    }
                }
            }
            for (pass, open) in pass.iter_mut().zip(&list_pass) {
                *pass &= *open;
            }
        }
        Some(pass)
    }

    /// Where mask source `idx` reaches its threshold this frame; `None`
    /// where it is no part or reaches nothing.
    fn reach(&mut self, idx: NodeIdx, raster: Raster) -> Option<&Reach> {
        let slot = idx.0 as usize;
        if self.reach.len() <= slot {
            self.reach.resize_with(slot + 1, || None);
        }
        if self.reach[slot].is_none() {
            let reached = match self.puppet.get(idx).map(|n| &n.kind) {
                Some(NodeKind::Part(part)) => self.mask_source(idx, part, raster),
                _ => None,
            };
            self.reach[slot] = Some(reached);
        }
        self.reach[slot].as_ref().and_then(Option::as_ref)
    }

    /// Where mask source `idx`, part `part`, reaches its mask threshold.
    fn mask_source(&mut self, idx: NodeIdx, part: &PartData, raster: Raster) -> Option<Reach> {
        let plane = self.paint.plane(part)?;
        self.source.clear();
        self.source
            .extend(posed(part, self.puppet.transforms().get(idx)).map(|world| {
                Vec2::new(
                    (world.x - raster.corner.x) * raster.scale,
                    (raster.corner.y - world.y) * raster.scale,
                )
            }));
        let (cols, rows) = pixel_bounds(&self.source, raster)?;
        let across = cols.1 - cols.0 + 1;
        let mut on = vec![false; across * (rows.1 - rows.0 + 1)];
        let mesh = &part.mesh;
        let uv = |i: usize| mesh.uvs.get(i).copied().unwrap_or(Vec2::ZERO);
        let threshold = part.mask_threshold;
        let mut indices = mesh.indices.iter_u32();
        while let (Some(a), Some(b), Some(c)) = (indices.next(), indices.next(), indices.next()) {
            let [a, b, c] = [a as usize, b as usize, c as usize];
            let (Some(&pa), Some(&pb), Some(&pc)) =
                (self.source.get(a), self.source.get(b), self.source.get(c))
            else {
                continue;
            };
            let corners = Corners {
                at: [pa, pb, pc],
                uv: [uv(a), uv(b), uv(c)],
                rest: None,
            };
            cover(&corners, raster, |col, row, weights| {
                let [ua, ub, uc] = corners.uv;
                let sum = weights[0] + weights[1] + weights[2];
                let at = (ua * weights[0] + ub * weights[1] + uc * weights[2]) / sum;
                if plane.sample(at) > threshold {
                    on[(row - rows.0) * across + (col - cols.0)] = true;
                }
            });
        }
        Some(Reach { cols, rows, on })
    }
}

/// Where one mask source reaches its threshold: its pixel columns and rows,
/// inclusive, and row by row whether it does at each.
struct Reach {
    cols: (usize, usize),
    rows: (usize, usize),
    on: Vec<bool>,
}

/// The pixel columns and rows, inclusive, that `points`, in pixels, can
/// reach within `raster`.
fn pixel_bounds(points: &[Vec2], raster: Raster) -> Option<((usize, usize), (usize, usize))> {
    let (mut min, mut max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    for p in points {
        min = min.min(*p);
        max = max.max(*p);
    }
    if !(min.is_finite() && max.is_finite()) {
        return None;
    }
    let cols = Raster::span(min.x, max.x, raster.width)?;
    let rows = Raster::span(min.y, max.y, raster.height)?;
    Some((cols, rows))
}

/// Calls `fragment` with each pixel whose centre the triangle covers and
/// the weights of its corners there, which sum to the triangle's doubled
/// area. Two triangles sharing an edge never both take, or both leave, a
/// pixel on it.
fn cover(corners: &Corners, raster: Raster, mut fragment: impl FnMut(usize, usize, [f32; 3])) {
    let [a, b, c] = corners.at;
    let area = cross(b - a, c - a);
    if area.abs() <= f32::EPSILON || !area.is_finite() {
        return;
    }
    let turn = area.signum();
    let (min, max) = (a.min(b).min(c), a.max(b).max(c));
    let Some((col0, col1)) = Raster::span(min.x, max.x, raster.width) else {
        return;
    };
    let Some((row0, row1)) = Raster::span(min.y, max.y, raster.height) else {
        return;
    };
    let edges = [
        Edge::new(b, c, turn),
        Edge::new(c, a, turn),
        Edge::new(a, b, turn),
    ];
    for row in row0..=row1 {
        let y = row as f32 + 0.5;
        let (mut lo, mut hi) = (col0 as f32, col1 as f32);
        for edge in &edges {
            edge.narrow(y, &mut lo, &mut hi);
        }
        if lo > hi {
            continue;
        }
        for col in lo as usize..=hi as usize {
            let at = Vec2::new(col as f32 + 0.5, y);
            let weights = [
                edges[0].weight(at),
                edges[1].weight(at),
                edges[2].weight(at),
            ];
            if edges[0].owns(weights[0]) && edges[1].owns(weights[1]) && edges[2].owns(weights[2]) {
                fragment(col, row, weights);
            }
        }
    }
}

/// One edge of a triangle set up once for all its pixels. Its weights are
/// [`crate::hit::edge`]'s, bit for bit, times the triangle's turn.
struct Edge {
    /// The lesser end and the way to the other, as `edge` orders them.
    from: Vec2,
    along: Vec2,
    /// The turn, and -1 more where the ends swapped.
    sign: f32,
    /// Whether a pixel exactly on the edge is this triangle's.
    tie: bool,
}

impl Edge {
    fn new(from: Vec2, to: Vec2, turn: f32) -> Self {
        let wound = (to - from) * turn;
        let tie = wound.y > 0.0 || (wound.y == 0.0 && wound.x < 0.0);
        if (from.x, from.y) <= (to.x, to.y) {
            Self {
                from,
                along: to - from,
                sign: turn,
                tie,
            }
        } else {
            Self {
                from: to,
                along: from - to,
                sign: -turn,
                tie,
            }
        }
    }

    fn weight(&self, at: Vec2) -> f32 {
        cross(self.along, at - self.from) * self.sign
    }

    fn owns(&self, weight: f32) -> bool {
        weight > 0.0 || (weight == 0.0 && self.tie)
    }

    /// Narrows the columns `lo..=hi` of the row at pixel height `y` to
    /// those the edge can own, a margin wider than rounding reaches. An edge
    /// rising less than a pixel is left to the per-pixel test.
    fn narrow(&self, y: f32, lo: &mut f32, hi: &mut f32) {
        if self.along.y.abs() < 1.0 {
            return;
        }
        // Where the weight crosses zero, as a column index.
        let x = self.from.x + self.along.x * (y - self.from.y) / self.along.y - 0.5;
        if -self.sign * self.along.y > 0.0 {
            *lo = lo.max((x - MARGIN).floor());
        } else {
            *hi = hi.min((x + MARGIN).ceil());
        }
    }
}

/// Pixels past where an edge's weight is worked out to cross zero that a
/// row is still tested over.
const MARGIN: f32 = 2.0;

#[cfg(test)]
mod tests {
    use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
    use catchlight_core::{ModelNode, ModelNodeKind, ModelPart, ModelTexture, NodeId, SeededHex};

    use super::*;

    fn png(image: image::RgbaImage) -> ModelTexture {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::from(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode a png");
        ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: bytes.into_inner().into(),
        }
    }

    /// A model of opaque quads, each `(name, [x0, y0, x1, y1], z)`.
    fn quads(quads: &[(&str, [f32; 4], f32)]) -> (Model, Vec<NodeId>) {
        let mut model = Model::new();
        let mut hex = SeededHex::new(7);
        let root = model.root().expect("a fresh model has one root").clone();
        let mut ids = Vec::new();
        for &(name, [x0, y0, x1, y1], z) in quads {
            let mut node = ModelNode::new(
                name,
                ModelNodeKind::Part(ModelPart::new(ClmMesh {
                    verts: vec![x0, y0, x1, y0, x1, y1, x0, y1],
                    uvs: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                    indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
                    origin: [0.0, 0.0],
                })),
            );
            node.properties.z_order = z;
            let id = model.add_node(&root, node, &mut hex).expect("add part");
            let texture = png(image::RgbaImage::from_pixel(
                64,
                64,
                image::Rgba([0, 0, 0, 255]),
            ));
            model
                .add_texture(&id, texture, &mut hex)
                .expect("add texture");
            ids.push(id);
        }
        (model, ids)
    }

    fn drawn(model: &Model, raster: Raster) -> Coverage {
        let paint = Paint::new(model, 1);
        let mut puppet = Puppet::new(model);
        puppet.tick(model, 0.0);
        Coverage::draw(model, &puppet, &paint, raster)
    }

    #[test]
    fn the_part_in_front_owns_each_pixel_and_keeps_where_it_lay() {
        let (model, ids) = quads(&[
            ("back", [0.0, 0.0, 10.0, 10.0], 0.0),
            ("front", [5.0, 0.0, 10.0, 10.0], 1.0),
        ]);
        let raster = Raster::over(Vec2::ZERO, Vec2::new(12.0, 10.0), 1.0);
        let coverage = drawn(&model, raster);
        let puppet = Puppet::new(&model);
        let slot = |id: &NodeId| puppet.node_idx(id).unwrap().0;
        // Row 0 is the top, y 9.5.
        let at = |col: usize| coverage.owner()[col];
        assert_eq!(at(2), slot(&ids[0]));
        assert_eq!(at(7), slot(&ids[1]));
        assert_eq!(at(11), NO_PART);
        assert!(coverage.solid(4) && !coverage.solid(10));
        assert_eq!(coverage.rest()[7], Vec2::new(7.5, 9.5));
        assert!(coverage.rest()[11].is_nan());
    }

    #[test]
    fn quads_that_share_an_edge_leave_no_pixel_between_them() {
        let (model, _) = quads(&[
            ("left", [0.0, 0.0, 3.3, 8.0], 0.0),
            ("right", [3.3, 0.0, 8.0, 8.0], 0.0),
        ]);
        // Inside the quads: a texture fades out over its last texel.
        let raster = Raster::over(Vec2::splat(0.5), Vec2::splat(7.5), 3.0);
        let coverage = drawn(&model, raster);
        assert!((0..raster.len()).all(|i| coverage.solid(i)));
    }
}
