pub mod camera;
pub mod components;
pub mod deform;
mod dense_set;
pub mod extension;
pub mod fill;
pub mod formats;
pub mod geometry;
pub mod id;
pub mod interpolate;
pub mod load;
pub mod load_budget;
pub(crate) mod meshgroup;
pub mod model;
pub mod motion_response;
pub mod node;
mod points;
pub mod puppet;
mod rank;
mod sorted_map;
mod srgb;
pub mod texture;
pub(crate) mod weld;

pub use components::{
    BlendMode, CompositeData, HIDDEN_OPACITY, Mask, MaskMode, Mesh, MeshGroupData,
    MeshIndexOutOfRange, MeshIndices, MeshIndicesIter, Node, NodeIdx, NodeKind, PartData,
    TextureIdx, Transform,
};
pub use deform::Deform;
pub use dense_set::DenseSet;
pub use id::{
    AnyId, EXTENSION_RESERVED_PREFIX, ExtensionKey, HexSource, IdError, MAX_ID_BYTES,
    MAX_NAME_BYTES, Name, NodeId, NodeIdKind, ParamId, SeededHex, SlotId, TexId,
};
pub use interpolate::InterpolateMode;
pub use load::{ModelFormat, load_model};
pub use load_budget::{
    LoadBudget, LoadLimitError, LoadLimits, LoadResource, MAX_BINDING_GRID_CELLS,
    MAX_TEXTURE_DIMENSION, MAX_TREE_DEPTH,
};
pub use model::{
    BindingKey, BindingParams, BindingTarget, CheckWarning, DEFAULT_SLOT_WEIGHT, ExtensionValue,
    ExtensionWarning, InstallError, Installed, LoadError, Model, ModelBinding, ModelBindingValues,
    ModelComposite, ModelError, ModelMask, ModelMesh, ModelMeshGroup, ModelNode, ModelNodeKind,
    ModelParam, ModelPart, ModelTexture, ModelWeld, ModelWeldPair, NodeProperties, Pose,
    ReadOptions, Required, Requirement, RequirementOwner, Requirements, ScalarTarget, Slot,
    SlotPair, param_range_is_valid,
};
pub use motion_response::{MotionResponse, ResponseInput, ResponseSource};
pub use node::{NodeTree, NodeTreeError};
pub use puppet::{
    GlobalTransforms, Motion, ParamLimits, Puppet, ResponseClock, ResponseInputSample,
    ResponseTrace, ScratchTransform,
};
pub use rank::{rank, sort_by_rank};
pub use sorted_map::SortedMap;
pub use texture::{
    DecodedTexture, EncodedTexture, PreppedTexture, TextureError, TextureFormat, UvCrop,
};

pub type Vec2 = glam::Vec2;
pub type Vec3 = glam::Vec3;
pub type Mat2 = glam::Mat2;
pub type Mat4 = glam::Mat4;
