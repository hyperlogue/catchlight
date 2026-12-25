/// Why a character could not be rigged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RigError {
    #[error("{0}")]
    Source(String),
    #[error("{0}")]
    Expression(String),
    #[error("{0}")]
    Rig(String),
    #[error("image: {0}")]
    Image(#[from] image::ImageError),
    #[error(transparent)]
    Project(#[from] catchlight_project::ProjectError),
    #[error("manifest: {0}")]
    Json(#[from] serde_json::Error),
    #[error("model: {0}")]
    Load(#[from] catchlight_core::LoadError),
    #[error("model: {0}")]
    Model(#[from] catchlight_core::ModelError),
    #[error("model: {0}")]
    Geometry(#[from] catchlight_core::geometry::GeometryError),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    /// An image service refused a request or could not be reached; `said`
    /// is the service's own reason, with the key never in it.
    #[error("the image edit failed: {said}")]
    Service {
        failure: ServiceFailure,
        said: String,
    },
}

/// Why an image service did not answer with a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceFailure {
    /// The key is missing, wrong or revoked.
    Key,
    /// The account has no credit or quota left.
    Credit,
    /// Rate-limited, overloaded or too slow: worth trying again later.
    Busy,
    Other,
}

/// What a step gives, or why it could not.
pub type Result<T> = std::result::Result<T, RigError>;
