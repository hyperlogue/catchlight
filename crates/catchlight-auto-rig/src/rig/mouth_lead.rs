//! How far the mouth leads the eyes in a turn of the head. The rig puts it
//! where the head takes it, and a person can tune that.

use catchlight_core::formats::clm::ClmMesh;
use catchlight_core::{BindingKey, BindingTarget, Model, ModelError, NodeId, ParamId};
use glam::DVec2;

use super::layers::{Rect, SOLID};
use crate::error::Result;
use crate::ops::math::{argmax, argmin};
use crate::ops::mesh::barycentric;
use crate::rigmeasure::{Geometry, geometry, textured};

pub(super) const MOUTH: &str = "mg-mouth";
/// How far tuning can move it, in face widths.
pub(super) const MAX_FACE_SHARE: f64 = 0.06;
/// The most lead on offer where the head itself gives less.
const MOST: f64 = 0.2;
const FIT: f64 = 0.005;

struct Landmarks {
    eyes: Vec<NodeId>,
    lips: Vec<NodeId>,
    nose: NodeId,
    face: NodeId,
    yaw: ParamId,
}

impl Landmarks {
    fn new(model: &Model) -> Result<Self> {
        let node = |id: &str| NodeId::new(id).map_err(ModelError::from);
        let mut eyes = vec![node("irides-l")?, node("irides-r")?];
        eyes.retain(|id| model.node(id).is_some());
        // Lips drawn as nothing but their line leave the lower one bare.
        let mut lips = vec![node("mouth-upper")?, node("mouth-lower")?];
        let drawn = |id: &NodeId| model.node_mesh(id).map_or(0, ClmMesh::vertex_count) > 0;
        lips.retain(drawn);
        Ok(Self {
            eyes,
            lips,
            nose: node("nose")?,
            face: node("face")?,
            yaw: ParamId::new("head_yaw").map_err(ModelError::from)?,
        })
    }

    fn nodes(&self) -> impl Iterator<Item = &NodeId> {
        let features = self.eyes.iter().chain(&self.lips);
        features.chain([&self.nose, &self.face])
    }

    fn pose(&self, model: &Model, yaw: f64) -> Result<Geometry> {
        geometry(model, &[(&self.yaw, yaw)], self.nodes())
    }
}

#[derive(Debug, Clone, Copy)]
struct Travel {
    eyes: [f64; 2],
    mouth: f64,
}

impl Travel {
    const fn eye(&self) -> f64 {
        f64::midpoint(self.eyes[0], self.eyes[1])
    }

    const fn ratio(&self) -> f64 {
        self.mouth / self.eye()
    }
}

fn reliable<'a>(mut travel: impl Iterator<Item = &'a Travel>, width: f64) -> bool {
    travel.all(|travel| {
        let [a, b] = travel.eyes;
        a.min(b) > 0.01 * width && a.min(b) >= 0.6 * a.max(b)
    })
}

struct Turn {
    marks: Landmarks,
    key: BindingKey,
    keys: Vec<f64>,
    width: f64,
    rest: Geometry,
    travel: Vec<(f64, Travel)>,
}

fn measure_travel(
    model: &Model,
    marks: &Landmarks,
    rest: &Geometry,
    pose: &Geometry,
    yaw: f64,
) -> Result<Travel> {
    let moved = |pose: &Geometry, id: &NodeId, yaw: f64| {
        let [from, to] = [rest, pose].map(|geometry| Rect::of(&geometry[id]).cx());
        (to - from) * yaw.signum()
    };
    let eyes = match &marks.eyes[..] {
        [left, right] => [left, right].map(|id| moved(pose, id, yaw)),
        // The hidden eye travels as this one does in the opposite turn.
        eyes => {
            let mirrored = marks.pose(model, -yaw)?;
            [(pose, yaw), (&mirrored, -yaw)].map(|(pose, yaw)| moved(pose, &eyes[0], yaw))
        }
    };
    let lips = marks.lips.iter().map(|id| moved(pose, id, yaw));
    Ok(Travel {
        eyes,
        mouth: lips.sum::<f64>() / marks.lips.len() as f64,
    })
}

/// How the features travel in a turn, if that can be told for sure.
fn measure(model: &Model) -> Result<Option<Turn>> {
    let marks = Landmarks::new(model)?;
    let missing = marks.nodes().any(|id| model.node(id).is_none());
    if marks.eyes.is_empty() || marks.lips.is_empty() || missing {
        return Ok(None);
    }
    let pitch = ParamId::new("head_pitch").map_err(ModelError::from)?;
    let mouth = NodeId::new(MOUTH).map_err(ModelError::from)?;
    let key = BindingKey::pair(marks.yaw.clone(), pitch, mouth, BindingTarget::Deform);
    let Some(binding) = model.binding(&key) else {
        return Ok(None);
    };
    let positions = binding.key_positions()[0].iter();
    let keys: Vec<f64> = positions.map(|&x| 60.0 * f64::from(x) - 30.0).collect();
    let ends = keys.first() == Some(&-30.0) && keys.last() == Some(&30.0);
    if !ends || !keys.contains(&0.0) {
        return Ok(None);
    }
    let rest = marks.pose(model, 0.0)?;
    let bounds = |id: &NodeId| Rect::of(&rest[id]);
    let middle =
        |ids: &[NodeId]| ids.iter().map(|id| bounds(id).cy()).sum::<f64>() / ids.len() as f64;
    let (face, nose) = (bounds(&marks.face), bounds(&marks.nose));
    let (chin, lip, eye) = (face.y0, middle(&marks.lips), middle(&marks.eyes));
    let ordered = chin < lip && lip < nose.cy() && nose.cy() < eye;
    if !ordered || face.w() <= 0.0 {
        return Ok(None);
    }
    let mut travel = Vec::new();
    for &yaw in keys.iter().filter(|&&yaw| yaw != 0.0) {
        let pose = marks.pose(model, yaw)?;
        let moved = measure_travel(model, &marks, &rest, &pose, yaw)?;
        travel.push((yaw, moved));
    }
    if !reliable(travel.iter().map(|row| &row.1), face.w())
        || travel.iter().any(|(_, travel)| travel.ratio() <= 0.0)
    {
        return Ok(None);
    }
    Ok(Some(Turn {
        key,
        keys,
        width: face.w(),
        travel,
        rest,
        marks,
    }))
}

fn shift(model: &mut Model, turn: &Turn, shifts: &[f64]) -> Result<()> {
    let cells = model.binding(&turn.key);
    let cells = cells.and_then(|binding| binding.values().deform_cells());
    for cell in cells.unwrap_or_default().to_vec() {
        let yaw = turn.keys[cell.x as usize];
        let Some(at) = turn.travel.iter().position(|row| row.0 == yaw) else {
            continue;
        };
        let mut offsets = cell.value;
        for [x, _] in offsets.as_chunks_mut::<2>().0 {
            *x = (f64::from(*x) + shifts[at]) as f32;
        }
        model.set_deform_vertices(&turn.key, [cell.x, cell.y], offsets)?;
    }
    Ok(())
}

fn on_face(model: &Model, marks: &Landmarks, poses: &[Geometry]) -> Result<bool> {
    let (mesh, alpha) = textured(model, &marks.face)?;
    let size = DVec2::new(alpha.w() as f64, alpha.h() as f64);
    let painted = |hit: &Option<(usize, [f64; 3])>| {
        let Some((triangle, weights)) = hit else {
            return false;
        };
        let corners = mesh.tris[*triangle].map(|i| mesh.uvs[i]);
        let uv: DVec2 = corners.iter().zip(weights).map(|(&uv, &w)| w * uv).sum();
        if uv.min_element() < 0.0 || uv.max_element() > 1.0 {
            return false;
        }
        let texel = (uv * size).min(size - 1.0);
        f64::from(alpha[(texel.y as usize, texel.x as usize)]) / 255.0 >= SOLID
    };
    Ok(poses.iter().all(|pose| {
        let lips: Vec<DVec2> = marks
            .lips
            .iter()
            .flat_map(|id| &pose[id])
            .copied()
            .collect();
        let xs: Vec<f64> = lips.iter().map(|p| p.x).collect();
        let (low, high) = (lips[argmin(&xs)], lips[argmax(&xs)]);
        let points = [low, high, low.midpoint(high)];
        let hits = barycentric(&points, &pose[&marks.face], &mesh.tris);
        hits.iter().all(painted)
    }))
}

/// Whether the mouth leads by `lead`, if given, and stays on the face, at the
/// keys of the turn and halfway between.
fn holds(model: &Model, turn: &Turn, lead: Option<f64>) -> Result<bool> {
    let between = turn
        .keys
        .windows(2)
        .map(|pair| f64::midpoint(pair[0], pair[1]));
    let mut travel = Vec::new();
    let mut poses = Vec::new();
    for yaw in between.chain(turn.travel.iter().map(|row| row.0)) {
        let pose = turn.marks.pose(model, yaw)?;
        travel.push(measure_travel(model, &turn.marks, &turn.rest, &pose, yaw)?);
        poses.push(pose);
    }
    let close = |t: &Travel| lead.is_none_or(|lead| (t.ratio() - 1.0 - lead).abs() <= FIT);
    Ok(reliable(travel.iter(), turn.width)
        && travel.iter().all(close)
        && on_face(model, &turn.marks, &poses)?)
}

/// How much farther than the eyes the mouth can travel, as a share of their
/// way.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LeadRange {
    pub min: f64,
    pub default: f64,
    pub max: f64,
}

impl Turn {
    fn lead(&self) -> f64 {
        let ratios = self.travel.iter().map(|(_, travel)| travel.ratio());
        ratios.sum::<f64>() / self.travel.len() as f64 - 1.0
    }

    /// `model` with the mouth leading by `lead` at every key.
    fn at(&self, model: &Model, lead: f64) -> Result<Option<Model>> {
        let shift_of = |(yaw, t): &(f64, Travel)| yaw.signum() * ((1.0 + lead) * t.eye() - t.mouth);
        let shifts: Vec<_> = self.travel.iter().map(shift_of).collect();
        let far = |d: &f64| !d.is_finite() || d.abs() > MAX_FACE_SHARE * self.width;
        if shifts.iter().any(far) {
            return Ok(None);
        }
        let mut candidate = model.clone();
        shift(&mut candidate, self, &shifts)?;
        Ok(holds(&candidate, self, Some(lead))?.then_some(candidate))
    }
}

pub fn lead_range(model: &Model) -> Result<Option<LeadRange>> {
    let Some(turn) = measure(model)? else {
        return Ok(None);
    };
    let default = turn.lead();
    if !holds(model, &turn, None)? {
        return Ok(None);
    }
    let end = |mut limit: f64| -> Result<f64> {
        if turn.at(model, limit)?.is_some() {
            return Ok(limit);
        }
        let mut held = default;
        for _ in 0..6 {
            let mid = f64::midpoint(limit, held);
            if turn.at(model, mid)?.is_some() {
                held = mid;
            } else {
                limit = mid;
            }
        }
        Ok(held)
    };
    let min = end(default.min(0.0))?;
    let max = end(default.max(MOST))?;
    Ok((max > min).then_some(LeadRange { min, max, default }))
}

pub fn with_lead(model: &Model, lead: f64) -> Result<Model> {
    if let Some(turn) = measure(model)?
        && let Some(candidate) = turn.at(model, lead)?
    {
        return Ok(candidate);
    }
    Err(crate::RigError::Rig(
        "mouth lead fails the face travel checks".into(),
    ))
}

#[cfg(test)]
mod tests {
    use catchlight_core::formats::clm::{TextureAlpha, TextureEncoding};
    use catchlight_core::{ModelMeshGroup, ModelNode, ModelNodeKind, ModelTexture, TexId};
    use glam::dvec2;

    use super::*;
    use crate::error::RigError;
    use crate::grid::Rgba8;
    use crate::ops::pil::encode_png;
    use crate::rig::fixture::{add_part, bend, deform, head, node, param};

    fn follow(key: &BindingKey, model: &mut Model, travel: f64) -> Result<()> {
        bend(model, key, &[0.0, 0.5, 1.0], |x, _| {
            dvec2((x as f64 - 1.0) * travel, 0.0)
        })
    }

    fn face(mouth_travel: f64) -> Result<Model> {
        let mut model = head()?;
        let root = model.roots()[0].clone();
        let rows = [
            ("irides-l", -20.0, 15.0, 10.0),
            ("irides-r", 20.0, 15.0, 10.0),
            ("nose", 0.0, 0.0, 12.0),
        ];
        for (id, x, y, travel) in rows {
            let area = Rect::new(x - 4.0, y - 4.0, x + 4.0, y + 4.0);
            add_part(&mut model, id, &root, area)?;
            follow(&deform("head_yaw", id)?, &mut model, travel)?;
        }
        let group = ModelMeshGroup::new(ClmMesh::clone(
            model
                .node_mesh(&node("face")?)
                .ok_or_else(|| RigError::Rig("no face".into()))?,
        ));
        let group = ModelNode::new("mouth", ModelNodeKind::MeshGroup(group));
        let mouth = node("mg-mouth")?;
        model.add_node_with_id(mouth.clone(), &root, group)?;
        for (id, y) in [("mouth-upper", -30.0), ("mouth-lower", -34.0)] {
            let area = Rect::new(-8.0, y - 2.0, 8.0, y + 2.0);
            add_part(&mut model, id, &mouth, area)?;
        }
        let [yaw, pitch] = [param("head_yaw")?, param("head_pitch")?];
        let key = BindingKey::pair(yaw, pitch, mouth.clone(), BindingTarget::Deform);
        let turn = vec![vec![0.0, 0.5, 1.0], vec![0.0, 0.5, 1.0]];
        model.add_binding_with_positions(&key, turn)?;
        let count = model.node_mesh(&mouth).map_or(0, ClmMesh::vertex_count);
        for x in 0..3_u32 {
            let offset = [(f64::from(x) - 1.0) * mouth_travel, 0.0].map(|v| v as f32);
            for y in 0..3 {
                model.set_deform_vertices(&key, [x, y], offset.repeat(count))?;
            }
        }
        Ok(model)
    }

    #[test]
    fn tuning_the_lead_changes_eye_relative_motion_within_its_range() {
        use catchlight_project::tuning::{self, TuningValue};
        let clothing = crate::repair::Clothing::new();
        let mut held = crate::tuning::tests::tuned(face(10.5).unwrap(), &clothing).unwrap();
        let store = catchlight_project::MemoryStore::new();
        let range = lead_range(&held.model).unwrap().unwrap();
        assert!((range.default - 0.05).abs() < 1e-5, "{range:?}");
        for lead in [range.min, range.max, range.default] {
            tuning::select(&mut held, &store, "mouth-lead", TuningValue::Slider(lead)).unwrap();
            let turn = measure(&held.model).unwrap().unwrap();
            assert!((turn.lead() - lead).abs() < 1e-5);
        }
        assert!(range.min < 0.02 && range.max > 0.15, "{range:?}");
        for lead in [f64::NAN, range.max + 0.1, range.min - 0.1] {
            assert!(
                tuning::select(&mut held, &store, "mouth-lead", TuningValue::Slider(lead)).is_err()
            );
        }
    }

    #[test]
    fn a_lone_eye_stands_in_for_the_one_hidden() {
        let key = deform("head_yaw", "irides-l").unwrap();
        let mut both = face(9.0).unwrap();
        let mut lone = face(9.0).unwrap();
        lone.delete_node(&node("irides-r").unwrap()).unwrap();
        // The eye nearer the turn travels less, so a lone one would pull the
        // mouth off to its side.
        for model in [&mut both, &mut lone] {
            bend(model, &key, &[0.0, 0.5, 1.0], |x, _| {
                dvec2([-11.0, 0.0, 9.0][x], 0.0)
            })
            .unwrap();
        }
        let other = deform("head_yaw", "irides-r").unwrap();
        bend(&mut both, &other, &[0.0, 0.5, 1.0], |x, _| {
            dvec2([-9.0, 0.0, 11.0][x], 0.0)
        })
        .unwrap();
        let lead = |model| measure(model).unwrap().unwrap().lead();
        assert!((lead(&both) - lead(&lone)).abs() < 1e-5);
    }

    #[test]
    fn a_lone_lip_stands_in_for_the_one_without_paint() {
        let lead = |model: &Model| measure(model).unwrap().unwrap().lead();
        let both = face(9.0).unwrap();
        let mut lone = both.clone();
        let lower = node("mouth-lower").unwrap();
        lone.delete_node(&lower).unwrap();
        assert!((lead(&both) - lead(&lone)).abs() < 1e-5);
        lone.delete_node(&node("mouth-upper").unwrap()).unwrap();
        assert_eq!(lead_range(&lone).unwrap(), None);
    }

    #[test]
    fn no_lead_is_offered_where_it_cannot_be_told() {
        let none = |model: Model| assert_eq!(lead_range(&model).unwrap(), None);
        assert!(lead_range(&face(9.0).unwrap()).unwrap().is_some());
        none(head().unwrap());
        none(face(-9.0).unwrap());

        let mut still = face(9.0).unwrap();
        follow(&deform("head_yaw", "irides-l").unwrap(), &mut still, 0.0).unwrap();
        none(still);

        let mut low = face(9.0).unwrap();
        let nose = deform("head_pitch", "nose").unwrap();
        low.delete_node(&nose.node).unwrap();
        let root = low.roots()[0].clone();
        let area = Rect::new(-4.0, -54.0, 4.0, -46.0);
        add_part(&mut low, "nose", &root, area).unwrap();
        none(low);

        let mut blank = face(9.0).unwrap();
        let face_part = node("face").unwrap();
        let clear = ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: encode_png(&Rgba8::new(8, 8, [0; 4])).unwrap().into(),
        };
        let id = TexId::new("tex-clear").unwrap();
        blank.add_texture_with_id(id, &face_part, clear).unwrap();
        none(blank);
    }
}
