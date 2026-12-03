//! Browser-owned drafts over Rust authoring tools, and the JSON they cross
//! the boundary in. A draft owns geometry or a captured keypoint, never a
//! mutable reference to the replica's model.

use catchlight_core::id::IdError;
use catchlight_core::{BindingParams, NodeId, ParamId};
use catchlight_editor_core::{MeshError, RecordProperties, Recording, RecordingError};
use catchlight_editor_protocol::MeshInfo;
use catchlight_editor_view::PartMeshDraft;
use serde::Serialize;
use thiserror::Error;

/// Why a recording patch could not be read or applied.
#[derive(Debug, Error)]
pub enum PatchError {
    #[error(transparent)]
    Recording(#[from] RecordingError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Serialize)]
pub struct MeshDraftView {
    pub mesh: MeshInfo,
    pub constraints: Vec<(u32, u32)>,
    /// Local coordinates at the texture's top left and bottom right, signed
    /// so flipped mappings keep their orientation in a browser image transform.
    pub texture_rect: [f32; 4],
    pub texture: String,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

pub fn draft_view(state: &PartMeshDraft) -> Result<MeshDraftView, MeshError> {
    let d = &state.draft;
    let mesh = d.working();
    let uv = d.uv_map();
    let a = uv.local([0., 0.]);
    let b = uv.local([1., 1.]);
    let verts: Vec<_> = mesh.verts().as_chunks::<2>().0.to_vec();
    Ok(MeshDraftView {
        mesh: MeshInfo {
            uvs: verts.iter().map(|v| uv.uv(*v)).collect(),
            verts,
            indices: mesh.triangulate()?,
            origin: mesh.origin,
        },
        constraints: mesh.constraints().to_vec(),
        texture_rect: [a[0], a[1], b[0], b[1]],
        texture: state.texture.to_string(),
        dirty: d.dirty(),
        can_undo: d.can_undo(),
        can_redo: d.can_redo(),
    })
}

pub fn finished_mesh(state: &PartMeshDraft) -> Result<MeshInfo, MeshError> {
    let mesh = state.draft.finish()?;
    let flat: Vec<u32> = match mesh.indices {
        catchlight_core::formats::clm::ClmIndices::U16(v) => v.into_iter().map(u32::from).collect(),
        catchlight_core::formats::clm::ClmIndices::U32(v) => v,
    };
    Ok(MeshInfo {
        verts: mesh.verts.as_chunks::<2>().0.to_vec(),
        uvs: mesh.uvs.as_chunks::<2>().0.to_vec(),
        indices: flat.as_chunks::<3>().0.to_vec(),
        origin: mesh.origin,
    })
}

/// The node and the one or two params a recording is armed on.
pub fn recording_ids(
    node: &str,
    param: &str,
    param_y: Option<&str>,
) -> Result<(NodeId, BindingParams), IdError> {
    let id = NodeId::new(node)?;
    let x = ParamId::new(param)?;
    let params = match param_y {
        Some(y) => BindingParams::Two(x, ParamId::new(y)?),
        None => BindingParams::One(x),
    };
    Ok((id, params))
}

pub fn recording_patch(
    recording: &Recording,
    json: &str,
    authored_basis: bool,
) -> Result<String, PatchError> {
    let patch: RecordProperties = serde_json::from_str(json)?;
    let writes = recording.writes(&patch, authored_basis)?;
    Ok(serde_json::to_string(&writes)?)
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use super::*;
    use wasm_bindgen::prelude::*;

    fn js(e: impl std::fmt::Display) -> JsValue {
        JsValue::from_str(&e.to_string())
    }

    #[wasm_bindgen]
    #[derive(Debug)]
    pub struct MeshEditDraft {
        pub(crate) state: PartMeshDraft,
    }

    #[wasm_bindgen]
    impl MeshEditDraft {
        #[must_use]
        pub fn vertices(&self) -> Vec<f32> {
            self.state.draft.working().verts().to_vec()
        }
        pub fn triangles(&self) -> Result<Vec<u32>, JsValue> {
            self.state
                .draft
                .working()
                .triangulate()
                .map(|v| v.into_iter().flatten().collect())
                .map_err(js)
        }
        pub fn view(&self) -> Result<String, JsValue> {
            serde_json::to_string(&draft_view(&self.state).map_err(js)?).map_err(js)
        }
        #[must_use]
        pub fn dirty(&self) -> bool {
            self.state.draft.dirty()
        }
        #[wasm_bindgen(js_name = canUndo)]
        #[must_use]
        pub fn can_undo(&self) -> bool {
            self.state.draft.can_undo()
        }
        #[wasm_bindgen(js_name = canRedo)]
        #[must_use]
        #[expect(
            clippy::missing_const_for_fn,
            reason = "wasm_bindgen cannot export a const fn"
        )]
        pub fn can_redo(&self) -> bool {
            self.state.draft.can_redo()
        }
        pub fn finish(&self) -> Result<String, JsValue> {
            serde_json::to_string(&finished_mesh(&self.state).map_err(js)?).map_err(js)
        }
        #[wasm_bindgen(js_name = beginGesture)]
        pub fn begin_gesture(&mut self) {
            self.state.draft.begin_gesture();
        }
        #[wasm_bindgen(js_name = endGesture)]
        pub fn end_gesture(&mut self, commit: bool) {
            self.state.draft.end_gesture(commit);
        }
        #[wasm_bindgen(js_name = moveVertex)]
        pub fn move_vertex(&mut self, index: u32, x: f32, y: f32) -> Result<(), JsValue> {
            self.state.draft.move_vertex(index, [x, y]).map_err(js)
        }
        #[wasm_bindgen(js_name = translateVertices)]
        pub fn translate_vertices(
            &mut self,
            indices: &[u32],
            dx: f32,
            dy: f32,
        ) -> Result<(), JsValue> {
            self.state
                .draft
                .translate_vertices(indices, [dx, dy])
                .map_err(js)
        }
        #[wasm_bindgen(js_name = addVertex)]
        pub fn add_vertex(&mut self, x: f32, y: f32) -> Result<u32, JsValue> {
            self.state.draft.add_vertex([x, y]).map_err(js)
        }
        #[wasm_bindgen(js_name = deleteVertices)]
        pub fn delete_vertices(&mut self, indices: &[u32]) -> Result<(), JsValue> {
            self.state.draft.delete_vertices(indices).map_err(js)
        }
        #[wasm_bindgen(js_name = toggleEdge)]
        pub fn toggle_edge(&mut self, a: u32, b: u32) -> Result<(), JsValue> {
            self.state.draft.toggle_edge(a, b).map_err(js)
        }
        #[wasm_bindgen(js_name = generateContour)]
        pub fn generate_contour(&mut self, spacing: u32, margin: u32) -> Result<(), JsValue> {
            self.state
                .draft
                .generate_contour(spacing, margin)
                .map_err(js)
        }
        #[wasm_bindgen(js_name = generateGrid)]
        pub fn generate_grid(&mut self, cols: u32, rows: u32) -> Result<(), JsValue> {
            self.state.draft.generate_grid(cols, rows).map_err(js)
        }
        pub fn undo(&mut self) {
            self.state.draft.undo();
        }
        pub fn redo(&mut self) {
            self.state.draft.redo();
        }
    }

    #[wasm_bindgen]
    #[derive(Debug)]
    pub struct RecordingGesture {
        pub(crate) state: Recording,
    }
    #[wasm_bindgen]
    impl RecordingGesture {
        pub fn posed(&self) -> Result<String, JsValue> {
            serde_json::to_string(&self.state.posed).map_err(js)
        }
        pub fn patch(&self, json: &str, authored_basis: bool) -> Result<String, JsValue> {
            recording_patch(&self.state, json, authored_basis).map_err(js)
        }
        pub fn deform(&self, deltas: &[f32]) -> Result<String, JsValue> {
            serde_json::to_string(&self.state.deform_write(deltas).map_err(js)?).map_err(js)
        }
    }
}
