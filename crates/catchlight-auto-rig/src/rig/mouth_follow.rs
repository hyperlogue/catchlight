use catchlight_core::{BindingKey, BindingTarget, Model, ModelError, NodeId, ParamId};
use glam::DVec2;

use super::layers::{Rect, SOLID};
use crate::error::Result;
use crate::ops::math::{argmax, argmin};
use crate::ops::mesh::barycentric;
use crate::rigmeasure::{Geometry, geometry, textured};

pub(super) const MOUTH: &str = "mg-mouth";
const REVIEWED_LEAD: (f64, f64) = (0.164, 0.216);
const PREFERRED_MOUTH_LEAD: f64 = 0.10;
const MAX_FACE_SHARE: f64 = 0.06;
const FIT_TOLERANCE: f64 = 0.005;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calibration {
    Unsuitable(&'static str),
    InRange,
    Rejected(&'static str),
    Applied,
}

struct Landmarks {
    eyes: Vec<NodeId>,
    lips: [NodeId; 2],
    nose: NodeId,
    face: NodeId,
    yaw: ParamId,
}

impl Landmarks {
    fn new(model: &Model) -> Result<Self> {
        let node = |id: &str| NodeId::new(id).map_err(ModelError::from);
        let mut eyes = vec![node("irides-l")?, node("irides-r")?];
        eyes.retain(|id| model.node(id).is_some());
        Ok(Self {
            eyes,
            lips: [node("mouth-upper")?, node("mouth-lower")?],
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

fn reliable(travel: &[Travel], width: f64) -> bool {
    travel.iter().all(|travel| {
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
    lip_height: f64,
    lead: f64,
    travel: Vec<(f64, Travel)>,
}

impl Turn {
    fn target(&self) -> f64 {
        1.0 + PREFERRED_MOUTH_LEAD * self.unit()
    }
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
    let [upper, lower] = marks.lips.each_ref().map(|id| moved(pose, id, yaw));
    Ok(Travel {
        eyes,
        mouth: f64::midpoint(upper, lower),
    })
}

fn measure(model: &Model) -> Result<std::result::Result<Turn, &'static str>> {
    let marks = Landmarks::new(model)?;
    if marks.eyes.is_empty() || marks.nodes().any(|id| model.node(id).is_none()) {
        return Ok(Err("missing landmarks"));
    }
    let pitch = ParamId::new("head_pitch").map_err(ModelError::from)?;
    let mouth = NodeId::new(MOUTH).map_err(ModelError::from)?;
    let key = BindingKey::pair(marks.yaw.clone(), pitch, mouth, BindingTarget::Deform);
    let Some(binding) = model.binding(&key) else {
        return Ok(Err("no mouth turn binding"));
    };
    let positions = binding.key_positions()[0].iter();
    let keys: Vec<f64> = positions.map(|&x| 60.0 * f64::from(x) - 30.0).collect();
    let ends = keys.first() == Some(&-30.0) && keys.last() == Some(&30.0);
    if !ends || !keys.contains(&0.0) {
        return Ok(Err("unsupported mouth turn keys"));
    }
    let rest = marks.pose(model, 0.0)?;
    let bounds = |id: &NodeId| Rect::of(&rest[id]);
    let middle =
        |ids: &[NodeId]| ids.iter().map(|id| bounds(id).cy()).sum::<f64>() / ids.len() as f64;
    let (face, nose) = (bounds(&marks.face), bounds(&marks.nose));
    let (chin, lip, eye) = (face.y0, middle(&marks.lips), middle(&marks.eyes));
    let ordered = chin < lip && lip < nose.cy() && nose.cy() < eye;
    if !ordered || face.w() <= 0.0 {
        return Ok(Err("unreliable face landmarks"));
    }
    let mut travel = Vec::new();
    let mut leads = Vec::new();
    for &yaw in keys.iter().filter(|&&yaw| yaw != 0.0) {
        let pose = marks.pose(model, yaw)?;
        let moved = measure_travel(model, &marks, &rest, &pose, yaw)?;
        let nose = (Rect::of(&pose[&marks.nose]).cx() - nose.cx()) * yaw.signum();
        leads.push(nose / moved.eye() - 1.0);
        travel.push((yaw, moved));
    }
    if !reliable(
        &travel.iter().map(|row| row.1).collect::<Vec<_>>(),
        face.w(),
    ) {
        return Ok(Err("unreliable eye travel"));
    }
    let lead = [leads[0], leads[leads.len() - 1]];
    let follows = travel.iter().all(|(_, travel)| travel.ratio() > 0.0);
    if !follows || lead.iter().any(|&v| v < 0.0) || (lead[0] - lead[1]).abs() > 0.15 {
        return Ok(Err("inconsistent landmark travel"));
    }
    Ok(Ok(Turn {
        key,
        keys,
        width: face.w(),
        lip_height: (lip - chin) / (nose.cy() - chin),
        lead: f64::midpoint(lead[0], lead[1]),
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

fn check(model: &Model, turn: &Turn, target: f64) -> Result<Option<&'static str>> {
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
    if !reliable(&travel, turn.width) {
        return Ok(Some("unreliable eyes at a validation pose"));
    }
    if !travel.iter().all(|travel| close(travel, target)) {
        return Ok(Some("candidate missed its target at a validation pose"));
    }
    if !on_face(model, &turn.marks, &poses)? {
        return Ok(Some("candidate lip landmarks leave painted face"));
    }
    Ok(None)
}

const fn close(travel: &Travel, target: f64) -> bool {
    (travel.ratio() - target).abs() <= FIT_TOLERANCE
}

pub fn calibrate(model: &mut Model) -> Result<Calibration> {
    let turn = match measure(model)? {
        Ok(turn) => turn,
        Err(reason) => return Ok(Calibration::Unsuitable(reason)),
    };
    let target = turn.target();
    if turn.travel.iter().all(|(_, travel)| close(travel, target)) {
        return Ok(Calibration::InRange);
    }
    let shift_of =
        |(yaw, travel): &(f64, Travel)| (target * travel.eye() - travel.mouth) * yaw.signum();
    let shifts: Vec<f64> = turn.travel.iter().map(shift_of).collect();
    if shifts
        .iter()
        .any(|shift| shift.abs() > MAX_FACE_SHARE * turn.width)
    {
        return Ok(Calibration::Rejected(
            "required shift exceeds face-width limit",
        ));
    }
    let mut candidate = model.clone();
    shift(&mut candidate, &turn, &shifts)?;
    if let Some(reason) = check(&candidate, &turn, target)? {
        return Ok(Calibration::Rejected(reason));
    }
    *model = candidate;
    Ok(Calibration::Applied)
}

/// Lead is the extra share of eye travel before the rig scales it by face relief.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LeadRange {
    pub min: f64,
    pub default: f64,
    pub max: f64,
}

impl Turn {
    fn unit(&self) -> f64 {
        let relief = self.lead * self.lip_height;
        relief / relief.clamp(REVIEWED_LEAD.0, REVIEWED_LEAD.1)
    }

    fn current(&self) -> f64 {
        self.travel
            .iter()
            .map(|(_, t)| t.ratio() - 1.0)
            .sum::<f64>()
            / (self.travel.len() as f64 * self.unit())
    }

    fn at(&self, model: &Model, lead: f64) -> Result<Option<Model>> {
        let per = (lead - self.current()) * self.unit();
        let shifts: Vec<_> = self
            .travel
            .iter()
            .map(|(yaw, t)| yaw.signum() * t.eye() * per)
            .collect();
        if shifts
            .iter()
            .any(|d| !d.is_finite() || d.abs() > MAX_FACE_SHARE * self.width)
        {
            return Ok(None);
        }
        let mut candidate = model.clone();
        shift(&mut candidate, self, &shifts)?;
        Ok(check(&candidate, self, 1.0 + lead * self.unit())?
            .is_none()
            .then_some(candidate))
    }
}

pub fn lead_range(model: &Model) -> Result<Option<LeadRange>> {
    let Ok(turn) = measure(model)? else {
        return Ok(None);
    };
    if turn.unit() <= 0.0 {
        return Ok(None);
    }
    let default = turn.current();
    if !default.is_finite() || check(model, &turn, 1.0 + default * turn.unit())?.is_some() {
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
    let max = end(default.max(2.0 * PREFERRED_MOUTH_LEAD))?;
    Ok((max > min).then_some(LeadRange { min, max, default }))
}

pub(crate) fn with_lead(model: &Model, lead: f64) -> Result<Model> {
    if let Ok(turn) = measure(model)?
        && turn.unit() > 0.0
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
    use catchlight_core::formats::clm::{ClmMesh, TextureAlpha, TextureEncoding};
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
    fn tuning_the_lead_changes_eye_relative_motion_within_the_calibrated_range() {
        use catchlight_project::tuning::{self, TuningValue};
        let mut model = face(9.0).unwrap();
        calibrate(&mut model).unwrap();
        let mut held = crate::tuning::create(
            "head".into(),
            model,
            false,
            &crate::rig::sway_map::Maps::default(),
            Default::default(),
            crate::repair::Clothing::new(),
        )
        .unwrap();
        let store = catchlight_project::MemoryStore::new();
        let range = lead_range(&held.model).unwrap().unwrap();
        let mut positions = Vec::new();
        for lead in [range.min, range.max, range.default] {
            tuning::select(&mut held, &store, "mouth-lead", TuningValue::Slider(lead)).unwrap();
            let turn = measure(&held.model).unwrap().unwrap();
            assert!((turn.current() - lead).abs() < 1e-5);
            positions.push(turn.travel[0].1.ratio());
        }
        assert!(positions[0] < positions[2] && positions[2] < positions[1]);
        for lead in [f64::NAN, range.max + 0.1, range.min - 0.1] {
            assert!(
                tuning::select(&mut held, &store, "mouth-lead", TuningValue::Slider(lead)).is_err()
            );
        }
    }

    #[test]
    fn the_mouth_travels_slightly_further_than_the_eyes() {
        let mut model = face(9.0).unwrap();
        assert_eq!(calibrate(&mut model).unwrap(), Calibration::Applied);
        let turn = measure(&model).unwrap().unwrap();
        let target = turn.target();
        assert!(target > 1.0 && target <= 1.1 + 1e-9);
        assert!(turn.travel.iter().all(|(_, travel)| close(travel, target)));
        assert_eq!(calibrate(&mut model).unwrap(), Calibration::InRange);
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
        let mouth = |model: &mut Model| {
            assert_eq!(calibrate(model).unwrap(), Calibration::Applied);
            let turn = measure(model).unwrap().unwrap();
            turn.travel
                .iter()
                .map(|row| row.1.mouth)
                .collect::<Vec<_>>()
        };
        let [both, lone] = [&mut both, &mut lone].map(mouth);
        assert!(both.iter().zip(&lone).all(|(a, b)| (a - b).abs() < 1e-4));
    }

    #[test]
    fn unreliable_faces_are_left_alone() {
        let check = |mut model: Model, expected| {
            let before = model.to_clm_bytes().unwrap();
            assert_eq!(calibrate(&mut model).unwrap(), expected);
            assert_eq!(model.to_clm_bytes().unwrap(), before);
        };
        use Calibration::{Rejected, Unsuitable};
        check(head().unwrap(), Unsuitable("missing landmarks"));
        check(
            face(-9.0).unwrap(),
            Unsuitable("inconsistent landmark travel"),
        );
        let far = "required shift exceeds face-width limit";
        check(face(25.0).unwrap(), Rejected(far));

        let mut still = face(9.0).unwrap();
        follow(&deform("head_yaw", "irides-l").unwrap(), &mut still, 0.0).unwrap();
        check(still, Unsuitable("unreliable eye travel"));

        let mut low = face(9.0).unwrap();
        let nose = deform("head_pitch", "nose").unwrap();
        low.delete_node(&nose.node).unwrap();
        let root = low.roots()[0].clone();
        let area = Rect::new(-4.0, -54.0, 4.0, -46.0);
        add_part(&mut low, "nose", &root, area).unwrap();
        check(low, Unsuitable("unreliable face landmarks"));

        let mut blank = face(9.0).unwrap();
        let face_part = node("face").unwrap();
        let clear = ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: encode_png(&Rgba8::new(8, 8, [0; 4])).unwrap().into(),
        };
        let id = TexId::new("tex-clear").unwrap();
        blank.add_texture_with_id(id, &face_part, clear).unwrap();
        let off = "candidate lip landmarks leave painted face";
        check(blank, Rejected(off));
    }
}
