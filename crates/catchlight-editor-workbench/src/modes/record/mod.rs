//! Record mode: edits in the viewport and the recording dock write binding
//! keypoints instead of base values.
//!
//! The recording's destination is the selected node, the chosen param (or
//! the pair of params a two-param binding drives jointly) at the pose's
//! position along it, and what is recorded: the mesh shape or the transform
//! and appearance. Recording is armed on one destination at one pose; a
//! change to either stops it, with a notice. Each completed gesture or field
//! edit is one `edit_apply` at the revision it started at, so nothing is
//! held that leaving could lose, and no guard asks before leaving.
//!
//! The React editor's `editing.tsx`, `recording-panel.tsx`, `gizmo.tsx` and
//! `workspace.ts` are the record of what it shows and does.

mod dock;

use std::cell::RefCell;

use catchlight_editor_core::{
    RecordProperties, Recording, RecordingError, RecordingValue, RecordingWrite,
};
use catchlight_editor_protocol::{
    BindingAddArgs, BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingCellsUnsetArgs,
    BindingIdentity, BindingInfo, BindingKeyInsertArgs, BindingParams, BindingTarget, Command,
    EditOp, ErrorCode, NodeId, NodeInfo, NodeKind, ParamId, ParamInfo, ResponseBody, SessionId,
};

use super::{Mode, ModeState};
use crate::{NoticeLevel, Refusal, Replica, Workbench};

pub use dock::{
    Appearance, Channel, EditingBar, FieldGroup, FieldInput, InspectorBody, InspectorView,
    KeyButton, KeyLayout, KeyMatrix, KeyShelf, KeySlider, KeyStepper, KeysView, MAX_SHELF_CELLS,
    MatrixRow, ModeButton, PairChoice, PairNote, ParamChoice, RecordButton, RecordDock,
    RecordInspector, RecordedField, RecordedFields, ShapeActions, TargetCard, ToolChoice, display,
};

/// Recording stopped by the pose or the destination moving under it
/// (packages/editor-web/src/lib/editing.tsx:143).
pub const STOPPED: &str = "Recording stopped when the pose changed.";
/// A gesture whose revision moved before it committed
/// (packages/editor-core/src/authoring.ts:118).
pub const MOVED: &str = "The model changed during this gesture. Start the gesture again.";
/// Arming without a node, from the inspector's empty state
/// (recording-panel.tsx:155-158).
pub const NO_NODE: &str = "Select a part or group in the tree. Then choose the param and \
                           keypoint it should respond to.";
/// Arming without a param, from the key shelf's empty state
/// (recording-panel.tsx:458-461).
pub const NO_PARAM: &str = "Create a param in the Params tab before recording keypoints.";
/// The web disables the record button on a node with no vertices while the
/// mesh shape is chosen (recording-panel.tsx:139); this says why.
pub const NO_VERTICES: &str =
    "This node has no mesh shape to record. Record its transform instead.";
/// The shape tool's key actions write nothing under the transform tool,
/// which the web never offers them to (recording-panel.tsx:302-336).
pub const NOT_SHAPE: &str = "Choose Mesh shape to set or clear its keypoint.";
const NOT_RECORDING: &str = "Start recording to capture edits at this keypoint.";
const NOT_IN_RECORD_MODE: &str = "Not in record mode.";

/// A key position and a pose value match within this, in normalized units,
/// absorbing a pose's round trip through the param's range
/// (packages/editor-web/src/lib/bindings.ts:115-131, as in Rust recording).
pub const KEY_TOLERANCE: f32 = 0.00001;

/// What a recording writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RecordTool {
    /// The node's deform: its vertices are the handles.
    #[default]
    Shape,
    /// Translation, rotation, scale, draw order, opacity and tints.
    Transform,
}

impl RecordTool {
    /// recording-panel.tsx:104.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shape => "Mesh shape",
            Self::Transform => "Transform & appearance",
        }
    }

    pub(crate) const fn records(self, target: BindingTarget) -> bool {
        matches!(self, Self::Shape) == matches!(target, BindingTarget::Deform)
    }
}

/// Which param of a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
}

/// A step through one param's key positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    Previous,
    Next,
}

/// Where a recording writes: one node's bindings on `x`, or on `x` and `y`
/// jointly, at `position` along them.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordTarget {
    pub node: NodeId,
    pub x: ParamId,
    pub y: Option<ParamId>,
    /// Normalized 0..1 along each param; `y` is 0 without a pair.
    pub position: [f32; 2],
    pub tool: RecordTool,
}

impl RecordTarget {
    fn core_params(&self) -> catchlight_core::BindingParams {
        match &self.y {
            Some(y) => catchlight_core::BindingParams::Two(self.x.clone(), y.clone()),
            None => catchlight_core::BindingParams::One(self.x.clone()),
        }
    }

    fn params(&self) -> BindingParams {
        BindingParams {
            param: self.x.clone(),
            param_y: self.y.clone(),
        }
    }
}

/// The recording's choices that outlive record mode on a replica, as the
/// web keeps them per session.
#[derive(Debug, Default)]
pub(crate) struct RecordChoices {
    pub(crate) tool: RecordTool,
    /// The pair the person chose; another pair of the param's is used while
    /// this one is not offered.
    pub(crate) pair: Option<(ParamId, ParamId)>,
}

/// Every param's value, in the model's order.
type PoseValues = Vec<(ParamId, f32)>;

#[derive(Debug, Clone, PartialEq)]
struct Armed {
    target: RecordTarget,
    pose: PoseValues,
}

/// Record mode's state on one replica.
#[derive(Debug, Default)]
pub struct RecordMode {
    armed: Option<Armed>,
    /// Recording stopped on its own and the notice is not yet posted.
    owed: bool,
    /// The posed values at a target, pose and revision.
    posed: RefCell<Option<(Posed, Option<RecordProperties>)>>,
}

#[derive(Debug, Clone, PartialEq)]
struct Posed {
    rev: u64,
    target: RecordTarget,
    pose: PoseValues,
}

/// What a commit asks the recording for.
#[derive(Debug, Clone)]
pub(crate) enum Change {
    /// `authored_basis`: the values are edited base values, as the gizmo
    /// and the arrange keys produce; otherwise edited posed values, as the
    /// recorded fields do.
    Properties {
        properties: RecordProperties,
        authored_basis: bool,
    },
    /// One `[x, y]` delta per vertex, flattened, in the node's local units.
    Deform(Vec<f32>),
}

/// The destination as the replica holds it now, with what the dock shows
/// of it.
#[derive(Debug, Clone)]
pub(crate) struct Destination {
    pub(crate) params: Vec<ParamInfo>,
    /// The chosen param: the selected one, or the model's first.
    pub(crate) param: Option<ParamId>,
    pub(crate) pairs: Vec<(ParamId, ParamId)>,
    pub(crate) pair: Option<(ParamId, ParamId)>,
    pub(crate) primary: Option<ParamInfo>,
    pub(crate) secondary: Option<ParamInfo>,
    /// The values of `primary` and `secondary`, or 0.
    pub(crate) values: [f32; 2],
    pub(crate) info: Option<NodeInfo>,
    pub(crate) tool: RecordTool,
    pub(crate) target: Option<RecordTarget>,
    /// The node's bindings on `primary` and `secondary` that `tool` records.
    pub(crate) relevant: Vec<BindingInfo>,
    pub(crate) x_positions: Vec<f32>,
    pub(crate) y_positions: Vec<f32>,
}

impl Destination {
    /// Whether any relevant binding has a keypoint at `at`.
    pub(crate) fn authored_at(&self, at: [f32; 2]) -> bool {
        self.relevant.iter().any(|b| authored_at(b, at))
    }

    /// The key index of `primary`'s value and of `secondary`'s, or 0
    /// without a pair (editing.tsx:96-97).
    pub(crate) fn key(&self) -> (Option<usize>, Option<usize>) {
        let x = self
            .primary
            .as_ref()
            .and_then(|p| key_index_near(p, self.values[0], &self.x_positions));
        let y = match &self.secondary {
            Some(p) => key_index_near(p, self.values[1], &self.y_positions),
            None => Some(0),
        };
        (x, y)
    }
}

/// `value` along `param`'s range, clamped to 0..1; 0 for an empty range
/// (bindings.ts:93).
#[must_use]
pub fn normalized(param: &ParamInfo, value: f32) -> f32 {
    let span = param.max - param.min;
    if span == 0.0 {
        return 0.0;
    }
    ((value - param.min) / span).clamp(0.0, 1.0)
}

/// The value at a key position; the default for an index past the end
/// (bindings.ts:86).
#[must_use]
pub fn value_at_key(param: &ParamInfo, index: usize, positions: &[f32]) -> f32 {
    positions
        .get(index)
        .map_or(param.default, |p| param.min + p * (param.max - param.min))
}

/// The key position nearest `value`, within [`KEY_TOLERANCE`]; of equally
/// near ones, the last (bindings.ts:100).
#[must_use]
pub fn key_index_near(param: &ParamInfo, value: f32, positions: &[f32]) -> Option<usize> {
    let at = normalized(param, value);
    let mut best = None;
    let mut distance = KEY_TOLERANCE;
    for (index, position) in positions.iter().enumerate() {
        let gap = (position - at).abs();
        if gap <= distance {
            distance = gap;
            best = Some(index);
        }
    }
    best
}

/// The binding's cell at `position`, `[x, y]`, when every axis has a key
/// position there; of equally near ones, the first (bindings.ts:117).
#[must_use]
pub fn cell_at(binding: &BindingInfo, position: [f32; 2]) -> Option<[u32; 2]> {
    let mut cell = [0; 2];
    for (axis, positions) in binding.key_positions.iter().enumerate().take(2) {
        let mut nearest = None;
        let mut distance = f32::INFINITY;
        for (index, value) in positions.iter().enumerate() {
            let gap = (value - position[axis]).abs();
            if gap <= KEY_TOLERANCE && gap < distance {
                nearest = Some(index);
                distance = gap;
            }
        }
        cell[axis] = u32::try_from(nearest?).ok()?;
    }
    Some(cell)
}

fn authored_at(binding: &BindingInfo, at: [f32; 2]) -> bool {
    cell_at(binding, at).is_some_and(|[x, y]| {
        binding
            .authored
            .get(y as usize)
            .and_then(|row| row.get(x as usize))
            .copied()
            .unwrap_or(false)
    })
}

/// The union of the bindings' key positions on one axis with the range's
/// ends and the default, sorted, each once (editing.tsx:86-90).
fn axis_positions(relevant: &[BindingInfo], axis: usize, param: Option<&ParamInfo>) -> Vec<f32> {
    let mut positions: Vec<f32> = relevant
        .iter()
        .filter_map(|b| b.key_positions.get(axis))
        .flatten()
        .copied()
        .collect();
    match param {
        Some(p) => positions.extend([0.0, normalized(p, p.default), 1.0]),
        None => positions.push(0.0),
    }
    positions.sort_by(f32::total_cmp);
    positions.dedup();
    positions
}

impl Replica {
    /// Record mode's state; `None` in other modes.
    #[must_use]
    pub fn record(&self) -> Option<&RecordMode> {
        match &self.mode {
            ModeState::Record(record) => Some(record),
            _ => None,
        }
    }

    fn record_mut(&mut self) -> Option<&mut RecordMode> {
        match &mut self.mode {
            ModeState::Record(record) => Some(record),
            _ => None,
        }
    }

    /// A recording is armed: gestures and field edits record keypoints.
    /// Panels that edit base values hold back while this is true.
    #[must_use]
    pub fn recording(&self) -> bool {
        self.record().is_some_and(|record| record.armed.is_some())
    }

    /// What recording writes, kept across modes.
    #[must_use]
    pub const fn record_tool(&self) -> RecordTool {
        self.tools.record.tool
    }

    /// Where a recording would write now; `None` without a selected node or
    /// a param. Panels that show keypoints can mark this one.
    #[must_use]
    pub fn record_target(&self) -> Option<RecordTarget> {
        self.destination().target
    }

    pub(crate) fn params_now(&self) -> Vec<ParamInfo> {
        let session = self.session();
        match self.query(&Command::ParamList { session }).as_deref() {
            Ok(ResponseBody::Params { params }) => params.clone(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn node_info(&self, node: &NodeId) -> Option<NodeInfo> {
        let session = self.session();
        let command = Command::NodeInfo {
            session,
            node: node.clone(),
        };
        match self.query(&command).as_deref() {
            Ok(ResponseBody::NodeInfo { node }) => Some((**node).clone()),
            _ => None,
        }
    }

    fn node_bindings(&self, node: &NodeId) -> Vec<BindingInfo> {
        let session = self.session();
        let command = Command::BindingList {
            session,
            node: node.clone(),
        };
        match self.query(&command).as_deref() {
            Ok(ResponseBody::Bindings { bindings }) => bindings.clone(),
            _ => Vec::new(),
        }
    }

    fn pose_values(&self, params: &[ParamInfo]) -> PoseValues {
        params
            .iter()
            .map(|p| (p.id.clone(), self.param_value(&p.id).unwrap_or(p.default)))
            .collect()
    }

    pub(crate) fn destination(&self) -> Destination {
        let params = self.params_now();
        let param = self
            .selected_param()
            .filter(|id| params.iter().any(|p| &p.id == *id))
            .or_else(|| params.first().map(|p| &p.id))
            .cloned();
        let node = self
            .selection()
            .filter(|node| self.model().node(node).is_some())
            .cloned();
        let info = node.as_ref().and_then(|node| self.node_info(node));
        let pairs = match (&node, &param) {
            (Some(node), Some(param)) => {
                catchlight_editor_view::recording_pairs(self.model(), node, param)
            }
            _ => Vec::new(),
        };
        let pair = self
            .tools
            .record
            .pair
            .clone()
            .filter(|pair| pairs.contains(pair))
            .or_else(|| pairs.first().cloned());
        let find = |id: &ParamId| params.iter().find(|p| &p.id == id).cloned();
        let primary = pair
            .as_ref()
            .map(|(x, _)| x)
            .or(param.as_ref())
            .and_then(find);
        let secondary = pair.as_ref().and_then(|(_, y)| find(y));
        let value = |p: &ParamInfo| self.param_value(&p.id).unwrap_or(p.default);
        let values = [
            primary.as_ref().map_or(0.0, value),
            secondary.as_ref().map_or(0.0, value),
        ];
        let tool = self.tools.record.tool;
        let target = match (&node, &primary) {
            (Some(node), Some(x)) => Some(RecordTarget {
                node: node.clone(),
                x: x.id.clone(),
                y: secondary.as_ref().map(|y| y.id.clone()),
                position: [
                    normalized(x, values[0]),
                    secondary.as_ref().map_or(0.0, |y| normalized(y, values[1])),
                ],
                tool,
            }),
            _ => None,
        };
        let relevant: Vec<BindingInfo> = match &node {
            Some(node) => self
                .node_bindings(node)
                .into_iter()
                .filter(|b| {
                    Some(&b.param) == primary.as_ref().map(|p| &p.id)
                        && b.param_y.as_ref() == secondary.as_ref().map(|p| &p.id)
                        && tool.records(b.target)
                })
                .collect(),
            None => Vec::new(),
        };
        let x_positions = axis_positions(&relevant, 0, primary.as_ref());
        let y_positions = axis_positions(&relevant, 1, secondary.as_ref());
        Destination {
            params,
            param,
            pairs,
            pair,
            primary,
            secondary,
            values,
            info,
            tool,
            target,
            relevant,
            x_positions,
            y_positions,
        }
    }

    /// The posed values a recording at `target` starts from, as the
    /// recorded fields show them; `None` when no recording can start there.
    pub(crate) fn posed_at(&self, target: &RecordTarget) -> Option<RecordProperties> {
        let record = self.record()?;
        let key = Posed {
            rev: self.rev(),
            target: target.clone(),
            pose: self.pose_values(&self.params_now()),
        };
        if let Some((held, posed)) = &*record.posed.borrow()
            && *held == key
        {
            return posed.clone();
        }
        let posed = self.capture(target).ok().map(|recording| recording.posed);
        *record.posed.borrow_mut() = Some((key, posed.clone()));
        posed
    }

    /// Takes the recording's starting point from the model and the posed
    /// puppet, before any scratch.
    pub(crate) fn capture(&self, target: &RecordTarget) -> Result<Recording, RecordingError> {
        self.scene().lock().view_mut().recording(
            &target.node,
            target.core_params(),
            target.position,
        )
    }

    /// Arms a recording on the destination at the pose now, once a capture
    /// there shows it can record.
    fn arm(&mut self) -> Result<(), ArmError> {
        if self.mode() != Mode::Record {
            return Err(ArmError::Refused(Refusal::new(
                ErrorCode::BadRequest,
                NOT_IN_RECORD_MODE,
            )));
        }
        let destination = self.destination();
        let refused = |text: &str| ArmError::Refused(Refusal::new(ErrorCode::BadTarget, text));
        let Some(info) = destination.info.as_ref() else {
            return Err(refused(NO_NODE));
        };
        let Some(target) = destination.target.clone() else {
            return Err(refused(NO_PARAM));
        };
        if target.tool == RecordTool::Shape && info.vertex_count.unwrap_or(0) == 0 {
            return Err(refused(NO_VERTICES));
        }
        self.capture(&target).map_err(ArmError::Capture)?;
        let pose = self.pose_values(&destination.params);
        if let Some(record) = self.record_mut() {
            record.armed = Some(Armed { target, pose });
            record.owed = false;
        }
        self.sync_gizmo();
        self.changed();
        Ok(())
    }

    /// Stops recording without a notice, for the person's own changes to
    /// the destination. A recording gesture ends without an edit.
    pub(crate) fn stop_recording_quietly(&mut self) {
        let Some(record) = self.record_mut() else {
            return;
        };
        if record.armed.take().is_none() {
            return;
        }
        if self.record_gesture() {
            self.cancel_gesture();
        }
        self.sync_gizmo();
        self.changed();
    }

    /// After the pose, the selection or the model changed by any path:
    /// recording stops, owing a notice, if its destination or pose moved.
    pub(crate) fn recheck_recording(&mut self) {
        let Some(armed) = self.record().and_then(|record| record.armed.clone()) else {
            return;
        };
        let destination = self.destination();
        let pose = self.pose_values(&destination.params);
        if destination.target.as_ref() == Some(&armed.target) && pose == armed.pose {
            return;
        }
        self.stop_recording_quietly();
        if let Some(record) = self.record_mut() {
            record.owed = true;
        }
    }

    /// The web keeps the transform tool for a node with no mesh to shape
    /// (editing.tsx:131-135).
    pub(crate) fn record_selection_moved(&mut self) {
        let shapeless = self.selection().is_some_and(|node| {
            self.node_info(node)
                .is_some_and(|info| !matches!(info.kind, NodeKind::Part | NodeKind::MeshGroup))
        });
        if shapeless {
            self.tools.record.tool = RecordTool::Transform;
        }
        self.recheck_recording();
    }

    /// The armed target, for a gesture or a field edit about to record.
    pub(crate) fn armed_target(&self) -> Option<RecordTarget> {
        self.record()?
            .armed
            .as_ref()
            .map(|armed| armed.target.clone())
    }
}

enum ArmError {
    Refused(Refusal),
    Capture(RecordingError),
}

/// The edits that write `writes` at `target`, in the order the web sends
/// them (authoring.ts:136-147).
fn recording_edits(target: &RecordTarget, writes: Vec<RecordingWrite>) -> Vec<EditOp> {
    let params = target.params();
    let node = &target.node;
    let mut edits = Vec::new();
    for write in writes {
        let Some(binding) = catchlight_core::BindingTarget::parse(&write.target) else {
            continue;
        };
        let binding = BindingTarget::from(binding);
        edits.push(EditOp::BindingAdd {
            params: params.clone(),
            edit: BindingAddArgs {
                node: node.clone(),
                target: binding,
                key_positions: Some(write.key_positions),
            },
        });
        for insert in write.inserts {
            edits.push(EditOp::BindingKeyInsert {
                params: params.clone(),
                edit: BindingKeyInsertArgs {
                    node: node.clone(),
                    target: binding,
                    axis: insert.axis,
                    value: insert.value,
                },
            });
        }
        edits.push(EditOp::BindingCellsSet {
            params: params.clone(),
            edit: BindingCellsSetArgs {
                node: node.clone(),
                target: binding,
                cells: write
                    .cells
                    .into_iter()
                    .map(|cell| BindingCellWrite {
                        cell: cell.cell,
                        value: match cell.value {
                            RecordingValue::Scalar(value) => BindingCellValue::Scalar(value),
                            RecordingValue::Offsets(offsets) => BindingCellValue::Offsets(offsets),
                        },
                    })
                    .collect(),
            },
        });
    }
    edits
}

/// A deform this small changes nothing (authoring.ts:128).
const DEFORM_EPSILON: f32 = 1e-6;

fn writes(recording: &Recording, change: &Change) -> Result<Vec<RecordingWrite>, RecordingError> {
    match change {
        Change::Properties {
            properties,
            authored_basis,
        } => recording.writes(properties, *authored_basis),
        Change::Deform(deltas) => {
            if deltas.iter().all(|v| v.abs() <= DEFORM_EPSILON) {
                return Ok(Vec::new());
            }
            recording.deform_write(deltas).map(|write| vec![write])
        }
    }
}

impl Workbench {
    fn recorder(&mut self, session: SessionId) -> Result<&mut Replica, Refusal> {
        let replica = self.editing(session)?;
        if replica.mode() != Mode::Record {
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_IN_RECORD_MODE));
        }
        Ok(replica)
    }

    /// R: into record mode; in it, starts or stops recording. Starting
    /// where nothing can be recorded does nothing, as the web's disabled
    /// button does.
    pub fn toggle_record(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        if replica.mode() != Mode::Record {
            return self.set_mode(session, Mode::Record);
        }
        if replica.recording() {
            return self.stop_recording(session);
        }
        match self.arm_recording(session) {
            Err(refusal) if refusal.code == ErrorCode::BadTarget => Ok(()),
            other => other,
        }
    }

    /// Starts recording at the destination and pose now. Refused without a
    /// node, a param, or, for the mesh shape, vertices; a destination that
    /// cannot record is refused with a notice saying why.
    pub fn arm_recording(&mut self, session: SessionId) -> Result<(), Refusal> {
        match self.recorder(session)?.arm() {
            Ok(()) => Ok(()),
            Err(ArmError::Refused(refusal)) => Err(refusal),
            Err(ArmError::Capture(error)) => {
                let text = error.to_string();
                self.notify(NoticeLevel::Error, Some(session), text.clone());
                Err(Refusal::new(ErrorCode::BadTarget, text))
            }
        }
    }

    /// Stops recording; the keypoints already recorded stay.
    pub fn stop_recording(&mut self, session: SessionId) -> Result<(), Refusal> {
        self.recorder(session)?.stop_recording_quietly();
        Ok(())
    }

    /// Records the mesh shape or the transform. The mesh shape needs a node
    /// with vertices.
    pub fn set_record_tool(&mut self, session: SessionId, tool: RecordTool) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        if tool == RecordTool::Shape {
            let vertices = replica
                .destination()
                .info
                .and_then(|info| info.vertex_count)
                .unwrap_or(0);
            if vertices == 0 {
                return Err(Refusal::new(ErrorCode::BadTarget, NO_VERTICES));
            }
        }
        replica.stop_recording_quietly();
        replica.tools.record.tool = tool;
        replica.sync_gizmo();
        replica.changed();
        Ok(())
    }

    /// The param the recording is driven by, which is also the selected
    /// param.
    pub fn choose_record_param(
        &mut self,
        session: SessionId,
        param: ParamId,
    ) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        if !replica.params_now().iter().any(|p| p.id == param) {
            return Err(Refusal::new(
                ErrorCode::NoParam,
                format!("The model has no param {param}."),
            ));
        }
        replica.stop_recording_quietly();
        replica.tools.record.pair = None;
        replica.select_param(Some(param));
        Ok(())
    }

    /// One of the pairs the chosen param drives a binding jointly with.
    pub fn choose_record_pair(
        &mut self,
        session: SessionId,
        x: ParamId,
        y: ParamId,
    ) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        let pair = (x, y);
        if !replica.destination().pairs.contains(&pair) {
            return Err(Refusal::new(
                ErrorCode::BadTarget,
                "Those params drive no binding of this node together.",
            ));
        }
        replica.stop_recording_quietly();
        replica.tools.record.pair = Some(pair);
        replica.changed();
        Ok(())
    }

    /// Poses the destination's params at one key position of the shelf,
    /// stopping recording.
    pub fn choose_key(&mut self, session: SessionId, x: usize, y: usize) -> Result<(), Refusal> {
        let replica = self.recorder(session)?;
        let destination = replica.destination();
        let Some(primary) = &destination.primary else {
            return Err(Refusal::new(ErrorCode::NoParam, NO_PARAM));
        };
        let out_of_range = || Refusal::new(ErrorCode::BadRequest, "No key position there.");
        if x >= destination.x_positions.len() {
            return Err(out_of_range());
        }
        if destination.secondary.is_some() && y >= destination.y_positions.len() {
            return Err(out_of_range());
        }
        replica.stop_recording_quietly();
        replica.set_param(
            &primary.id,
            value_at_key(primary, x, &destination.x_positions),
        );
        if let Some(secondary) = &destination.secondary {
            replica.set_param(
                &secondary.id,
                value_at_key(secondary, y, &destination.y_positions),
            );
        }
        Ok(())
    }

    /// Poses one of the destination's params at its previous or next key
    /// position, as the shelf's steppers do when it has too many to show.
    /// A recording stops, as for any pose change.
    pub fn step_key(&mut self, session: SessionId, axis: Axis, step: Step) -> Result<(), Refusal> {
        let replica = self.recorder(session)?;
        let destination = replica.destination();
        let Some((param, index)) = dock::step_index(&destination, axis, step) else {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "No key position there.",
            ));
        };
        let positions = match axis {
            Axis::X => &destination.x_positions,
            Axis::Y => &destination.y_positions,
        };
        replica.set_param(&param.id, value_at_key(&param, index, positions));
        Ok(())
    }

    /// Poses one of the destination's params from its slider or number
    /// field, within its range. A recording stops, as for any pose change.
    pub fn set_record_value(
        &mut self,
        session: SessionId,
        param: &ParamId,
        value: f32,
    ) -> Result<(), Refusal> {
        let replica = self.recorder(session)?;
        let Some(info) = replica.params_now().into_iter().find(|p| &p.id == param) else {
            return Err(Refusal::new(
                ErrorCode::NoParam,
                format!("The model has no param {param}."),
            ));
        };
        if !value.is_finite() {
            return Err(Refusal::new(ErrorCode::BadRequest, "Enter a finite value."));
        }
        replica.set_param(
            param,
            value.clamp(info.min.min(info.max), info.max.max(info.min)),
        );
        Ok(())
    }

    /// Records one of the recorded fields' values, in the field's own unit,
    /// as one edit. Needs a recording.
    pub fn set_recorded_field(
        &mut self,
        session: SessionId,
        field: RecordedField,
        value: f32,
    ) -> Result<(), Refusal> {
        let replica = self.recorder(session)?;
        let Some(target) = replica.armed_target() else {
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_RECORDING));
        };
        if target.tool != RecordTool::Transform {
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_RECORDING));
        }
        let Some(posed) = replica.posed_at(&target) else {
            return Err(Refusal::new(ErrorCode::BadTarget, NO_NODE));
        };
        let properties = field.patch(&posed, value);
        self.record_now(
            session,
            Change::Properties {
                properties,
                authored_basis: false,
            },
        )
    }

    /// Records a change at the armed destination as it is now, as one edit:
    /// a key on a gizmo handle, an arrow nudge or a recorded field.
    pub(crate) fn record_now(&mut self, session: SessionId, change: Change) -> Result<(), Refusal> {
        let replica = self.recorder(session)?;
        let Some(target) = replica.armed_target() else {
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_RECORDING));
        };
        let rev = replica.rev();
        match replica.capture(&target) {
            Ok(recording) => self.commit_recording(session, &recording, &target, rev, &change),
            Err(error) => Err(self.recording_failed(session, &error)),
        }
    }

    /// One recording's writes as one `edit_apply` at `rev`, the revision the
    /// recording was captured at. A refusal stops recording and is a notice.
    pub(crate) fn commit_recording(
        &mut self,
        session: SessionId,
        recording: &Recording,
        target: &RecordTarget,
        rev: u64,
        change: &Change,
    ) -> Result<(), Refusal> {
        let writes = match writes(recording, change) {
            Ok(writes) => writes,
            Err(error) => return Err(self.recording_failed(session, &error)),
        };
        if writes.is_empty() {
            return Ok(());
        }
        let edits = recording_edits(target, writes);
        let command = Command::EditApply {
            session,
            if_rev: rev,
            edits,
        };
        self.send(command).map(drop).inspect_err(|_| {
            if let Some(replica) = self.replica_mut(session) {
                replica.stop_recording_quietly();
            }
        })
    }

    /// A recording that could not write stops, and says why.
    pub(crate) fn recording_failed(
        &mut self,
        session: SessionId,
        error: &RecordingError,
    ) -> Refusal {
        self.refuse_recording(
            session,
            Refusal::new(ErrorCode::BadTarget, error.to_string()),
        )
    }

    pub(crate) fn refuse_recording(&mut self, session: SessionId, refusal: Refusal) -> Refusal {
        if let Some(replica) = self.replica_mut(session) {
            replica.stop_recording_quietly();
        }
        self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
        refusal
    }

    /// Records the neutral shape at the keypoint: zero offsets on every
    /// mesh-shape binding of the destination that has a cell there.
    pub fn set_neutral_key(&mut self, session: SessionId) -> Result<(), Refusal> {
        self.key_action(session, true)
    }

    /// Unsets the keypoint on every mesh-shape binding of the destination,
    /// returning its cell to interpolation.
    pub fn clear_key(&mut self, session: SessionId) -> Result<(), Refusal> {
        self.key_action(session, false)
    }

    /// editing.tsx:318-336.
    fn key_action(&mut self, session: SessionId, neutral: bool) -> Result<(), Refusal> {
        let replica = self.recorder(session)?;
        let destination = replica.destination();
        let Some(target) = destination.target.clone() else {
            return Err(Refusal::new(ErrorCode::NoParam, NO_PARAM));
        };
        if target.tool != RecordTool::Shape {
            return Err(Refusal::new(ErrorCode::BadRequest, NOT_SHAPE));
        }
        if !neutral && !destination.authored_at(target.position) {
            return Err(Refusal::new(
                ErrorCode::BadTarget,
                "No keypoint is authored here.",
            ));
        }
        replica.stop_recording_quietly();
        let edits = key_edits(&target, &destination.relevant, neutral);
        if edits.is_empty() {
            return Ok(());
        }
        let command = replica.batch(edits);
        self.send(command).map(drop)
    }

    /// Posts the notices owed for recordings that stopped on their own.
    pub(crate) fn post_recording_stops(&mut self) {
        let sessions: Vec<SessionId> = self.tabs().iter().map(|tab| tab.session).collect();
        for session in sessions {
            let owed = self
                .replica_mut(session)
                .and_then(Replica::record_mut)
                .is_some_and(|record| std::mem::take(&mut record.owed));
            if owed {
                self.notify(NoticeLevel::Info, Some(session), STOPPED);
            }
        }
    }

    /// An undo or redo stops recording first, as the web's does.
    pub(crate) fn stop_recording_for_history(&mut self, session: SessionId) {
        if let Some(replica) = self.replica_mut(session) {
            replica.stop_recording_quietly();
        }
    }
}

fn key_edits(target: &RecordTarget, relevant: &[BindingInfo], neutral: bool) -> Vec<EditOp> {
    relevant
        .iter()
        .filter_map(|binding| {
            let cell = cell_at(binding, target.position)?;
            let params = BindingParams {
                param: binding.param.clone(),
                param_y: binding.param_y.clone(),
            };
            let node = target.node.clone();
            Some(if neutral {
                let value = match binding.identity {
                    BindingIdentity::Scalar { scalar } => BindingCellValue::Scalar(scalar),
                    BindingIdentity::Deform {
                        offset,
                        vertex_count,
                    } => BindingCellValue::Offsets(vec![offset; vertex_count as usize]),
                };
                EditOp::BindingCellsSet {
                    params,
                    edit: BindingCellsSetArgs {
                        node,
                        target: binding.target,
                        cells: vec![BindingCellWrite { cell, value }],
                    },
                }
            } else {
                EditOp::BindingCellsUnset {
                    params,
                    edit: BindingCellsUnsetArgs {
                        node,
                        target: binding.target,
                        cells: vec![cell],
                    },
                }
            })
        })
        .collect()
}
