//! Evaluating a model's bindings at a pose.

use std::collections::HashMap;

use crate::deform::add_cells;
use crate::id::ParamId;
use crate::interpolate::{Keys, normalize, read_cells, read_value};
use crate::points::LANES;

use super::{BindingKey, DenseGrid, Model};

/// A param the pose does not mention reads its default.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pose(HashMap<ParamId, f32>);

impl Pose {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A non-finite `value` is ignored: the param keeps what it had.
    pub fn set(&mut self, param: ParamId, value: f32) {
        if !value.is_finite() {
            return;
        }
        self.0.insert(param, value);
    }

    #[must_use]
    pub fn get(&self, param: &ParamId) -> Option<f32> {
        self.0.get(param).copied()
    }

    pub fn remove(&mut self, param: &ParamId) {
        self.0.remove(param);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&ParamId, f32)> {
        self.0.iter().map(|(k, &v)| (k, v))
    }
}

impl FromIterator<(ParamId, f32)> for Pose {
    fn from_iter<T: IntoIterator<Item = (ParamId, f32)>>(iter: T) -> Self {
        Self(iter.into_iter().filter(|(_, v)| v.is_finite()).collect())
    }
}

impl Model {
    pub fn eval_scalar(&self, key: &BindingKey, pose: &Pose) -> Option<f32> {
        let DenseGrid::Scalar(cells) = self.binding_dense(key)? else {
            return None;
        };
        let (width, x, y) = self.keys_at(key, cells.len(), pose)?;
        Some(read_value(cells, width, &x, &y))
    }

    /// Flat `[dx, dy, …]`.
    pub fn eval_deform(&self, key: &BindingKey, pose: &Pose) -> Option<Vec<f32>> {
        let DenseGrid::Deform(cells) = self.binding_dense(key)? else {
            return None;
        };
        let (width, x, y) = self.keys_at(key, cells.len(), pose)?;
        let mut shares = Vec::new();
        read_cells(width, &x, &y, |cell, share| {
            shares.extend(cells.moving(cell).map(|cell| (share, cell)));
        });
        let mut sum = vec![glam::Vec2::ZERO; cells.vertex_count().next_multiple_of(LANES)];
        add_cells(&mut sum, &shares);
        sum.truncate(cells.vertex_count());
        Some(bytemuck::cast_slice(&sum).to_vec())
    }

    /// The keys that a pose reads of a binding's grid of so many cells, after
    /// the grid's width.
    fn keys_at(&self, key: &BindingKey, cells: usize, pose: &Pose) -> Option<(usize, Keys, Keys)> {
        let (axis_x, axis_y) = self.binding_axes(key).ok()?;
        let (width, height) = (axis_x.len(), axis_y.len());
        if width == 0 || height == 0 || cells < width * height {
            return None;
        }
        let mode = self.binding(key)?.interpolate_mode();
        let find = |param: &ParamId, axis: &[f32]| {
            let p = self.param(param)?;
            let value = pose.get(param).unwrap_or(p.default);
            let neutral_output = value == 0. && self.response_owner(param).is_some();
            let normalized = normalize(value, p.min, p.max);
            Some(Keys::find(axis, normalized, neutral_output, mode))
        };
        let x = find(key.params.x(), &axis_x)?;
        let y = match key.params.y() {
            Some(param) => find(param, &axis_y)?,
            None => Keys::FIRST,
        };
        Some((width, x, y))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::formats::clm::{ClmIndices, ClmMesh};
    use crate::id::{Name, SeededHex};
    use crate::model::{
        BindingParams, BindingTarget, ModelNode, ModelNodeKind, ModelParam, ModelPart, ScalarTarget,
    };

    #[test]
    fn a_pose_takes_no_value_that_is_not_a_number() {
        let [kept, never] = ["kept", "never"].map(|id| ParamId::new(id).unwrap());
        let mut pose = Pose::new();
        pose.set(kept.clone(), 0.5);
        pose.set(kept.clone(), f32::NAN);
        pose.set(never.clone(), f32::INFINITY);
        assert_eq!((pose.get(&kept), pose.get(&never)), (Some(0.5), None));
        let collected: Pose = std::iter::once((kept, f32::NAN)).collect();
        assert_eq!(collected, Pose::new());
    }

    pub(super) fn fixture() -> (Model, BindingKey, ParamId, ParamId) {
        let mut hex = SeededHex::new(13);
        let mut model = Model::new();
        let root = model.root().unwrap().clone();
        let node = model
            .add_node(
                &root,
                ModelNode::new(
                    "part",
                    ModelNodeKind::Part(ModelPart::new(ClmMesh {
                        verts: vec![0.0, 0.0, 1.0, 0.0],
                        uvs: vec![0.0; 4],
                        indices: ClmIndices::U16(Vec::new()),
                        origin: [0.0, 0.0],
                    })),
                ),
                &mut hex,
            )
            .unwrap();
        let mut add = |name: &str, model: &mut Model| {
            model
                .add_param(
                    ModelParam {
                        name: Name::truncated(name),
                        min: 0.0,
                        max: 1.0,
                        default: 0.0,
                    },
                    &mut hex,
                )
                .unwrap()
        };
        let x = add("head.x", &mut model);
        let y = add("head.y", &mut model);
        let key = BindingKey::pair(x.clone(), y.clone(), node, BindingTarget::Deform);
        model
            .add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]; 2])
            .unwrap();
        (model, key, x, y)
    }

    fn pose(x: (&ParamId, f32), y: (&ParamId, f32)) -> Pose {
        [(x.0.clone(), x.1), (y.0.clone(), y.1)]
            .into_iter()
            .collect()
    }

    #[test]
    fn a_two_param_deform_binding_is_bilinear_over_its_grid() {
        let (mut model, key, x, y) = fixture();
        model
            .set_deform_vertices(&key, [0, 0], vec![0.0, 0.0, 0.0, 0.0])
            .unwrap();
        model
            .set_deform_vertices(&key, [2, 0], vec![10.0, 0.0, 10.0, 0.0])
            .unwrap();
        model
            .set_deform_vertices(&key, [0, 2], vec![0.0, 20.0, 0.0, 20.0])
            .unwrap();
        model
            .set_deform_vertices(&key, [2, 2], vec![10.0, 20.0, 10.0, 20.0])
            .unwrap();

        assert_eq!(
            model
                .eval_deform(&key, &pose((&x, 1.0), (&y, 0.0)))
                .unwrap(),
            vec![10.0, 0.0, 10.0, 0.0],
        );
        assert_eq!(
            model
                .eval_deform(&key, &pose((&x, 0.0), (&y, 1.0)))
                .unwrap(),
            vec![0.0, 20.0, 0.0, 20.0],
        );
        let mid = model
            .eval_deform(&key, &pose((&x, 0.5), (&y, 0.5)))
            .unwrap();
        assert!((mid[0] - 5.0).abs() < 1e-5, "{mid:?}");
        assert!((mid[1] - 10.0).abs() < 1e-5, "{mid:?}");
    }

    #[test]
    fn each_param_drives_its_own_axis() {
        let (mut model, key, x, y) = fixture();
        model.reset_binding_key(&key, [0, 0]).unwrap();
        model
            .set_deform_vertices(&key, [2, 0], vec![4.0, 0.0, 0.0, 0.0])
            .unwrap();
        let only_x = model
            .eval_deform(&key, &pose((&x, 1.0), (&y, 0.0)))
            .unwrap();
        let only_y = model
            .eval_deform(&key, &pose((&x, 0.0), (&y, 1.0)))
            .unwrap();
        assert!((only_x[0] - 4.0).abs() < 1e-5, "{only_x:?}");
        assert!(only_y[0].abs() < 1e-5, "{only_y:?}");
    }

    #[test]
    fn a_one_param_scalar_binding_is_linear() {
        let (mut model, _, x, _) = fixture();
        let node = model
            .nodes_in_order()
            .into_iter()
            .find(|id| Some(id) != model.root())
            .unwrap();
        let key = BindingKey::new(x.clone(), node, BindingTarget::Scalar(ScalarTarget::ZOrder));
        model
            .add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]])
            .unwrap();
        model.set_binding_key(&key, [0, 0], -2.0).unwrap();
        model.set_binding_key(&key, [2, 0], 6.0).unwrap();
        assert!(matches!(key.params, BindingParams::One(_)));

        let at = |v: f32| {
            model
                .eval_scalar(&key, &std::iter::once((x.clone(), v)).collect())
                .unwrap()
        };
        assert!((at(0.0) + 2.0).abs() < 1e-5);
        assert!((at(1.0) - 6.0).abs() < 1e-5);
        assert!((at(0.5) - 2.0).abs() < 1e-5, "{}", at(0.5));
        assert!(at(0.25).abs() < 1e-5, "{}", at(0.25));
    }
}

#[cfg(test)]
mod memo_tests {
    use super::tests::*;
    use super::*;
    use crate::formats::clm::{ClmIndices, ClmMesh};
    use crate::model::DenseGrid;

    /// The memo must be invalidated by authored cells, key positions, and the
    /// mesh a deform's identity is sized to.
    #[test]
    fn the_dense_grid_is_rebuilt_when_what_it_came_from_moves() {
        let (mut model, key, x, _) = fixture();
        model.reset_binding_key(&key, [0, 0]).unwrap();
        model
            .set_deform_vertices(&key, [2, 0], vec![4.0, 0.0, 0.0, 0.0])
            .unwrap();
        let at = |m: &Model| m.eval_deform(&key, &std::iter::once((x.clone(), 0.25)).collect());

        let before = at(&model).unwrap();
        assert_eq!(at(&model).unwrap(), before, "a second read is the memo");

        model
            .set_deform_vertices(&key, [1, 0], vec![9.0, 0.0, 0.0, 0.0])
            .unwrap();
        let after_cell = at(&model).unwrap();
        assert_ne!(after_cell, before, "the new keypoint reached the grid");

        model.key_move(&key, &x, 1, 0.9).unwrap();
        assert_ne!(at(&model).unwrap(), after_cell, "moving the key re-derived");

        let node = key.node.clone();
        model
            .set_node_mesh(
                &node,
                ClmMesh {
                    verts: vec![0.0, 0.0, 1.0, 0.0, 2.0, 0.0],
                    uvs: vec![0.0; 6],
                    indices: ClmIndices::U16(Vec::new()),
                    origin: [0.0, 0.0],
                },
            )
            .unwrap();
        assert_eq!(
            at(&model).unwrap().len(),
            6,
            "the grid follows the new vertex count",
        );
    }

    #[test]
    fn a_snapshot_keeps_the_grid_it_was_taken_with() {
        let (mut model, key, x, _) = fixture();
        model.reset_binding_key(&key, [0, 0]).unwrap();
        model
            .set_deform_vertices(&key, [2, 0], vec![4.0, 0.0, 0.0, 0.0])
            .unwrap();
        let pose: Pose = std::iter::once((x, 1.0)).collect();
        let snapshot = model.clone();
        let before = snapshot.eval_deform(&key, &pose).unwrap();

        model
            .set_deform_vertices(&key, [2, 0], vec![-4.0, 0.0, 0.0, 0.0])
            .unwrap();

        assert_eq!(snapshot.eval_deform(&key, &pose).unwrap(), before);
        assert_eq!(
            model.eval_deform(&key, &pose).unwrap(),
            vec![-4.0, 0.0, 0.0, 0.0],
        );
    }

    #[test]
    fn an_unauthored_binding_derives_the_identity_grid() {
        let (mut model, key, _, _) = fixture();
        model.add_binding(&key).unwrap();
        match model.binding_dense(&key).unwrap() {
            DenseGrid::Deform(cells) => {
                assert_eq!(cells.len(), 9);
                assert!(cells.iter().all(|c| c == [glam::Vec2::ZERO; 2]));
            }
            DenseGrid::Scalar(_) => panic!("a deform binding derives a deform grid"),
        }
    }
}
