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
}

pub type Result<T> = std::result::Result<T, RigError>;
