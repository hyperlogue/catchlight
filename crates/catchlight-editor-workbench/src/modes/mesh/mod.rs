//! Mesh mode: one part's mesh edited over its artwork as a draft.
//!
//! The draft is the part's mesh at the revision it was taken at, with its
//! own undo history. Nothing reaches the session until it is applied as one
//! `mesh_set` at that revision; an edit from anywhere else in the meantime
//! makes it stale, and a stale draft can only be reloaded or dropped.
//!
//! Vertex positions are in the part's local space, Y up, in its local units;
//! the mesh camera's world is that space.

use std::sync::atomic::{AtomicU64, Ordering};

use catchlight_core::Vec2;
use catchlight_core::formats::clm::ClmIndices;
use catchlight_editor_core::{MeshError, WorkingMesh};
use catchlight_editor_protocol::{
    Camera, Command, ErrorCode, MeshSetArgs, NodeId, ResponseBody, SessionId,
};
use catchlight_editor_view::PartMeshDraft;

use crate::tools::Fitting;
use crate::tools::vertices::MeshOverlay;
use crate::{Background, Content, JobId, NoticeLevel, Refusal, Replica, Workbench};

/// An arrow key nudges the selected vertices by local units, Shift ten
/// (packages/editor-web/src/lib/mesh-editor.tsx:338).
pub const NUDGE_STEP: f32 = 1.0;
pub const NUDGE_SHIFT_STEP: f32 = 10.0;
/// Deleting may not leave fewer vertices than this (mesh-editor.tsx:483).
pub const MIN_VERTICES: usize = 3;
/// The artwork's opacity slider: `min="0.1" max="1" step="0.05"`, starting
/// at 1 (mesh-editor.tsx:69, 436-439).
pub const OPACITY_MIN: f32 = 0.1;
pub const OPACITY_MAX: f32 = 1.0;
pub const OPACITY_STEP: f32 = 0.05;
/// Contour spacing in texels, `min={1} max={4096}`, starting at 32
/// (mesh-editor.tsx:500, 611-612).
pub const CONTOUR_SPACING_MIN: u32 = 1;
pub const CONTOUR_SPACING_MAX: u32 = 4096;
pub const CONTOUR_SPACING_DEFAULT: u32 = 32;
/// Contour margin in texels, `min={0} max={128}`, starting at 4
/// (mesh-editor.tsx:501, 621-622).
pub const CONTOUR_MARGIN_MAX: u32 = 128;
pub const CONTOUR_MARGIN_DEFAULT: u32 = 4;
/// Grid columns and rows, `min={2} max={128}`, starting at 8
/// (mesh-editor.tsx:502-503, 632-633).
pub const GRID_MIN: u32 = 2;
pub const GRID_MAX: u32 = 128;
pub const GRID_DEFAULT: u32 = 8;
/// A press must move this far, in local units, before it drags
/// (mesh-editor.tsx:288).
pub(crate) const DRAG_THRESHOLD: f32 = 1e-6;

/// The web's messages (packages/editor-core/src/authoring.ts:67-73).
const STALE: &str = "The model changed. Reload the mesh draft before applying it.";
const UNCOVERED: &str =
    "The mesh does not cover any artwork. Add vertices over the image before applying.";
const DROPPED: &str = "The generated mesh was dropped because the draft changed while it was made.";

mod view;

pub use view::{
    BarButton, GenerateButton, GenerateField, GenerateForm, GenerateMethod, GenerateView, MeshBar,
    MeshCanvasView, MeshInspector, MeshNumber, MeshTools, MeshView, OpacitySlider, SelectionView,
    StaleCard, ToolButton,
};

/// What a primary press on the mesh canvas does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MeshTool {
    /// Selects and drags vertices.
    #[default]
    Move,
    /// A press on empty canvas adds a vertex; on a vertex, moves it.
    Add,
    /// Two vertices pressed in turn toggle the constraint edge between them.
    Connect,
}

/// How to generate a new mesh for the draft, in the artwork's texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generate {
    /// Traces the artwork's outline, with free vertices `spacing` apart
    /// inside it, `margin` outside the art.
    Contour { spacing: u32, margin: u32 },
    /// A regular grid over the art's bounds.
    Grid { cols: u32, rows: u32 },
}

impl Generate {
    /// Clamped to the web's fields' limits.
    #[must_use]
    pub fn clamped(self) -> Self {
        match self {
            Self::Contour { spacing, margin } => Self::Contour {
                spacing: spacing.clamp(CONTOUR_SPACING_MIN, CONTOUR_SPACING_MAX),
                margin: margin.min(CONTOUR_MARGIN_MAX),
            },
            Self::Grid { cols, rows } => Self::Grid {
                cols: cols.clamp(GRID_MIN, GRID_MAX),
                rows: rows.clamp(GRID_MIN, GRID_MAX),
            },
        }
    }
}

impl Default for Generate {
    fn default() -> Self {
        Self::Contour {
            spacing: CONTOUR_SPACING_DEFAULT,
            margin: CONTOUR_MARGIN_DEFAULT,
        }
    }
}

/// Marks each change to any draft, so a job started on one state can tell
/// whether the draft is still in it.
fn next_stamp() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What arrange mode had, put back on leaving mesh mode.
#[derive(Debug)]
pub(crate) struct Stash {
    pub(crate) camera: Camera,
    pub(crate) fitting: Fitting,
    pub(crate) background: Background,
}

/// Mesh mode's state on one replica: the draft, its selection and tools.
#[derive(Debug)]
pub struct MeshMode {
    node: NodeId,
    pub(crate) draft: PartMeshDraft,
    /// The revision the draft was taken at.
    rev: u64,
    stale: bool,
    pub(crate) stamp: u64,
    /// Vertex indices in the order they were selected; Connect joins the
    /// last.
    pub(crate) selection: Vec<u32>,
    pub(crate) hovered: Option<u32>,
    tool: MeshTool,
    opacity: f32,
    error: Option<String>,
    triangles: usize,
    /// The stamp a running generation started from.
    generating: Option<u64>,
    pub(crate) form: GenerateForm,
    pub(crate) stash: Stash,
}

impl MeshMode {
    /// The part whose mesh this drafts.
    #[must_use]
    pub const fn node(&self) -> &NodeId {
        &self.node
    }

    #[must_use]
    pub const fn vertex_count(&self) -> usize {
        self.draft.draft.working().vertex_count()
    }

    /// The draft's whole triangulation, before applying drops triangles
    /// over no artwork.
    #[must_use]
    pub const fn triangle_count(&self) -> usize {
        self.triangles
    }

    /// Changed from the part's mesh.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.draft.draft.dirty()
    }

    /// The model moved since the draft was taken; it can be reloaded or
    /// dropped, not changed or applied.
    #[must_use]
    pub const fn stale(&self) -> bool {
        self.stale
    }

    /// The revision the draft was taken at; applying sends it as `if_rev`.
    #[must_use]
    pub const fn rev(&self) -> u64 {
        self.rev
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.draft.draft.can_undo()
    }

    #[must_use]
    pub const fn can_redo(&self) -> bool {
        self.draft.draft.can_redo()
    }

    /// In the order selected.
    #[must_use]
    pub fn selection(&self) -> &[u32] {
        &self.selection
    }

    #[must_use]
    pub const fn hovered(&self) -> Option<u32> {
        self.hovered
    }

    /// The selected vertex and its position, when exactly one is selected.
    #[must_use]
    pub fn selected_vertex(&self) -> Option<(u32, Vec2)> {
        let &[index] = self.selection.as_slice() else {
            return None;
        };
        Some((index, self.position(index)?))
    }

    #[must_use]
    pub fn position(&self, index: u32) -> Option<Vec2> {
        let working = self.draft.draft.working();
        ((index as usize) < working.vertex_count()).then(|| Vec2::from_array(working.pos(index)))
    }

    /// Whether deleting the selection keeps [`MIN_VERTICES`].
    #[must_use]
    pub const fn can_delete(&self) -> bool {
        !self.selection.is_empty()
            && !self.stale
            && self.vertex_count().saturating_sub(self.selection.len()) >= MIN_VERTICES
    }

    #[must_use]
    pub const fn tool(&self) -> MeshTool {
        self.tool
    }

    /// The artwork's opacity on the canvas.
    #[must_use]
    pub const fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Why the last change to the draft failed, until one succeeds.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// A generated mesh is being made.
    #[must_use]
    pub const fn generating(&self) -> bool {
        self.generating.is_some()
    }

    pub(crate) fn into_stash(self) -> Stash {
        self.stash
    }

    /// Runs one change to the draft unless it is stale, keeping its error.
    fn change(&mut self, change: impl FnOnce(&mut Self) -> Result<(), MeshError>) -> bool {
        if self.stale {
            self.error = Some(STALE.to_owned());
            return false;
        }
        match change(self) {
            Ok(()) => {
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    /// After the draft's mesh changed by any path.
    pub(crate) fn changed(&mut self) {
        self.stamp = next_stamp();
        let count = self.vertex_count() as u32;
        self.selection.retain(|&i| i < count);
        if self.hovered.is_some_and(|i| i >= count) {
            self.hovered = None;
        }
    }

    pub(crate) fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    pub(crate) const fn mark_stale(&mut self, rev: u64) {
        if rev != self.rev {
            self.stale = true;
        }
    }

    /// The scene's copy of the draft's marks: selection, hover, tool and
    /// opacity.
    fn mark(&self, overlay: &mut MeshOverlay) {
        overlay.opacity = self.opacity;
        overlay.connecting = self.tool == MeshTool::Connect;
        overlay.hovered = self.hovered;
        overlay.selected.clear();
        overlay.selected.resize(self.vertex_count(), false);
        for &i in &self.selection {
            if let Some(selected) = overlay.selected.get_mut(i as usize) {
                *selected = true;
            }
        }
    }

    fn place(&self, overlay: &mut MeshOverlay) {
        overlay.vertices.clear();
        overlay.vertices.extend(
            self.draft
                .draft
                .working()
                .verts()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&p| Vec2::from_array(p)),
        );
    }

    /// Everything, with the draft's triangulation given or worked out here.
    fn draw(&mut self, overlay: &mut MeshOverlay, triangles: Option<Vec<[u32; 3]>>) {
        let working = self.draft.draft.working();
        let triangles = triangles.unwrap_or_else(|| working.triangulate().unwrap_or_default());
        self.triangles = triangles.len();
        overlay.edges.clear();
        overlay.edges.reserve(triangles.len() * 3);
        for [a, b, c] in triangles {
            for (p, q) in [(a, b), (b, c), (c, a)] {
                overlay.edges.push([p.min(q), p.max(q)]);
            }
        }
        overlay.edges.sort_unstable();
        overlay.edges.dedup();
        overlay.constraints.clear();
        overlay
            .constraints
            .extend(working.constraints().iter().map(|&(a, b)| [a, b]));
        overlay.texture = Some(self.draft.texture.clone());
        overlay.texture_rect = self.draft.texture_rect();
        self.place(overlay);
        self.mark(overlay);
    }
}

/// How much of the scene's copy a change touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sync {
    /// Selection, hover, tool or opacity.
    Marks,
    /// Vertex positions during a drag; the triangulation follows on release.
    Positions,
    /// The topology may have changed.
    All,
}

impl Replica {
    /// Enters mesh mode on the selected part, from arrange or record.
    pub(crate) fn enter_mesh(&mut self) -> Result<(), Refusal> {
        let not_a_part = || {
            Refusal::new(
                ErrorCode::BadTarget,
                catchlight_editor_view::MeshDraftError::NotAPart.to_string(),
            )
        };
        let node = self.selection().cloned().ok_or_else(not_a_part)?;
        let draft = PartMeshDraft::new(self.model(), &node)
            .map_err(|error| Refusal::new(ErrorCode::BadTarget, error.to_string()))?;
        self.cancel_gesture();
        let stash = Stash {
            camera: self.camera(),
            fitting: std::mem::take(&mut self.tools.fitting),
            background: self.scene().lock().background(),
        };
        let mut mesh = MeshMode {
            node,
            draft,
            rev: self.rev(),
            stale: false,
            stamp: next_stamp(),
            selection: Vec::new(),
            hovered: None,
            tool: MeshTool::default(),
            opacity: OPACITY_MAX,
            error: None,
            triangles: 0,
            generating: None,
            form: GenerateForm::default(),
            stash,
        };
        let mut overlay = MeshOverlay::default();
        mesh.draw(&mut overlay, None);
        let bounds = overlay.bounds();
        self.mode = super::ModeState::Mesh(Box::new(mesh));
        self.with_scene(|scene| {
            scene.view_mut().set_editing(true);
            scene.set_content(Content::Nothing);
            scene.set_background(Background::Checker);
            *scene.mesh_mut() = Some(overlay);
        });
        self.fit_to(bounds);
        self.sync_gizmo();
        Ok(())
    }

    /// Puts arrange mode's camera, fit and backdrop back.
    pub(crate) fn restore_arrange(&mut self, stash: Stash) {
        self.tools.fitting = stash.fitting;
        self.with_scene(|scene| {
            *scene.mesh_mut() = None;
            scene.set_content(Content::Model);
            scene.set_background(stash.background);
            scene.set_camera(stash.camera);
        });
        // A resize while away refits a camera that was still fitted.
        self.viewport_changed();
    }

    /// Copies what the overlay draws of the draft into the scene.
    pub(crate) fn sync_mesh(&mut self, what: Sync) {
        self.sync_mesh_with(what, None);
    }

    fn sync_mesh_with(&mut self, what: Sync, triangles: Option<Vec<[u32; 3]>>) {
        let scene = self.scene().clone();
        let Some(mesh) = self.mesh_mut() else {
            return;
        };
        scene.change(|scene| {
            let Some(overlay) = scene.mesh_mut() else {
                return;
            };
            match what {
                Sync::Marks => mesh.mark(overlay),
                Sync::Positions => mesh.place(overlay),
                Sync::All => mesh.draw(overlay, triangles),
            }
        });
        self.changed();
    }

    /// Runs one change to the draft and copies the result into the scene.
    fn edit_mesh(&mut self, change: impl FnOnce(&mut MeshMode) -> Result<(), MeshError>) -> bool {
        let Some(mesh) = self.mesh_mut() else {
            return false;
        };
        let done = mesh.change(change);
        if done {
            mesh.changed();
        }
        self.sync_mesh(Sync::All);
        done
    }

    /// `false` on a stale draft, whose tools are disabled.
    pub fn set_mesh_tool(&mut self, tool: MeshTool) -> bool {
        let Some(mesh) = self.mesh_mut() else {
            return false;
        };
        if mesh.stale {
            return false;
        }
        if mesh.tool != tool {
            mesh.tool = tool;
            self.cancel_gesture();
            self.sync_mesh(Sync::Marks);
        }
        true
    }

    /// Clamped to [`OPACITY_MIN`]`..=`[`OPACITY_MAX`].
    pub fn set_artwork_opacity(&mut self, opacity: f32) {
        let Some(mesh) = self.mesh_mut() else {
            return;
        };
        let opacity = if opacity.is_finite() {
            opacity.clamp(OPACITY_MIN, OPACITY_MAX)
        } else {
            OPACITY_MAX
        };
        mesh.opacity = opacity;
        self.sync_mesh(Sync::Marks);
    }

    /// Selects every vertex, in index order.
    pub fn select_all_vertices(&mut self) -> bool {
        let Some(mesh) = self.mesh_mut() else {
            return false;
        };
        mesh.selection = (0..mesh.vertex_count() as u32).collect();
        self.sync_mesh(Sync::Marks);
        true
    }

    pub(crate) fn set_vertex_selection(&mut self, selection: Vec<u32>) {
        let Some(mesh) = self.mesh_mut() else {
            return;
        };
        if mesh.selection != selection {
            mesh.selection = selection;
            self.sync_mesh(Sync::Marks);
        }
    }

    /// Removes the selected vertices; the selection empties. `false`, the
    /// draft untouched, unless [`MeshMode::can_delete`]; `false` with the
    /// draft's error set when what is left cannot be triangulated.
    pub fn delete_selected_vertices(&mut self) -> bool {
        if !self.mesh().is_some_and(MeshMode::can_delete) {
            return false;
        }
        self.edit_mesh(|mesh| {
            mesh.draft.draft.delete_vertices(&mesh.selection)?;
            mesh.selection.clear();
            Ok(())
        })
    }

    /// Moves the selection by `delta` local units as one undo step.
    pub fn nudge_vertices(&mut self, delta: Vec2) -> bool {
        self.edit_mesh(|mesh| {
            let draft = &mut mesh.draft.draft;
            draft.begin_gesture();
            let moved = draft.translate_vertices(&mesh.selection, delta.to_array());
            draft.end_gesture(moved.is_ok());
            moved
        })
    }

    /// Moves one vertex to a local position as one undo step.
    pub fn set_vertex_position(&mut self, index: u32, position: Vec2) -> bool {
        self.edit_mesh(|mesh| {
            let draft = &mut mesh.draft.draft;
            draft.begin_gesture();
            let moved = draft.move_vertex(index, position.to_array());
            draft.end_gesture(moved.is_ok());
            moved
        })
    }

    /// Adds a vertex at a local position and selects it alone.
    pub(crate) fn add_vertex(&mut self, position: Vec2) -> bool {
        self.edit_mesh(|mesh| {
            let added = mesh.draft.draft.add_vertex(position.to_array())?;
            mesh.selection = vec![added];
            Ok(())
        })
    }

    pub(crate) fn toggle_edge(&mut self, a: u32, b: u32) -> bool {
        self.edit_mesh(|mesh| mesh.draft.draft.toggle_edge(a, b))
    }

    /// Steps the draft's own history back; the session's is untouched.
    pub fn undo_mesh(&mut self) -> bool {
        self.cancel_gesture();
        self.edit_mesh(|mesh| {
            mesh.draft.draft.undo();
            Ok(())
        })
    }

    pub fn redo_mesh(&mut self) -> bool {
        self.cancel_gesture();
        self.edit_mesh(|mesh| {
            mesh.draft.draft.redo();
            Ok(())
        })
    }

    /// After a new revision is installed.
    pub(crate) fn mesh_model_installed(&mut self) {
        let rev = self.rev();
        if let Some(mesh) = self.mesh_mut() {
            mesh.mark_stale(rev);
        }
    }
}

impl Workbench {
    /// Applies the draft as one `mesh_set` at the revision it was taken at,
    /// then returns to arrange mode with a notice. A draft with no changes
    /// just closes. A stale draft is refused, as is one whose mesh covers
    /// no artwork; the refusal is also the draft's error.
    pub fn apply_mesh(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        replica.cancel_gesture();
        let Some(mesh) = replica.mesh_mut() else {
            return Err(not_in_mesh_mode());
        };
        if !mesh.dirty() {
            replica.leave_mesh(Vec::new());
            self.follow_mode();
            return Ok(());
        }
        let edit = match finished(mesh) {
            Ok(edit) => edit,
            Err(refusal) => {
                mesh.set_error(Some(refusal.message.clone()));
                replica.changed();
                return Err(refusal);
            }
        };
        let command = Command::MeshSet {
            session,
            if_rev: Some(mesh.rev),
            edit,
        };
        match self.send_quiet(command) {
            Ok(done) => {
                let emptied = match done.body {
                    ResponseBody::Emptied { slots, .. } => slots,
                    _ => Vec::new(),
                };
                let text = applied_notice(emptied.len());
                self.editing(session)?.leave_mesh(emptied);
                self.follow_mode();
                self.notify(NoticeLevel::Info, Some(session), text);
                Ok(())
            }
            Err(refusal) => {
                let replica = self.editing(session)?;
                if let Some(mesh) = replica.mesh_mut() {
                    mesh.set_error(Some(refusal.message.clone()));
                }
                replica.changed();
                Err(refusal)
            }
        }
    }

    /// Drops the draft and returns to arrange mode, without asking.
    pub fn cancel_mesh(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        if replica.mesh().is_none() {
            return Err(not_in_mesh_mode());
        }
        replica.leave_mesh(Vec::new());
        self.follow_mode();
        Ok(())
    }

    /// Takes a stale draft again from the part as it is now, dropping its
    /// changes. The camera and tool stay. Refused while the draft is not
    /// stale: the stale card is its only control.
    pub fn reload_mesh(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        if !replica.mesh().is_some_and(MeshMode::stale) {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "only a stale mesh draft reloads",
            ));
        }
        replica.cancel_gesture();
        let rev = replica.rev();
        let Some(node) = replica.mesh().map(|mesh| mesh.node.clone()) else {
            return Err(not_in_mesh_mode());
        };
        let draft = match PartMeshDraft::new(replica.model(), &node) {
            Ok(draft) => draft,
            Err(error) => {
                let refusal = Refusal::new(ErrorCode::BadTarget, error.to_string());
                self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
                return Err(refusal);
            }
        };
        let replica = self.editing(session)?;
        if let Some(mesh) = replica.mesh_mut() {
            mesh.draft = draft;
            mesh.rev = rev;
            mesh.stale = false;
            mesh.error = None;
            mesh.generating = None;
            mesh.selection.clear();
            mesh.hovered = None;
            mesh.changed();
        }
        replica.sync_mesh(Sync::All);
        Ok(())
    }

    /// Replaces the draft's mesh with a generated one, as one step of the
    /// draft's history, on a job: generation over large artwork takes tens
    /// of milliseconds. The settings are clamped to the web's limits. The
    /// result is dropped, with a notice, if the draft changed meanwhile.
    /// Refused while one runs. The panel's form calls
    /// [`Self::generate_draft`].
    pub fn generate_mesh(&mut self, session: SessionId, how: Generate) -> Result<JobId, Refusal> {
        let replica = self.editing(session)?;
        let Some(mesh) = replica.mesh_mut() else {
            return Err(not_in_mesh_mode());
        };
        if mesh.generating() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "a mesh is already being generated",
            ));
        }
        if mesh.stale {
            mesh.set_error(Some(STALE.to_owned()));
            replica.changed();
            return Err(Refusal::new(ErrorCode::RevisionConflict, STALE));
        }
        let generator = mesh.draft.draft.generator();
        mesh.stamp = next_stamp();
        let stamp = mesh.stamp;
        mesh.generating = Some(stamp);
        replica.changed();
        let label = match how {
            Generate::Contour { .. } => "Tracing the artwork",
            Generate::Grid { .. } => "Laying out a mesh grid",
        };
        Ok(self.spawn_job(
            crate::JobKind::MeshGeneration,
            label,
            Some(session),
            move |_| {
                let generated = match how.clamped() {
                    Generate::Contour { spacing, margin } => generator.contour(spacing, margin),
                    Generate::Grid { cols, rows } => generator.grid(cols, rows),
                }?;
                let triangles = generated.triangulate()?;
                Ok((generated, triangles))
            },
            move |workbench, result| workbench.generated(session, stamp, result),
        ))
    }

    /// Generates the draft's mesh from the inspector's form.
    pub fn generate_draft(&mut self, session: SessionId) -> Result<JobId, Refusal> {
        let how = self
            .editing(session)?
            .mesh()
            .ok_or_else(not_in_mesh_mode)?
            .form
            .generate();
        self.generate_mesh(session, how)
    }

    fn generated(
        &mut self,
        session: SessionId,
        stamp: u64,
        result: Result<(WorkingMesh, Vec<[u32; 3]>), MeshError>,
    ) {
        let Some(replica) = self.replica_mut(session) else {
            return;
        };
        let pressed = replica.mesh_gesture();
        let Some(mesh) = replica.mesh_mut() else {
            return;
        };
        if mesh.generating != Some(stamp) {
            // Superseded, or the draft was reloaded.
            return;
        }
        mesh.generating = None;
        let outcome = match result {
            Err(error) => Err(error.to_string()),
            Ok(_) if mesh.stale => Err(STALE.to_owned()),
            Ok(_) if mesh.stamp != stamp || pressed => {
                replica.changed();
                self.notify(NoticeLevel::Info, Some(session), DROPPED);
                return;
            }
            Ok(generated) => Ok(generated),
        };
        match outcome {
            Ok((generated, triangles)) => {
                mesh.draft.draft.replace(generated);
                mesh.error = None;
                mesh.selection.clear();
                mesh.changed();
                replica.sync_mesh_with(Sync::All, Some(triangles));
            }
            Err(message) => {
                mesh.error = Some(message);
                replica.changed();
            }
        }
    }
}

/// The finished mesh as `mesh_set` takes it.
fn finished(mesh: &MeshMode) -> Result<MeshSetArgs, Refusal> {
    if mesh.stale {
        return Err(Refusal::new(ErrorCode::RevisionConflict, STALE));
    }
    let finished = mesh
        .draft
        .draft
        .finish()
        .map_err(|error| Refusal::new(ErrorCode::BadRequest, error.to_string()))?;
    let indices: Vec<u32> = match finished.indices {
        ClmIndices::U16(indices) => indices.into_iter().map(u32::from).collect(),
        ClmIndices::U32(indices) => indices,
    };
    if indices.is_empty() {
        return Err(Refusal::new(ErrorCode::BadRequest, UNCOVERED));
    }
    Ok(MeshSetArgs {
        node: mesh.node.clone(),
        verts: finished.verts.as_chunks::<2>().0.to_vec(),
        uvs: finished.uvs.as_chunks::<2>().0.to_vec(),
        indices: indices.as_chunks::<3>().0.to_vec(),
        origin: finished.origin,
        deform_mapping: None,
    })
}

/// The web's notice (packages/editor-web/src/lib/editing.tsx:229-232).
fn applied_notice(emptied: usize) -> String {
    match emptied {
        0 => "Mesh applied. Existing shape keys were refitted.".to_owned(),
        1 => "Mesh applied. 1 vertex slot needs reassignment.".to_owned(),
        n => format!("Mesh applied. {n} vertex slots need reassignment."),
    }
}

fn not_in_mesh_mode() -> Refusal {
    Refusal::new(ErrorCode::BadRequest, "the session is not in mesh mode")
}
