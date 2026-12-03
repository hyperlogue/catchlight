//! Whether a posed puppet draws anything at a point: [`HitTester`].
//!
//! Answered on the CPU from the puppet's own meshes and the alpha of its
//! textures, so an answer is of the pose as it stands and waits on no frame.
//! It follows the renderer's draw order, masks and blend states, and so stays
//! in step with `catchlight-wgpu`'s collector, blend table and mask shaders.
//! Texture alpha is read without mipmaps, which leaves soft edges a pixel or
//! two tighter than they are drawn.

use catchlight_core::components::Mask;
use catchlight_core::load_budget::LoadBudget;
use catchlight_core::texture::EncodedTexture;
use catchlight_core::{
    BlendMode, CompositeData, MaskMode, Mat4, MeshIndices, Model, NodeIdx, NodeKind, PartData,
    Puppet, TexId, Vec2, Vec3,
};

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

impl HitArea {
    #[must_use]
    pub const fn point(center: Vec2) -> Self {
        Self {
            center,
            radius: Vec2::ZERO,
            spacing: Vec2::ONE,
        }
    }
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
    planes: Vec<Option<(TexId, Plane)>>,
    budget: LoadBudget,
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
        if self.planes[index]
            .as_ref()
            .is_some_and(|(held, _)| held == id)
        {
            return;
        }
        self.planes[index] = model
            .texture(id)
            .and_then(|texture| self.decode(&EncodedTexture::from(texture)))
            .map(|plane| (id.clone(), plane));
    }

    pub fn prepare_all(&mut self, model: &Model) {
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
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.planes
            .iter()
            .flatten()
            .map(|(_, plane)| plane.alpha.len())
            .sum()
    }

    /// Whether the puppet, as posed, draws alpha at or above the threshold
    /// anywhere `area` samples.
    #[must_use]
    pub fn hit(&self, model: &Model, puppet: &Puppet, area: HitArea) -> bool {
        Query::new(self, model, puppet, Grid::of(area)).run()
    }

    fn plane(&self, model: &Model, part: &PartData) -> Option<&Plane> {
        let index = part.albedo_texture?.0 as usize;
        let (held, plane) = self.planes.get(index)?.as_ref()?;
        (model.texture_ids().get(index) == Some(held)).then_some(plane)
    }
}

/// One texture's alpha. An image with no alpha channel holds no bytes.
#[derive(Debug)]
struct Plane {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

impl Plane {
    const fn opaque(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            alpha: Vec::new(),
        }
    }

    /// The mean over each `detail` by `detail` block, as a mip level is.
    fn reduced(width: u32, height: u32, alpha: &[u8], detail: u32) -> Self {
        if detail <= 1 || width == 0 || height == 0 {
            return Self {
                width,
                height,
                alpha: alpha.to_vec(),
            };
        }
        let (w, h, d) = (width as usize, height as usize, detail as usize);
        let (cols, rows) = (w.div_ceil(d), h.div_ceil(d));
        let mut reduced = Vec::with_capacity(cols * rows);
        for row in 0..rows {
            for col in 0..cols {
                let (x1, y1) = (((col + 1) * d).min(w), ((row + 1) * d).min(h));
                let mut sum = 0u32;
                for y in row * d..y1 {
                    let line = &alpha[y * w..y * w + w];
                    sum += line[col * d..x1].iter().map(|a| u32::from(*a)).sum::<u32>();
                }
                let count = ((x1 - col * d) * (y1 - row * d)) as u32;
                reduced.push(((sum + count / 2) / count) as u8);
            }
        }
        Self {
            width: cols as u32,
            height: rows as u32,
            alpha: reduced,
        }
    }

    /// Alpha, 0..=1, at `uv`: bilinear, and transparent past the edge, as the
    /// part shader samples.
    fn sample(&self, uv: Vec2) -> f32 {
        if !(0.0..=1.0).contains(&uv.x) || !(0.0..=1.0).contains(&uv.y) {
            return 0.0;
        }
        let (width, height) = (self.width as f32, self.height as f32);
        let (x, y) = (uv.x * width - 0.5, uv.y * height - 0.5);
        if self.alpha.is_empty() {
            let inside = |at: f32, size: f32| (at + 1.0).min(size - at).clamp(0.0, 1.0);
            return inside(x, width) * inside(y, height);
        }
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let at = |x: i64, y: i64| -> f32 {
            if x < 0 || y < 0 || x >= i64::from(self.width) || y >= i64::from(self.height) {
                return 0.0;
            }
            let index = y as usize * self.width as usize + x as usize;
            f32::from(self.alpha.get(index).copied().unwrap_or(0))
        };
        let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1, y0) * fx;
        let bottom = at(x0, y0 + 1) * (1.0 - fx) + at(x0 + 1, y0 + 1) * fx;
        (top * (1.0 - fy) + bottom * fy) / 255.0
    }
}

/// The sample points: a lattice about the centre, kept to the ellipse.
struct Grid {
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
    fn of(area: HitArea) -> Self {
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
        let (cols, rows) = (2 * nx + 1, 2 * ny + 1);
        let mut inside = Vec::with_capacity(cols * rows);
        for row in 0..rows {
            for col in 0..cols {
                let x = (col as f32 - nx as f32) * sx / area.radius.x.max(f32::MIN_POSITIVE);
                let y = (row as f32 - ny as f32) * sy / area.radius.y.max(f32::MIN_POSITIVE);
                inside.push((col == nx && row == ny) || x * x + y * y <= 1.0);
            }
        }
        let step = Vec2::new(sx, sy);
        let reach = Vec2::new(nx as f32, ny as f32) * step;
        Self {
            origin: area.center - reach,
            step,
            cols,
            rows,
            inside,
            min: area.center - reach,
            max: area.center + reach,
        }
    }

    const fn cells(&self) -> usize {
        self.cols * self.rows
    }

    fn misses(&self, min: Vec2, max: Vec2) -> bool {
        max.x < self.min.x || max.y < self.min.y || min.x > self.max.x || min.y > self.max.y
    }

    /// The inclusive run of lattice indices along one axis within `lo..=hi`.
    fn span(lo: f32, hi: f32, origin: f32, step: f32, count: usize) -> Option<(usize, usize)> {
        let first = ((lo - origin) / step).ceil().max(0.0);
        let last = ((hi - origin) / step).floor().min(count as f32 - 1.0);
        (first <= last).then_some((first as usize, last as usize))
    }
}

/// A part or an isolating composite, drawn in its scope back to front.
struct Drawable {
    /// The slot of the isolating composite it is drawn into; `None` for the
    /// picture.
    scope: Option<u32>,
    z: f32,
    node: NodeIdx,
}

struct Query<'a> {
    tester: &'a HitTester,
    model: &'a Model,
    puppet: &'a Puppet,
    grid: Grid,
    /// Sorted by scope, then back to front.
    drawables: Vec<Drawable>,
    vertices: Vec<Vec2>,
    /// The least coverage, 0..=1, that rounds to the threshold.
    least: f32,
}

impl<'a> Query<'a> {
    fn new(tester: &'a HitTester, model: &'a Model, puppet: &'a Puppet, grid: Grid) -> Self {
        Self {
            tester,
            model,
            puppet,
            grid,
            drawables: Vec::new(),
            vertices: Vec::new(),
            least: (f32::from(tester.threshold) - 0.5) / 255.0,
        }
    }

    fn run(&mut self) -> bool {
        self.collect();
        let mut picture = vec![0.0; self.grid.cells()];
        self.draw(None, &mut picture) || self.reached(&picture)
    }

    fn reached(&self, coverage: &[f32]) -> bool {
        coverage
            .iter()
            .zip(&self.grid.inside)
            .any(|(alpha, inside)| *inside && *alpha >= self.least)
    }

    /// As the renderer's collector lists drawables. A part no sample can
    /// touch is left out: it would change nothing.
    fn collect(&mut self) {
        let tree = self.puppet.tree();
        let count = self.puppet.len();
        let mut enabled = vec![true; count];
        let mut scope: Vec<Option<NodeIdx>> = vec![None; count];
        let mut isolates = vec![false; count];
        for slot in 0..count {
            let idx = NodeIdx(slot as u32);
            let Some(node) = self.puppet.get(idx) else {
                continue;
            };
            let parent = tree.get_parent(idx);
            enabled[slot] = node.enabled && parent.is_none_or(|p| enabled[p.0 as usize]);
            let within = parent.and_then(|p| {
                let composite = matches!(self.puppet.get(p)?.kind, NodeKind::Composite(_));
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
                    isolates[slot] = within.is_none() || !self.passes_through(idx, composite);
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
                        || self.tester.plane(self.model, part).is_none()
                        || !self.reaches(idx, part)
                    {
                        continue;
                    }
                }
                _ => continue,
            }
            self.drawables.push(Drawable {
                scope: within.map(|scope| scope.0),
                z: self.puppet.accumulated_z(idx),
                node: idx,
            });
        }
        self.drawables
            .sort_by(|a, b| a.scope.cmp(&b.scope).then(a.z.total_cmp(&b.z)));
    }

    /// Whether drawing `composite`'s parts straight into its scope gives the
    /// picture its own slot would.
    fn passes_through(&self, idx: NodeIdx, composite: &CompositeData) -> bool {
        composite.blend_mode == BlendMode::Normal
            && composite.masks.is_empty()
            && composite.opacity == 1.0
            && composite.tint == Vec3::ONE
            && composite.screen_tint == Vec3::ZERO
            && self.puppet.tree().descendants(idx).all(|id| {
                match self.puppet.get(id).map(|node| &node.kind) {
                    Some(NodeKind::Composite(_)) => false,
                    Some(NodeKind::Part(part)) => part.blend_mode == BlendMode::Normal,
                    _ => true,
                }
            })
    }

    fn reaches(&self, idx: NodeIdx, part: &PartData) -> bool {
        let place = Placement::of(part, &self.puppet.transforms().get(idx));
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        for index in 0..part.mesh.vertices.len() {
            let at = place.vertex(index);
            min = min.min(at);
            max = max.max(at);
        }
        !self.grid.misses(min, max)
    }

    /// Draws `scope`'s drawables into `target`. True once the picture has
    /// reached the threshold and nothing still to draw can take it away.
    fn draw(&mut self, scope: Option<u32>, target: &mut [f32]) -> bool {
        let start = self.drawables.partition_point(|d| d.scope < scope);
        let end = self.drawables.partition_point(|d| d.scope <= scope);
        // A drawable that can lower what is under it makes an early answer
        // wrong until it has been drawn.
        let settled = (start..end)
            .rev()
            .find(|&at| self.blend_of(self.drawables[at].node).is_some_and(lowers))
            .map_or(start, |at| at + 1);
        let mut fragments = Vec::new();
        for at in start..end {
            let node = self.drawables[at].node;
            let Some(kind) = self.puppet.get(node).map(|n| &n.kind) else {
                continue;
            };
            fragments.clear();
            let (blend, opacity, masks) = match kind {
                NodeKind::Part(part) => {
                    self.raster(node, part, |cell, alpha| fragments.push((cell, alpha)));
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
            if scope.is_none() && at + 1 >= settled && self.reached(target) {
                return true;
            }
        }
        false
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
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        Some(pass)
    }

    /// Calls `fragment` with the sample and the texture's alpha there, for
    /// every sample each triangle of `part` covers, in the mesh's order.
    fn raster(&mut self, idx: NodeIdx, part: &PartData, mut fragment: impl FnMut(usize, f32)) {
        let Some(plane) = self.tester.plane(self.model, part) else {
            return;
        };
        let place = Placement::of(part, &self.puppet.transforms().get(idx));
        let mesh = &part.mesh;
        self.vertices.clear();
        self.vertices
            .extend((0..mesh.vertices.len()).map(|index| place.vertex(index)));
        let grid = &self.grid;
        let vertices = &self.vertices;
        let mut triangle = |ia: usize, ib: usize, ic: usize| {
            let (Some(&a), Some(&b), Some(&c)) =
                (vertices.get(ia), vertices.get(ib), vertices.get(ic))
            else {
                return;
            };
            let (min, max) = (a.min(b).min(c), a.max(b).max(c));
            if grid.misses(min, max) {
                return;
            }
            let area = cross(b - a, c - a);
            if area.abs() <= f32::EPSILON {
                return;
            }
            let turn = area.signum();
            let Some((col0, col1)) =
                Grid::span(min.x, max.x, grid.origin.x, grid.step.x, grid.cols)
            else {
                return;
            };
            let Some((row0, row1)) =
                Grid::span(min.y, max.y, grid.origin.y, grid.step.y, grid.rows)
            else {
                return;
            };
            let uv = |index: usize| mesh.uvs.get(index).copied().unwrap_or(Vec2::ZERO);
            let (ua, ub, uc) = (uv(ia), uv(ib), uv(ic));
            for row in row0..=row1 {
                for col in col0..=col1 {
                    let cell = row * grid.cols + col;
                    if !grid.inside[cell] {
                        continue;
                    }
                    let at = grid.origin + grid.step * Vec2::new(col as f32, row as f32);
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
                    fragment(cell, plane.sample(uv));
                }
            }
        };
        match &mesh.indices {
            MeshIndices::U16(indices) => {
                for t in indices.as_chunks::<3>().0 {
                    triangle(t[0] as usize, t[1] as usize, t[2] as usize);
                }
            }
            MeshIndices::U32(indices) => {
                for t in indices.as_chunks::<3>().0 {
                    triangle(t[0] as usize, t[1] as usize, t[2] as usize);
                }
            }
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

    fn vertex(&self, index: usize) -> Vec2 {
        let mesh = &self.part.mesh;
        let offset = self
            .deform
            .and_then(|deform| deform.get(index).copied())
            .unwrap_or(Vec2::ZERO);
        let local = mesh.vertices[index] - mesh.origin + offset;
        self.x * local.x + self.y * local.y + self.translation
    }
}

/// Whether drawing with `mode` can lower the alpha already under it.
const fn lowers(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::SliceFromLower | BlendMode::Subtract | BlendMode::Darken | BlendMode::Inverse
    )
}

/// The alpha `mode`'s blend state leaves where `source` is drawn over
/// `under`, both 0..=1.
fn blended(mode: BlendMode, under: f32, source: f32) -> f32 {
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
fn edge(from: Vec2, to: Vec2, at: Vec2) -> f32 {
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
fn owns(weight: f32, along: Vec2) -> bool {
    weight > 0.0 || (weight == 0.0 && (along.y > 0.0 || (along.y == 0.0 && along.x < 0.0)))
}

fn cross(a: Vec2, b: Vec2) -> f32 {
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

        fn hits(&self, tester: &HitTester, area: HitArea) -> bool {
            let mut puppet = Puppet::new(&self.model);
            puppet.compute_transforms();
            tester.hit(&self.model, &puppet, area)
        }

        fn hit(&self, x: f32, y: f32) -> bool {
            let mut tester = HitTester::new(10, 1);
            tester.prepare_all(&self.model);
            self.hits(&tester, HitArea::point(Vec2::new(x, y)))
        }
    }

    const UNIT: (Vec2, Vec2) = (Vec2::ZERO, Vec2::splat(10.0));

    fn plain(_: &mut ModelNode, _: &mut ModelPart) {}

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
        assert!(!fixture.hits(&tester, area(0.0)));
        assert!(!fixture.hits(&tester, area(2.0)));
        assert!(fixture.hits(&tester, area(4.0)));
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
        assert!(!fixture.hits(&tester, corner));
    }

    #[test]
    fn alpha_counts_from_the_threshold_up() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, flat(9), plain);
        let centre = HitArea::point(Vec2::splat(5.0));
        for (threshold, expected) in [(9, true), (10, false)] {
            let mut tester = HitTester::new(threshold, 1);
            tester.prepare_all(&fixture.model);
            assert_eq!(fixture.hits(&tester, centre), expected, "{threshold}");
        }
    }

    #[test]
    fn a_seam_between_triangles_is_drawn_once() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        let (min, max) = (Vec2::new(0.1, 0.3), Vec2::new(7.7, 3.9));
        fixture.part(&root, (min, max), flat(9), plain);
        // Twice would reach 18, and not at all would reach nothing.
        let mut once = HitTester::new(9, 1);
        let mut twice = HitTester::new(10, 1);
        once.prepare_all(&fixture.model);
        twice.prepare_all(&fixture.model);
        let mut puppet = Puppet::new(&fixture.model);
        puppet.compute_transforms();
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
        assert!(!fixture.hits(&tester, centre));
        tester.prepare(&fixture.model, 0);
        assert!(fixture.hits(&tester, centre));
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
        assert!(fixture.hits(&tester, HitArea::point(Vec2::splat(5.0))));
    }

    #[test]
    fn detail_keeps_fewer_texels_and_the_same_answer() {
        let mut fixture = Fixture::new();
        let root = fixture.root.clone();
        fixture.part(&root, UNIT, left_half(), plain);
        let mut tester = HitTester::new(10, 2);
        tester.prepare_all(&fixture.model);
        assert_eq!(tester.bytes(), 16);
        assert!(fixture.hits(&tester, HitArea::point(Vec2::new(2.0, 5.0))));
        assert!(!fixture.hits(&tester, HitArea::point(Vec2::new(8.0, 5.0))));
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
}
