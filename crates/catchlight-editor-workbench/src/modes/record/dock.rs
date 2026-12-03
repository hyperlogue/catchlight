//! What record mode shows outside the viewport, as plain data: the editing
//! bar, the mode buttons, the recording inspector and the key shelf
//! (packages/editor-web/src/lib/recording-panel.tsx).

use std::f32::consts::PI;

use catchlight_editor_core::RecordProperties;
use catchlight_editor_protocol::{NodeKind, ParamId, ParamInfo};

use super::{Axis, Destination, RecordTool, Step, normalized, value_at_key};
use crate::panels::official::EmptyState;
use crate::panels::properties::NumberRule;
use crate::{Mode, Replica};

/// More key positions than this together show as steppers instead
/// (recording-panel.tsx:22).
pub const MAX_SHELF_CELLS: usize = 256;

const NO_SELECTION: EmptyState = EmptyState {
    icon: "key",
    title: "Choose what to record",
    text: super::NO_NODE,
};
const NO_PARAMS: EmptyState = EmptyState {
    icon: "key",
    title: "No params",
    text: super::NO_PARAM,
};

/// A number as the web's panels print it: up to five decimals, a sign on
/// anything but zero, thousands grouped (recording-panel.tsx:16-20).
#[must_use]
pub fn display(n: f32) -> String {
    let rounded = (f64::from(n) * 1e5).round() / 1e5;
    if rounded.is_nan() {
        return "NaN".to_owned();
    }
    if rounded == 0.0 {
        return "0".to_owned();
    }
    if rounded.is_infinite() {
        return if rounded > 0.0 { "+∞" } else { "-∞" }.to_owned();
    }
    let digits = format!("{:.5}", rounded.abs());
    let digits = digits.trim_end_matches('0').trim_end_matches('.');
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let mut grouped = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if rounded > 0.0 { '+' } else { '-' };
    if fraction.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{fraction}")
    }
}

/// One of the workspace's mode buttons (recording-panel.tsx:24-90).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeButton {
    pub mode: Mode,
    pub label: &'static str,
    pub icon: &'static str,
    /// The tooltip.
    pub title: &'static str,
    pub pressed: bool,
    pub enabled: bool,
    /// Shows the recording dot.
    pub recording: bool,
}

/// Record mode's view outside the viewport; `None` in other modes.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordDock {
    pub bar: EditingBar,
    /// The right-hand panel, in place of the properties.
    pub inspector: InspectorView,
    /// The dock's Keypoints tab, in place of the bindings.
    pub keys: KeysView,
}

/// The bar over the viewport (recording-panel.tsx:92-158).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditingBar {
    pub title: &'static str,
    /// The selected node's name, or "Choose a node".
    pub node: String,
    /// The destination, as in "Angle +0.5 · Mesh shape".
    pub detail: String,
    pub state: &'static str,
    pub button: RecordButton,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordButton {
    pub label: &'static str,
    pub recording: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InspectorView {
    Empty(EmptyState),
    Ready(Box<RecordInspector>),
}

/// The recording inspector (recording-panel.tsx:160-354).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordInspector {
    pub node: String,
    /// "mesh" for the mesh shape, "key" for the transform.
    pub icon: &'static str,
    pub subtitle: &'static str,
    pub tools: [ToolChoice; 2],
    pub params: Vec<ParamChoice>,
    /// The chosen param.
    pub param: Option<ParamId>,
    /// The empty choice while the model has no param.
    pub placeholder: Option<&'static str>,
    /// The other param of the pair, as in "Paired with Angle Y".
    pub paired_with: Option<PairNote>,
    /// Above the param choice.
    pub param_label: &'static str,
    /// Above the pair choice.
    pub pair_label: &'static str,
    /// Offered only when there is more than one.
    pub pairs: Vec<PairChoice>,
    pub target: TargetCard,
    pub hint: &'static str,
    pub body: InspectorBody,
    pub footer: &'static str,
    /// "Edit base mesh…", into mesh mode on a part with artwork.
    pub edit_mesh_enabled: bool,
    pub edit_mesh: &'static str,
}

/// "Paired with" and the other param of the pair, which the web
/// emphasises (recording-panel.tsx:241-249).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairNote {
    pub lead: &'static str,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolChoice {
    pub tool: RecordTool,
    pub label: &'static str,
    pub icon: &'static str,
    pub pressed: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamChoice {
    pub id: ParamId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairChoice {
    pub x: ParamId,
    pub y: ParamId,
    /// As in "Angle X × Angle Y".
    pub label: String,
    pub chosen: bool,
}

/// What the recording writes and where (recording-panel.tsx:259-290).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetCard {
    pub heading: &'static str,
    pub what: &'static str,
    /// As in "Angle +0.5", or "No param selected".
    pub x: String,
    pub y: Option<String>,
    /// As in "Authored keypoint" or "Derived · no keypoint authored here".
    pub state: String,
    pub authored: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InspectorBody {
    Shape(ShapeActions),
    Fields(RecordedFields),
    /// No recording can start here, so there are no posed values to show.
    NoFields(&'static str),
}

/// The mesh shape's instructions and keypoint actions
/// (recording-panel.tsx:296-336).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeActions {
    pub instructions: &'static str,
    /// The disclosure holding the actions, closed at first.
    pub title: &'static str,
    pub neutral: &'static str,
    pub neutral_enabled: bool,
    pub clear: &'static str,
    pub clear_enabled: bool,
    pub note: &'static str,
}

/// The posed values a recording starts from, which a field edit records
/// over (recording-panel.tsx:356-466). Editable only while recording.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedFields {
    pub enabled: bool,
    pub position: [f32; 2],
    /// Degrees about Z.
    pub rotation: f32,
    pub scale: [f32; 2],
    pub draw_order: f32,
    /// On parts and composites only, under a closed disclosure.
    pub appearance: Option<Appearance>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    /// Percent, 0..=100.
    pub opacity: f32,
    pub tint: [f32; 3],
    pub screen_tint: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    Red,
    Green,
    Blue,
}

impl Channel {
    const fn index(self) -> usize {
        match self {
            Self::Red => 0,
            Self::Green => 1,
            Self::Blue => 2,
        }
    }
}

/// One recorded field, in its own unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecordedField {
    PositionX,
    PositionY,
    /// Degrees.
    Rotation,
    ScaleX,
    ScaleY,
    DrawOrder,
    /// Percent; clamped to 0..=100.
    Opacity,
    /// Not below 0.
    Tint(Channel),
    ScreenTint(Channel),
}

/// A group of recorded fields under one label, as in "Position" over X
/// and Y.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldGroup {
    pub label: &'static str,
    pub inputs: Vec<FieldInput>,
}

/// One recorded field's number input, committed with
/// [`Workbench::set_recorded_field`](crate::Workbench::set_recorded_field).
#[derive(Debug, Clone, PartialEq)]
pub struct FieldInput {
    pub field: RecordedField,
    /// For a screen reader: "Recorded position X".
    pub label: &'static str,
    /// Inside the field, before the value: "X", "R".
    pub prefix: Option<&'static str>,
    /// After the value: "°", "%".
    pub unit: Option<&'static str>,
    pub value: f32,
    pub rule: NumberRule,
}

impl RecordedFields {
    /// The "Transform" disclosure's title, open at first.
    pub const TRANSFORM: &'static str = "Transform";
    /// The "Appearance" disclosure's title, closed at first.
    pub const APPEARANCE: &'static str = "Appearance";

    /// Position, rotation, scale and draw order, as the web lays them out
    /// (recording-panel.tsx:378-438).
    #[must_use]
    pub fn transform(&self) -> Vec<FieldGroup> {
        use RecordedField::{DrawOrder, PositionX, PositionY, Rotation, ScaleX, ScaleY};
        let group = |label, inputs: &[(RecordedField, f32)]| FieldGroup {
            label,
            inputs: inputs.iter().map(|&(f, v)| f.input(v)).collect(),
        };
        vec![
            group(
                "Position",
                &[(PositionX, self.position[0]), (PositionY, self.position[1])],
            ),
            group("Rotation", &[(Rotation, self.rotation)]),
            group("Scale", &[(ScaleX, self.scale[0]), (ScaleY, self.scale[1])]),
            group("Draw order", &[(DrawOrder, self.draw_order)]),
        ]
    }

    /// Opacity, tint and screen tint, on parts and composites only
    /// (recording-panel.tsx:440-466).
    #[must_use]
    pub fn appearance_groups(&self) -> Option<Vec<FieldGroup>> {
        let a = self.appearance.as_ref()?;
        let channels = |make: fn(Channel) -> RecordedField, values: [f32; 3]| {
            [Channel::Red, Channel::Green, Channel::Blue]
                .into_iter()
                .zip(values)
                .map(|(c, v)| make(c).input(v))
                .collect()
        };
        Some(vec![
            FieldGroup {
                label: "Opacity",
                inputs: vec![RecordedField::Opacity.input(a.opacity)],
            },
            FieldGroup {
                label: "Tint",
                inputs: channels(RecordedField::Tint, a.tint),
            },
            FieldGroup {
                label: "Screen",
                inputs: channels(RecordedField::ScreenTint, a.screen_tint),
            },
        ])
    }
}

impl RecordedField {
    fn input(self, value: f32) -> FieldInput {
        let rgb = |c: Channel| Some(["R", "G", "B"][c.index()]);
        let (label, prefix, unit, rule) = match self {
            Self::PositionX => ("Recorded position X", Some("X"), None, NumberRule::ANY),
            Self::PositionY => ("Recorded position Y", Some("Y"), None, NumberRule::ANY),
            Self::Rotation => ("Recorded rotation", None, Some("°"), NumberRule::ANY),
            Self::ScaleX => ("Recorded scale X", Some("X"), None, NumberRule::ANY),
            Self::ScaleY => ("Recorded scale Y", Some("Y"), None, NumberRule::ANY),
            Self::DrawOrder => ("Recorded draw order", None, None, NumberRule::ANY),
            Self::Opacity => (
                "Recorded opacity",
                None,
                Some("%"),
                NumberRule::between(0.0, 100.0),
            ),
            Self::Tint(c) => (
                [
                    "Recorded Tint red",
                    "Recorded Tint green",
                    "Recorded Tint blue",
                ][c.index()],
                rgb(c),
                None,
                NumberRule::at_least(0.0),
            ),
            Self::ScreenTint(c) => (
                [
                    "Recorded Screen red",
                    "Recorded Screen green",
                    "Recorded Screen blue",
                ][c.index()],
                rgb(c),
                None,
                NumberRule::at_least(0.0),
            ),
        };
        FieldInput {
            field: self,
            label,
            prefix,
            unit,
            value,
            rule,
        }
    }

    /// The posed values with this field set to `value`, each property whole
    /// (recording-panel.tsx:378-460).
    pub(crate) fn patch(self, posed: &RecordProperties, value: f32) -> RecordProperties {
        let mut patch = RecordProperties::default();
        match self {
            Self::PositionX | Self::PositionY => {
                let mut translate = posed.translate.unwrap_or_default();
                translate[usize::from(self == Self::PositionY)] = value;
                patch.translate = Some(translate);
            }
            Self::Rotation => {
                let [x, y, _] = posed.rotate.unwrap_or_default();
                patch.rotate = Some([x, y, value * PI / 180.0]);
            }
            Self::ScaleX | Self::ScaleY => {
                let mut scale = posed.scale.unwrap_or([1.0, 1.0]);
                scale[usize::from(self == Self::ScaleY)] = value;
                patch.scale = Some(scale);
            }
            Self::DrawOrder => patch.z_order = Some(value),
            Self::Opacity => patch.opacity = Some(value.clamp(0.0, 100.0) / 100.0),
            Self::Tint(channel) => {
                let mut tint = posed.tint.unwrap_or_default();
                tint[channel.index()] = value.max(0.0);
                patch.tint = Some(tint);
            }
            Self::ScreenTint(channel) => {
                let mut tint = posed.screen_tint.unwrap_or_default();
                tint[channel.index()] = value.max(0.0);
                patch.screen_tint = Some(tint);
            }
        }
        patch
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeysView {
    Empty(EmptyState),
    Shelf(KeyShelf),
}

/// The dock's key shelf (recording-panel.tsx:468-624).
#[derive(Debug, Clone, PartialEq)]
pub struct KeyShelf {
    /// The selected node's name, or "Selection".
    pub node: String,
    pub what: &'static str,
    pub legend: &'static str,
    /// The destination's params, posed from here.
    pub sliders: Vec<KeySlider>,
    pub keys: KeyLayout,
    pub hint: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeySlider {
    pub param: ParamId,
    pub name: String,
    /// The number field beside it, for a screen reader: "Angle recording
    /// value".
    pub value_label: String,
    pub value: f32,
    pub min: f32,
    pub max: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyLayout {
    /// One param: a strip of its key positions.
    Strip(Vec<KeyButton>),
    /// A pair: a grid, its top row the pair's last key position.
    Matrix(KeyMatrix),
    /// More than [`MAX_SHELF_CELLS`] together: a stepper per param.
    Steppers {
        hint: &'static str,
        steppers: Vec<KeyStepper>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyMatrix {
    /// As in "Angle Y ↑".
    pub y_label: String,
    /// As in "Angle X →".
    pub x_label: String,
    pub columns: Vec<String>,
    pub rows: Vec<MatrixRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatrixRow {
    pub label: String,
    pub keys: Vec<KeyButton>,
}

/// A key position, chosen by [`Workbench::choose_key`](crate::Workbench::choose_key)
/// with its `x` and `y`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyButton {
    pub x: usize,
    pub y: usize,
    /// As in "Angle +0.5, Angle Y -1".
    pub label: String,
    /// The first param's value there; a matrix cell shows none.
    pub value: String,
    pub state: &'static str,
    pub authored: bool,
    /// The pose is at this key.
    pub selected: bool,
    /// Recording here.
    pub recording: bool,
}

/// Steps one param through its key positions with
/// [`Workbench::step_key`](crate::Workbench::step_key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyStepper {
    pub axis: Axis,
    pub param: ParamId,
    /// As in "Angle · 300 positions".
    pub label: String,
    pub previous: bool,
    pub next: bool,
    /// The buttons' words: "Previous" and "Next".
    pub previous_label: &'static str,
    pub next_label: &'static str,
}

/// The key index a step goes to, with its param (recording-panel.tsx:568-573).
pub fn step_index(destination: &Destination, axis: Axis, step: Step) -> Option<(ParamInfo, usize)> {
    let (x, y) = destination.key();
    let (param, positions, current, index) = match axis {
        Axis::X => (
            destination.primary.as_ref()?,
            &destination.x_positions,
            x,
            0,
        ),
        Axis::Y => (
            destination.secondary.as_ref()?,
            &destination.y_positions,
            y,
            1,
        ),
    };
    let at = normalized(param, destination.values[index]);
    let len = positions.len() as isize;
    let next = current.map_or_else(
        || {
            positions
                .iter()
                .position(|&p| p > at)
                .map_or(-1, |i| i as isize)
        },
        |c| c as isize + 1,
    );
    let previous =
        current.map_or_else(|| if next < 0 { len } else { next } - 1, |c| c as isize - 1);
    let wanted = match step {
        Step::Previous => previous,
        Step::Next => next,
    };
    (0..len)
        .contains(&wanted)
        .then(|| (param.clone(), wanted as usize))
}

fn plural_properties(n: usize) -> String {
    format!("{n} {}", if n == 1 { "property" } else { "properties" })
}

impl Replica {
    /// The mode buttons, in order; only arrange while a saved version is on
    /// show. The web also disables them while an edit is in flight; edits
    /// here finish before the call returns.
    #[must_use]
    pub fn mode_buttons(&self) -> [ModeButton; 3] {
        let mode = self.mode();
        let viewing = self.viewing_version();
        let artwork = self
            .selection()
            .and_then(|node| self.node_info(node))
            .is_some_and(|info| info.kind == NodeKind::Part && info.texture.is_some());
        let recording = self.recording();
        [
            ModeButton {
                mode: Mode::Arrange,
                label: "Arrange",
                icon: "select",
                title: "Arrange the model",
                pressed: mode == Mode::Arrange,
                enabled: true,
                recording: false,
            },
            ModeButton {
                mode: Mode::Mesh,
                label: "Mesh",
                icon: "mesh",
                title: "Edit mesh on artwork (M)",
                pressed: mode == Mode::Mesh,
                enabled: !viewing && (mode == Mode::Mesh || artwork),
                recording: false,
            },
            ModeButton {
                mode: Mode::Record,
                label: "Record",
                icon: "key",
                title: "Record parameter keypoints (R)",
                pressed: mode == Mode::Record,
                enabled: !viewing,
                recording,
            },
        ]
    }

    /// What record mode shows outside the viewport; `None` in other modes.
    #[must_use]
    pub fn record_dock(&self) -> Option<RecordDock> {
        self.record()?;
        let destination = self.destination();
        let recording = self.recording();
        Some(RecordDock {
            bar: bar(&destination, recording),
            inspector: self.inspector(&destination, recording),
            keys: shelf(&destination, recording),
        })
    }

    fn inspector(&self, d: &Destination, recording: bool) -> InspectorView {
        let Some(info) = &d.info else {
            return InspectorView::Empty(NO_SELECTION);
        };
        let vertices = info.vertex_count.unwrap_or(0) > 0;
        let tool = d.tool;
        let authored = d
            .target
            .as_ref()
            .is_some_and(|target| d.authored_at(target.position));
        let keyed = d.target.as_ref().map_or(0, |target| {
            d.relevant
                .iter()
                .filter(|b| super::authored_at(b, target.position))
                .count()
        });
        let target = TargetCard {
            heading: if recording {
                "Recording here"
            } else {
                "Selected keypoint"
            },
            what: tool.label(),
            x: d.primary.as_ref().map_or_else(
                || "No param selected".to_owned(),
                |p| format!("{} {}", p.name, display(d.values[0])),
            ),
            y: d.secondary
                .as_ref()
                .map(|p| format!("{} {}", p.name, display(d.values[1]))),
            state: if d.target.is_none() {
                "Choose a parameter".to_owned()
            } else if authored {
                match tool {
                    RecordTool::Shape => "Authored keypoint".to_owned(),
                    RecordTool::Transform => format!("{} keyed", plural_properties(keyed)),
                }
            } else {
                "Derived · no keypoint authored here".to_owned()
            },
            authored,
        };
        let body = match tool {
            RecordTool::Shape => InspectorBody::Shape(ShapeActions {
                instructions: "Drag a vertex on the canvas to shape the artwork. The base mesh \
                               stays fixed.",
                title: "Keypoint actions",
                neutral: "Set neutral shape",
                neutral_enabled: d.target.is_some(),
                clear: "Clear authored keypoint",
                clear_enabled: d.target.is_some() && authored,
                note: "Neutral records zero offsets. Clear returns this cell to interpolation.",
            }),
            RecordTool::Transform => match d.target.as_ref().and_then(|t| self.posed_at(t)) {
                Some(posed) => InspectorBody::Fields(fields(&posed, recording)),
                None => InspectorBody::NoFields(
                    "Choose a key position to inspect and edit its posed values.",
                ),
            },
        };
        let name = |id: &ParamId| {
            d.params
                .iter()
                .find(|p| &p.id == id)
                .map_or_else(|| id.to_string(), |p| p.name.clone())
        };
        let paired_with = d.secondary.as_ref().map(|secondary| PairNote {
            lead: "Paired with",
            name: if d.param.as_ref() == Some(&secondary.id) {
                d.primary
                    .as_ref()
                    .map_or_else(String::new, |p| p.name.clone())
            } else {
                secondary.name.clone()
            },
        });
        let pairs = if d.pairs.len() > 1 {
            d.pairs
                .iter()
                .map(|(x, y)| PairChoice {
                    x: x.clone(),
                    y: y.clone(),
                    label: format!("{} × {}", name(x), name(y)),
                    chosen: d.pair.as_ref() == Some(&(x.clone(), y.clone())),
                })
                .collect()
        } else {
            Vec::new()
        };
        InspectorView::Ready(Box::new(RecordInspector {
            node: info.name.clone(),
            icon: match tool {
                RecordTool::Shape => "mesh",
                RecordTool::Transform => "key",
            },
            subtitle: "Recording destination",
            tools: [
                ToolChoice {
                    tool: RecordTool::Shape,
                    label: "Mesh shape",
                    icon: "mesh",
                    pressed: tool == RecordTool::Shape,
                    enabled: vertices,
                },
                ToolChoice {
                    tool: RecordTool::Transform,
                    label: "Transform",
                    icon: "select",
                    pressed: tool == RecordTool::Transform,
                    enabled: true,
                },
            ],
            params: d
                .params
                .iter()
                .map(|p| ParamChoice {
                    id: p.id.clone(),
                    name: p.name.clone(),
                })
                .collect(),
            param: d.param.clone(),
            placeholder: d.params.is_empty().then_some("Create a param below"),
            paired_with,
            param_label: "Driven by",
            pair_label: "Param pair",
            pairs,
            target,
            hint: if recording {
                "Each completed gesture records this keypoint. Escape cancels the current drag."
            } else {
                "Start recording to capture edits at this keypoint. Your first edit creates the \
                 keypoint."
            },
            body,
            footer: "Changing the selection or scrubbing a param stops recording. Stop recording \
                     keeps the keypoints you have already made.",
            edit_mesh_enabled: info.kind == NodeKind::Part && info.texture.is_some(),
            edit_mesh: "Edit base mesh…",
        }))
    }
}

fn bar(d: &Destination, recording: bool) -> EditingBar {
    let detail = d.primary.as_ref().map_or_else(
        || "Choose a param to define the recording destination".to_owned(),
        |x| {
            let pair = d.secondary.as_ref().map_or_else(String::new, |y| {
                format!(" × {} {}", y.name, display(d.values[1]))
            });
            format!(
                "{} {}{pair} · {}",
                x.name,
                display(d.values[0]),
                d.tool.label()
            )
        },
    );
    let vertices = d
        .info
        .as_ref()
        .is_some_and(|info| info.vertex_count.unwrap_or(0) > 0);
    EditingBar {
        title: if recording {
            "Recording keypoint"
        } else {
            "Record a keypoint"
        },
        node: d
            .info
            .as_ref()
            .map_or_else(|| "Choose a node".to_owned(), |info| info.name.clone()),
        detail,
        state: "Motion responses paused",
        button: RecordButton {
            label: if recording {
                "Stop recording"
            } else {
                "Start recording"
            },
            recording,
            enabled: d.info.is_some()
                && d.primary.is_some()
                && (d.tool == RecordTool::Transform || vertices),
        },
    }
}

fn fields(posed: &RecordProperties, recording: bool) -> RecordedFields {
    let translate = posed.translate.unwrap_or_default();
    let scale = posed.scale.unwrap_or([1.0, 1.0]);
    RecordedFields {
        enabled: recording,
        position: [translate[0], translate[1]],
        rotation: posed.rotate.unwrap_or_default()[2] * 180.0 / PI,
        scale,
        draw_order: posed.z_order.unwrap_or(0.0),
        appearance: posed.opacity.map(|opacity| Appearance {
            opacity: opacity * 100.0,
            tint: posed.tint.unwrap_or_default(),
            screen_tint: posed.screen_tint.unwrap_or_default(),
        }),
    }
}

fn shelf(d: &Destination, recording: bool) -> KeysView {
    let Some(primary) = &d.primary else {
        return KeysView::Empty(NO_PARAMS);
    };
    let secondary = d.secondary.as_ref();
    let (at_x, at_y) = d.key();
    let compact = d.x_positions.len() * d.y_positions.len() > MAX_SHELF_CELLS;
    let key = |x: usize, y: usize| {
        let x_value = display(value_at_key(primary, x, &d.x_positions));
        let label = match secondary {
            Some(s) => format!(
                "{} {x_value}, {} {}",
                primary.name,
                s.name,
                display(value_at_key(s, y, &d.y_positions))
            ),
            None => format!("{} {x_value}", primary.name),
        };
        let authored = d.authored_at([
            d.x_positions.get(x).copied().unwrap_or(0.0),
            d.y_positions.get(y).copied().unwrap_or(0.0),
        ]);
        let selected = at_x == Some(x) && at_y == Some(y);
        KeyButton {
            x,
            y,
            label,
            value: x_value,
            state: if authored { "Authored" } else { "Derived" },
            authored,
            selected,
            recording: selected && recording,
        }
    };
    let keys = if compact {
        let stepper = |axis: Axis, param: &ParamInfo, positions: &[f32]| {
            let can = |step| step_index(d, axis, step).is_some();
            KeyStepper {
                axis,
                param: param.id.clone(),
                label: format!("{} · {} positions", param.name, positions.len()),
                previous: can(Step::Previous),
                next: can(Step::Next),
                previous_label: "Previous",
                next_label: "Next",
            }
        };
        let mut steppers = vec![stepper(Axis::X, primary, &d.x_positions)];
        if let Some(s) = secondary {
            steppers.push(stepper(Axis::Y, s, &d.y_positions));
        }
        KeyLayout::Steppers {
            hint: "Too many key positions to show together. Use the sliders or step through \
                   each param’s key positions.",
            steppers,
        }
    } else if let Some(s) = secondary {
        KeyLayout::Matrix(KeyMatrix {
            y_label: format!("{} ↑", s.name),
            x_label: format!("{} →", primary.name),
            columns: (0..d.x_positions.len())
                .map(|x| display(value_at_key(primary, x, &d.x_positions)))
                .collect(),
            rows: (0..d.y_positions.len())
                .rev()
                .map(|y| MatrixRow {
                    label: display(value_at_key(s, y, &d.y_positions)),
                    keys: (0..d.x_positions.len()).map(|x| key(x, y)).collect(),
                })
                .collect(),
        })
    } else {
        KeyLayout::Strip((0..d.x_positions.len()).map(|x| key(x, 0)).collect())
    };
    let slider = |p: &ParamInfo, value: f32| KeySlider {
        param: p.id.clone(),
        name: p.name.clone(),
        value_label: format!("{} recording value", p.name),
        value,
        min: p.min,
        max: p.max,
    };
    let mut sliders = vec![slider(primary, d.values[0])];
    if let Some(s) = secondary {
        sliders.push(slider(s, d.values[1]));
    }
    KeysView::Shelf(KeyShelf {
        node: d
            .info
            .as_ref()
            .map_or_else(|| "Selection".to_owned(), |info| info.name.clone()),
        what: d.tool.label(),
        legend: "◇ derived   ◆ authored",
        sliders,
        keys,
        hint: if recording {
            "Recording is on. Scrubbing stops capture; completed edits are kept."
        } else {
            "Scrub to preview, then start recording at any value. Only edited properties receive \
             a key."
        },
    })
}
