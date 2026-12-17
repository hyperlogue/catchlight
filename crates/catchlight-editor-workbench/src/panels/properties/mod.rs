//! The properties panel: the selected node's fields and what hangs off
//! them (`properties-panel.tsx`, `inspector.tsx`, the mask and slot parts
//! of `model-panels.tsx`, and `rigging.tsx`).

mod masks;
mod number;
mod response;
mod slots;

use std::f32::consts::PI;
use std::path::PathBuf;

use catchlight_editor_protocol::{
    BlendMode, Command, NodeId, NodeInfo, NodeKind, NodePatch, ResponseBody, ReviewTarget,
    SessionId, SlotId, TexId,
};

pub use masks::{MASK_MODES, MaskRow, MasksView, NO_MASKS_HINT};
pub use number::{NumberRule, shown};
pub use response::{
    NO_OUTPUT_LABEL, ResponseInputView, ResponseNumber, ResponseView, SourceChoice, SourceKey,
};
pub use slots::{SLOTS_HINT, SlotRow, SlotsView};

use crate::jobs::JobId;
use crate::modes::Mode;
use crate::notices::NoticeLevel;
use crate::panels::official::EmptyState;
use crate::panels::review::{CommentButton, ReviewMarks};
use crate::panels::structure::{
    add_texture, arranging_base, artwork_encoding, kind_icon, kind_label, refuse_non_artwork,
    textures_of,
};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// The web's `EmptyState` without an icon draws its default, "select".
pub const NO_NODE_SELECTED: EmptyState = EmptyState {
    icon: "select",
    title: "No node selected",
    text: "Select a node on the canvas or in the tree to inspect its properties.",
};

/// The texture option that draws none.
pub const NO_TEXTURE_LABEL: &str = "none";

// The panel's own wording (`properties-panel.tsx`, `inspector.tsx`).
/// The name field's label.
pub const NAME_LABEL: &str = "Name";
/// The drop zone under a part's inspector, and its file dialog's title.
pub const REPLACE_ARTWORK: &str = "Replace artwork";
pub const REPLACE_ARTWORK_ICON: &str = "upload";
pub const IDENTITY_HEADING: &str = "Identity";

// Masks (`MasksPanel` in `model-panels.tsx`).
pub const MASKS_HEADING: &str = "Masks";
pub const MASK_SOURCE_PLACEHOLDER: &str = "Choose a source part…";
pub const ADD_MASK: &str = "Add mask";

// The mesh summary (`MeshPanel` in `rigging.tsx`): a count, then its word.
pub const MESH_HEADING: &str = "Mesh";
pub const VERTICES_WORD: &str = "vertices";
pub const TRIANGLES_WORD: &str = "triangles";
pub const EDIT_MESH_ON_ARTWORK: &str = "Edit mesh on artwork…";

// The motion response (`MotionResponsePanel` in `rigging.tsx`).
pub const RESPONSE_HEADING: &str = "Motion response";
pub const PERIOD_LABEL: &str = "Period";
pub const PERIOD_UNIT: &str = "s";
pub const DAMPING_LABEL: &str = "Damping ratio";
pub const OUTPUT_LABEL: &str = "Output";
pub const INPUT_LABEL: &str = "Input";
pub const GAIN_LABEL: &str = "Gain";
/// The field label of a slot input's projection angle, and its input's.
pub const ANGLE_LABEL: &str = "Angle";
pub const PROJECTION_ANGLE_LABEL: &str = "Projection angle";
pub const DEGREES_UNIT: &str = "°";
pub const REFERENCE_LENGTH_LABEL: &str = "Reference length";
pub const REMOVE_INPUT: &str = "Remove input";
pub const ADD_INPUT_PLACEHOLDER: &str = "Add input…";

// Vertex slots (`SlotsPanel` in `model-panels.tsx`).
pub const SLOTS_HEADING: &str = "Vertex slots";
pub const FILL_SLOT: &str = "Fill";
pub const ADD_SLOT: &str = "Add slot";

/// The properties panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// The node `mask_source` was chosen on; another node starts afresh.
    node: Option<NodeId>,
    mask_source: Option<NodeId>,
}

impl State {
    fn mask_source(&self, node: &NodeId) -> Option<&NodeId> {
        self.mask_source
            .as_ref()
            .filter(|_| self.node.as_ref() == Some(node))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertiesView {
    Empty(EmptyState),
    Node(Box<NodeProperties>),
}

/// One node's panel, top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeProperties {
    pub node: NodeId,
    pub name: String,
    pub kind: NodeKind,
    pub kind_label: &'static str,
    /// The kind's icon name.
    pub icon: &'static str,
    /// Shown above everything after a mesh apply emptied slots.
    pub emptied_warning: Option<String>,
    pub inspector: Vec<Section>,
    /// Whether a part's artwork can be replaced from a file.
    pub replace_artwork: bool,
    pub masks: Option<MasksView>,
    pub mesh: Option<MeshSummary>,
    pub motion_response: Option<ResponseView>,
    pub slots: Option<SlotsView>,
    /// Read only, closed by default: "Node ID", and "Parent" unless root.
    pub identity: Vec<(&'static str, String)>,
    /// Mesh mode holds the panel and record mode replaces it: it takes
    /// nothing outside arrange mode, nor while a saved version is on show.
    pub inert: bool,
    /// Starts a review comment on the node, from the panel's header.
    pub comment: CommentButton,
}

/// A run of inspector rows, with a heading when it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: Option<&'static str>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: &'static str,
    pub control: Control,
}

impl Row {
    /// A row of three axes or channels puts its inputs under the label,
    /// across the row (theme.css, an inspector row with a z or b axis).
    #[must_use]
    pub fn wide(&self) -> bool {
        matches!(&self.control, Control::Numbers(inputs)
            if inputs.iter().any(|input| matches!(input.axis, "z" | "b")))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    /// The name; commit with [`Workbench::commit_node_name`].
    Name(String),
    /// One input per axis or channel; commit with
    /// [`Workbench::commit_node_number`].
    Numbers(Vec<NumberInput>),
    /// Commit with [`Workbench::commit_node_flag`].
    Flag { field: FlagField, value: bool },
    /// Commit with [`Workbench::commit_blend_mode`].
    Blend {
        value: BlendMode,
        options: Vec<(BlendMode, String)>,
    },
    /// Commit with [`Workbench::commit_texture`]; `None` draws none.
    Texture {
        value: Option<TexId>,
        options: Vec<(Option<TexId>, String)>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct NumberInput {
    pub field: NumberField,
    /// "x", "r", or empty for a single value.
    pub axis: &'static str,
    /// For a screen reader: "Rotate x".
    pub label: String,
    /// In the field's display units.
    pub value: f32,
    pub shown: String,
    /// "°" or "×", after the value.
    pub unit: Option<&'static str>,
    pub rule: NumberRule,
}

/// A number the inspector sets; an axis is 0 for x or red.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberField {
    Translate(usize),
    /// Shown and entered in degrees; the model holds radians.
    Rotate(usize),
    Scale(usize),
    ZOrder,
    Opacity,
    MaskThreshold,
    Tint(usize),
    ScreenTint(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagField {
    LockToRoot,
    Enabled,
    PropagateMeshgroup,
    MgTranslateChildren,
}

/// A node's mesh in numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshSummary {
    /// "12 vertices", on the section's header.
    pub badge: String,
    pub vertices: u32,
    pub triangles: u32,
    /// For a part, whether "Edit mesh on artwork" applies: it needs art.
    pub edit_on_artwork: Option<bool>,
    pub hint: Option<&'static str>,
}

/// Said under a part's mesh while it has no art (`MeshPanel`).
pub const NO_ART_FOR_MESH: &str = "Add artwork to generate a mesh from its silhouette.";

const XYZ: [&str; 3] = ["x", "y", "z"];
const RGB: [&str; 3] = ["r", "g", "b"];

/// A blend mode as the select names it: "Color dodge".
fn blend_label(mode: BlendMode) -> String {
    let words = mode.wire_name().replace('_', " ");
    let mut chars = words.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The warning a mesh apply that emptied slots leaves, until another mode
/// is entered.
fn emptied_warning(slots: &[SlotId]) -> Option<String> {
    (!slots.is_empty()).then(|| {
        let names: Vec<&str> = slots.iter().map(SlotId::as_str).collect();
        format!(
            "Mesh applied. Reassign slots: {}. Open the Slots section below.",
            names.join(", ")
        )
    })
}

/// `node_get` at the replica's revision.
pub(crate) fn node_info(replica: &Replica, node: &NodeId) -> Option<NodeInfo> {
    match replica
        .query(&Command::NodeInfo {
            session: replica.session(),
            node: node.clone(),
        })
        .as_deref()
    {
        Ok(ResponseBody::NodeInfo { node }) => Some((**node).clone()),
        _ => None,
    }
}

impl NumberField {
    /// The value in display units, and how the field reads.
    fn read(
        self,
        info: &NodeInfo,
    ) -> Option<(
        f32,
        &'static str,
        &'static str,
        Option<&'static str>,
        NumberRule,
    )> {
        Some(match self {
            Self::Translate(axis) => (
                info.translate[axis],
                XYZ[axis],
                "Translate",
                None,
                NumberRule::ANY,
            ),
            Self::Rotate(axis) => (
                info.rotate[axis] * 180.0 / PI,
                XYZ[axis],
                "Rotate",
                Some("°"),
                NumberRule::ANY,
            ),
            Self::Scale(axis) => (
                info.scale[axis],
                XYZ[axis],
                "Scale",
                Some("×"),
                NumberRule::ANY,
            ),
            Self::ZOrder => (info.z_order, "", "Z order", None, NumberRule::ANY),
            Self::Opacity => (info.opacity?, "", "Opacity", None, NumberRule::UNIT),
            Self::MaskThreshold => (
                info.mask_threshold?,
                "",
                "Mask threshold",
                None,
                NumberRule::UNIT,
            ),
            Self::Tint(axis) => (info.tint?[axis], RGB[axis], "Tint", None, NumberRule::UNIT),
            Self::ScreenTint(axis) => (
                info.screen_tint?[axis],
                RGB[axis],
                "Screen tint",
                None,
                NumberRule::UNIT,
            ),
        })
    }

    fn input(self, info: &NodeInfo) -> Option<NumberInput> {
        let (value, axis, label, unit, rule) = self.read(info)?;
        Some(NumberInput {
            field: self,
            axis,
            label: if axis.is_empty() {
                label.to_owned()
            } else {
                format!("{label} {axis}")
            },
            value,
            shown: shown(value),
            unit,
            rule,
        })
    }

    /// The patch setting this field to `value`, in display units, leaving
    /// the node's other axes as they are.
    fn patch(self, info: &NodeInfo, value: f32) -> Option<NodePatch> {
        let mut patch = NodePatch::default();
        match self {
            Self::Translate(axis) => {
                let mut v = info.translate;
                v[axis] = value;
                patch.translate = Some(v);
            }
            Self::Rotate(axis) => {
                let mut v = info.rotate;
                v[axis] = value * PI / 180.0;
                patch.rotate = Some(v);
            }
            Self::Scale(axis) => {
                let mut v = info.scale;
                v[axis] = value;
                patch.scale = Some(v);
            }
            Self::ZOrder => patch.z_order = Some(value),
            Self::Opacity => patch.opacity = Some(value),
            Self::MaskThreshold => patch.mask_threshold = Some(value),
            Self::Tint(axis) => {
                let mut v = info.tint?;
                v[axis] = value;
                patch.tint = Some(v);
            }
            Self::ScreenTint(axis) => {
                let mut v = info.screen_tint?;
                v[axis] = value;
                patch.screen_tint = Some(v);
            }
        }
        Some(patch)
    }
}

fn numbers(info: &NodeInfo, fields: impl IntoIterator<Item = NumberField>) -> Control {
    Control::Numbers(
        fields
            .into_iter()
            .filter_map(|field| field.input(info))
            .collect(),
    )
}

/// The inspector's rows for a node, as `Fields` in `inspector.tsx` decides
/// them from what `node_get` reports for its kind. `Fields` also lists Id,
/// Kind and Parent, which theme.css hides; the identity section has them.
fn inspector(info: &NodeInfo, textures: &[(TexId, u32, u32)]) -> Vec<Section> {
    let flag = |label, field, value| Row {
        label,
        control: Control::Flag { field, value },
    };
    let top = Section {
        title: None,
        rows: vec![Row {
            label: "Name",
            control: Control::Name(info.name.clone()),
        }],
    };
    let transform = Section {
        title: Some("Transform"),
        rows: vec![
            Row {
                label: "Position",
                control: numbers(info, (0..3).map(NumberField::Translate)),
            },
            Row {
                label: "Rotation",
                control: numbers(info, (0..3).map(NumberField::Rotate)),
            },
            Row {
                label: "Scale",
                control: numbers(info, (0..2).map(NumberField::Scale)),
            },
            Row {
                label: "Z order",
                control: numbers(info, [NumberField::ZOrder]),
            },
            flag("Lock to root", FlagField::LockToRoot, info.lock_to_root),
        ],
    };
    let mut appearance = Section {
        title: Some("Appearance"),
        rows: vec![flag("Enabled", FlagField::Enabled, info.enabled)],
    };
    if info.opacity.is_some() {
        appearance.rows.push(Row {
            label: "Opacity",
            control: numbers(info, [NumberField::Opacity]),
        });
    }
    if info.mask_threshold.is_some() {
        appearance.rows.push(Row {
            label: "Mask threshold",
            control: numbers(info, [NumberField::MaskThreshold]),
        });
    }
    if let Some(value) = info.blend_mode {
        appearance.rows.push(Row {
            label: "Blend",
            control: Control::Blend {
                value,
                options: BlendMode::ALL
                    .iter()
                    .map(|&mode| (mode, blend_label(mode)))
                    .collect(),
            },
        });
    }
    if info.tint.is_some() {
        appearance.rows.push(Row {
            label: "Tint",
            control: numbers(info, (0..3).map(NumberField::Tint)),
        });
    }
    if info.screen_tint.is_some() {
        appearance.rows.push(Row {
            label: "Screen tint",
            control: numbers(info, (0..3).map(NumberField::ScreenTint)),
        });
    }
    if info.kind == NodeKind::Part {
        let options = std::iter::once((None, NO_TEXTURE_LABEL.to_owned()))
            .chain(
                textures
                    .iter()
                    .map(|(id, w, h)| (Some(id.clone()), format!("{id} ({w}×{h})"))),
            )
            .collect();
        appearance.rows.push(Row {
            label: "Texture",
            control: Control::Texture {
                value: info.texture.clone(),
                options,
            },
        });
    }
    let mut tail = Section {
        title: None,
        rows: Vec::new(),
    };
    if let Some(value) = info.propagate_meshgroup {
        tail.rows.push(flag(
            "Propagate mesh group",
            FlagField::PropagateMeshgroup,
            value,
        ));
    }
    if let Some(value) = info.mg_translate_children {
        tail.rows.push(flag(
            "Translate children",
            FlagField::MgTranslateChildren,
            value,
        ));
    }
    let mut sections = vec![top, transform, appearance];
    if !tail.rows.is_empty() {
        sections.push(tail);
    }
    sections
}

fn mesh_summary(info: &NodeInfo) -> Option<MeshSummary> {
    let vertices = info.vertex_count?;
    let part = info.kind == NodeKind::Part;
    Some(MeshSummary {
        badge: format!("{vertices} vertices"),
        vertices,
        triangles: info.triangle_count.unwrap_or(0),
        edit_on_artwork: part.then_some(info.texture.is_some()),
        hint: (part && info.texture.is_none()).then_some(NO_ART_FOR_MESH),
    })
}

impl Replica {
    pub fn properties_panel(&self) -> PropertiesView {
        let Some(info) = self.selection().and_then(|node| node_info(self, node)) else {
            return PropertiesView::Empty(NO_NODE_SELECTED);
        };
        let state = &self.panels.properties;
        let textures: Vec<(TexId, u32, u32)> = textures_of(self)
            .into_iter()
            .map(|t| (t.id, t.width, t.height))
            .collect();
        let part = info.kind == NodeKind::Part;
        let mut identity = vec![("Node ID", info.id.to_string())];
        if let Some(parent) = &info.parent {
            identity.push(("Parent", parent.to_string()));
        }
        PropertiesView::Node(Box::new(NodeProperties {
            node: info.id.clone(),
            name: info.name.clone(),
            kind: info.kind,
            kind_label: kind_label(info.kind),
            icon: kind_icon(info.kind),
            emptied_warning: emptied_warning(self.emptied_slots()),
            inspector: inspector(&info, &textures),
            replace_artwork: part,
            masks: self.masks_view(&info, state.mask_source(&info.id)),
            mesh: mesh_summary(&info),
            motion_response: self.response_view(&info),
            slots: part.then(|| self.slots_view(&info)),
            identity,
            inert: self.mode() != Mode::Arrange || self.viewing_version() || self.read_only(),
            comment: ReviewMarks::comment(
                ReviewTarget::Node {
                    node: info.id.clone(),
                },
                &info.name,
            ),
        }))
    }
}

impl Workbench {
    fn properties_node_info(&self, session: SessionId, node: &NodeId) -> Result<NodeInfo, Refusal> {
        node_info(arranging_base(self, session)?, node).ok_or_else(|| {
            Refusal::new(
                catchlight_editor_protocol::ErrorCode::NoNode,
                format!("the model has no node {node}"),
            )
        })
    }

    fn send_node_patch(
        &mut self,
        session: SessionId,
        node: NodeId,
        patch: NodePatch,
    ) -> Result<(), Refusal> {
        self.send(Command::NodeSet {
            session,
            node,
            patch,
        })
        .map(drop)
    }

    /// Commits the name field; unchanged text sends nothing.
    pub fn commit_node_name(
        &mut self,
        session: SessionId,
        node: NodeId,
        text: &str,
    ) -> Result<(), Refusal> {
        let info = self.properties_node_info(session, &node)?;
        if text == info.name {
            return Ok(());
        }
        let patch = NodePatch {
            name: Some(text.to_owned()),
            ..NodePatch::default()
        };
        self.send_node_patch(session, node, patch)
    }

    /// Commits one number field's text, in its display units. Text that is
    /// no edit by the field's [`NumberRule`] sends nothing.
    pub fn commit_node_number(
        &mut self,
        session: SessionId,
        node: NodeId,
        field: NumberField,
        text: &str,
    ) -> Result<(), Refusal> {
        let info = self.properties_node_info(session, &node)?;
        let Some((current, _, _, _, rule)) = field.read(&info) else {
            return Ok(());
        };
        let Some(value) = rule.accept(text, current) else {
            return Ok(());
        };
        let Some(patch) = field.patch(&info, value) else {
            return Ok(());
        };
        self.send_node_patch(session, node, patch)
    }

    pub fn commit_node_flag(
        &mut self,
        session: SessionId,
        node: NodeId,
        field: FlagField,
        value: bool,
    ) -> Result<(), Refusal> {
        let info = self.properties_node_info(session, &node)?;
        let mut patch = NodePatch::default();
        let current = match field {
            FlagField::LockToRoot => {
                patch.lock_to_root = Some(value);
                Some(info.lock_to_root)
            }
            FlagField::Enabled => {
                patch.enabled = Some(value);
                Some(info.enabled)
            }
            FlagField::PropagateMeshgroup => {
                patch.propagate_meshgroup = Some(value);
                info.propagate_meshgroup
            }
            FlagField::MgTranslateChildren => {
                patch.mg_translate_children = Some(value);
                info.mg_translate_children
            }
        };
        if current.is_none_or(|current| current == value) {
            return Ok(());
        }
        self.send_node_patch(session, node, patch)
    }

    pub fn commit_blend_mode(
        &mut self,
        session: SessionId,
        node: NodeId,
        mode: BlendMode,
    ) -> Result<(), Refusal> {
        let info = self.properties_node_info(session, &node)?;
        if info.blend_mode.is_none_or(|current| current == mode) {
            return Ok(());
        }
        let patch = NodePatch {
            blend_mode: Some(mode),
            ..NodePatch::default()
        };
        self.send_node_patch(session, node, patch)
    }

    /// Points a part at one of the model's textures, or at none.
    pub fn commit_texture(
        &mut self,
        session: SessionId,
        node: NodeId,
        texture: Option<TexId>,
    ) -> Result<(), Refusal> {
        let info = self.properties_node_info(session, &node)?;
        if info.kind != NodeKind::Part || info.texture == texture {
            return Ok(());
        }
        let patch = NodePatch {
            texture: Some(texture),
            ..NodePatch::default()
        };
        self.send_node_patch(session, node, patch)
    }

    /// Replaces a part's artwork with an image file, read on a job. The old
    /// texture goes if nothing else draws it.
    pub fn replace_artwork(
        &mut self,
        session: SessionId,
        node: NodeId,
        file: PathBuf,
    ) -> Result<JobId, Refusal> {
        arranging_base(self, session)?;
        refuse_non_artwork(self, session, std::slice::from_ref(&file))?;
        debug_assert!(artwork_encoding(&file).is_some());
        let label = format!(
            "Replacing artwork from {}",
            file.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        );
        Ok(self.spawn_job(
            crate::JobKind::Texture,
            label,
            Some(session),
            {
                let node = node.clone();
                move |host| add_texture(host, session, node, &file)
            },
            move |workbench, added: Result<(), String>| match added {
                Ok(()) => workbench.draft_aspect(session, &node, "artwork"),
                Err(message) => {
                    workbench.notify(NoticeLevel::Error, Some(session), message);
                }
            },
        ))
    }
}
