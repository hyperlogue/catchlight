//! What mesh mode shows outside the viewport, as plain data: the editing
//! bar, the tools over the canvas, the canvas's caption and opacity slider,
//! and the inspector with its generate form
//! (packages/editor-web/src/lib/mesh-editor.tsx, and the editing bar in
//! recording-panel.tsx:92-158).

use catchlight_core::Vec2;

use super::{
    CONTOUR_MARGIN_DEFAULT, CONTOUR_MARGIN_MAX, CONTOUR_SPACING_DEFAULT, CONTOUR_SPACING_MAX,
    CONTOUR_SPACING_MIN, GRID_DEFAULT, GRID_MAX, GRID_MIN, Generate, MeshMode, MeshTool,
    OPACITY_MAX, OPACITY_MIN, OPACITY_STEP,
};
use crate::Replica;
use crate::chrome::Shortcut;
use crate::panels::properties::{NumberRule, shown};

/// Mesh mode's view outside the viewport; `None` in other modes.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshView {
    pub bar: MeshBar,
    pub tools: MeshTools,
    pub canvas: MeshCanvasView,
    /// The right-hand panel, in place of the properties.
    pub inspector: MeshInspector,
}

/// The bar over the viewport (recording-panel.tsx:92-158).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshBar {
    pub icon: &'static str,
    pub title: &'static str,
    /// The part's name.
    pub node: String,
    pub detail: &'static str,
    /// "Draft modified" or "Mesh draft".
    pub state: &'static str,
    /// [`Workbench::cancel_mesh`](crate::Workbench::cancel_mesh).
    pub cancel: BarButton,
    /// [`Workbench::apply_mesh`](crate::Workbench::apply_mesh): "Apply
    /// mesh", or "Done" with no changes.
    pub apply: BarButton,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarButton {
    pub label: &'static str,
    pub enabled: bool,
}

/// The toolbar over the canvas (mesh-editor.tsx:454-494).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshTools {
    /// Move, Add and Connect, for [`Replica::set_mesh_tool`].
    pub tools: [ToolButton; 3],
    /// [`Replica::delete_selected_vertices`].
    pub delete: ToolButton,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolButton {
    /// `None` for the delete button.
    pub tool: Option<MeshTool>,
    pub label: &'static str,
    pub icon: &'static str,
    /// The web's mesh tools have no keys; deleting is ⌫ or Delete.
    pub shortcut: Option<Shortcut>,
    pub pressed: bool,
    pub enabled: bool,
}

/// What lies over the canvas besides the tools (mesh-editor.tsx:420-444).
#[derive(Debug, Clone, PartialEq)]
pub struct MeshCanvasView {
    /// "Original artwork", with the part icon.
    pub caption: &'static str,
    pub caption_icon: &'static str,
    /// What the canvas is, or how the Connect tool works.
    pub subcaption: &'static str,
    pub opacity: OpacitySlider,
}

/// [`Replica::set_artwork_opacity`].
#[derive(Debug, Clone, PartialEq)]
pub struct OpacitySlider {
    pub label: &'static str,
    /// For a screen reader.
    pub description: &'static str,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

/// The inspector (mesh-editor.tsx:496-681).
#[derive(Debug, Clone, PartialEq)]
pub struct MeshInspector {
    pub icon: &'static str,
    /// The part's name.
    pub heading: String,
    pub subtitle: &'static str,
    pub explainer_title: &'static str,
    pub explainer: &'static str,
    pub vertices: MeshCount,
    pub triangles: MeshCount,
    /// While the model has moved past the draft.
    pub stale: Option<StaleCard>,
    /// Why the last change to the draft failed.
    pub error: Option<String>,
    /// The "Selection" disclosure, open at first.
    pub selection_title: &'static str,
    pub selection: SelectionView,
    pub nudge_hint: &'static str,
    pub generate: GenerateView,
    pub footer: &'static str,
    /// "Unsaved mesh changes" or "No mesh changes".
    pub draft_state: &'static str,
}

/// A number with the word after it, which the web always writes plural
/// (mesh-editor.tsx:526-533).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshCount {
    pub value: usize,
    /// "vertices" or "triangles".
    pub label: &'static str,
}

/// [`Workbench::reload_mesh`](crate::Workbench::reload_mesh) is its action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleCard {
    pub title: &'static str,
    pub text: &'static str,
    pub reload: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SelectionView {
    /// One vertex: its position, set with [`Replica::commit_vertex_position`].
    One {
        /// As in "Vertex 3", counted from 1.
        title: String,
        index: u32,
        /// Above "X" and "Y".
        label: &'static str,
        position: Box<[MeshNumber; 2]>,
    },
    /// None or several: "2 vertices selected", or how to select.
    Hint(String),
}

/// A number field of the inspector.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshNumber {
    /// For a screen reader.
    pub label: &'static str,
    /// Inside the field, before the value: "X", "C".
    pub prefix: Option<&'static str>,
    pub value: f32,
    pub shown: String,
    /// After the value: "px".
    pub unit: Option<&'static str>,
    pub rule: NumberRule,
    pub enabled: bool,
}

/// How the generate form makes a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GenerateMethod {
    /// "Trace artwork".
    #[default]
    Contour,
    /// "Regular grid".
    Grid,
}

impl GenerateMethod {
    const fn label(self) -> &'static str {
        match self {
            Self::Contour => "Trace artwork",
            Self::Grid => "Regular grid",
        }
    }
}

/// One of the generate form's numbers, committed with
/// [`Replica::commit_generate_field`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GenerateField {
    /// Texels between traced vertices.
    Spacing,
    /// Texels the trace keeps outside the art.
    Margin,
    Columns,
    Rows,
}

impl GenerateField {
    /// Whole texels or cells within the web's fields' limits
    /// (mesh-editor.tsx:607-647).
    #[must_use]
    pub const fn rule(self) -> NumberRule {
        let (min, max) = match self {
            Self::Spacing => (CONTOUR_SPACING_MIN, CONTOUR_SPACING_MAX),
            Self::Margin => (0, CONTOUR_MARGIN_MAX),
            Self::Columns | Self::Rows => (GRID_MIN, GRID_MAX),
        };
        NumberRule::whole(min as f32, max as f32)
    }
}

/// The generate form as the person left it, kept while mesh mode lasts
/// (mesh-editor.tsx:499-503).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenerateForm {
    pub method: GenerateMethod,
    pub spacing: u32,
    pub margin: u32,
    pub columns: u32,
    pub rows: u32,
}

impl Default for GenerateForm {
    fn default() -> Self {
        Self {
            method: GenerateMethod::Contour,
            spacing: CONTOUR_SPACING_DEFAULT,
            margin: CONTOUR_MARGIN_DEFAULT,
            columns: GRID_DEFAULT,
            rows: GRID_DEFAULT,
        }
    }
}

impl GenerateForm {
    pub(crate) const fn generate(self) -> Generate {
        match self.method {
            GenerateMethod::Contour => Generate::Contour {
                spacing: self.spacing,
                margin: self.margin,
            },
            GenerateMethod::Grid => Generate::Grid {
                cols: self.columns,
                rows: self.rows,
            },
        }
    }

    const fn get(&self, field: GenerateField) -> u32 {
        match field {
            GenerateField::Spacing => self.spacing,
            GenerateField::Margin => self.margin,
            GenerateField::Columns => self.columns,
            GenerateField::Rows => self.rows,
        }
    }

    const fn slot(&mut self, field: GenerateField) -> &mut u32 {
        match field {
            GenerateField::Spacing => &mut self.spacing,
            GenerateField::Margin => &mut self.margin,
            GenerateField::Columns => &mut self.columns,
            GenerateField::Rows => &mut self.rows,
        }
    }
}

/// The "Generate mesh" disclosure, closed at first
/// (mesh-editor.tsx:591-670).
#[derive(Debug, Clone, PartialEq)]
pub struct GenerateView {
    pub title: &'static str,
    /// The fields and the button take nothing: the draft is stale, or a
    /// mesh is being generated.
    pub enabled: bool,
    pub method_label: &'static str,
    /// For a screen reader.
    pub method_description: &'static str,
    pub method: GenerateMethod,
    /// Every method with its label, in order, for
    /// [`Replica::set_generate_method`].
    pub methods: [(GenerateMethod, &'static str); 2],
    /// Each with its field label: "Spacing" and "Margin", or "Grid" twice.
    pub fields: Vec<(&'static str, GenerateField, MeshNumber)>,
    /// [`Workbench::generate_draft`](crate::Workbench::generate_draft).
    pub button: GenerateButton,
    pub hint: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerateButton {
    /// "Generate draft", or "Generating…" while the job runs.
    pub label: &'static str,
    pub icon: &'static str,
    pub enabled: bool,
}

impl MeshMode {
    /// The form takes changes: the draft is not stale and no mesh is being
    /// generated.
    const fn form_open(&self) -> bool {
        !self.stale() && !self.generating()
    }
}

impl Replica {
    /// What mesh mode shows outside the viewport; `None` in other modes.
    #[must_use]
    pub fn mesh_view(&self) -> Option<MeshView> {
        let mesh = self.mesh()?;
        let name = self
            .node_info(mesh.node())
            .map_or_else(|| "Mesh".to_owned(), |info| info.name);
        let dirty = mesh.dirty();
        let stale = mesh.stale();
        let tool = |tool, label, icon| ToolButton {
            tool: Some(tool),
            label,
            icon,
            shortcut: None,
            pressed: mesh.tool() == tool,
            enabled: !stale,
        };
        Some(MeshView {
            bar: MeshBar {
                icon: "mesh",
                title: "Edit mesh",
                node: name.clone(),
                detail: "Original artwork · texture stays fixed",
                state: if dirty {
                    "Draft modified"
                } else {
                    "Mesh draft"
                },
                cancel: BarButton {
                    label: "Cancel",
                    enabled: true,
                },
                apply: BarButton {
                    label: if dirty { "Apply mesh" } else { "Done" },
                    enabled: !(stale && dirty),
                },
            },
            tools: MeshTools {
                tools: [
                    tool(MeshTool::Move, "Move vertices", "select"),
                    tool(MeshTool::Add, "Add vertex", "plus"),
                    tool(MeshTool::Connect, "Connect vertices", "link"),
                ],
                delete: ToolButton {
                    tool: None,
                    label: "Delete selected vertices",
                    icon: "trash",
                    shortcut: Some(Shortcut::key("⌫")),
                    pressed: false,
                    enabled: mesh.can_delete(),
                },
            },
            canvas: MeshCanvasView {
                caption: "Original artwork",
                caption_icon: "part",
                subcaption: if mesh.tool() == MeshTool::Connect {
                    "Solid edges are pinned · select two vertices to toggle"
                } else {
                    "Texture space · image stays fixed"
                },
                opacity: OpacitySlider {
                    label: "Artwork",
                    description: "Artwork preview opacity",
                    value: mesh.opacity(),
                    min: OPACITY_MIN,
                    max: OPACITY_MAX,
                    step: OPACITY_STEP,
                },
            },
            inspector: MeshInspector {
                icon: "mesh",
                heading: name,
                subtitle: "Editing base mesh",
                explainer_title: "Place the mesh on your artwork",
                explainer: "Vertices move over the image. Your drawing stays fixed.",
                vertices: MeshCount {
                    value: mesh.vertex_count(),
                    label: "vertices",
                },
                triangles: MeshCount {
                    value: mesh.triangle_count(),
                    label: "triangles",
                },
                stale: stale.then_some(StaleCard {
                    title: "The model changed",
                    text: "This draft is preserved, but it can’t overwrite newer edits.",
                    reload: "Reload mesh",
                }),
                error: mesh.error().map(str::to_owned),
                selection_title: "Selection",
                selection: selection(mesh),
                nudge_hint: "Arrow keys nudge by 1. Hold Shift for 10. Escape cancels a drag.",
                generate: generate(mesh),
                footer: "Apply saves one mesh edit and refits existing shape keys. Filled slots \
                         will need reassignment.",
                draft_state: if dirty {
                    "Unsaved mesh changes"
                } else {
                    "No mesh changes"
                },
            },
        })
    }

    /// One axis, 0 for x, of the single selected vertex's position, from a
    /// field's text. `false` when it is no edit or the draft refused it.
    pub fn commit_vertex_position(&mut self, axis: usize, text: &str) -> bool {
        let Some((index, at)) = self.mesh().and_then(MeshMode::selected_vertex) else {
            return false;
        };
        let current = if axis == 0 { at.x } else { at.y };
        let Some(value) = NumberRule::ANY.accept(text, current) else {
            return false;
        };
        let next = if axis == 0 {
            Vec2::new(value, at.y)
        } else {
            Vec2::new(at.x, value)
        };
        self.set_vertex_position(index, next)
    }

    /// `false` while the form is disabled.
    pub fn set_generate_method(&mut self, method: GenerateMethod) -> bool {
        let Some(mesh) = self.mesh_mut().filter(|mesh| mesh.form_open()) else {
            return false;
        };
        mesh.form.method = method;
        self.changed();
        true
    }

    /// A field of the generate form from its text; `false` when it is no
    /// edit, outside [`GenerateField::rule`], or the form is disabled.
    pub fn commit_generate_field(&mut self, field: GenerateField, text: &str) -> bool {
        let Some(mesh) = self.mesh_mut().filter(|mesh| mesh.form_open()) else {
            return false;
        };
        let current = mesh.form.get(field);
        let Some(value) = field.rule().accept(text, current as f32) else {
            return false;
        };
        *mesh.form.slot(field) = value as u32;
        self.changed();
        true
    }
}

fn selection(mesh: &MeshMode) -> SelectionView {
    if let Some((index, at)) = mesh.selected_vertex() {
        let enabled = !mesh.stale();
        let axis = |label, prefix, value: f32| MeshNumber {
            label,
            prefix: Some(prefix),
            value,
            shown: shown(value),
            unit: None,
            rule: NumberRule::ANY,
            enabled,
        };
        return SelectionView::One {
            title: format!("Vertex {}", index + 1),
            index,
            label: "Position",
            position: Box::new([
                axis("Mesh vertex X", "X", at.x),
                axis("Mesh vertex Y", "Y", at.y),
            ]),
        };
    }
    SelectionView::Hint(match mesh.selection().len() {
        0 => "Click a vertex to select it. Shift-click to select several.".to_owned(),
        n => format!("{n} vertices selected"),
    })
}

fn generate(mesh: &MeshMode) -> GenerateView {
    let enabled = mesh.form_open();
    let form = mesh.form;
    let number = |field: GenerateField, label, prefix, unit| {
        let value = form.get(field) as f32;
        MeshNumber {
            label,
            prefix,
            value,
            shown: shown(value),
            unit,
            rule: field.rule(),
            enabled,
        }
    };
    let fields = match form.method {
        GenerateMethod::Contour => vec![
            (
                "Spacing",
                GenerateField::Spacing,
                number(
                    GenerateField::Spacing,
                    "Draft mesh spacing",
                    None,
                    Some("px"),
                ),
            ),
            (
                "Margin",
                GenerateField::Margin,
                number(GenerateField::Margin, "Draft mesh margin", None, Some("px")),
            ),
        ],
        GenerateMethod::Grid => vec![
            (
                "Grid",
                GenerateField::Columns,
                number(
                    GenerateField::Columns,
                    "Draft mesh columns",
                    Some("C"),
                    None,
                ),
            ),
            (
                "Grid",
                GenerateField::Rows,
                number(GenerateField::Rows, "Draft mesh rows", Some("R"), None),
            ),
        ],
    };
    GenerateView {
        title: "Generate mesh",
        enabled,
        method_label: "Method",
        method_description: "Draft mesh method",
        method: form.method,
        methods: [GenerateMethod::Contour, GenerateMethod::Grid].map(|m| (m, m.label())),
        fields,
        button: GenerateButton {
            label: if mesh.generating() {
                "Generating…"
            } else {
                "Generate draft"
            },
            icon: "mesh",
            enabled,
        },
        hint: "Replaces this draft’s topology. You can Undo or Cancel before applying.",
    }
}
