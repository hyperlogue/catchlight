//! Whether a posed puppet draws anything at a point: [`HitTester`].
//!
//! Answered on the CPU from the puppet's own meshes and the alpha of its
//! textures, so an answer is of the pose as it stands and waits on no frame.
//! It follows the renderer's draw order, masks and blend states, and so stays
//! in step with `catchlight-wgpu`'s collector, blend table and mask shaders.
//! Texture alpha is read without mipmaps, which leaves soft edges a pixel or
//! two tighter than they are drawn.

use std::sync::Arc;

use catchlight_core::components::Mask;
use catchlight_core::geometry::EvaluatedGeometry;
use catchlight_core::load_budget::LoadBudget;
use catchlight_core::texture::EncodedTexture;
use catchlight_core::{
    BlendMode, CompositeData, MaskMode, Mat4, MeshIndices, Model, ModelTexture, NodeId, NodeIdx,
    NodeKind, PartData, Puppet, TexId, Vec2, Vec3,
};
use catchlight_extension_humanoid::Body;
use serde::Serialize;

/// A radius query samples at most this many points along each axis; a wider
/// one spaces them further apart.
const MAX_SAMPLES_PER_AXIS: usize = 65;

/// Where to look, in world units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitArea {
    pub center: Vec2,
    /// Per axis, for a canvas whose pixels are not square in the world. Zero
    /// asks about `center` alone.
    pub radius: Vec2,
    /// The gap between sample points, per axis. Anything narrower can fall
    /// between them.
    pub spacing: Vec2,
}

#[cfg(test)]
impl HitArea {
    const fn point(center: Vec2) -> Self {
        Self {
            center,
            radius: Vec2::ZERO,
            spacing: Vec2::ONE,
        }
    }
}

/// What a touch at a point finds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Touch {
    /// The parts that draw there, front to back; never empty.
    pub parts: Vec<TouchedPart>,
    /// Where the point lies by height against the chest and the waist, as
    /// [`catchlight_extension_humanoid::Band`] names it; `None` unless the
    /// model marks both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band: Option<&'static str>,
}

/// A part that draws at a touched point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TouchedPart {
    pub id: NodeId,
    pub name: String,
    /// The keys of the zones it is in, in key order.
    pub zones: Vec<String>,
}

/// The alpha of a model's textures, held to answer [`Self::hit`].
///
/// Holds nothing until [`Self::prepare`] has been called for each texture; a
/// part whose texture is not held is not hit.
#[derive(Debug)]
pub struct HitTester {
    /// The least alpha, 0..=255, that counts.
    threshold: u8,
    /// Texels of the texture, per axis, behind each one held.
    detail: u32,
    /// Indexed as the model's textures are.
    planes: Vec<Option<Held>>,
    budget: LoadBudget,
    /// By node slot: where each part's vertices lie before its matrix.
    kept: Vec<Kept>,
    /// The model's identity and generation `kept` is of.
    of: (u64, u64),
    posed: Posed,
    /// The last two lattices asked for, the latest first: a pointer asks
    /// about its point and about a radius around it in turn.
    asked: [Asked; 2],
    /// The one sample of the last touch.
    touched: Grid,
    scratch: Scratch,
}

impl HitTester {
    /// `threshold` is the least alpha, 0..=255, a point needs to count.
    /// `detail` trades accuracy for memory: alpha is kept at one texel per
    /// `detail` by `detail` of the texture, clamped to 1..=8.
    #[must_use]
    pub fn new(threshold: u8, detail: u32) -> Self {
        Self {
            threshold: threshold.max(1),
            detail: detail.clamp(1, 8),
            planes: Vec::new(),
            budget: LoadBudget::default(),
            kept: Vec::new(),
            of: (0, 0),
            posed: Posed::default(),
            asked: [Asked::default(), Asked::default()],
            touched: Grid::default(),
            scratch: Scratch::default(),
        }
    }

    /// Decodes the alpha of `model`'s texture `index`, unless it is held
    /// already. A texture that cannot be decoded is left out, as it is from
    /// the picture.
    pub fn prepare(&mut self, model: &Model, index: usize) {
        let ids = model.texture_ids();
        self.planes.resize_with(ids.len(), || None);
        let Some(id) = ids.get(index) else {
            return;
        };
        let Some(texture) = model.texture(id) else {
            self.planes[index] = None;
            return;
        };
        if self.planes[index]
            .as_ref()
            .is_some_and(|held| held.is(id, texture))
        {
            return;
        }
        self.planes[index] = self
            .decode(&EncodedTexture::from(texture))
            .map(|plane| Held {
                id: id.clone(),
                bytes: Arc::clone(&texture.data),
                plane,
            });
    }

    #[cfg(test)]
    fn prepare_all(&mut self, model: &Model) {
        for index in 0..model.texture_ids().len() {
            self.prepare(model, index);
        }
    }

    fn decode(&mut self, texture: &EncodedTexture) -> Option<Plane> {
        let (width, height) = texture.dimensions().ok()?;
        self.budget.check_texture_dimensions(width, height).ok()?;
        let (width, height, alpha) = texture.decode_alpha().ok()?;
        Some(match alpha {
            None => Plane::opaque(width, height),
            Some(alpha) => Plane::reduced(width, height, &alpha, self.detail),
        })
    }

    /// Bytes of alpha held.
    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.planes
            .iter()
            .flatten()
            .map(|held| held.plane.alpha.len())
            .sum()
    }

    /// Whether the puppet, as posed, draws alpha at or above the threshold
    /// anywhere `area` samples.
    pub fn hit(&mut self, model: &Model, puppet: &Puppet, area: HitArea) -> bool {
        self.renew(model, puppet);
        if self.asked[0].grid.shape != Some((area.radius, area.spacing)) {
            self.asked.swap(0, 1);
        }
        let Asked { grid, decider } = &mut self.asked[0];
        if grid.place(area) {
            *decider = None;
        }
        let mut query = Query {
            planes: &self.planes,
            posed: &self.posed,
            kept: &mut self.kept,
            scratch: &mut self.scratch,
            decider,
            model,
            puppet,
            grid,
            least: (f32::from(self.threshold) - 0.5) / 255.0,
        };
        query.run()
    }

    /// What draws at `point`, and where on the body that is by the model's
    /// zones and landmarks. `None` where no part draws.
    ///
    /// Asked on a press rather than a move: it draws every part at the point
    /// and stops early for none, ten times the work of a [`Self::hit`] that
    /// a pointer resting on the model gets.
    pub fn touch(&mut self, model: &Model, puppet: &Puppet, point: Vec2) -> Option<Touch> {
        let nodes = self.parts_at(model, puppet, point);
        let ids: Vec<NodeId> = nodes
            .iter()
            .filter_map(|idx| puppet.node_id(*idx).cloned())
            .collect();
        if ids.is_empty() {
            return None;
        }
        let zones = Body::zones_of(model, &ids);
        let parts = ids
            .into_iter()
            .zip(zones)
            .map(|(id, zones)| TouchedPart {
                name: model
                    .node(&id)
                    .map_or_default(|node| node.properties.name.to_string()),
                id,
                zones,
            })
            .collect();
        let band = EvaluatedGeometry::new(model, puppet)
            .ok()
            .and_then(|geometry| Body::band(model, &geometry, point).ok().flatten())
            .map(catchlight_extension_humanoid::Band::name);
        Some(Touch { parts, band })
    }

    /// The parts that draw at `point`, front to back, whether or not another
    /// covers them: each one's own alpha, through its opacity and that of
    /// the composites it is in, reaches the threshold there, and its masks
    /// pass it. A part that only takes away, a slice or a subtraction, is
    /// never one, and neither is anything under it that it takes below the
    /// threshold.
    pub fn parts_at(&mut self, model: &Model, puppet: &Puppet, point: Vec2) -> Vec<NodeIdx> {
        self.parts_in(model, puppet, point, |_| true)
    }

    pub(crate) fn parts_in(
        &mut self,
        model: &Model,
        puppet: &Puppet,
        point: Vec2,
        keep: impl Fn(NodeIdx) -> bool,
    ) -> Vec<NodeIdx> {
        self.renew(model, puppet);
        self.touched.place(HitArea {
            center: point,
            radius: Vec2::ZERO,
            spacing: Vec2::ONE,
        });
        let mut query = Query {
            planes: &self.planes,
            posed: &self.posed,
            kept: &mut self.kept,
            scratch: &mut self.scratch,
            decider: &mut None,
            model,
            puppet,
            grid: &self.touched,
            least: (f32::from(self.threshold) - 0.5) / 255.0,
        };
        let mut parts = Vec::new();
        query.list(None, &mut [0.0], &mut parts, &keep);
        parts.reverse();
        parts
    }

    /// Brings what is kept between queries up to `model` and `puppet`.
    fn renew(&mut self, model: &Model, puppet: &Puppet) {
        let of = (model.identity(), model.generation());
        if self.of != of {
            self.of = of;
            self.kept.clear();
        }
        self.kept.resize(puppet.len(), Kept::default());
        self.place(model, puppet);
    }
}

/// A texture's alpha, and the bytes it was read from: a texture whose bytes
/// change under the same id is read again.
#[derive(Debug)]
struct Held {
    id: TexId,
    bytes: Arc<[u8]>,
    plane: Plane,
}

impl Held {
    fn is(&self, id: &TexId, texture: &ModelTexture) -> bool {
        self.id == *id && Arc::ptr_eq(&self.bytes, &texture.data)
    }
}

fn plane_of<'a>(planes: &'a [Option<Held>], model: &Model, part: &PartData) -> Option<&'a Plane> {
    let index = part.albedo_texture?.0 as usize;
    let held = planes.get(index)?.as_ref()?;
    let id = model.texture_ids().get(index)?;
    held.is(id, model.texture(id)?).then_some(&held.plane)
}

/// How far along a mesh's list of triangles to look about the one that
/// answered last, before drawing the whole part: a mesh mostly lists
/// neighbours close together.
const NEAR: usize = 8;

/// Bits kept of each alpha value. Most of a texture is clear or solid, and
/// the edges between are interpolated, so a few levels lose little.
const BITS: usize = 4;
const LEVELS: u32 = (1 << BITS) - 1;
/// Each packed level's alpha.
const LEVEL: [f32; 1 << BITS] = {
    let mut level = [0.0; 1 << BITS];
    let mut at = 0;
    while at < level.len() {
        level[at] = at as f32 / LEVELS as f32;
        at += 1;
    }
    level
};

/// One texture's alpha, packed `BITS` to a texel. An image with no alpha
/// channel holds no bytes.
#[derive(Debug)]
pub struct Plane {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

impl Plane {
    pub const fn opaque(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            alpha: Vec::new(),
        }
    }

    /// The mean over each `detail` by `detail` block, as a mip level is.
    pub fn reduced(width: u32, height: u32, alpha: &[u8], detail: u32) -> Self {
        let (w, h, d) = (width as usize, height as usize, detail.max(1) as usize);
        let (cols, rows) = (w.div_ceil(d), h.div_ceil(d));
        let mut packed = vec![0u8; (cols * rows * BITS).div_ceil(8)];
        for row in 0..rows {
            for col in 0..cols {
                let (x1, y1) = (((col + 1) * d).min(w), ((row + 1) * d).min(h));
                let mut sum = 0u32;
                for y in row * d..y1 {
                    let line = &alpha[y * w..y * w + w];
                    sum += line[col * d..x1].iter().map(|a| u32::from(*a)).sum::<u32>();
                }
                let most = ((x1 - col * d) * (y1 - row * d)) as u32 * 255;
                let level = (sum * LEVELS + most / 2) / most;
                let bit = (row * cols + col) * BITS;
                packed[bit / 8] |= (level as u8) << (bit % 8);
            }
        }
        Self {
            width: cols as u32,
            height: rows as u32,
            alpha: packed,
        }
    }

    /// Alpha, 0..=1, of one texel; clear past the edge.
    fn texel(&self, x: i64, y: i64) -> f32 {
        if x < 0 || y < 0 || x >= i64::from(self.width) || y >= i64::from(self.height) {
            return 0.0;
        }
        self.packed(y as usize * self.width as usize + x as usize)
    }

    /// Alpha of the texel at `index`, row by row, which lies in the plane.
    fn packed(&self, index: usize) -> f32 {
        let bit = index * BITS;
        let byte = self.alpha.get(bit / 8).copied().unwrap_or(0);
        LEVEL[usize::from((byte >> (bit % 8)) & LEVELS as u8)]
    }

    /// Two adjacent four-bit levels, low nibble first. The pair can
    /// straddle two bytes or lie entirely in the last byte.
    fn pair(&self, index: usize) -> u8 {
        let bit = index * BITS;
        let byte = bit / 8;
        let next = self.alpha.get(byte + 1).copied().unwrap_or(0);
        (u16::from_le_bytes([self.alpha[byte], next]) >> (bit % 8)) as u8
    }

    /// Alpha, 0..=1, at `uv`: bilinear, and transparent past the edge, as the
    /// part shader samples.
    pub fn sample(&self, uv: Vec2) -> f32 {
        if !(0.0..=1.0).contains(&uv.x) || !(0.0..=1.0).contains(&uv.y) {
            return 0.0;
        }
        let (width, height) = (self.width as f32, self.height as f32);
        let (x, y) = (uv.x * width - 0.5, uv.y * height - 0.5);
        if self.alpha.is_empty() {
            let inside = |at: f32, size: f32| (at + 1.0).min(size - at).clamp(0.0, 1.0);
            return inside(x, width) * inside(y, height);
        }
        // Coordinates start at -0.5, so only the leading half texel
        // needs a correction from truncation to floor.
        let x0 = x as i64 - i64::from(x < 0.0);
        let y0 = y as i64 - i64::from(y < 0.0);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let inside =
            x0 >= 0 && y0 >= 0 && x0 + 1 < i64::from(self.width) && y0 + 1 < i64::from(self.height);
        let [t00, t10, t01, t11] = if inside {
            let at = y0 as usize * self.width as usize + x0 as usize;
            match (self.pair(at), self.pair(at + self.width as usize)) {
                (0, 0) => return 0.0,
                (u8::MAX, u8::MAX) => return 1.0,
                (top, bottom) => [
                    LEVEL[usize::from(top & LEVELS as u8)],
                    LEVEL[usize::from(top >> BITS)],
                    LEVEL[usize::from(bottom & LEVELS as u8)],
                    LEVEL[usize::from(bottom >> BITS)],
                ],
            }
        } else {
            [
                self.texel(x0, y0),
                self.texel(x0 + 1, y0),
                self.texel(x0, y0 + 1),
                self.texel(x0 + 1, y0 + 1),
            ]
        };
        let top = t00 * (1.0 - fx) + t10 * fx;
        let bottom = t01 * (1.0 - fx) + t11 * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// A lattice and what answered the last query over it.
#[derive(Debug, Default)]
struct Asked {
    grid: Grid,
    /// The part that decided and which of its triangles did, asked first in
    /// the next query: a pointer mostly stays over what it was over.
    decider: Option<(NodeIdx, usize)>,
}

/// The sample points: a lattice about the centre, kept to the ellipse.
#[derive(Debug, Default)]
struct Grid {
    /// The radius and spacing `inside` was laid out for.
    shape: Option<(Vec2, Vec2)>,
    /// The point of column 0, row 0.
    origin: Vec2,
    step: Vec2,
    cols: usize,
    rows: usize,
    /// Row-major; false for a lattice point outside the ellipse.
    inside: Vec<bool>,
    min: Vec2,
    max: Vec2,
}

impl Grid {
    /// Moves the lattice to `area`, laying it out again only for another
    /// radius or spacing: a pointer asks with the same ones every time.
    /// Returns whether it was laid out again.
    fn place(&mut self, area: HitArea) -> bool {
        let axis = |radius: f32, spacing: f32| -> (usize, f32) {
            if !radius.is_finite() || radius <= 0.0 {
                return (0, 1.0);
            }
            let limit = (MAX_SAMPLES_PER_AXIS / 2) as f32;
            let spacing = if spacing > 0.0 && spacing.is_finite() {
                spacing.max(radius / limit)
            } else {
                radius / limit
            };
            ((radius / spacing).floor() as usize, spacing)
        };
        let (nx, sx) = axis(area.radius.x, area.spacing.x);
        let (ny, sy) = axis(area.radius.y, area.spacing.y);
        let anew = self.shape != Some((area.radius, area.spacing));
        if anew {
            self.shape = Some((area.radius, area.spacing));
            (self.cols, self.rows) = (2 * nx + 1, 2 * ny + 1);
            self.step = Vec2::new(sx, sy);
            self.inside.clear();
            for row in 0..self.rows {
                for col in 0..self.cols {
                    let x = (col as f32 - nx as f32) * sx / area.radius.x.max(f32::MIN_POSITIVE);
                    let y = (row as f32 - ny as f32) * sy / area.radius.y.max(f32::MIN_POSITIVE);
                    self.inside
                        .push((col == nx && row == ny) || x * x + y * y <= 1.0);
                }
            }
        }
        let reach = Vec2::new(nx as f32, ny as f32) * self.step;
        self.origin = area.center - reach;
        self.min = area.center - reach;
        self.max = area.center + reach;
        anew
    }

    const fn cells(&self) -> usize {
        self.cols * self.rows
    }

    /// Whether the box `min..max`, placed by `place`, holds no sample. The
    /// box of the placed box's corners is tested: looser than the vertices'
    /// own under a rotation, and never tighter.
    fn misses_all(&self, (min, max): (Vec2, Vec2), place: &Placement) -> bool {
        if min.x > max.x || min.y > max.y {
            return true;
        }
        let corners = [
            place.world(min),
            place.world(max),
            place.world(Vec2::new(min.x, max.y)),
            place.world(Vec2::new(max.x, min.y)),
        ];
        corners.iter().all(|at| at.x < self.min.x)
            || corners.iter().all(|at| at.x > self.max.x)
            || corners.iter().all(|at| at.y < self.min.y)
            || corners.iter().all(|at| at.y > self.max.y)
    }

    /// Calls `fragment` with each sample the triangle of `corners` covers
    /// and the alpha of `plane` there, until it answers true. Returns whether
    /// it did.
    fn cover(
        &self,
        plane: &Plane,
        [a, b, c]: [Vec2; 3],
        [ua, ub, uc]: [Vec2; 3],
        fragment: &mut impl FnMut(usize, f32) -> bool,
    ) -> bool {
        let (min, max) = (a.min(b).min(c), a.max(b).max(c));
        let area = cross(b - a, c - a);
        if area.abs() <= f32::EPSILON {
            return false;
        }
        let turn = area.signum();
        let Some((col0, col1)) = Self::span(min.x, max.x, self.origin.x, self.step.x, self.cols)
        else {
            return false;
        };
        let Some((row0, row1)) = Self::span(min.y, max.y, self.origin.y, self.step.y, self.rows)
        else {
            return false;
        };
        for row in row0..=row1 {
            for col in col0..=col1 {
                let cell = row * self.cols + col;
                if !self.inside[cell] {
                    continue;
                }
                let at = self.origin + self.step * Vec2::new(col as f32, row as f32);
                let wa = edge(b, c, at) * turn;
                let wb = edge(c, a, at) * turn;
                let wc = edge(a, b, at) * turn;
                if !(owns(wa, (c - b) * turn)
                    && owns(wb, (a - c) * turn)
                    && owns(wc, (b - a) * turn))
                {
                    continue;
                }
                let uv = (ua * wa + ub * wb + uc * wc) / (wa + wb + wc);
                if fragment(cell, plane.sample(uv)) {
                    return true;
                }
            }
        }
        false
    }

    /// The inclusive run of lattice indices along one axis within `lo..=hi`.
    fn span(lo: f32, hi: f32, origin: f32, step: f32, count: usize) -> Option<(usize, usize)> {
        let first = ((lo - origin) / step).ceil().max(0.0);
        let last = ((hi - origin) / step).floor().min(count as f32 - 1.0);
        (first <= last).then_some((first as usize, last as usize))
    }
}

/// A part or an isolating composite, drawn in its scope back to front.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drawable {
    /// The slot of the isolating composite it is drawn into; `None` for the
    /// picture.
    scope: Option<u32>,
    z: f32,
    node: NodeIdx,
}

/// The boxes of a part's vertices in its own space, before its matrix.
#[derive(Debug, Clone, Copy, Default)]
struct Kept {
    /// The mesh's address; zero for none. Good only within one generation of
    /// the model, past which the address may be another mesh's.
    mesh: usize,
    /// Of `v - origin`.
    rest: (Vec2, Vec2),
    /// The generation of the deform `posed` is of, which every recombination
    /// renews; zero for none.
    deform: u64,
    /// Of `v - origin + deform`.
    posed: (Vec2, Vec2),
}

impl Kept {
    /// Whether no vertex of `part`, as `place` has it, can be at a sample.
    fn misses(&mut self, part: &PartData, place: &Placement, grid: &Grid) -> bool {
        let mesh = Arc::as_ptr(&part.mesh) as usize;
        if self.mesh != mesh {
            *self = Self {
                mesh,
                rest: place.span(&[]),
                ..Self::default()
            };
        }
        let Some(deform) = place.deform else {
            return grid.misses_all(self.rest, place);
        };
        let generation = part.deform_stack.generation();
        if self.deform != generation || generation == 0 {
            // Every frame renews most deforms, and a pointer is near few
            // parts: the box the stack keeps of its offsets rules out the
            // rest without reading a vertex.
            let (least, most) = part.deform_stack.span();
            if deform.len() == part.mesh.vertices.len()
                && grid.misses_all((self.rest.0 + least, self.rest.1 + most), place)
            {
                return true;
            }
            self.posed = place.span(deform);
            self.deform = generation;
        }
        grid.misses_all(self.posed, place)
    }
}

/// Buffers a query fills and leaves for the next.
#[derive(Debug, Default)]
struct Scratch {
    vertices: Vec<Vec2>,
    /// Per vertex: which sides of the samples' box it is beyond.
    beyond: Vec<u8>,
    picture: Vec<f32>,
}

/// What draws, rebuilt for each query: the buffers are kept.
#[derive(Debug, Default)]
struct Posed {
    /// As the renderer's collector lists them: sorted by scope, then back to
    /// front.
    drawables: Vec<Drawable>,
    /// The same, as the tree lists them: while a query finds these as the
    /// last did, and `order` as it was, the order it sorted them into still
    /// stands.
    listed: Vec<Drawable>,
    /// Each one's scope and node.
    found: Vec<(Option<u32>, NodeIdx)>,
    /// By node slot: its own z order's bits and its parent, which are all an
    /// accumulated z is made of.
    order: Vec<Option<(u32, Option<NodeIdx>)>>,
    enabled: Vec<bool>,
    scope: Vec<Option<NodeIdx>>,
    isolates: Vec<bool>,
}

impl HitTester {
    fn place(&mut self, model: &Model, puppet: &Puppet) {
        let tree = puppet.tree();
        let count = puppet.len();
        let Posed {
            drawables,
            listed,
            found,
            order,
            enabled,
            scope,
            isolates,
        } = &mut self.posed;
        let mut moved = order.len() != count;
        order.resize(count, None);
        found.clear();
        enabled.resize(count, true);
        scope.resize(count, None);
        isolates.resize(count, false);
        for &idx in puppet.visible_nodes() {
            let slot = idx.0 as usize;
            let Some(node) = puppet.get(idx) else {
                moved |= order[slot].take().is_some();
                continue;
            };
            let parent = tree.get_parent(idx);
            let now = Some((node.z_order.to_bits(), parent));
            if order[slot] != now {
                order[slot] = now;
                moved = true;
            }
            enabled[slot] = node.enabled && parent.is_none_or(|p| enabled[p.0 as usize]);
            let within = parent.and_then(|p| {
                let composite = matches!(puppet.get(p)?.kind, NodeKind::Composite(_));
                if composite && isolates[p.0 as usize] {
                    Some(p)
                } else {
                    scope[p.0 as usize]
                }
            });
            scope[slot] = within;
            if !enabled[slot] {
                continue;
            }
            match &node.kind {
                NodeKind::Composite(composite) => {
                    isolates[slot] = within.is_none() || !passes_through(puppet, idx, composite);
                    if !isolates[slot] {
                        continue;
                    }
                    if composite.blend_mode.hides_at(composite.opacity) {
                        enabled[slot] = false;
                        continue;
                    }
                }
                NodeKind::Part(part) => {
                    if part.blend_mode.hides_at(part.opacity)
                        || plane_of(&self.planes, model, part).is_none()
                    {
                        continue;
                    }
                }
                _ => continue,
            }
            found.push((within.map(|scope| scope.0), idx));
        }
        let stands = !moved
            && found.len() == listed.len()
            && found
                .iter()
                .zip(listed.iter())
                .all(|(found, listed)| *found == (listed.scope, listed.node));
        if !stands {
            listed.clear();
            listed.extend(found.iter().map(|&(scope, node)| Drawable {
                scope,
                z: puppet.accumulated_z(node),
                node,
            }));
            drawables.clone_from(listed);
            drawables.sort_by(|a, b| a.scope.cmp(&b.scope).then(a.z.total_cmp(&b.z)));
        }
    }
}

/// Whether drawing `composite`'s parts straight into its scope gives the
/// picture its own slot would.
pub fn passes_through(puppet: &Puppet, idx: NodeIdx, composite: &CompositeData) -> bool {
    composite.blend_mode == BlendMode::Normal
        && composite.masks.is_empty()
        && composite.opacity == 1.0
        && composite.tint == Vec3::ONE
        && composite.screen_tint == Vec3::ZERO
        && puppet
            .tree()
            .descendants(idx)
            .all(|id| match puppet.get(id).map(|node| &node.kind) {
                Some(NodeKind::Composite(_)) => false,
                Some(NodeKind::Part(part)) => part.blend_mode == BlendMode::Normal,
                _ => true,
            })
}

struct Query<'a> {
    planes: &'a [Option<Held>],
    posed: &'a Posed,
    kept: &'a mut [Kept],
    scratch: &'a mut Scratch,
    decider: &'a mut Option<(NodeIdx, usize)>,
    model: &'a Model,
    puppet: &'a Puppet,
    grid: &'a Grid,
    /// The least coverage, 0..=1, that rounds to the threshold.
    least: f32,
}

impl Query<'_> {
    fn run(&mut self) -> bool {
        let mut picture = std::mem::take(&mut self.scratch.picture);
        picture.clear();
        picture.resize(self.grid.cells(), 0.0);
        let hit = self.draw(None, &mut picture) || self.reached(&picture);
        self.scratch.picture = picture;
        if !hit {
            // Off the puppet, asking it again would cost every query.
            *self.decider = None;
        }
        hit
    }

    fn reached(&self, coverage: &[f32]) -> bool {
        coverage
            .iter()
            .zip(&self.grid.inside)
            .any(|(alpha, inside)| *inside && *alpha >= self.least)
    }

    /// Draws `scope`'s drawables into `target`. True once the picture has
    /// reached the threshold and nothing still to draw can take it away.
    fn draw(&mut self, scope: Option<u32>, target: &mut [f32]) -> bool {
        let drawables = &self.posed.drawables;
        let start = drawables.partition_point(|d| d.scope < scope);
        let end = drawables.partition_point(|d| d.scope <= scope);
        // A drawable that can lower what is under it makes an early answer
        // wrong until it has been drawn.
        let settled = (start..end)
            .rev()
            .find(|&at| self.blend_of(drawables[at].node).is_some_and(lowers))
            .map_or(start, |at| at + 1);
        let least = self.least;
        // Any part that could give the answer in its turn below gives the
        // same one out of turn.
        if let Some((again, triangle)) = self.decider.filter(|_| scope.is_none()) {
            let listed = (settled.max(start + 1) - 1..end).any(|at| drawables[at].node == again);
            if listed
                && let Some(NodeKind::Part(part)) = self.puppet.get(again).map(|n| &n.kind)
                && part.masks.is_empty()
                && raises(part.blend_mode)
            {
                let reaches = |_, alpha: f32| alpha * part.opacity >= least;
                let found = self
                    .near(again, part, triangle, reaches)
                    .or_else(|| self.raster(again, part, reaches));
                if let Some(triangle) = found {
                    *self.decider = Some((again, triangle));
                    return true;
                }
            }
        }
        let mut fragments = Vec::new();
        for (at, drawable) in drawables.iter().enumerate().take(end).skip(start) {
            let node = drawable.node;
            // Nothing later can lower the picture, so reaching the threshold
            // anywhere is the answer.
            let last_word = scope.is_none() && at + 1 >= settled;
            let Some(kind) = self.puppet.get(node).map(|n| &n.kind) else {
                continue;
            };
            fragments.clear();
            let (blend, opacity, masks) = match kind {
                NodeKind::Part(part) => {
                    let opacity = part.opacity;
                    let decides = last_word && part.masks.is_empty() && raises(part.blend_mode);
                    let decided = self.raster(node, part, |cell, alpha| {
                        fragments.push((cell, alpha));
                        decides && alpha * opacity >= least
                    });
                    if let Some(triangle) = decided {
                        *self.decider = Some((node, triangle));
                        return true;
                    }
                    (part.blend_mode, part.opacity, &part.masks)
                }
                NodeKind::Composite(composite) => {
                    let mut slot = vec![0.0; target.len()];
                    self.draw(Some(node.0), &mut slot);
                    fragments.extend(slot.into_iter().enumerate());
                    (composite.blend_mode, composite.opacity, &composite.masks)
                }
                _ => continue,
            };
            if blend != BlendMode::Darken {
                fragments.retain(|(_, alpha)| *alpha > 0.0);
            }
            if fragments.is_empty() {
                continue;
            }
            let pass = self.mask(masks);
            for &(cell, alpha) in &fragments {
                if pass.as_ref().is_none_or(|pass| pass[cell]) {
                    let source = (alpha * opacity).clamp(0.0, 1.0);
                    target[cell] = blended(blend, target[cell], source);
                }
            }
            if last_word && self.reached(target) {
                return true;
            }
        }
        false
    }

    /// Draws `scope`'s drawables into `target`, the grid's one sample, as
    /// [`Self::draw`] does without stopping early, and adds to `listed`,
    /// back to front, those of its parts that draw there.
    fn list(
        &mut self,
        scope: Option<u32>,
        target: &mut [f32],
        listed: &mut Vec<NodeIdx>,
        keep: &impl Fn(NodeIdx) -> bool,
    ) {
        let drawables = &self.posed.drawables;
        let start = drawables.partition_point(|d| d.scope < scope);
        let end = drawables.partition_point(|d| d.scope <= scope);
        let least = self.least;
        let covered = |target: &[f32]| target.first().copied().unwrap_or(0.0);
        // Where this scope's own begin: what it loses, it loses from here.
        let base = listed.len();
        let mut fragments = Vec::new();
        for drawable in &drawables[start..end] {
            let node = drawable.node;
            if !keep(node) {
                continue;
            }
            let Some(kind) = self.puppet.get(node).map(|n| &n.kind) else {
                continue;
            };
            fragments.clear();
            let own = listed.len();
            let (blend, opacity, masks) = match kind {
                NodeKind::Part(part) => {
                    self.raster(node, part, |cell, alpha| {
                        fragments.push((cell, alpha));
                        false
                    });
                    if !matches!(
                        part.blend_mode,
                        BlendMode::SliceFromLower | BlendMode::Subtract
                    ) {
                        listed.push(node);
                    }
                    (part.blend_mode, part.opacity, &part.masks)
                }
                NodeKind::Composite(composite) => {
                    let mut slot = vec![0.0; target.len()];
                    self.list(Some(node.0), &mut slot, listed, keep);
                    fragments.extend(slot.into_iter().enumerate());
                    (composite.blend_mode, composite.opacity, &composite.masks)
                }
                _ => continue,
            };
            if blend != BlendMode::Darken {
                fragments.retain(|(_, alpha)| *alpha > 0.0);
            }
            let pass = if fragments.is_empty() {
                None
            } else {
                self.mask(masks)
            };
            let under = covered(target);
            let mut drew = 0.0_f32;
            for &(cell, alpha) in &fragments {
                if pass.as_ref().is_none_or(|pass| pass[cell]) {
                    let source = (alpha * opacity).clamp(0.0, 1.0);
                    target[cell] = blended(blend, target[cell], source);
                    drew = drew.max(source);
                }
            }
            if covered(target) < least {
                listed.truncate(base);
            } else if drew < least && under >= least {
                // Too faint to count, over a picture that already did.
                listed.truncate(own);
            }
        }
    }

    fn blend_of(&self, node: NodeIdx) -> Option<BlendMode> {
        match &self.puppet.get(node)?.kind {
            NodeKind::Part(part) => Some(part.blend_mode),
            NodeKind::Composite(composite) => Some(composite.blend_mode),
            _ => None,
        }
    }

    /// Which samples a drawable masked by `masks` may draw at; `None` when
    /// it is not masked.
    fn mask(&mut self, masks: &[Mask]) -> Option<Vec<bool>> {
        if masks.is_empty() {
            return None;
        }
        // Sources replace: a mask writes pass, a dodge writes block, and with
        // dodges alone everything passes to begin with.
        let open = !masks.iter().any(|mask| mask.mode == MaskMode::Mask);
        let mut pass = vec![open; self.grid.cells()];
        for mask in masks {
            let value = mask.mode == MaskMode::Mask;
            match self.puppet.get(mask.source).map(|node| &node.kind) {
                Some(NodeKind::Part(part)) => {
                    let threshold = part.mask_threshold;
                    self.raster(mask.source, part, |cell, alpha| {
                        if alpha > threshold {
                            pass[cell] = value;
                        }
                        false
                    });
                }
                Some(NodeKind::Composite(composite)) => {
                    if composite.opacity <= composite.mask_threshold {
                        continue;
                    }
                    for source in self.puppet.tree().descendants(mask.source) {
                        if let Some(NodeKind::Part(part)) = self.puppet.get(source).map(|n| &n.kind)
                        {
                            let threshold = part.mask_threshold;
                            self.raster(source, part, |cell, alpha| {
                                if alpha > threshold {
                                    pass[cell] = value;
                                }
                                false
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        Some(pass)
    }

    /// [`Self::raster`] of the triangles of `part` listed within
    /// [`NEAR`] of `triangle` alone, nearest first, reading no other vertex:
    /// it answers only where the whole part's would.
    fn near(
        &self,
        idx: NodeIdx,
        part: &PartData,
        triangle: usize,
        mut fragment: impl FnMut(usize, f32) -> bool,
    ) -> Option<usize> {
        let plane = plane_of(self.planes, self.model, part)?;
        let place = Placement::of(part, &self.puppet.transforms().get(idx));
        let mesh = &part.mesh;
        let count = mesh.indices.len() / 3;
        let corner = |at: usize| match &mesh.indices {
            MeshIndices::U16(indices) => indices.get(at).map(|index| *index as usize),
            MeshIndices::U32(indices) => indices.get(at).map(|index| *index as usize),
        };
        let uv = |index: usize| mesh.uvs.get(index).copied().unwrap_or(Vec2::ZERO);
        let mut covers = |triangle: usize| -> Option<bool> {
            let (ia, ib, ic) = (
                corner(triangle * 3)?,
                corner(triangle * 3 + 1)?,
                corner(triangle * 3 + 2)?,
            );
            let corners = [place.vertex(ia)?, place.vertex(ib)?, place.vertex(ic)?];
            Some(
                self.grid
                    .cover(plane, corners, [uv(ia), uv(ib), uv(ic)], &mut fragment),
            )
        };
        let about = (1..=NEAR).flat_map(|by| [triangle.checked_add(by), triangle.checked_sub(by)]);
        std::iter::once(Some(triangle))
            .chain(about)
            .flatten()
            .filter(|at| *at < count)
            .find(|at| covers(*at) == Some(true))
    }

    /// Calls `fragment` with the sample and the texture's alpha there, for
    /// every sample each triangle of `part` covers, in the mesh's order,
    /// until it answers true. Returns the triangle it did so in.
    fn raster(
        &mut self,
        idx: NodeIdx,
        part: &PartData,
        mut fragment: impl FnMut(usize, f32) -> bool,
    ) -> Option<usize> {
        let plane = plane_of(self.planes, self.model, part)?;
        let place = Placement::of(part, &self.puppet.transforms().get(idx));
        let grid = &self.grid;
        let kept = self.kept.get_mut(idx.0 as usize)?;
        if kept.misses(part, &place, grid) {
            return None;
        }
        let mesh = &part.mesh;
        let Scratch {
            vertices, beyond, ..
        } = &mut *self.scratch;
        vertices.clear();
        beyond.clear();
        for local in place.locals(place.deform.unwrap_or(&[])) {
            let at = place.world(local);
            vertices.push(at);
            beyond.push(
                u8::from(at.x < grid.min.x)
                    | u8::from(at.x > grid.max.x) << 1
                    | u8::from(at.y < grid.min.y) << 2
                    | u8::from(at.y > grid.max.y) << 3,
            );
        }
        let (vertices, beyond) = (&*vertices, &*beyond);
        let mut triangle = |ia: usize, ib: usize, ic: usize| {
            let (Some(&ka), Some(&kb), Some(&kc)) =
                (beyond.get(ia), beyond.get(ib), beyond.get(ic))
            else {
                return false;
            };
            // All three beyond one side of the samples.
            if ka & kb & kc != 0 {
                return false;
            }
            let uv = |index: usize| mesh.uvs.get(index).copied().unwrap_or(Vec2::ZERO);
            grid.cover(
                plane,
                [vertices[ia], vertices[ib], vertices[ic]],
                [uv(ia), uv(ib), uv(ic)],
                &mut fragment,
            )
        };
        match &mesh.indices {
            MeshIndices::U16(indices) => indices
                .as_chunks::<3>()
                .0
                .iter()
                .position(|t| triangle(t[0] as usize, t[1] as usize, t[2] as usize)),
            MeshIndices::U32(indices) => indices
                .as_chunks::<3>()
                .0
                .iter()
                .position(|t| triangle(t[0] as usize, t[1] as usize, t[2] as usize)),
        }
    }
}

/// Where a part's vertices are in the world: `v - origin + deform`, then the
/// node's matrix, as the vertex shader places them.
struct Placement<'a> {
    part: &'a PartData,
    deform: Option<&'a [Vec2]>,
    x: Vec2,
    y: Vec2,
    translation: Vec2,
}

impl<'a> Placement<'a> {
    fn of(part: &'a PartData, matrix: &Mat4) -> Self {
        Self {
            part,
            deform: part
                .deform_stack
                .is_active()
                .then(|| part.deform_stack.combined()),
            x: matrix.x_axis.truncate().truncate(),
            y: matrix.y_axis.truncate().truncate(),
            translation: matrix.w_axis.truncate().truncate(),
        }
    }

    /// Each vertex before the matrix, in the mesh's order, moved by its
    /// offset in `deform`.
    fn locals(&self, deform: &'a [Vec2]) -> impl Iterator<Item = Vec2> {
        let mesh = &self.part.mesh;
        mesh.vertices
            .iter()
            .enumerate()
            .map(move |(index, vertex)| {
                *vertex - mesh.origin + deform.get(index).copied().unwrap_or(Vec2::ZERO)
            })
    }

    /// One of [`Self::locals`], in the world.
    fn vertex(&self, index: usize) -> Option<Vec2> {
        let mesh = &self.part.mesh;
        let offset = self.deform.and_then(|deform| deform.get(index));
        let local =
            *mesh.vertices.get(index)? - mesh.origin + offset.copied().unwrap_or(Vec2::ZERO);
        Some(self.world(local))
    }

    /// The box of every [`Self::locals`].
    fn span(&self, deform: &'a [Vec2]) -> (Vec2, Vec2) {
        let (mut min, mut max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for at in self.locals(deform) {
            // Not `Vec2::min`: a comparison is cheaper than a minimum that
            // orders NaN, and this runs over every vertex.
            if at.x < min.x {
                min.x = at.x;
            }
            if at.y < min.y {
                min.y = at.y;
            }
            if at.x > max.x {
                max.x = at.x;
            }
            if at.y > max.y {
                max.y = at.y;
            }
        }
        (min, max)
    }

    fn world(&self, local: Vec2) -> Vec2 {
        self.x * local.x + self.y * local.y + self.translation
    }
}

/// Whether what `mode` leaves is never less than the alpha it draws.
pub const fn raises(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Normal
            | BlendMode::Screen
            | BlendMode::LinearDodge
            | BlendMode::Overlay
            | BlendMode::ColorBurn
            | BlendMode::LinearBurn
            | BlendMode::Add
            | BlendMode::Lighten
    )
}

/// Whether drawing with `mode` can lower the alpha already under it.
pub const fn lowers(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::SliceFromLower | BlendMode::Subtract | BlendMode::Darken | BlendMode::Inverse
    )
}

/// The alpha `mode`'s blend state leaves where `source` is drawn over
/// `under`, both 0..=1.
pub fn blended(mode: BlendMode, under: f32, source: f32) -> f32 {
    let alpha = match mode {
        BlendMode::Normal
        | BlendMode::Screen
        | BlendMode::LinearDodge
        | BlendMode::Overlay
        | BlendMode::ColorBurn
        | BlendMode::LinearBurn => source + under * (1.0 - source),
        BlendMode::Multiply | BlendMode::ClipToLower => under,
        BlendMode::SliceFromLower => under * (1.0 - source),
        BlendMode::ColorDodge => under * (1.0 + source),
        BlendMode::Add => under + source,
        BlendMode::Subtract => under - source,
        BlendMode::Darken => under.min(source),
        BlendMode::Lighten => under.max(source),
        BlendMode::Inverse => source * (1.0 - under) + under * (1.0 - source),
    };
    alpha.clamp(0.0, 1.0)
}

/// Which side of the edge `from..to` the point `at` is on: positive to its
/// left. The two triangles sharing an edge get exactly opposite answers, in
/// whichever direction each names it, so no sample on a seam is lost to
/// rounding or drawn twice.
pub fn edge(from: Vec2, to: Vec2, at: Vec2) -> f32 {
    if (from.x, from.y) <= (to.x, to.y) {
        cross(to - from, at - from)
    } else {
        -cross(from - to, at - to)
    }
}

/// Whether a sample `weight` to the left of an edge is the triangle's. One
/// exactly on the edge goes to one of the two triangles that share it, as a
/// rasterizer's fill rule gives it. `along` is the edge's direction in
/// counter-clockwise winding.
pub fn owns(weight: f32, along: Vec2) -> bool {
    weight > 0.0 || (weight == 0.0 && (along.y > 0.0 || (along.y == 0.0 && along.x < 0.0)))
}

pub fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
    use catchlight_core::{
        ModelComposite, ModelNode, ModelNodeKind, ModelPart, ModelTexture, NodeId, SeededHex,
    };

    fn png(image: image::DynamicImage) -> ModelTexture {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode a png");
        ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: bytes.into_inner().into(),
        }
    }

    /// 8 by 8, every texel at `alpha`.
    fn flat(alpha: u8) -> ModelTexture {
        png(image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 100, 50, alpha])).into())
    }

    /// 8 by 8, opaque where `u < 0.5` and clear beyond.
    fn left_half() -> ModelTexture {
        png(image::RgbaImage::from_fn(8, 8, |x, _| {
            image::Rgba([0, 0, 0, if x < 4 { 255 } else { 0 }])
        })
        .into())
    }

    struct Fixture {
        model: Model,
        hex: SeededHex,
        root: NodeId,
    }

    impl Fixture {
        fn new() -> Self {
            let model = Model::new();
            let root = model.root().expect("a fresh model has one root").clone();
            Self {
                model,
                hex: SeededHex::new(7),
                root,
            }
        }

        /// A quad over `min..max` whose `u` runs left to right.
        fn part(
            &mut self,
            parent: &NodeId,
            (min, max): (Vec2, Vec2),
            texture: ModelTexture,
            set: impl FnOnce(&mut ModelNode, &mut ModelPart),
        ) -> NodeId {
            let mesh = ClmMesh {
                verts: vec![min.x, min.y, max.x, min.y, max.x, max.y, min.x, max.y],
                uvs: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
                origin: [0.0, 0.0],
            };
            let mut part = ModelPart::new(mesh);
            let mut node = ModelNode::new("part", ModelNodeKind::Group);
            set(&mut node, &mut part);
            node.kind = ModelNodeKind::Part(part);
            let id = self
                .model
                .add_node(parent, node, &mut self.hex)
                .expect("add part");
            self.model
                .add_texture(&id, texture, &mut self.hex)
                .expect("add texture");
            id
        }

        fn composite(&mut self, set: impl FnOnce(&mut ModelComposite)) -> NodeId {
            let mut composite = ModelComposite::new();
            set(&mut composite);
            let node = ModelNode::new("composite", ModelNodeKind::Composite(composite));
            self.model
                .add_node(&self.root.clone(), node, &mut self.hex)
                .expect("add composite")
        }

        fn puppet(&self) -> Puppet {
            let mut puppet = Puppet::new(&self.model);
            puppet.compute_transforms();
            puppet
        }

        fn hits(&self, tester: &mut HitTester, area: HitArea) -> bool {
            tester.hit(&self.model, &self.puppet(), area)
        }

        /// The parts at a point, front to back.
        fn parts(&self, x: f32, y: f32) -> Vec<NodeId> {
            let mut tester = HitTester::new(10, 1);
            tester.prepare_all(&self.model);
            let puppet = self.puppet();
            tester
                .parts_at(&self.model, &puppet, Vec2::new(x, y))
                .into_iter()
                .map(|idx| puppet.node_id(idx).expect("a listed part").clone())
                .collect()
        }

        fn hit(&self, x: f32, y: f32) -> bool {
            let mut tester = HitTester::new(10, 1);
            tester.prepare_all(&self.model);
            self.hits(&mut tester, HitArea::point(Vec2::new(x, y)))
        }
    }

    const UNIT: (Vec2, Vec2) = (Vec2::ZERO, Vec2::splat(10.0));

    /// The least alpha above none that is kept exactly.
    const FAINT: u8 = (255 / LEVELS) as u8;

    fn plain(_: &mut ModelNode, _: &mut ModelPart) {}

    #[test]
    fn packed_samples_match_four_texel_interpolation() {
        for width in [1, 2, 5, 6] {
            let height = 5;
            let alpha: Vec<_> = (0..width * height)
                .map(|i| match i / width {
                    0 | 1 => 0,
                    2 => (i * 37) as u8,
                    _ => 255,
                })
                .collect();
            let plane = Plane::reduced(width, height, &alpha, 1);
            for row in 0..=height * 7 {
                for col in 0..=width * 7 {
                    let uv = Vec2::new(
                        col as f32 / (width * 7) as f32,
                        row as f32 / (height * 7) as f32,
                    );
                    let x = uv.x * width as f32 - 0.5;
                    let y = uv.y * height as f32 - 0.5;
                    let (left, top) = (x.floor() as i64, y.floor() as i64);
                    let (fx, fy) = (x - x.floor(), y - y.floor());
                    let line =
                        |j| plane.texel(left, j) * (1.0 - fx) + plane.texel(left + 1, j) * fx;
                    let expected = line(top) * (1.0 - fy) + line(top + 1) * fy;
                    assert_eq!(plane.sample(uv), expected, "{width} columns at {uv:?}");
                }
            }
        }
    }

    #[test]
    fn a_part_is_hit_where_its_texture_has_alpha() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, left_half(), plain);
        assert!(fixture.hit(2.0, 5.0));
        assert!(!fixture.hit(8.0, 5.0), "the clear half");
        assert!(!fixture.hit(-1.0, 5.0), "off the mesh");
    }

    #[test]
    fn a_radius_reaches_what_the_point_misses() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(255), plain);
        let mut tester = HitTester::new(10, 1);
        tester.prepare_all(&fixture.model);
        let area = |radius: f32| HitArea {
            center: Vec2::new(-3.0, 5.0),
            radius: Vec2::splat(radius),
            spacing: Vec2::splat(0.5),
        };
        assert!(!fixture.hits(&mut tester, area(0.0)));
        assert!(!fixture.hits(&mut tester, area(2.0)));
        assert!(fixture.hits(&mut tester, area(4.0)));
    }

    #[test]
    fn a_radius_is_an_ellipse_not_its_box() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(255), plain);
        let mut tester = HitTester::new(10, 1);
        tester.prepare_all(&fixture.model);
        // The part's corner is 3 away on each axis: inside the box of a
        // radius of 4, outside its circle.
        let corner = HitArea {
            center: Vec2::new(-3.0, -3.0),
            radius: Vec2::splat(4.0),
            spacing: Vec2::splat(0.25),
        };
        assert!(!fixture.hits(&mut tester, corner));
    }

    #[test]
    fn alpha_counts_from_the_threshold_up() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(FAINT), plain);
        let centre = HitArea::point(Vec2::splat(5.0));
        for (threshold, expected) in [(FAINT, true), (FAINT + 1, false)] {
            let mut tester = HitTester::new(threshold, 1);
            tester.prepare_all(&fixture.model);
            assert_eq!(fixture.hits(&mut tester, centre), expected, "{threshold}");
        }
    }

    #[test]
    fn a_seam_between_triangles_is_drawn_once() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let (min, max) = (Vec2::new(0.1, 0.3), Vec2::new(7.7, 3.9));
        fixture.part(&root, (min, max), flat(FAINT), plain);
        // Twice would reach 33, and not at all would reach nothing.
        let mut once = HitTester::new(FAINT, 1);
        let mut twice = HitTester::new(FAINT + 1, 1);
        once.prepare_all(&fixture.model);
        twice.prepare_all(&fixture.model);
        let puppet = fixture.puppet();
        // Short of the corners, where the texture's edge fades the alpha.
        for step in 100..900 {
            let on_seam = HitArea::point(min + (max - min) * (step as f32 / 1000.0));
            assert!(once.hit(&fixture.model, &puppet, on_seam), "{step}");
            assert!(!twice.hit(&fixture.model, &puppet, on_seam), "{step}");
        }
    }

    #[test]
    fn opacity_scales_the_alpha() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(255), |_, part| part.opacity = 0.02);
        assert!(!fixture.hit(5.0, 5.0));
    }

    #[test]
    fn nothing_is_hit_before_its_texture_is_prepared() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(255), plain);
        let mut tester = HitTester::new(10, 1);
        let centre = HitArea::point(Vec2::splat(5.0));
        assert!(!fixture.hits(&mut tester, centre));
        tester.prepare(&fixture.model, 0);
        assert!(fixture.hits(&mut tester, centre));
    }

    #[test]
    fn an_image_without_alpha_is_opaque_and_holds_no_bytes() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let rgb = png(image::RgbImage::from_pixel(8, 8, image::Rgb([9, 9, 9])).into());
        fixture.part(&root, UNIT, rgb, plain);
        let mut tester = HitTester::new(10, 1);
        tester.prepare_all(&fixture.model);
        assert_eq!(tester.bytes(), 0);
        assert!(fixture.hits(&mut tester, HitArea::point(Vec2::splat(5.0))));
    }

    #[test]
    fn detail_keeps_fewer_texels_and_the_same_answer() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, left_half(), plain);
        let mut tester = HitTester::new(10, 2);
        tester.prepare_all(&fixture.model);
        assert_eq!(tester.bytes(), 16 * BITS / 8);
        assert!(fixture.hits(&mut tester, HitArea::point(Vec2::new(2.0, 5.0))));
        assert!(!fixture.hits(&mut tester, HitArea::point(Vec2::new(8.0, 5.0))));
    }

    #[test]
    fn an_answer_follows_the_pose_and_the_model() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let part = fixture.part(&root, UNIT, flat(255), plain);
        let mut tester = HitTester::new(10, 1);
        tester.prepare_all(&fixture.model);
        let mut puppet = fixture.puppet();
        let (centre, moved) = (Vec2::splat(5.0), Vec2::new(105.0, 5.0));
        let model = &fixture.model;
        assert!(tester.hit(model, &puppet, HitArea::point(centre)));
        assert!(!tester.hit(model, &puppet, HitArea::point(moved)));

        let aside = Mat4::from_translation(Vec3::new(100.0, 0.0, 0.0));
        puppet.tick_with_root(model, aside, 0.0);
        assert!(
            !tester.hit(model, &puppet, HitArea::point(centre)),
            "moved away"
        );
        assert!(
            tester.hit(model, &puppet, HitArea::point(moved)),
            "moved to"
        );

        fixture.model.delete_node(&part).expect("delete the part");
        let puppet = fixture.puppet();
        assert!(
            !tester.hit(&fixture.model, &puppet, HitArea::point(moved)),
            "deleted"
        );
    }

    #[test]
    fn an_answer_follows_each_deform() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, (Vec2::ZERO, Vec2::splat(10.0)), flat(255), |_, _| {});
        let mut tester = HitTester::new(10, 1);
        tester.prepare_all(&fixture.model);
        let mut puppet = fixture.puppet();
        let part = puppet
            .iter()
            .find_map(|(idx, node)| matches!(node.kind, NodeKind::Part(_)).then_some(idx))
            .expect("the part");
        let model = &fixture.model;
        let mut at = Vec2::splat(5.0);
        assert!(tester.hit(model, &puppet, HitArea::point(at)));
        for by in [Vec2::new(100.0, 0.0), Vec2::new(0.0, -40.0), Vec2::ZERO] {
            let was = at;
            at = Vec2::splat(5.0) + by;
            assert!(puppet.set_scratch_deform(part, &[by; 4]));
            puppet.tick(model, 0.0);
            assert!(
                !tester.hit(model, &puppet, HitArea::point(was)),
                "{by}: left"
            );
            assert!(
                tester.hit(model, &puppet, HitArea::point(at)),
                "{by}: reached"
            );
        }
    }

    #[test]
    fn a_remembered_triangle_answers_only_for_itself() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, left_half(), plain);
        let mut tester = HitTester::new(10, 1);
        tester.prepare_all(&fixture.model);
        let puppet = fixture.puppet();
        let mut hit =
            |x: f32, y: f32| tester.hit(&fixture.model, &puppet, HitArea::point(Vec2::new(x, y)));
        // The quad's first triangle is under its diagonal, the second over.
        assert!(hit(4.0, 1.0), "the first triangle");
        assert!(hit(1.0, 4.0), "the second, with the first remembered");
        assert!(!hit(8.0, 5.0), "the first, where its texture is clear");
        assert!(!hit(-1.0, 5.0), "off the mesh");
        assert!(hit(4.0, 1.0), "the first again");
    }

    #[test]
    fn a_disabled_node_is_not_hit() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(255), |node, _| {
            node.properties.enabled = false;
        });
        assert!(!fixture.hit(5.0, 5.0));
    }

    #[test]
    fn a_mask_passes_a_part_only_where_its_source_draws() {
        for (mode, over_source, elsewhere) in [
            (MaskMode::Mask, true, false),
            (MaskMode::DodgeMask, false, true),
        ] {
            let mut fixture = Fixture::new();
            let root = fixture.root.clone();
            // Hidden, so only its masking shows.
            let source = fixture.part(
                &root,
                (Vec2::ZERO, Vec2::new(5.0, 10.0)),
                flat(255),
                |_, part| part.opacity = 0.0,
            );
            let masked = fixture.part(&root, UNIT, flat(255), plain);
            fixture
                .model
                .mask_add(&masked, &source, mode)
                .expect("mask the part");
            assert_eq!(fixture.hit(2.0, 5.0), over_source, "{mode:?}");
            assert_eq!(fixture.hit(8.0, 5.0), elsewhere, "{mode:?}");
        }
    }

    #[test]
    fn a_composite_applies_its_opacity_to_what_is_in_it() {
        for (opacity, expected) in [(1.0, true), (0.02, false), (0.0, false)] {
            let mut fixture = Fixture::new();
            let composite = fixture.composite(|composite| composite.opacity = opacity);
            fixture.part(&composite, UNIT, flat(255), plain);
            assert_eq!(fixture.hit(5.0, 5.0), expected, "{opacity}");
        }
    }

    #[test]
    fn a_slice_takes_away_what_is_under_it_and_nothing_over_it() {
        for (slice_z, expected) in [(1.0, false), (-1.0, true)] {
            let mut fixture = Fixture::new();
            let root = fixture.root.clone();
            fixture.part(&root, UNIT, flat(255), plain);
            fixture.part(&root, UNIT, flat(255), |node, part| {
                node.properties.z_order = slice_z;
                part.blend_mode = BlendMode::SliceFromLower;
            });
            assert_eq!(fixture.hit(5.0, 5.0), expected, "slice at z {slice_z}");
        }
    }

    #[test]
    fn the_parts_at_a_point_are_listed_front_to_back_through_what_covers_them() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let back = fixture.part(&root, UNIT, flat(255), |node, _| {
            node.properties.z_order = -1.0;
        });
        let front = fixture.part(&root, UNIT, left_half(), |node, _| {
            node.properties.z_order = 2.0;
        });
        let composite = fixture.composite(|_| {});
        let inner_back = fixture.part(&composite, UNIT, flat(255), plain);
        let inner_front = fixture.part(&composite, UNIT, flat(255), |node, _| {
            node.properties.z_order = 0.5;
        });
        fixture.part(&root, UNIT, flat(255), |node, part| {
            node.properties.z_order = 3.0;
            part.opacity = 0.02;
        });
        fixture.part(
            &root,
            (Vec2::splat(20.0), Vec2::splat(30.0)),
            flat(255),
            plain,
        );
        assert_eq!(
            fixture.parts(2.0, 5.0),
            [front, inner_front.clone(), inner_back.clone(), back.clone()]
        );
        assert_eq!(fixture.parts(8.0, 5.0), [inner_front, inner_back, back]);
        assert!(fixture.parts(15.0, 5.0).is_empty());
    }

    #[test]
    fn of_parts_too_faint_to_count_the_one_that_makes_the_picture_count_is_listed() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let faint = |z: f32| {
            move |node: &mut ModelNode, part: &mut ModelPart| {
                node.properties.z_order = z;
                part.opacity = 0.03;
            }
        };
        fixture.part(&root, UNIT, flat(255), faint(0.0));
        assert!(fixture.parts(5.0, 5.0).is_empty());
        assert!(!fixture.hit(5.0, 5.0));
        let second = fixture.part(&root, UNIT, flat(255), faint(1.0));
        fixture.part(&root, UNIT, flat(255), faint(2.0));
        assert_eq!(fixture.parts(5.0, 5.0), [second]);
        assert!(fixture.hit(5.0, 5.0));
    }

    #[test]
    fn a_part_is_not_listed_where_a_mask_a_slice_or_a_composite_takes_it_away() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let source = fixture.part(
            &root,
            (Vec2::ZERO, Vec2::new(5.0, 10.0)),
            flat(255),
            |_, part| part.opacity = 0.0,
        );
        let masked = fixture.part(&root, UNIT, flat(255), plain);
        fixture
            .model
            .mask_add(&masked, &source, MaskMode::Mask)
            .expect("mask the part");
        assert_eq!(fixture.parts(2.0, 5.0), [masked]);
        assert!(fixture.parts(8.0, 5.0).is_empty());

        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(255), plain);
        fixture.part(
            &root,
            (Vec2::ZERO, Vec2::new(5.0, 10.0)),
            flat(255),
            |node, part| {
                node.properties.z_order = 1.0;
                part.blend_mode = BlendMode::SliceFromLower;
            },
        );
        let over = fixture.part(&root, UNIT, flat(255), |node, _| {
            node.properties.z_order = 2.0;
        });
        assert_eq!(fixture.parts(2.0, 5.0), std::slice::from_ref(&over));
        assert_eq!(fixture.parts(8.0, 5.0).first(), Some(&over));
        assert_eq!(fixture.parts(8.0, 5.0).len(), 2);

        let mut fixture = Fixture::new();
        let composite = fixture.composite(|composite| composite.opacity = 0.02);
        fixture.part(&composite, UNIT, flat(255), plain);
        assert!(fixture.parts(5.0, 5.0).is_empty());
    }

    #[test]
    fn a_touch_names_each_part_and_its_zones() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let part = fixture.part(&root, UNIT, flat(255), plain);
        let mut tester = HitTester::new(10, 1);
        tester.prepare_all(&fixture.model);
        let puppet = fixture.puppet();
        assert_eq!(
            tester.touch(&fixture.model, &puppet, Vec2::splat(5.0)),
            Some(Touch {
                parts: vec![TouchedPart {
                    id: part,
                    name: "part".to_owned(),
                    zones: vec!["full_body".to_owned()],
                }],
                band: None,
            })
        );
        assert_eq!(
            tester.touch(&fixture.model, &puppet, Vec2::splat(15.0)),
            None
        );
    }
}
