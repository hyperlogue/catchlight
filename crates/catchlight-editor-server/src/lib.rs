//! The catchlight editor server.

#[cfg(not(target_arch = "wasm32"))]
mod atomic;
#[cfg(not(target_arch = "wasm32"))]
pub mod character_job;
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
mod kept_store;
#[cfg(not(target_arch = "wasm32"))]
pub mod launch;
mod lifecycle;
mod limits;
mod official;
mod ops;
#[cfg(not(target_arch = "wasm32"))]
mod preview;
mod project;
mod query;
mod review;
mod see_through;
mod session;
mod storage;
#[cfg(unix)]
mod transport;
mod versions;

pub use catchlight_editor_protocol::ImageService;
#[cfg(not(target_arch = "wasm32"))]
pub use character_job::{CharacterJob, CharacterJobs, JobId, Unit, user_jobs_dir};
pub use editor::{Attachments, Editor, Observer, Payload, Subscription};
pub use error::EditorError;
#[cfg(not(target_arch = "wasm32"))]
pub use face_weights::{LOCAL_FACE_WEIGHTS, face_landmarker};
#[cfg(not(target_arch = "wasm32"))]
pub use http::{HttpOptions, HttpServer, OnLaunch, bind_http, serve_http};
#[cfg(not(target_arch = "wasm32"))]
pub use image_model::{ImageModel, ImageModelChange, ImageServiceStatus};
pub use kept_store::{KeptStore, NoKeptStore};
#[cfg(not(target_arch = "wasm32"))]
pub use kept_store::{SidecarKeptStore, UnusedKept, UserKeptStore, user_kept_dir};
#[cfg(not(target_arch = "wasm32"))]
pub use preview::PreviewError;
pub use project::ProjectPlan;
pub use query::{extension_value_info, model_query, replica_query, replica_reply};
pub use review::MAX_COMMENT_IMAGES;
pub use see_through::{ArtRequests, NamedBytes, SplitStep, expression_art_requests};
#[cfg(not(target_arch = "wasm32"))]
pub use see_through::{SplitBody, split_drawing_with};
pub use session::SessionStatus;
#[cfg(not(target_arch = "wasm32"))]
pub use storage::{FileStorage, GrantedStorage};
pub use storage::{NoStorage, Storage, join_key, key_stem, parent_key};
#[cfg(unix)]
pub use transport::{default_socket_path, serve_unix};
