use std::f64::consts::PI;

use catchlight_core::MaskMode;
use catchlight_core::formats::clm::{ClmBindingValues, ClmCells};
use glam::{DVec2, dvec2};

use super::body::Role;
use super::cloth::Cloth;
use super::layers::{Layer, Rect, Stack};
use super::parts::{Detail, PartMesh, mesh};
use super::tree::{Axis, Binding, Model, Param, cells, to_world};
use crate::clm::{Node, NodeKind, Part};
use crate::error::Result;
use crate::grid::{Grid, Rgba8};
use crate::layers::Blend;
use crate::ops::math::smoothstep;
use crate::ops::pil;

/// Bends the body, forward as it grows.
pub const CONTROL: Param = Param::new("body_pitch", -2.5, 3.6, 0.0);

const SHADE_COLOR: [u8; 3] = [46, 36, 57];
const SHADE_ROWS: (f64, f64) = (0.12, 0.92);
const SHADE_SIZE: usize = 256;

const WARP_BACK: [[f64; 5]; 18] = [
    [-0.0037, 0.0084, 0.0997, 0.1394, -0.075],
    [-0.0149, -0.002, 0.0703, 0.1074, -0.049],
    [-0.0085, 0.0026, 0.0825, 0.0911, -0.0317],
    [0.0014, 0.0011, 0.0629, 0.1139, -0.0345],
    [0.0135, -0.0026, 0.0242, 0.1663, -0.0628],
    [0.0318, -0.0059, -0.0034, 0.2142, -0.0817],
    [0.0553, -0.0168, -0.0541, 0.2686, -0.1061],
    [0.0637, -0.0066, -0.0008, 0.1794, -0.0619],
    [0.0828, 0.0035, -0.0218, 0.2, -0.0702],
    [0.1209, -0.046, -0.0093, 0.1985, -0.0949],
    [0.0747, -0.0299, -0.0097, 0.1162, -0.0428],
    [0.0304, -0.0198, -0.0064, 0.0536, 0.0085],
    [-0.0102, 0.0111, -0.005, 0.0647, -0.0282],
    [-0.009, 0.0167, -0.0021, 0.0451, -0.0212],
    [0.0076, 0.0039, -0.0016, 0.0326, -0.0066],
    [-0.0002, 0.0104, -0.0038, 0.0409, -0.0169],
    [-0.023, 0.012, 0.0, 0.0311, -0.0138],
    [-0.0103, 0.0207, 0.0018, -0.0166, 0.0029],
];

const WARP_FORWARD: [[f64; 5]; 18] = [
    [0.4398, -0.5226, 0.2425, -0.6162, 0.5696],
    [0.5127, -0.1417, 0.0642, 0.2304, -0.1604],
    [0.4939, -0.1845, 0.1628, -0.1439, 0.141],
    [0.4639, -0.0408, 0.1808, 0.027, -0.0109],
    [0.4482, -0.067, 0.2594, -0.1102, 0.0537],
    [0.3395, -0.016, 0.2354, -0.1078, 0.0569],
    [0.3821, -0.0064, 0.2437, -0.1268, 0.1043],
    [0.2886, 0.0415, 0.1843, -0.0788, 0.0721],
    [0.2207, 0.0723, 0.1775, -0.1165, 0.0921],
    [0.1592, 0.0349, 0.1587, -0.0941, 0.0726],
    [0.1055, 0.0572, 0.1216, -0.0842, 0.0566],
    [-0.0425, 0.0806, 0.0958, -0.0157, 0.0063],
    [-0.0288, 0.0322, 0.0632, 0.0075, 0.0009],
    [-0.0244, 0.0282, 0.0482, -0.0124, 0.0094],
    [-0.0615, 0.0281, 0.0398, -0.0361, 0.0297],
    [-0.0551, 0.0225, 0.0168, 0.0004, 0.0019],
    [-0.0701, 0.0175, 0.0043, 0.016, -0.0142],
    [-0.0392, 0.012, -0.0261, 0.0474, -0.0404],
];

const SHADE_BACK: [[f64; 3]; 18] = [
    [15.0, 0.0, -1.0],
    [-2.0, 8.0, 3.0],
    [10.0, -3.0, -2.0],
    [10.0, 5.0, -1.0],
    [-1.0, 4.0, 4.0],
    [2.0, -5.0, -6.0],
    [8.0, 16.0, 9.0],
    [2.0, 1.0, 0.0],
    [2.0, 2.0, 1.0],
    [4.0, -5.0, -3.0],
    [6.0, 8.0, 0.0],
    [0.0, 0.0, 1.0],
    [2.0, 1.0, -1.0],
    [2.0, 2.0, 0.0],
    [1.0, -2.0, -1.0],
    [3.0, -2.0, -1.0],
    [0.0, 0.0, -1.0],
    [3.0, 2.0, 0.0],
];

const SHADE_FORWARD: [[f64; 4]; 18] = [
    [1.0, -1.0, -1.0, 0.0],
    [3.0, 7.0, 4.0, 1.0],
    [4.0, -6.0, -8.0, -4.0],
    [9.0, 17.0, 11.0, 3.0],
    [49.0, -10.0, -19.0, -1.0],
    [24.0, -22.0, -9.0, 7.0],
    [102.0, -8.0, -14.0, 13.0],
    [158.0, 19.0, -26.0, 2.0],
    [186.0, 37.0, -16.0, 8.0],
    [144.0, 27.0, -16.0, 4.0],
    [183.0, 21.0, -25.0, 7.0],
    [174.0, 47.0, -13.0, 4.0],
    [179.0, 20.0, -20.0, 11.0],
    [154.0, 60.0, -16.0, -8.0],
    [90.0, 71.0, 25.0, 8.0],
    [60.0, -7.0, 1.0, 17.0],
    [-12.0, 4.0, -5.0, -8.0],
    [6.0, 1.0, 3.0, 3.0],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Back,
    Forward,
}

impl Direction {
    const fn name(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Forward => "forward",
        }
    }

    /// The share of the fitted lean played at the control's end. Leaning
    /// in further swells the chest past the hips.
    const fn travel(self) -> f64 {
        match self {
            Self::Back => 2.0 / 3.0,
            Self::Forward => 0.36,
        }
    }

    fn extent(self) -> f64 {
        match self {
            Self::Back => CONTROL.min,
            Self::Forward => CONTROL.max,
        }
    }

    const fn warp(self) -> &'static [[f64; 5]; 18] {
        match self {
            Self::Back => &WARP_BACK,
            Self::Forward => &WARP_FORWARD,
        }
    }

    fn shade(self) -> Rgba8 {
        match self {
            Self::Back => shade(&SHADE_BACK),
            Self::Forward => shade(&SHADE_FORWARD),
        }
    }
}

fn spline<const N: usize>(x: f64, table: &[[f64; N]]) -> [f64; N] {
    let t = x.clamp(0.0, 1.0) * (table.len() - 3) as f64;
    let first = (t as usize).min(table.len() - 4);
    let f = t - first as f64;
    let weights = [
        (1.0 - f).powi(3),
        3.0 * f.powi(3) - 6.0 * f.powi(2) + 4.0,
        -3.0 * f.powi(3) + 3.0 * f.powi(2) + 3.0 * f + 1.0,
        f.powi(3),
    ];
    let rows = || table[first..].iter().zip(weights);
    std::array::from_fn(|c| rows().map(|(row, weight)| row[c] * weight / 6.0).sum())
}

fn warp(p: DVec2, direction: Direction) -> DVec2 {
    let across = p.x.abs().min(1.0);
    let [x1, x3, y0, y2, y4] = spline(p.y, direction.warp());
    let side = if p.x == 0.0 { 0.0 } else { p.x.signum() };
    dvec2(
        (x1 * across + x3 * across.powi(3)) * side,
        y0 + y2 * across.powi(2) + y4 * across.powi(4),
    )
}

fn shade<const N: usize>(table: &[[f64; N]]) -> Rgba8 {
    let edge = [[0.0; N]; 3];
    let table = [&edge, table, &edge].concat();
    let texel = |i: usize| (i as f64 + 0.5) / SHADE_SIZE as f64;
    let (top, bottom) = SHADE_ROWS;
    let rows: Vec<[f64; N]> = (0..SHADE_SIZE)
        .map(|y| spline((texel(y) - top) / (bottom - top), &table))
        .collect();
    Grid::from_fn(SHADE_SIZE, SHADE_SIZE, |y, x| {
        let angle = PI * (2.0 * (2.0 * texel(x) - 1.0).abs()).min(1.0);
        let waves = rows[y].iter().enumerate();
        let alpha: f64 = waves.map(|(n, v)| v * (angle * n as f64).cos()).sum();
        let [r, g, b] = SHADE_COLOR;
        [r, g, b, alpha.clamp(0.0, 255.0).round_ties_even() as u8]
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub centre: f64,
    pub top: f64,
    pub half_width: f64,
    pub height: f64,
    pub planted: f64,
}

impl Fit {
    #[must_use]
    pub fn from_garments(shirt: Option<Rect>, lower: Option<Rect>, ankle: f64) -> Option<Self> {
        let (shirt, lower) = (shirt?, lower?);
        let torso = lower.y0 - shirt.y0;
        if torso <= 0.0
            || lower.y0 > shirt.y1
            || torso < 0.15 * shirt.w()
            || !(lower.x0..=lower.x1).contains(&shirt.cx())
        {
            return None;
        }
        let height = torso / 0.485;
        let top = shirt.y0 - 0.09 * height;
        Some(Self {
            centre: shirt.cx(),
            top,
            half_width: shirt.w() * 0.94,
            height,
            planted: ankle.min(top + 1.22 * height),
        })
    }

    const fn size(&self) -> DVec2 {
        dvec2(self.half_width, self.height)
    }

    fn material(&self, p: DVec2) -> DVec2 {
        (p - dvec2(self.centre, self.top)) / self.size()
    }

    fn displacement(&self, p: DVec2, direction: Direction) -> DVec2 {
        let fade = smoothstep((self.planted - p.y) / (0.23 * self.height));
        warp(self.material(p), direction) * self.size() * fade
    }

    #[must_use]
    pub fn posed(&self, points: &[DVec2], pitch: f64, role: Role<'_>) -> Vec<DVec2> {
        let direction = if pitch > 0.0 {
            Direction::Forward
        } else {
            Direction::Back
        };
        let amount = direction.travel() * (pitch / direction.extent()).clamp(0.0, 1.0);
        let moved = |p: DVec2| self.displacement(p, direction);
        let collar = dvec2(self.centre, self.top + 0.082 * self.height);
        let span = 0.21 * self.half_width;
        let centre = moved(collar);
        let scale = 0.62 * (moved(collar + dvec2(span, 0.0)).x - centre.x) / span;
        let head = |p: DVec2| centre + (p - collar) * scale;
        let torso = |p: DVec2| {
            let neck = (collar.y + 0.046 * self.height - p.y) / (0.096 * self.height);
            moved(p).lerp(head(p), smoothstep(neck))
        };
        let delta = |p: DVec2| match role {
            Role::Head => head(p),
            Role::Torso => torso(p),
            Role::Arm(arm) => {
                let hanging = moved(arm.root) + (p - arm.root) * (0.18 * scale);
                torso(p).lerp(hanging, arm.free(p, 0.16))
            }
        };
        points.iter().map(|&p| p + amount * delta(p)).collect()
    }

    pub fn shade(
        &self,
        model: &mut Model,
        stack: &Stack,
        cloth: &Cloth,
        textures: &mut Vec<Vec<u8>>,
    ) -> Result<()> {
        let mut hosts: Vec<(usize, &Layer)> = Vec::new();
        for (index, node) in model.nodes.iter().enumerate() {
            let layer = stack.layers.iter().find(|layer| layer.name == node.name);
            if let (NodeKind::Part(part), Some(layer)) = (&node.kind, layer)
                && matches!(&*layer.tag, "topwear" | "bottomwear")
                && layer.opacity != 0.0
                && part.masks.is_empty()
                && cloth.find(&layer.name).is_none()
            {
                hosts.push((index, layer));
            }
        }
        if hosts.is_empty() {
            return Ok(());
        }
        // The loose pieces lie right over what they were cut from, so one
        // shadow falls on them all.
        let wholes: Vec<_> = hosts
            .iter()
            .map(|(host, layer)| {
                let (whole, pieces) = cloth.cut_from(&layer.name)?;
                let named = |name: &str| model.nodes.iter().position(|node| node.name == name);
                let on = pieces.into_iter().filter_map(named);
                let on: Vec<usize> = std::iter::once(*host).chain(on).collect();
                let mut mesh = mesh(whole, Detail::Body);
                for p in &mut mesh.verts {
                    *p = to_world(*p, stack.world);
                }
                Some((mesh, on))
            })
            .collect();
        for direction in [Direction::Back, Direction::Forward] {
            let texture = textures.len();
            textures.push(pil::encode_png(&direction.shade())?);
            for (&(host, layer), whole) in hosts.iter().zip(&wholes) {
                if let Some(mut shadow) = self.shadow(host, &model.nodes[host], layer, texture) {
                    if let (Some((mesh, on)), NodeKind::Part(part)) = (whole, &mut shadow.kind) {
                        part.mesh = self.shaded(mesh, layer);
                        part.masks = on.iter().map(|&on| (on, MaskMode::Mask)).collect();
                        let front = on.iter().map(|&on| model.nodes[on].z_order);
                        shadow.z_order = front.fold(f64::NEG_INFINITY, f64::max) + 0.1;
                    }
                    model.nodes.push(Node {
                        name: format!("{} pitch {}", layer.name, direction.name()),
                        ..shadow
                    });
                    bind_shadow(model, host, direction);
                }
            }
        }
        Ok(())
    }

    /// `mesh` over `layer` with its shade in place of the paint.
    fn shaded(&self, mesh: &PartMesh, layer: &Layer) -> PartMesh {
        let [x, y, w, h] = layer.place;
        let mut mesh = mesh.clone();
        for uv in &mut mesh.uvs {
            *uv = self.material(*uv * dvec2(w, h) + dvec2(x, y));
            uv.x = f64::midpoint(uv.x, 1.0);
        }
        mesh
    }

    fn shadow(&self, host: usize, node: &Node, layer: &Layer, texture: usize) -> Option<Node> {
        let NodeKind::Part(part) = &node.kind else {
            return None;
        };
        Some(Node {
            kind: NodeKind::Part(Part {
                mesh: self.shaded(&part.mesh, layer),
                albedo: texture,
                opacity: part.opacity,
                blend: Blend::Multiply,
                masks: vec![(host, MaskMode::Mask)],
            }),
            id: None,
            z_order: node.z_order + 0.1,
            ..node.clone()
        })
    }
}

fn bind_shadow(model: &mut Model, host: usize, direction: Direction) {
    let node = model.nodes.len() - 1;
    let follows = |b: &&Binding| {
        let values = &b.values;
        b.node == host
            && matches!(
                values,
                ClmBindingValues::Deform(_) | ClmBindingValues::Opacity(_)
            )
    };
    let follow: Vec<Binding> = model.bindings.iter().filter(follows).cloned().collect();
    model
        .bindings
        .extend(follow.into_iter().map(|b| Binding { node, ..b }));
    let axes = vec![Axis::new(&CONTROL, [CONTROL.min, 0.0, CONTROL.max])];
    let opacity: ClmCells<f32> = cells(&axes, |x, _| {
        if axes[0].keys[x] == direction.extent() {
            direction.travel() as f32
        } else {
            0.0
        }
    });
    model.bindings.push(Binding {
        node,
        axes,
        values: ClmBindingValues::Opacity(opacity),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::parts::lattice;
    use crate::rig::tree::{Group, Part as Piece, flatten};
    use crate::rig::{parts::PartMesh, tree::Deform};

    const CENTRE: f64 = 500.0;
    const HALF: f64 = 188.0;
    const HEIGHT: f64 = 400.0;
    const SHIRT: Rect = Rect::new(CENTRE - 100.0, 200.0, CENTRE + 100.0, 420.0);

    fn lower(y: f64) -> Rect {
        Rect::new(CENTRE - 80.0, y, CENTRE + 80.0, 600.0)
    }

    fn fit() -> Fit {
        Fit::from_garments(Some(SHIRT), Some(lower(200.0 + 0.485 * HEIGHT)), 900.0).unwrap()
    }

    #[test]
    fn a_lean_is_symmetric_and_never_folds() {
        let (cols, rows) = (64, 180);
        let bounds = Rect::new(CENTRE - HALF, 170.0, CENTRE + HALF, 900.0);
        let (points, _, _) = lattice(&bounds, cols, rows, &[]);
        let cell = bounds.w() / cols as f64 * bounds.h() / rows as f64;
        for pitch in [CONTROL.min, CONTROL.max] {
            let posed = fit().posed(&points, pitch, Role::Torso);
            let at = |row: usize, column: usize| posed[row * (cols + 1) + column];
            for row in 0..=rows {
                for column in 0..=cols {
                    let (p, q) = (at(row, column), at(row, cols - column));
                    assert!((p - dvec2(2.0 * CENTRE - q.x, q.y)).length() < 1e-9);
                    if row < rows && column < cols {
                        let across = at(row, column + 1) - p;
                        let down = at(row + 1, column) - p;
                        assert!(across.perp_dot(down) > 0.25 * cell);
                    }
                }
            }
            let feet = points.len() - cols - 1;
            assert_eq!(posed[feet..], points[feet..]);
        }
    }

    #[test]
    fn a_full_bow_keeps_the_chest_within_reach_of_the_hips() {
        let width = |pitch: f64, y: f64| {
            let edges = [dvec2(SHIRT.x0, y), dvec2(SHIRT.x1, y)];
            let posed = fit().posed(&edges, pitch, Role::Torso);
            posed[1].x - posed[0].x
        };
        let chest = SHIRT.y0 + 0.2 * SHIRT.h();
        let swell = width(CONTROL.max, chest) / width(0.0, chest);
        assert!((1.05..1.2).contains(&swell), "{swell}");
    }

    #[test]
    fn the_head_and_arms_stay_rigid_through_a_lean() {
        let arm = crate::rig::body::Arm {
            root: dvec2(600.0, 240.0),
            length: 200.0,
            seam: None,
        };
        let points = [arm.root, dvec2(600.0, 300.0), dvec2(610.0, 400.0)];
        let posed = fit().posed(&points, CONTROL.max, Role::Arm(&arm));
        let torso = fit().posed(&points, CONTROL.max, Role::Torso);
        assert_eq!(posed[0], torso[0]);
        let step = posed[2] - posed[1];
        assert!(step.angle_to(dvec2(10.0, 100.0)).abs() < 1e-12);
        let head = fit().posed(&points, CONTROL.min, Role::Head);
        assert!((head[1] - head[0]).x.abs() < 1e-9);
    }

    #[test]
    fn the_shade_fades_out() {
        for direction in [Direction::Back, Direction::Forward] {
            let alpha = direction.shade().alpha();
            assert!(alpha.data().iter().any(|&a| a > 0));
            for y in 0..SHADE_SIZE {
                let row = alpha.row(y);
                assert!(row.iter().eq(row.iter().rev()));
                let edge = !(30..SHADE_SIZE - 20).contains(&y);
                assert!(!edge || row.iter().all(|&a| a == 0));
            }
        }
    }

    #[test]
    fn a_lean_needs_overlapping_garments() {
        assert_eq!(Fit::from_garments(Some(SHIRT), None, 900.0), None);
        assert_eq!(Fit::from_garments(None, Some(SHIRT), 900.0), None);
        for y in [190.0, 210.0, 430.0] {
            assert_eq!(Fit::from_garments(Some(SHIRT), Some(lower(y)), 900.0), None);
        }
        let beside = Rect::new(CENTRE + 10.0, 394.0, CENTRE + 80.0, 600.0);
        assert_eq!(Fit::from_garments(Some(SHIRT), Some(beside), 900.0), None);
    }

    #[test]
    fn each_garment_gets_a_shade_for_each_direction() {
        let image = Rgba8::new(4, 4, [9, 9, 9, 255]);
        let place = [SHIRT.x0, SHIRT.y0, SHIRT.w(), SHIRT.h()];
        let shirt = Layer::new("topwear", place, image.clone());
        let stack = Stack::new(
            dvec2(1000.0, 1000.0),
            vec![Layer::new("neck", place, image), shirt],
        );
        let piece = |layer| {
            let (verts, uvs, tris) = lattice(&SHIRT, 1, 1, &[]);
            let mut piece = Piece::new(layer, PartMesh { verts, uvs, tris });
            let axes = [Axis::new(&CONTROL, [CONTROL.min, 0.0, CONTROL.max])];
            piece.deforms.push(Deform::each(axes, |p, v| p + v[0]));
            piece.into()
        };
        let children = stack.layers.iter().map(piece).collect();
        let root = Group::new("Body", [], (1, 1), children);
        let mut model = flatten(&root, &stack).unwrap();
        let mut textures = vec![Vec::new(); 2];
        fit()
            .shade(&mut model, &stack, &Cloth::default(), &mut textures)
            .unwrap();
        assert_eq!((textures.len(), model.nodes.len()), (4, 6));
        let shadow = &model.nodes[5];
        assert_eq!(shadow.name, "topwear pitch forward");
        assert_eq!((shadow.parent, shadow.z_order), (Some(1), 0.1));
        let NodeKind::Part(part) = &shadow.kind else {
            unreachable!()
        };
        assert_eq!((part.albedo, part.blend), (3, Blend::Multiply));
        assert_eq!(part.masks, [(3, MaskMode::Mask)]);
        assert!((part.mesh.uvs[0].x + part.mesh.uvs[1].x - 1.0).abs() < 1e-12);
        let [follow, fade] = &model.bindings[4..] else {
            unreachable!()
        };
        assert_eq!((follow.node, fade.node), (5, 5));
        assert_eq!(follow.values, model.bindings[1].values);
        let ClmBindingValues::Opacity(opacity) = &fade.values else {
            unreachable!()
        };
        let opacity: Vec<f32> = opacity.cells.iter().map(|cell| cell.value).collect();
        assert_eq!(opacity, [0.0, 0.0, 0.36]);
    }
}
