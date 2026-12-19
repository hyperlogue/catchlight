//! The catchlight editor server.

#[cfg(not(target_arch = "wasm32"))]
mod atomic;
#[cfg(not(target_arch = "wasm32"))]
mod beside;
mod brief;
mod casts;
pub mod character_job;
#[cfg(not(target_arch = "wasm32"))]
mod checks;
mod clip_library;
#[cfg(not(target_arch = "wasm32"))]
mod clip_render;
#[cfg(not(target_arch = "wasm32"))]
pub mod connection;
#[cfg(not(target_arch = "wasm32"))]
mod doors;
mod edit;
mod editor;
mod error;
#[cfg(not(target_arch = "wasm32"))]
mod face_weights;
#[cfg(not(target_arch = "wasm32"))]
mod http;
#[cfg(not(target_arch = "wasm32"))]
mod image_model;
mod kept;
#[cfg(not(target_arch = "wasm32"))]
pub mod launch;
mod lettering;
mod lifecycle;
mod limits;
mod model_diff;
mod official;
mod ops;
#[cfg(not(target_arch = "wasm32"))]
mod preferences;
#[cfg(not(target_arch = "wasm32"))]
mod preview;
mod progress;
mod project;
mod query;
#[cfg(not(target_arch = "wasm32"))]
pub mod recent;
mod review;
pub mod scene_panel;
mod see_through;
mod session;
pub mod split;
#[cfg(not(target_arch = "wasm32"))]
mod state_dir;
#[cfg(not(target_arch = "wasm32"))]
mod still;
mod storage;
#[cfg(unix)]
mod transport;
mod tuning;
mod versions;
#[cfg(all(feature = "tracking", not(target_arch = "wasm32")))]
mod video;

pub use catchlight_editor_protocol::ImageService;
pub use character_job::{CharacterJob, CharacterJobs, Unit};
pub use editor::{Attachments, Editor, Observer, Payload, Subscription};
pub use error::EditorError;
#[cfg(not(target_arch = "wasm32"))]
pub use face_weights::{LOCAL_FACE_WEIGHTS, face_landmarker};
#[cfg(not(target_arch = "wasm32"))]
pub use http::{HttpOptions, HttpServer, OnLaunch, bind_http, serve_http};
#[cfg(not(target_arch = "wasm32"))]
pub use image_model::{ImageModel, ImageModelChange, ImageServiceStatus};
#[cfg(not(target_arch = "wasm32"))]
pub use preferences::{DesignPreferences, MAX_PREFERENCES_BYTES};
#[cfg(not(target_arch = "wasm32"))]
pub use preview::PreviewError;
pub use project::ProjectPlan;
pub use query::{extension_value_info, model_query, replica_query, replica_reply};
pub use review::{MAX_COMMENT_IMAGES, lanes_of};
pub use see_through::{ArtRequests, NamedBytes, SplitStep, expression_art_requests};
#[cfg(not(target_arch = "wasm32"))]
pub use see_through::{SplitBody, split_drawing_with};
pub use session::SessionStatus;
#[cfg(not(target_arch = "wasm32"))]
pub use state_dir::user_state_dir;
#[cfg(not(target_arch = "wasm32"))]
pub use storage::{FileStorage, GrantedStorage};
pub use storage::{NoStorage, Storage};
pub(crate) use storage::{join_key, key_stem, parent_key};
#[cfg(unix)]
pub use transport::{default_socket_path, serve_unix};
