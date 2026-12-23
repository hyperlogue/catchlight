//! The tab's own copy of one session: [`ReplicaState`].
//!
//! Feeds at or below the held revision are dropped whole, except into a
//! pristine replica: its revision is absent, since a never-edited session is
//! at rev `0`. Textures are fetched by Id (immutable) and byte extensions by
//! hash (their bytes change under a stable key). Pose and scratch live on the
//! [`EditorView`], never in the model, so they survive a rebake.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use catchlight_core::formats::clm::{
    ClmError, ClmTextureRef, TextureAlpha, TextureEncoding, decode_structure, extension_hash,
};
use catchlight_core::{ExtensionKey, LoadError, ModelTexture, TexId};
use catchlight_editor_protocol::{ErrorCode, Reply, Request, RequestId, SessionId};
use catchlight_editor_server::{Editor, replica_reply};
use catchlight_editor_view::EditorView;
use catchlight_editor_view::room::clip_play::{ClipAt, ClipPlay, Played};
use serde::{Deserialize, Serialize};

use crate::clip::{ClipStatus, animation_played, review_played};

/// What a structure names that the replica has yet to fetch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Needs {
    /// In model order.
    pub textures: Vec<ClmTextureRef>,
    /// By hash: a stale value under the same key must still be fetched.
    pub extensions: Vec<ExtensionNeed>,
}

/// One byte extension a structure names and the replica has yet to fetch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionNeed {
    pub key: ExtensionKey,
    pub hash: String,
}

/// One session's model and pose, in the tab: an [`EditorView`] fed from the
/// host. No GPU, so it tests natively.
pub struct ReplicaState {
    view: EditorView,
    /// Shared with the model, so a rebuild is a pointer copy.
    textures: HashMap<TexId, Arc<[u8]>>,
    /// The hash rides along so deciding what to fetch costs no re-hashing.
    extension_bytes: HashMap<ExtensionKey, (String, Arc<[u8]>)>,
    /// The revision this model reads as, or `None` while pristine.
    rev: Option<u64>,
    /// A clip holding the puppet, in place of posing.
    clip: Option<ClipPlay>,
}

/// The model and the texture and extension bytes it shares are left out.
impl std::fmt::Debug for ReplicaState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplicaState")
            .field("view", &self.view)
            .field("textures", &self.textures.len())
            .field("extensions", &self.extension_bytes.len())
            .field("rev", &self.rev)
            .field("clip", &self.clip)
            .finish_non_exhaustive()
    }
}

impl Default for ReplicaState {
    fn default() -> Self {
        Self::new()
    }
}

/// A replica is a view of its model; what it adds is the feed.
impl Deref for ReplicaState {
    type Target = EditorView;

    fn deref(&self) -> &EditorView {
        &self.view
    }
}

impl DerefMut for ReplicaState {
    fn deref_mut(&mut self) -> &mut EditorView {
        &mut self.view
    }
}

#[cfg(target_arch = "wasm32")]
impl catchlight_player_wasm::Scene for ReplicaState {
    fn playback(&self) -> &catchlight_player::Playback {
        self.view.playback()
    }

    fn playback_mut(&mut self) -> &mut catchlight_player::Playback {
        self.view.playback_mut()
    }

    fn frame(&mut self, now_ms: f64) -> bool {
        Self::frame(self, now_ms)
    }
}

impl ReplicaState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            view: EditorView::new(),
            textures: HashMap::new(),
            extension_bytes: HashMap::new(),
            rev: None,
            clip: None,
        }
    }

    pub fn rev(&self) -> u64 {
        self.rev.unwrap_or(0)
    }

    fn accepts(&self, rev: u64) -> bool {
        self.rev.is_none_or(|held| rev > held)
    }

    /// The textures and byte extensions `structure` names that are not held.
    pub fn needs(&self, structure: &[u8]) -> Result<Needs, ClmError> {
        let structure = decode_structure(structure)?;
        let textures = structure
            .textures
            .into_iter()
            .filter(|t| !self.textures.contains_key(&t.id))
            .collect();
        let extensions = structure
            .doc
            .extensions
            .iter()
            .filter_map(|(key, value)| Some((key, value.marker()?)))
            .filter(|(key, marker)| {
                self.extension_bytes
                    .get(*key)
                    .is_none_or(|(held, _)| *held != marker.hash)
            })
            .map(|(key, marker)| ExtensionNeed {
                key: key.clone(),
                hash: marker.hash.clone(),
            })
            .collect();
        Ok(Needs {
            textures,
            extensions,
        })
    }

    /// Hold `bytes` under `key`; an invalid key is dropped.
    pub fn put_extension(&mut self, key: &str, bytes: Vec<u8>) {
        if let Ok(key) = key.parse::<ExtensionKey>() {
            let bytes: Arc<[u8]> = bytes.into();
            self.extension_bytes
                .insert(key, (extension_hash(&bytes), bytes));
        }
    }

    /// Hold `bytes` under `id`. An invalid Id is dropped: the structure naming it
    /// fails with a better error.
    pub fn put_texture(&mut self, id: &str, bytes: Vec<u8>) {
        if let Ok(id) = id.parse::<TexId>() {
            self.textures.insert(id, bytes.into());
        }
    }

    /// Rebuild the model from a structure-only container at `rev`, over the held
    /// payloads. `Ok(false)` when `rev` is not newer; on either refusal nothing is
    /// touched.
    pub fn apply_structure(&mut self, structure: &[u8], rev: u64) -> Result<bool, LoadError> {
        if !self.accepts(rev) {
            return Ok(false);
        }
        let textures = &self.textures;
        let extension_bytes = &self.extension_bytes;
        self.view.update_model(|model| {
            model.replace_structure(
                structure,
                |id| {
                    textures.get(id).map(|data| ModelTexture {
                        // `replace_structure` reads the structure's own manifest for these; any
                        // value does.
                        encoding: TextureEncoding::Png,
                        alpha: TextureAlpha::Straight,
                        data: data.clone(),
                    })
                },
                // A marker whose bytes were never put is an error naming the key.
                |key| extension_bytes.get(key).map(|(_, data)| data.clone()),
                None,
            )
        })?;
        self.accept(rev);
        Ok(true)
    }

    /// Take the model from an in-tab [`Editor`]'s session, sharing its texture
    /// `Arc`s. Returns the revision held afterwards.
    pub fn sync_from_editor(&mut self, editor: &Editor, session: SessionId) -> u64 {
        let Some(rev) = editor.revision(session) else {
            return self.rev();
        };
        if !self.accepts(rev) {
            return self.rev();
        }
        if editor
            .with_model(session, |model| self.view.replace_model(model))
            .is_ok()
        {
            self.accept(rev);
        }
        self.rev()
    }

    fn accept(&mut self, rev: u64) {
        self.rev = Some(rev);
        self.textures = self
            .model()
            .texture_ids()
            .iter()
            .filter_map(|id| Some((id.clone(), self.model().texture(id)?.data.clone())))
            .collect();
        let held = std::mem::take(&mut self.extension_bytes);
        self.extension_bytes = self
            .model()
            .extensions()
            .iter()
            .filter_map(|(key, value)| {
                let data = value.bytes()?;
                let hash = match held.get(key) {
                    Some((hash, before)) if Arc::ptr_eq(before, data) => hash.clone(),
                    _ => extension_hash(data),
                };
                Some((key.clone(), (hash, data.clone())))
            })
            .collect();
    }

    /// Advances the puppet to `now_ms`, or the held clip to its frame for
    /// that time. Whether the puppet is still moving.
    pub fn frame(&mut self, now_ms: f64) -> bool {
        match &mut self.clip {
            Some(clip) => clip.step(&mut self.view, Some(now_ms)),
            None => self.view.frame(now_ms),
        }
    }

    /// Holds `played` on the puppet, paused at `at` seconds, in place of
    /// any clip held before; the puppet comes back to posing with
    /// [`Self::release_clip`].
    pub fn hold_clip(&mut self, held: u64, played: Arc<Played>, at: f32) {
        let kept = match self.clip.take() {
            Some(clip) => clip.into_kept(),
            None => {
                self.view.stop();
                self.view.puppet().clone()
            }
        };
        self.clip = Some(ClipPlay::new(held, played, &self.view, kept, at));
        self.change_clip(|_| ());
    }

    /// Holds a review clip, as JSON, with the bytes of its sound; see
    /// [`review_played`].
    pub fn hold_review_clip(
        &mut self,
        review_json: &str,
        wav: Option<&[u8]>,
        held: u64,
        at: f32,
    ) -> Result<(), String> {
        let played = review_played(review_json, wav)?;
        self.hold_clip(held, Arc::new(played), at);
        Ok(())
    }

    /// Holds the model's animation `name`.
    pub fn hold_animation(&mut self, name: &str, held: u64, at: f32) -> Result<(), String> {
        let played = animation_played(self.view.model(), name)?;
        self.hold_clip(held, Arc::new(played), at);
        Ok(())
    }

    /// Gives the puppet back to posing, as it was before a clip held it.
    pub fn release_clip(&mut self) -> bool {
        let Some(clip) = self.clip.take() else {
            return false;
        };
        *self.view.puppet_mut() = clip.into_kept();
        // A feed may have landed while the clip held the puppet.
        self.view.playback_mut().update_model(|_| ());
        self.view.tick(0.0);
        true
    }

    /// The clip held, and where it is.
    pub fn clip_at(&self) -> Option<(&Arc<Played>, ClipAt)> {
        self.clip.as_ref().map(|clip| (clip.played(), clip.at()))
    }

    /// [`Self::clip_at`] as the page reads it.
    pub fn clip_status(&self) -> Option<ClipStatus> {
        self.clip_at()
            .map(|(played, at)| ClipStatus::of(played, at))
    }

    /// Changes the held clip and shows the frame it is on now.
    pub fn change_clip<R>(&mut self, change: impl FnOnce(&mut ClipPlay) -> R) -> Option<R> {
        let clip = self.clip.as_mut()?;
        let result = change(clip);
        clip.step(&mut self.view, None);
        Some(result)
    }

    /// Answer one model-only JSON [`Request`]; anything else is `bad_request`.
    pub fn query(&self, request_json: &str) -> String {
        let reply = match serde_json::from_str::<Request>(request_json) {
            Ok(request) => replica_reply(self.model(), self.rev(), request),
            // Answer against the id the caller is waiting on, not against 0.
            Err(e) => Reply::Err {
                op_index: None,
                limit: None,
                id: serde_json::from_str::<RequestId>(request_json).map_or(0, |r| r.id),
                code: ErrorCode::BadRequest,
                message: e.to_string(),
            },
        };
        serde_json::to_string(&reply).unwrap_or_else(|_| {
            r#"{"reply":"err","id":0,"code":"bad_request","message":"reply could not be serialized"}"#
                .to_string()
        })
    }
}

/// Reads the page's scratch-transform fields.
#[cfg(any(target_arch = "wasm32", test))]
mod scratch_fields {
    use catchlight_core::{ScratchTransform, Vec2, Vec3};
    use thiserror::Error;

    /// A scratch-transform field from the page that is not a usable value.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
    pub enum ScratchFieldError {
        #[error("scratch {field} needs {expected} numbers, not {got}")]
        Length {
            field: &'static str,
            expected: usize,
            got: usize,
        },
        #[error("scratch {field} holds a number that is not finite")]
        NotFinite { field: &'static str },
    }

    pub fn scratch_transform(
        translate: Option<&[f32]>,
        rotate: Option<&[f32]>,
        scale: Option<&[f32]>,
        z_order: Option<f32>,
        opacity: Option<f32>,
    ) -> Result<ScratchTransform, ScratchFieldError> {
        fn values<const N: usize>(
            field: &'static str,
            v: Option<&[f32]>,
        ) -> Result<Option<[f32; N]>, ScratchFieldError> {
            let Some(v) = v else { return Ok(None) };
            let v: [f32; N] = v.try_into().map_err(|_| ScratchFieldError::Length {
                field,
                expected: N,
                got: v.len(),
            })?;
            if v.iter().all(|x| x.is_finite()) {
                Ok(Some(v))
            } else {
                Err(ScratchFieldError::NotFinite { field })
            }
        }
        let scalar = |field, v: Option<f32>| {
            values::<1>(field, v.as_ref().map(std::slice::from_ref)).map(|v| v.map(|[x]| x))
        };
        Ok(ScratchTransform {
            translation: values::<3>("translate", translate)?.map(Vec3::from_array),
            rotation: values::<3>("rotate", rotate)?.map(Vec3::from_array),
            scale: values::<2>("scale", scale)?.map(Vec2::from_array),
            z_order: scalar("z_order", z_order)?,
            opacity: scalar("opacity", opacity)?,
        })
    }
}
#[cfg(any(target_arch = "wasm32", test))]
use scratch_fields::scratch_transform;

/// [`ReplicaState`] with the GPU half attached: what JavaScript holds.
///
/// Built with no GPU: pipelines need a surface format, so the first
/// `Viewport::new` hands it the device, and the first frame builds the cache.
#[cfg(target_arch = "wasm32")]
pub mod browser {
    use std::cell::RefCell;
    use std::rc::Rc;

    use catchlight_core::{NodeId, ParamId, TexId, Vec2};
    use catchlight_editor_protocol::SessionId;
    use catchlight_editor_view::TextureImage;
    use catchlight_editor_view::room::clip_play::ClipPlay;
    use catchlight_player_wasm::{Drawn, Player};
    use wasm_bindgen::prelude::*;

    use super::ReplicaState;
    use crate::CatchlightEditor;

    /// One bounded, straight-alpha artwork thumbnail.
    #[wasm_bindgen]
    pub struct TextureThumbnail {
        pub width: u32,
        pub height: u32,
        rgba: Vec<u8>,
    }

    impl std::fmt::Debug for TextureThumbnail {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("TextureThumbnail")
                .field("width", &self.width)
                .field("height", &self.height)
                .finish_non_exhaustive()
        }
    }

    #[wasm_bindgen]
    impl TextureThumbnail {
        /// Copied straight into a JavaScript array, never through a Rust clone.
        pub fn pixels(&self) -> js_sys::Uint8Array {
            js_sys::Uint8Array::from(self.rgba.as_slice())
        }
    }

    impl From<TextureImage> for TextureThumbnail {
        fn from(image: TextureImage) -> Self {
            Self {
                width: image.width,
                height: image.height,
                rgba: image.rgba,
            }
        }
    }

    fn js_u64(value: f64, what: &str) -> Result<u64, JsValue> {
        super::wire_u64(value).ok_or_else(|| {
            JsValue::from_str(&format!("{what} must be a safe integer, not {value}"))
        })
    }

    #[wasm_bindgen]
    pub struct Replica {
        inner: Rc<RefCell<Drawn<ReplicaState>>>,
    }

    impl std::fmt::Debug for Replica {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let mut s = f.debug_struct("Replica");
            if let Ok(inner) = self.inner.try_borrow() {
                s.field("state", &inner.scene);
            }
            s.finish_non_exhaustive()
        }
    }

    impl Default for Replica {
        fn default() -> Self {
            Self::new()
        }
    }

    /// Revisions and session ids cross as `f64`: a `u64` would reach JavaScript
    /// as a `bigint`, giving one wire number two spellings.
    #[wasm_bindgen]
    impl Replica {
        #[wasm_bindgen(constructor)]
        #[must_use]
        pub fn new() -> Self {
            Self {
                inner: Rc::new(RefCell::new(Drawn::new(ReplicaState::new()))),
            }
        }

        /// Plays and draws this replica's model. Every one made is freed apart
        /// from the replica.
        #[must_use]
        pub fn player(&self) -> Player {
            Player::of(self.inner.clone())
        }

        #[must_use]
        pub fn rev(&self) -> f64 {
            self.inner.borrow().scene.rev() as f64
        }

        /// As JSON `{ textures: [{ id, encoding, alpha }], extensions: [{ key, hash }] }`.
        pub fn needs(&self, structure: &[u8]) -> Result<String, JsValue> {
            let needs = self
                .inner
                .borrow()
                .scene
                .needs(structure)
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            serde_json::to_string(&needs).map_err(|e| JsValue::from_str(&e.to_string()))
        }

        #[wasm_bindgen(js_name = putTexture)]
        pub fn put_texture(&self, id: &str, bytes: Vec<u8>) {
            self.inner.borrow_mut().scene.put_texture(id, bytes);
        }

        #[wasm_bindgen(js_name = putExtension)]
        pub fn put_extension(&self, key: &str, bytes: Vec<u8>) {
            self.inner.borrow_mut().scene.put_extension(key, bytes);
        }

        /// Throws when the structure is malformed or names a texture that was not
        /// put, with the model untouched.
        #[wasm_bindgen(js_name = applyStructure)]
        pub fn apply_structure(&self, structure: &[u8], rev: f64) -> Result<bool, JsValue> {
            let rev = js_u64(rev, "rev")?;
            self.inner
                .borrow_mut()
                .scene
                .apply_structure(structure, rev)
                .map_err(|e| JsValue::from_str(&e.to_string()))
        }

        #[wasm_bindgen(js_name = syncFromEditor)]
        pub fn sync_from_editor(
            &self,
            editor: &CatchlightEditor,
            session: f64,
        ) -> Result<f64, JsValue> {
            let session = SessionId(js_u64(session, "session")?);
            Ok(self
                .inner
                .borrow_mut()
                .scene
                .sync_from_editor(editor.editor(), session) as f64)
        }

        #[must_use]
        pub fn query(&self, request_json: &str) -> String {
            self.inner.borrow().scene.query(request_json)
        }

        /// Per-vertex offsets as pairs `[dx0, dy0, dx1, dy1, ...]`. A trailing
        /// odd value is dropped.
        #[wasm_bindgen(js_name = scratchDeform)]
        #[must_use]
        pub fn scratch_deform(&self, node: &str, offsets: &[f32]) -> bool {
            let Ok(node) = node.parse::<NodeId>() else {
                return false;
            };
            let (pairs, _odd) = offsets.as_chunks::<2>();
            let pairs: Vec<Vec2> = pairs.iter().map(|p| Vec2::new(p[0], p[1])).collect();
            self.inner
                .borrow_mut()
                .scene
                .set_scratch_deform(&node, &pairs)
        }

        #[wasm_bindgen(js_name = clearScratchDeform)]
        #[must_use]
        pub fn clear_scratch_deform(&self, node: &str) -> bool {
            let Ok(node) = node.parse::<NodeId>() else {
                return false;
            };
            self.inner.borrow_mut().scene.clear_scratch_deform(&node)
        }

        /// Absolute values, the ones a `node_set` patch will commit. NaN means
        /// "leave what the fold produced" for that field.
        /// Each field is absolute or `undefined`; throws on a vector of the
        /// wrong length or a value that is not finite, leaving the node as it was.
        #[wasm_bindgen(js_name = scratchTransform)]
        pub fn scratch_transform(
            &self,
            node: &str,
            translate: Option<Vec<f32>>,
            rotate: Option<Vec<f32>>,
            scale: Option<Vec<f32>>,
            z_order: Option<f32>,
            opacity: Option<f32>,
        ) -> Result<bool, JsValue> {
            let scratch = super::scratch_transform(
                translate.as_deref(),
                rotate.as_deref(),
                scale.as_deref(),
                z_order,
                opacity,
            )
            .map_err(|e| JsValue::from_str(&e.to_string()))?;
            let Ok(node) = node.parse::<NodeId>() else {
                return Ok(false);
            };
            Ok(self
                .inner
                .borrow_mut()
                .scene
                .set_scratch_transform(&node, scratch))
        }

        #[wasm_bindgen(js_name = clearScratchTransform)]
        #[must_use]
        pub fn clear_scratch_transform(&self, node: &str) -> bool {
            let Ok(node) = node.parse::<NodeId>() else {
                return false;
            };
            self.inner.borrow_mut().scene.clear_scratch_transform(&node)
        }

        #[wasm_bindgen(js_name = clearAllScratch)]
        pub fn clear_all_scratch(&self) {
            self.inner.borrow_mut().scene.clear_all_scratch();
        }

        #[wasm_bindgen(js_name = pickNode)]
        #[must_use]
        pub fn pick_node(&self, x: f32, y: f32) -> Option<String> {
            let hit = self.inner.borrow().scene.pick_node(Vec2::new(x, y))?;
            Some(hit.to_string())
        }

        /// World-space `[x0, y0, x1, y1, ...]`.
        #[wasm_bindgen(js_name = nodeVertices)]
        #[must_use]
        pub fn node_vertices(&self, node: &str) -> Option<Vec<f32>> {
            let node = node.parse::<NodeId>().ok()?;
            let vertices = self.inner.borrow().scene.node_vertices(&node)?;
            Some(vertices.iter().flat_map(Vec2::to_array).collect())
        }

        #[wasm_bindgen(js_name = meshDraft)]
        pub fn mesh_draft(
            &self,
            node: &str,
        ) -> Result<crate::authoring::browser::MeshEditDraft, JsValue> {
            let node = node
                .parse::<NodeId>()
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            self.inner
                .borrow()
                .scene
                .mesh_draft(&node)
                .map(|state| crate::authoring::browser::MeshEditDraft { state })
                .map_err(|e| JsValue::from_str(&e.to_string()))
        }

        /// As JSON `[[x, y], ...]`.
        #[wasm_bindgen(js_name = recordingPairs)]
        #[must_use]
        pub fn recording_pairs(&self, node: &str, param: &str) -> String {
            let pairs: Vec<[String; 2]> = match (node.parse::<NodeId>(), param.parse::<ParamId>()) {
                (Ok(node), Ok(param)) => self
                    .inner
                    .borrow()
                    .scene
                    .recording_pairs(&node, &param)
                    .into_iter()
                    .map(|(x, y)| [x.to_string(), y.to_string()])
                    .collect(),
                _ => Vec::new(),
            };
            serde_json::to_string(&pairs).unwrap_or_default()
        }

        pub fn recording(
            &self,
            node: &str,
            param: &str,
            param_y: Option<String>,
            x: f32,
            y: f32,
        ) -> Result<crate::authoring::browser::RecordingGesture, JsValue> {
            let js = |e: &dyn std::fmt::Display| JsValue::from_str(&e.to_string());
            let mut replica = self.inner.borrow_mut();
            // A refused Id ticks too, as an accepted one does before capture.
            let ids = crate::authoring::recording_ids(node, param, param_y.as_deref());
            let (node, params) = match ids {
                Ok(ids) => ids,
                Err(e) => {
                    replica.scene.tick(0.0);
                    return Err(js(&e));
                }
            };
            replica
                .scene
                .recording(&node, params, [x, y])
                .map(|state| crate::authoring::browser::RecordingGesture { state })
                .map_err(|e| js(&e))
        }

        #[wasm_bindgen(js_name = setEditing)]
        pub fn set_editing(&self, editing: bool) {
            self.inner.borrow_mut().scene.set_editing(editing);
        }

        #[wasm_bindgen(js_name = textureImage)]
        #[must_use]
        pub fn texture_image(&self, texture: &str) -> Option<TextureThumbnail> {
            let texture = texture.parse::<TexId>().ok()?;
            let image = self.inner.borrow().scene.texture_image(&texture, 0)?;
            Some(image.into())
        }

        #[wasm_bindgen(js_name = textureThumbnail)]
        #[must_use]
        pub fn texture_thumbnail(&self, texture: &str) -> Option<TextureThumbnail> {
            let texture = texture.parse::<TexId>().ok()?;
            let image = self.inner.borrow().scene.texture_thumbnail(&texture)?;
            Some(image.into())
        }

        /// 16 floats, column-major.
        #[wasm_bindgen(js_name = nodeWorldTransform)]
        #[must_use]
        pub fn node_world_transform(&self, node: &str) -> Option<Vec<f32>> {
            let node = node.parse::<NodeId>().ok()?;
            let transform = self.inner.borrow().scene.node_world_transform(&node)?;
            Some(transform.to_cols_array().to_vec())
        }

        /// `[tx, ty, tz, rx, ry, rz, sx, sy]`.
        #[wasm_bindgen(js_name = nodeLocalTransform)]
        #[must_use]
        pub fn node_local_transform(&self, node: &str) -> Option<Vec<f32>> {
            let node = node.parse::<NodeId>().ok()?;
            let transform = self.inner.borrow().scene.node_local_transform(&node)?;
            Some(
                transform
                    .translation
                    .to_array()
                    .into_iter()
                    .chain(transform.rotation.to_array())
                    .chain(transform.scale.to_array())
                    .collect(),
            )
        }

        #[wasm_bindgen(js_name = nodeDeltaFromWorld)]
        #[must_use]
        pub fn node_delta_from_world(&self, node: &str, dx: f32, dy: f32) -> Option<Vec<f32>> {
            let node = node.parse::<NodeId>().ok()?;
            let local = self
                .inner
                .borrow()
                .scene
                .node_delta_from_world(&node, Vec2::new(dx, dy))?;
            Some(local.to_array().to_vec())
        }

        /// `[x, y, z]`.
        #[wasm_bindgen(js_name = translationAfterWorldDelta)]
        #[must_use]
        pub fn translation_after_world_delta(
            &self,
            node: &str,
            dx: f32,
            dy: f32,
        ) -> Option<Vec<f32>> {
            let node = node.parse::<NodeId>().ok()?;
            let translation = self
                .inner
                .borrow()
                .scene
                .translation_after_world_delta(&node, Vec2::new(dx, dy))?;
            Some(translation.to_array().to_vec())
        }

        /// Holds a review clip, as JSON from `review_clip_get`, paused at
        /// `at` seconds; `sound` is its WAV. `held` counts the holds, so
        /// the page can tell one from the next. Throws the reason it cannot
        /// be played.
        #[wasm_bindgen(js_name = holdReviewClip)]
        pub fn hold_review_clip(
            &self,
            review_json: &str,
            sound: Option<Vec<u8>>,
            held: f64,
            at: f32,
        ) -> Result<(), JsValue> {
            let held = js_u64(held, "held")?;
            self.inner
                .borrow_mut()
                .scene
                .hold_review_clip(review_json, sound.as_deref(), held, at)
                .map_err(|e| JsValue::from_str(&e))
        }

        /// Holds the model's animation `name`, paused at `at` seconds.
        #[wasm_bindgen(js_name = holdAnimation)]
        pub fn hold_animation(&self, name: &str, held: f64, at: f32) -> Result<(), JsValue> {
            let held = js_u64(held, "held")?;
            self.inner
                .borrow_mut()
                .scene
                .hold_animation(name, held, at)
                .map_err(|e| JsValue::from_str(&e))
        }

        /// False when no clip was held.
        #[wasm_bindgen(js_name = releaseClip)]
        #[must_use]
        pub fn release_clip(&self) -> bool {
            self.inner.borrow_mut().scene.release_clip()
        }

        /// The clip changers below answer false when no clip is held.
        #[wasm_bindgen(js_name = playClipFrom)]
        #[must_use]
        pub fn play_clip_from(&self, seconds: f32, speed: f32) -> bool {
            self.change_clip(|clip| clip.play_from(seconds, speed))
        }

        #[wasm_bindgen(js_name = pauseClipOn)]
        #[must_use]
        pub fn pause_clip_on(&self, frame: u32) -> bool {
            self.change_clip(|clip| clip.pause_on(frame))
        }

        /// Pauses on the frame nearest `seconds`.
        #[wasm_bindgen(js_name = seekClip)]
        #[must_use]
        pub fn seek_clip(&self, seconds: f32) -> bool {
            self.change_clip(|clip| clip.seek_to(seconds))
        }

        /// Loops between `from` and `to` seconds while playing; with either
        /// missing it plays to the end and stops there.
        #[wasm_bindgen(js_name = setClipLooping)]
        #[must_use]
        pub fn set_clip_looping(&self, from: Option<f32>, to: Option<f32>) -> bool {
            self.change_clip(|clip| clip.set_looping(from.zip(to)))
        }

        /// Whether the clip's own camera drives the scene's.
        #[wasm_bindgen(js_name = setClipCamera)]
        #[must_use]
        pub fn set_clip_camera(&self, on: bool) -> bool {
            self.change_clip(|clip| clip.set_camera(on))
        }

        /// The held clip as JSON `ClipAt`, or nothing when none is held.
        #[wasm_bindgen(js_name = clipAt)]
        pub fn clip_at(&self) -> Result<Option<String>, JsValue> {
            self.inner
                .borrow()
                .scene
                .clip_status()
                .map(|status| serde_json::to_string(&status))
                .transpose()
                .map_err(|e| JsValue::from_str(&e.to_string()))
        }
    }

    impl Replica {
        fn change_clip(&self, change: impl FnOnce(&mut ClipPlay)) -> bool {
            self.inner.borrow_mut().scene.change_clip(change).is_some()
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use browser::Replica;

/// A JavaScript number as a wire id or revision: a non-negative integer no
/// larger than `Number.MAX_SAFE_INTEGER`.
#[cfg(any(target_arch = "wasm32", test))]
fn wire_u64(value: f64) -> Option<u64> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    (value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value <= MAX_SAFE_INTEGER)
        .then_some(value as u64)
}

#[cfg(test)]
mod tests {

    use super::scratch_fields::ScratchFieldError;
    use super::*;
    use crate::CatchlightEditor;
    use catchlight_core::{Model, NodeId, NodeKind, ParamId, Vec2, Vec3};
    use catchlight_editor_server::Attachments;
    use serde_json::{Value, json};

    const ROOT: &str = "root";

    fn nid(id: &str) -> NodeId {
        id.parse().unwrap()
    }

    fn call(editor: &CatchlightEditor, value: Value) -> Value {
        serde_json::from_str(&editor.handle(&value.to_string())).unwrap()
    }

    fn new_session(editor: &CatchlightEditor) -> SessionId {
        let reply = call(editor, json!({"id": 1, "cmd": "session_create"}));
        SessionId(reply["body"]["session"].as_u64().unwrap())
    }

    fn add_node(
        editor: &CatchlightEditor,
        session: SessionId,
        parent: &str,
        kind: &str,
        name: &str,
    ) -> String {
        let reply = call(
            editor,
            json!({"id": 2, "cmd": "node_add", "session": session.0,
                   "parent": parent, "kind": kind, "name": name}),
        );
        assert_eq!(reply["reply"], "ok", "reply was {reply}");
        reply["body"]["node"].as_str().unwrap().to_string()
    }

    fn add_part_with_texture(editor: &CatchlightEditor, session: SessionId) -> String {
        let part = add_node(editor, session, ROOT, "part", "face");
        let reply = with_texture(editor, 3, session, &part);
        assert_eq!(reply["reply"], "ok", "reply was {reply}");
        reply["body"]["texture"].as_str().unwrap().to_string()
    }

    fn with_texture(editor: &CatchlightEditor, id: u64, session: SessionId, node: &str) -> Value {
        let mut attachments = Attachments::none();
        attachments.insert("texture", one_pixel_png());
        let (reply, _) = editor.dispatch_with(
            &json!({"id": id, "cmd": "texture_add", "session": session.0,
                    "node": node, "encoding": "png"})
            .to_string(),
            attachments,
        );
        serde_json::from_str(&reply).unwrap()
    }

    fn structure_of(editor: &CatchlightEditor, session: SessionId) -> Vec<u8> {
        editor
            .editor()
            .with_model(session, Model::to_structure_bytes)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn only_safe_integers_cross_as_wire_numbers() {
        assert_eq!(wire_u64(0.0), Some(0));
        assert_eq!(
            wire_u64(9_007_199_254_740_991.0),
            Some(9_007_199_254_740_991)
        );
        for bad in [-1.0, 0.5, f64::NAN, f64::INFINITY, 9_007_199_254_740_992.0] {
            assert_eq!(wire_u64(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_structure_is_applied_once_and_never_backwards() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        add_node(&editor, session, ROOT, "group", "head");
        let structure = structure_of(&editor, session);

        let mut replica = ReplicaState::new();
        assert!(replica.apply_structure(&structure, 7).unwrap());
        assert_eq!(replica.rev(), 7);
        let generation = replica.model().generation();

        assert!(!replica.apply_structure(&structure, 7).unwrap());
        assert!(!replica.apply_structure(&structure, 3).unwrap());
        assert_eq!(replica.rev(), 7);
        assert_eq!(replica.model().generation(), generation);
    }

    #[test]
    fn a_missing_texture_leaves_the_model_alone() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        add_node(&editor, session, ROOT, "group", "head");
        let plain = structure_of(&editor, session);
        add_part_with_texture(&editor, session);
        let with_texture = structure_of(&editor, session);

        let mut replica = ReplicaState::new();
        assert!(replica.apply_structure(&plain, 1).unwrap());
        let generation = replica.model().generation();

        let err = replica
            .apply_structure(&with_texture, 2)
            .expect_err("a texture that was never put must fail");
        assert!(err.to_string().contains("texture"), "message was {err}");
        assert_eq!(
            replica.rev(),
            1,
            "a failed apply must not move the revision"
        );
        assert_eq!(replica.model().generation(), generation);
    }

    #[test]
    fn extensions_needed_follows_the_hash_and_not_the_key() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        set_extension(&editor, session, "acme.thumb", b"first");
        set_json_extension(&editor, session, "acme.meta");
        let structure = structure_of(&editor, session);

        let mut replica = ReplicaState::new();
        let needed = replica.needs(&structure).unwrap().extensions;
        assert_eq!(needed.len(), 1, "needed {needed:?}");
        assert_eq!(needed[0].key.as_str(), "acme.thumb");
        assert_eq!(needed[0].hash, extension_hash(b"first"));

        replica.put_extension("acme.thumb", b"first".to_vec());
        assert!(replica.needs(&structure).unwrap().extensions.is_empty());
        assert!(replica.apply_structure(&structure, 1).unwrap());
        assert!(replica.needs(&structure).unwrap().extensions.is_empty());
        assert_eq!(
            replica
                .model()
                .extensions()
                .get("acme.thumb")
                .and_then(|v| v.bytes().cloned())
                .as_deref(),
            Some(&b"first"[..]),
        );

        set_extension(&editor, session, "acme.thumb", b"second");
        let moved = structure_of(&editor, session);
        let needed = replica.needs(&moved).unwrap().extensions;
        assert_eq!(needed.len(), 1, "needed {needed:?}");
        assert_eq!(needed[0].hash, extension_hash(b"second"));

        assert!(replica.apply_structure(&moved, 2).is_err());
        replica.put_extension("acme.thumb", b"second".to_vec());
        assert!(replica.apply_structure(&moved, 2).unwrap());
    }

    #[test]
    fn an_unrelated_edit_needs_no_extension_fetch() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        set_extension(&editor, session, "acme.thumb", b"held");

        let mut replica = ReplicaState::new();
        replica.put_extension("acme.thumb", b"held".to_vec());
        assert!(
            replica
                .apply_structure(&structure_of(&editor, session), 1)
                .unwrap()
        );

        add_node(&editor, session, ROOT, "group", "head");
        let after = structure_of(&editor, session);
        assert!(replica.needs(&after).unwrap().extensions.is_empty());
        assert!(replica.apply_structure(&after, 2).unwrap());
    }

    fn set_extension(editor: &CatchlightEditor, session: SessionId, key: &str, bytes: &[u8]) {
        let mut attachments = Attachments::none();
        attachments.insert("value", bytes.to_vec());
        let (reply, _) = editor.dispatch_with(
            &json!({"id": 90, "cmd": "extension_set", "session": session.0,
                    "key": key, "value": {"kind": "bytes"}})
            .to_string(),
            attachments,
        );
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["reply"], "ok", "reply was {reply}");
    }

    fn set_json_extension(editor: &CatchlightEditor, session: SessionId, key: &str) {
        let reply = call(
            editor,
            json!({"id": 91, "cmd": "extension_set", "session": session.0,
                   "key": key, "value": {"kind": "json", "value": {"v": 1}}}),
        );
        assert_eq!(reply["reply"], "ok", "reply was {reply}");
    }

    #[test]
    fn textures_needed_lists_the_missing_and_nothing_else() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let texture = add_part_with_texture(&editor, session);
        let structure = structure_of(&editor, session);

        let mut replica = ReplicaState::new();
        let needed = replica.needs(&structure).unwrap().textures;
        assert_eq!(needed.len(), 1, "needed {needed:?}");
        assert_eq!(needed[0].id.as_str(), texture);

        replica.put_texture(&texture, one_pixel_png());
        assert!(replica.needs(&structure).unwrap().textures.is_empty());
        assert!(replica.apply_structure(&structure, 1).unwrap());
        assert!(
            replica.needs(&structure).unwrap().textures.is_empty(),
            "an applied structure's payloads are still held",
        );
    }

    #[test]
    fn sync_from_editor_follows_the_session_it_reads() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let mut replica = ReplicaState::new();

        assert_eq!(replica.sync_from_editor(editor.editor(), session), 0);

        add_node(&editor, session, ROOT, "group", "head");
        assert_eq!(replica.sync_from_editor(editor.editor(), session), 1);

        let tree: Value = serde_json::from_str(
            &replica.query(&json!({"id": 5, "cmd": "node_tree_get", "session": 0}).to_string()),
        )
        .unwrap();
        assert_eq!(tree["reply"], "ok", "reply was {tree}");
        assert_eq!(tree["rev"], 1);
        let children = tree["body"]["root"]["children"].as_array().unwrap();
        assert!(
            children.iter().any(|c| c["name"] == "head"),
            "tree was {tree}",
        );

        assert_eq!(replica.sync_from_editor(editor.editor(), session), 1);
    }

    #[test]
    fn a_replica_answers_the_mesh_counts_a_node_carries() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let part = add_node(&editor, session, ROOT, "part", "face");
        let meshed = call(
            &editor,
            json!({"id": 4, "cmd": "mesh_set", "session": session.0, "node": part,
                   "verts": [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                   "uvs": [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                   "indices": [[0, 1, 2]], "origin": [0.0, 0.0]}),
        );
        assert_eq!(meshed["reply"], "ok", "reply was {meshed}");

        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        let info: Value = serde_json::from_str(&replica.query(
            &json!({"id": 9, "cmd": "node_get", "session": session.0, "node": part}).to_string(),
        ))
        .unwrap();
        assert_eq!(info["reply"], "ok", "reply was {info}");
        assert_eq!(info["body"]["node"]["vertex_count"], 3, "info was {info}");
        assert_eq!(info["body"]["node"]["triangle_count"], 1, "info was {info}");

        let group = add_node(&editor, session, ROOT, "group", "head");
        replica.sync_from_editor(editor.editor(), session);
        let info: Value = serde_json::from_str(&replica.query(
            &json!({"id": 10, "cmd": "node_get", "session": session.0, "node": group}).to_string(),
        ))
        .unwrap();
        assert!(
            info["body"]["node"]["vertex_count"].is_null(),
            "info was {info}"
        );
    }

    #[test]
    fn an_edit_command_is_refused_by_a_replica() {
        let replica = ReplicaState::new();
        let reply: Value = serde_json::from_str(
            &replica.query(
                &json!({"id": 11, "cmd": "node_add", "session": 1,
                    "parent": ROOT, "kind": "group", "name": "x"})
                .to_string(),
            ),
        )
        .unwrap();
        assert_eq!(reply["id"], 11, "reply was {reply}");
        assert_eq!(reply["code"], "bad_request");
        assert!(
            reply["message"].as_str().unwrap().contains("node_add"),
            "reply was {reply}",
        );
    }

    #[test]
    fn drain_events_yields_what_a_command_caused_and_then_nothing() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let opened = editor.drain_events();
        assert!(
            opened.iter().all(|e| e.contains("sessions_changed")),
            "events were {opened:?}",
        );
        assert!(
            editor.drain_events().is_empty(),
            "a drain empties the queue"
        );

        add_node(&editor, session, ROOT, "group", "head");
        let events = editor.drain_events();
        let changed: Vec<Value> = events
            .iter()
            .map(|e| serde_json::from_str(e).unwrap())
            .filter(|e: &Value| e["event"] == "model_changed")
            .collect();
        assert_eq!(changed.len(), 1, "events were {events:?}");
        assert_eq!(changed[0]["session"], session.0);
        assert_eq!(changed[0]["rev"], 1);
        assert!(editor.drain_events().is_empty());
    }

    #[test]
    fn a_scratch_transform_sets_only_the_fields_it_is_given() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let node = add_node(&editor, session, ROOT, "group", "head");

        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);

        let scratch = |translate: Option<&[f32]>, z_order: Option<f32>, opacity: Option<f32>| {
            scratch_transform(translate, None, None, z_order, opacity)
        };
        let node = nid(&node);
        assert!(replica.set_scratch_transform(
            &node,
            scratch(Some(&[1.0, 2.0, 3.0]), None, Some(0.5)).unwrap()
        ));
        let idx = replica.puppet().node_idx(&node).unwrap();
        let held = *replica.puppet().scratch_transform(idx).unwrap();
        assert_eq!(held.translation, Some(Vec3::new(1.0, 2.0, 3.0)));
        assert_eq!(held.rotation, None);
        assert_eq!(held.scale, None);
        assert_eq!(held.z_order, None);
        assert_eq!(held.opacity, Some(0.5));

        assert!(replica.clear_scratch_transform(&node));
        assert!(!replica.clear_scratch_transform(&node));
        assert!(
            !replica.set_scratch_transform(
                &nid("root/part-deadbeef"),
                scratch(None, None, None).unwrap()
            ),
            "an unknown node is false, not a panic",
        );

        assert_eq!(
            scratch(Some(&[9.0, 9.0, 9.0]), Some(f32::NAN), None),
            Err(ScratchFieldError::NotFinite { field: "z_order" })
        );
        assert!(
            replica.puppet().scratch_transform(idx).is_none(),
            "a refused field sets nothing"
        );
    }

    #[test]
    fn a_scratch_field_that_is_not_a_number_is_refused_rather_than_skipped() {
        assert_eq!(
            scratch_transform(None, Some(&[0.0, f32::NAN, 0.0]), None, None, None),
            Err(ScratchFieldError::NotFinite { field: "rotate" })
        );
        assert_eq!(
            scratch_transform(None, None, None, Some(f32::INFINITY), None),
            Err(ScratchFieldError::NotFinite { field: "z_order" })
        );
        assert_eq!(
            scratch_transform(None, None, Some(&[1.0]), None, None),
            Err(ScratchFieldError::Length {
                field: "scale",
                expected: 2,
                got: 1
            })
        );
    }

    #[test]
    fn a_node_world_transform_is_where_the_last_tick_put_it() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let node = add_node(&editor, session, ROOT, "group", "head");
        let moved = call(
            &editor,
            json!({"id": 3, "cmd": "node_set", "session": session.0,
                   "node": node, "translate": [4.0, 5.0, 0.0]}),
        );
        assert_eq!(moved["reply"], "ok", "reply was {moved}");

        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        replica.tick(0.0);

        let m = replica.node_world_transform(&nid(&node)).unwrap();
        assert_eq!((m.w_axis.x, m.w_axis.y), (4.0, 5.0), "matrix was {m:?}");
        assert!(
            replica
                .node_world_transform(&nid("root/part-deadbeef"))
                .is_none()
        );
    }

    #[test]
    fn a_world_delta_lands_in_the_parents_frame() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let parent = add_node(&editor, session, ROOT, "group", "torso");
        let child = add_node(&editor, session, &parent, "group", "head");
        call(
            &editor,
            json!({"id": 3, "cmd": "node_set", "session": session.0,
                   "node": parent, "scale": [2.0, 2.0]}),
        );
        call(
            &editor,
            json!({"id": 4, "cmd": "node_set", "session": session.0,
                   "node": child, "translate": [1.0, 0.0, 7.0]}),
        );

        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        replica.tick(0.0);

        let t = replica
            .translation_after_world_delta(&nid(&child), Vec2::new(2.0, 4.0))
            .unwrap();
        assert_eq!(t[0], 2.0, "x moved by half the world delta, got {t:?}");
        assert_eq!(t[1], 2.0, "y moved by half the world delta, got {t:?}");
        assert_eq!(t[2], 7.0, "a drag never touches the authored depth");

        let root = replica
            .translation_after_world_delta(&nid(ROOT), Vec2::new(3.0, 0.0))
            .unwrap();
        assert_eq!(root[0], 3.0, "root moved by the world delta, got {root:?}");

        assert!(
            replica
                .translation_after_world_delta(&nid("root/part-deadbeef"), Vec2::ONE)
                .is_none()
        );
    }

    fn add_drawn_part(editor: &CatchlightEditor, session: SessionId, name: &str) -> String {
        let part = add_node(editor, session, ROOT, "part", name);
        let reply = with_texture(editor, 20, session, &part);
        assert_eq!(reply["reply"], "ok", "reply was {reply}");
        part
    }

    #[test]
    fn selection_geometry_and_picking_follow_pose_visibility_and_order() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let back = add_drawn_part(&editor, session, "back");
        let front = add_drawn_part(&editor, session, "front");
        set_quad_mesh(&editor, session, &back, 2.0);
        set_quad_mesh(&editor, session, &front, 1.0);
        node_set(
            &editor,
            session,
            &front,
            json!({"z_order": 2.0, "translate": [1.0, 0.0, 0.0], "scale": [2.0, 2.0]}),
        );
        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        replica.tick(0.0);
        let (back, front) = (nid(&back), nid(&front));
        assert_eq!(replica.pick_node(Vec2::ZERO), Some(front.clone()));
        assert_eq!(
            replica.node_vertices(&front).unwrap(),
            [[-1.0, -2.0], [3.0, -2.0], [3.0, 2.0], [-1.0, 2.0]].map(Vec2::from_array)
        );
        assert_eq!(replica.node_vertices(&nid(ROOT)).unwrap().len(), 8);
        assert_eq!(
            replica.node_delta_from_world(&front, Vec2::new(4.0, 2.0)),
            Some(Vec2::new(2.0, 1.0))
        );
        let local = replica.node_local_transform(&front).unwrap();
        assert_eq!(
            (local.translation, local.rotation, local.scale),
            (Vec3::new(1.0, 0.0, 0.0), Vec3::ZERO, Vec2::new(2.0, 2.0))
        );
        node_set(&editor, session, front.as_str(), json!({"enabled": false}));
        replica.sync_from_editor(editor.editor(), session);
        replica.tick(0.0);
        assert_eq!(replica.pick_node(Vec2::ZERO), Some(back));
        assert_eq!(replica.node_vertices(&nid(ROOT)).unwrap().len(), 4);
        assert!(replica.pick_node(Vec2::splat(100.0)).is_none());
        assert!(replica.node_vertices(&nid("missing")).is_none());
        node_set(
            &editor,
            session,
            front.as_str(),
            json!({"scale": [0.0, 0.0]}),
        );
        replica.sync_from_editor(editor.editor(), session);
        replica.tick(0.0);
        assert!(replica.node_delta_from_world(&front, Vec2::ONE).is_none());
    }

    #[test]
    fn artwork_thumbnails_are_bounded_and_straight_alpha_in_every_format() {
        for (encoding, format) in [
            ("png", image::ImageFormat::Png),
            ("tga", image::ImageFormat::Tga),
            ("webp", image::ImageFormat::WebP),
        ] {
            let editor = CatchlightEditor::new();
            let session = new_session(&editor);
            let part = add_node(&editor, session, ROOT, "part", "artwork");
            let mut bytes = Vec::new();
            image::RgbaImage::from_pixel(512, 256, image::Rgba([200, 80, 40, 128]))
                .write_to(&mut std::io::Cursor::new(&mut bytes), format)
                .unwrap();
            let mut attachments = Attachments::none();
            attachments.insert("texture", bytes);
            let (reply, _) = editor.dispatch_with(&json!({"id": 10, "cmd": "texture_add", "session": session.0, "node": part, "encoding": encoding}).to_string(), attachments);
            let reply: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(reply["reply"], "ok", "{reply}");
            let texture: TexId = reply["body"]["texture"].as_str().unwrap().parse().unwrap();
            let mut replica = ReplicaState::new();
            replica.sync_from_editor(editor.editor(), session);
            let thumbnail = replica.texture_thumbnail(&texture).unwrap();
            assert_eq!((thumbnail.width, thumbnail.height), (128, 64));
            for (actual, expected) in thumbnail.rgba[..4].iter().zip([200u8, 80, 40, 128]) {
                assert!(
                    actual.abs_diff(expected) <= 2,
                    "{encoding}: {:?}",
                    &thumbnail.rgba[..4]
                );
            }
            assert!(
                replica
                    .texture_thumbnail(&"missing".parse().unwrap())
                    .is_none()
            );
            let listed = call(
                &editor,
                json!({"id": 11, "cmd": "texture_list", "session": session.0}),
            );
            assert_eq!(listed["body"]["textures"][0]["width"], 512);
            assert_eq!(listed["body"]["textures"][0]["height"], 256);
            // TGA has no magic bytes for a format sniffer. Both tracing and
            // dimension reads must use the texture's declared encoding.
            let meshed = call(
                &editor,
                json!({"id": 12, "cmd": "mesh_generate", "session": session.0, "node": part}),
            );
            assert_eq!(meshed["reply"], "ok", "{encoding}: {meshed}");
        }
    }

    fn set_quad_mesh(editor: &CatchlightEditor, session: SessionId, node: &str, half: f32) {
        let reply = call(
            editor,
            json!({"id": 21, "cmd": "mesh_set", "session": session.0, "node": node,
                   "verts": [[-half, -half], [half, -half], [half, half], [-half, half]],
                   "uvs": [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                   "indices": [[0, 1, 2], [0, 2, 3]],
                   "origin": [0.0, 0.0]}),
        );
        assert_eq!(reply["reply"], "ok", "reply was {reply}");
    }

    fn node_set(editor: &CatchlightEditor, session: SessionId, node: &str, patch: Value) {
        let mut body = json!({"id": 22, "cmd": "node_set", "session": session.0, "node": node});
        let (Some(body), Some(patch)) = (body.as_object_mut(), patch.as_object()) else {
            panic!("node_set takes an object patch");
        };
        for (k, v) in patch {
            body.insert(k.clone(), v.clone());
        }
        let reply = call(editor, Value::Object(body.clone()));
        assert_eq!(reply["reply"], "ok", "reply was {reply}");
    }

    /// Bounds compare as exact floats: every number below is a sum of small
    /// powers of two, so the transform walk reproduces it bit for bit.
    fn assert_bounds(replica: &ReplicaState, [min_x, min_y, max_x, max_y]: [f32; 4]) {
        let expected = catchlight_core::geometry::Bounds2 {
            min: Vec2::new(min_x, min_y),
            max: Vec2::new(max_x, max_y),
        };
        assert_eq!(replica.bounds(), Some(expected));
    }

    #[test]
    fn bounds_cover_every_drawn_part_where_the_tick_left_it() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let face = add_drawn_part(&editor, session, "face");
        set_quad_mesh(&editor, session, &face, 1.0);
        node_set(
            &editor,
            session,
            &face,
            json!({"translate": [10.0, 20.0, 0.0]}),
        );

        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(0.0);
        assert_bounds(&replica, [9.0, 19.0, 11.0, 21.0]);

        let hair = add_drawn_part(&editor, session, "hair");
        set_quad_mesh(&editor, session, &hair, 1.0);
        node_set(&editor, session, &hair, json!({"scale": [4.0, 2.0]}));
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(16.0);
        assert_bounds(&replica, [-4.0, -2.0, 11.0, 21.0]);

        node_set(&editor, session, &hair, json!({"enabled": false}));
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(32.0);
        assert_bounds(&replica, [9.0, 19.0, 11.0, 21.0]);

        node_set(
            &editor,
            session,
            &hair,
            json!({"enabled": true, "opacity": 0.0}),
        );
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(48.0);
        assert_bounds(&replica, [9.0, 19.0, 11.0, 21.0]);
    }

    fn deform_generation(replica: &ReplicaState, node: &str) -> u64 {
        let idx = replica
            .puppet()
            .node_idx(&nid(node))
            .expect("the node was baked");
        let Some(NodeKind::Part(part)) = replica.puppet().get(idx).map(|n| &n.kind) else {
            panic!("{node} is not a baked part");
        };
        part.deform_stack.generation()
    }

    #[test]
    fn a_scratch_deform_reaches_the_frame_with_no_pose_change() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let face = add_drawn_part(&editor, session, "face");
        set_quad_mesh(&editor, session, &face, 1.0);

        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(0.0);
        assert_bounds(&replica, [-1.0, -1.0, 1.0, 1.0]);
        let at_rest = deform_generation(&replica, &face);

        let offsets = [[0.0, 0.0], [0.0, 0.0], [4.0, 8.0], [0.0, 0.0]].map(Vec2::from_array);
        assert!(replica.set_scratch_deform(&nid(&face), &offsets));
        assert_bounds(&replica, [-1.0, -1.0, 5.0, 9.0]);
        let dragged = deform_generation(&replica, &face);
        assert_ne!(
            dragged, at_rest,
            "the deform generation is what gates the upload; unmoved, the \
             renderer goes on drawing the rest mesh",
        );

        assert!(!replica.frame(16.0));
        assert_bounds(&replica, [-1.0, -1.0, 5.0, 9.0]);
        assert_eq!(deform_generation(&replica, &face), dragged);

        assert!(replica.clear_scratch_deform(&nid(&face)));
        assert_bounds(&replica, [-1.0, -1.0, 1.0, 1.0]);
        assert_ne!(deform_generation(&replica, &face), dragged);
    }

    #[test]
    fn bounds_are_absent_when_nothing_is_drawn() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);

        let mut replica = ReplicaState::new();
        assert_eq!(replica.bounds(), None);
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(0.0);
        assert_eq!(replica.bounds(), None);

        let bare = add_node(&editor, session, ROOT, "part", "bare");
        set_quad_mesh(&editor, session, &bare, 1.0);
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(16.0);
        assert_eq!(replica.bounds(), None);

        let empty = add_drawn_part(&editor, session, "empty");
        replica.sync_from_editor(editor.editor(), session);
        replica.frame(32.0);
        assert_eq!(replica.bounds(), None, "node {empty} has no vertices");
    }

    #[test]
    fn one_animation_frame_ticks_once_however_many_viewports_draw() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let param = call(
            &editor,
            json!({"id": 30, "cmd": "param_add", "session": session.0,
                   "name": "swing", "min": -1.0, "max": 1.0}),
        )["body"]["param"]
            .as_str()
            .unwrap()
            .parse::<ParamId>()
            .unwrap();
        let drive = call(
            &editor,
            json!({"id":31, "cmd":"param_add","session":session.0,"name":"drive","min":-1,"max":1}),
        )["body"]["param"]
            .as_str()
            .unwrap()
            .to_string();
        let driver = add_node(&editor, session, ROOT, "motion_response", "follow");
        let reply = call(
            &editor,
            json!({"id":32, "cmd":"motion_response_set","session":session.0,"node":driver,
            "response":{"inputs":[{"source":{"kind":"pose_param","param":drive},"gain":1}],"period_s":0.4,"damping_ratio":0.7,"output_param":param}}),
        );
        assert_eq!(reply["reply"], "ok");
        let swinging = |editor: &CatchlightEditor| {
            let mut replica = ReplicaState::new();
            replica.sync_from_editor(editor.editor(), session);
            replica.tick(0.0);
            replica
                .puppet_mut()
                .set_param_value(&ParamId::new(drive.as_str()).unwrap(), 1.0);
            replica
        };

        let mut alone = swinging(&editor);
        let mut shared = swinging(&editor);
        let mut two_clocks = swinging(&editor);

        let mut motions = Vec::new();
        let mut previous_ms = 0.0f64;
        for step in 0..30 {
            let now_ms = f64::from(step) * 16.0;
            alone.frame(now_ms);

            let first = shared.frame(now_ms);
            let second = shared.frame(now_ms);
            assert_eq!(
                first, second,
                "the second viewport must hear the same motion, or it goes clean \
                 and stops following a puppet that is still moving",
            );
            motions.push(first);

            let dt = ((now_ms - previous_ms) / 1000.0) as f32;
            two_clocks.tick(dt);
            two_clocks.tick(dt);
            previous_ms = now_ms;
        }

        let alone_value = alone.param_value(&param).expect("the driver claims it");
        let shared_value = shared.param_value(&param).expect("the driver claims it");
        assert_eq!(
            alone_value, shared_value,
            "a second viewport must not advance the puppet a second time",
        );
        assert_ne!(
            alone_value,
            two_clocks
                .param_value(&param)
                .expect("the driver claims it"),
            "two dt clocks must land somewhere else, or the assertion above \
             would hold however the puppet was ticked",
        );
        assert!(
            motions.iter().any(|moving| *moving),
            "the driver never reported motion, so nothing was being compared",
        );
    }

    #[test]
    fn a_frame_at_a_new_timestamp_steps_by_the_time_between_them() {
        use catchlight_extension_animations::{Animations, Clip};

        let mut model = Model::new();
        *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([Clip {
            timestep: 0.1,
            length: 100,
            ..Clip::new("pulse")
        }]);
        let editor = CatchlightEditor::new();
        let mut attachments = Attachments::none();
        attachments.insert("model", model.to_clm_bytes().unwrap());
        let (reply, _) = editor.dispatch_with(
            &json!({"id": 1, "cmd": "session_create", "source": {"format": "clm"}}).to_string(),
            attachments,
        );
        let reply: Value = serde_json::from_str(&reply).unwrap();
        let session = SessionId(reply["body"]["session"].as_u64().unwrap());
        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        assert!(replica.play("pulse"));
        let time = |replica: &ReplicaState| replica.playing().expect("playing").time;

        replica.frame(1000.0);
        let start = time(&replica);
        replica.frame(1000.0);
        assert_eq!(time(&replica), start, "the same timestamp is no step");
        replica.frame(1050.0);
        assert!((time(&replica) - start - 0.05).abs() < 1e-4);
        replica.frame(1080.0);
        assert!((time(&replica) - start - 0.08).abs() < 1e-4);
    }

    #[test]
    fn recording_captures_one_cell_without_baking_other_params_into_it() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let face = add_drawn_part(&editor, session, "record-face");
        set_quad_mesh(&editor, session, &face, 1.0);
        let send = |value: Value| {
            let mut value = value;
            value["id"] = json!(90);
            value["session"] = json!(session.0);
            let reply = call(&editor, value);
            assert_eq!(reply["reply"], "ok", "{reply}");
            reply
        };
        for param in ["x", "y", "other"] {
            send(json!({"cmd":"param_add", "param":param, "name":param,
                "min":0, "max":1, "default":0}));
        }
        send(json!({"cmd":"node_set", "node":face, "translate":[100,0,0], "scale":[2,2]}));
        for (param, param_y, cell, tx, sx) in [
            ("x", Some("y"), [1, 1], 10.0, 3.0),
            ("other", None, [1, 0], 20.0, 2.0),
        ] {
            let axes = if param_y.is_some() {
                json!([[0, 1], [0, 1]])
            } else {
                json!([[0, 1]])
            };
            for (target, value) in [
                ("tx", json!({"scalar": tx})),
                ("sx", json!({"scalar": sx})),
                ("deform", json!({"offsets": [[tx,0],[tx,0],[tx,0],[tx,0]]})),
            ] {
                send(
                    json!({"cmd":"edit_apply", "if_rev":editor.editor().revision(session).unwrap(), "edits":[
                        {"op":"binding_add", "node":face, "param":param, "param_y":param_y, "target":target, "key_positions":axes},
                        {"op":"binding_cells_set", "node":face, "param":param, "param_y":param_y, "target":target, "cells":[{"cell":cell,"value":value}]}
                    ]}),
                );
            }
        }
        let mut replica = ReplicaState::new();
        replica.sync_from_editor(editor.editor(), session);
        replica.set_editing(true);
        for p in ["x", "y", "other"] {
            replica.set_param(&ParamId::new(p).unwrap(), 1.0);
        }
        let revision = replica.rev();
        let (node, xy) = crate::authoring::recording_ids(&face, "x", Some("y")).unwrap();
        let recording = replica.recording(&node, xy.clone(), [1.0, 1.0]).unwrap();
        assert_eq!(replica.rev(), revision, "arming never authors");
        assert_eq!(recording.posed.translate.unwrap()[0], 130.0);
        assert_eq!(recording.posed.scale.unwrap()[0], 12.0);
        let patch = catchlight_editor_core::RecordProperties {
            translate: Some([133.0, 0.0, 0.0]),
            scale: Some([18.0, 2.0]),
            ..Default::default()
        };
        let entries = recording.patch(&patch, false).unwrap();
        assert_eq!(
            entries,
            vec![
                (catchlight_core::ScalarTarget::Tx, 13.0),
                (catchlight_core::ScalarTarget::Sx, 4.5)
            ]
        );
        let offsets = recording
            .deform(&[5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
            .unwrap();
        assert_eq!(offsets, vec![15.0, 0.0, 10.0, 0.0, 10.0, 0.0, 10.0, 0.0]);
        let (x, y) = (ParamId::new("x").unwrap(), ParamId::new("y").unwrap());
        assert_eq!(replica.recording_pairs(&node, &y), vec![(x, y)]);
        replica.set_param(&ParamId::new("y").unwrap(), 0.25);
        assert!(replica.recording(&node, xy, [1.0, 1.0]).is_err());
        send(json!({"cmd":"node_set", "node":face, "name":"renamed"}));
        replica.sync_from_editor(editor.editor(), session);
        assert!(
            !replica.puppet().motion_responses_enabled(),
            "rebaking keeps motion responses paused while editing"
        );
        replica.set_editing(false);
        assert!(replica.puppet().motion_responses_enabled());
    }

    #[test]
    fn authoring_commands_refuse_a_stale_revision_without_history_or_model_changes() {
        let editor = CatchlightEditor::new();
        let session = new_session(&editor);
        let face = add_drawn_part(&editor, session, "draft-face");
        set_quad_mesh(&editor, session, &face, 1.0);
        let revision = editor.editor().revision(session).unwrap();
        let before = structure_of(&editor, session);
        let status = call(
            &editor,
            json!({"id":80,"cmd":"session_get","session":session.0}),
        );
        let commands = [
            json!({"cmd":"mesh_set","verts":[[0,0],[1,0],[1,1]],"uvs":[[0,0],[1,0],[1,1]],"indices":[[0,1,2]],"origin":[0,0]}),
            json!({"cmd":"binding_cells_set","param":"missing","target":"tx","cells":[{"cell":[0,0],"value":{"scalar":20}}]}),
            json!({"cmd":"binding_cells_set","param":"missing","target":"deform","cells":[{"cell":[0,0],"value":{"offsets":[[0,0],[0,0],[0,0],[0,0]]}}]}),
        ];
        for mut command in commands {
            command["id"] = json!(81);
            command["session"] = json!(session.0);
            command["node"] = json!(face);
            command["if_rev"] = json!(revision - 1);
            let reply = call(&editor, command);
            assert_eq!(reply["reply"], "err", "{reply}");
            assert_eq!(reply["code"], "revision_conflict", "{reply}");
            assert_eq!(editor.editor().revision(session), Some(revision));
            assert_eq!(structure_of(&editor, session), before);
            assert_eq!(
                call(
                    &editor,
                    json!({"id":80,"cmd":"session_get","session":session.0})
                ),
                status
            );
        }
    }

    /// The smallest valid PNG: one opaque pixel.
    fn one_pixel_png() -> Vec<u8> {
        use std::io::Cursor;
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }
}
