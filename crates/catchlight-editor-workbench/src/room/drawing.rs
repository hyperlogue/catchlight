//! The brief's drawing as a side of Compare: the character job's current
//! drawing, laid over the world where the rest check holds it, one drawing
//! pixel to a world unit and centred on the origin, so the rest pose and
//! the drawing line up under one camera. It is a picture only: nothing
//! poses it, plays on it or edits it, and the host keeps no session for it.

use std::cell::Cell;
use std::io::Cursor;

use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
use catchlight_core::{
    Model, ModelNode, ModelNodeKind, ModelPart, ModelTexture, NodeId, SeededHex,
};
use catchlight_editor_protocol::{Camera, CheckLevel, ErrorCode, SessionId};

use super::view::{CompareLayout, Side};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// Why Compare cannot show the drawing.
pub const NO_DRAWING: &str = "This character has no drawing to compare with.";

/// The drawing side's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// Built the first time it is compared, and kept with the tab.
    pub(crate) replica: Option<Box<Replica>>,
    /// Whether the character job has a drawing, as last read.
    known: Cell<Option<bool>>,
}

/// A model of one part: the drawing on a quad `width` by `height` world
/// units, centred on the origin.
fn drawing_model(bytes: &[u8]) -> Result<Model, String> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let png = reader.format() == Some(image::ImageFormat::Png);
    let (width, height, data) = if png {
        let (width, height) = reader.into_dimensions().map_err(|e| e.to_string())?;
        (width, height, bytes.to_vec())
    } else {
        let decoded = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
        let mut png = Cursor::new(Vec::new());
        decoded
            .write_to(&mut png, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        (decoded.width(), decoded.height(), png.into_inner())
    };
    let (w, h) = (width as f32 / 2.0, height as f32 / 2.0);
    let mesh = ClmMesh {
        verts: vec![-w, -h, w, -h, w, h, -w, h],
        uvs: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
        origin: [0.0, 0.0],
    };
    let mut model = Model::new();
    let root = model.root().ok_or("a new model has no root")?.clone();
    let id = NodeId::new("drawing").map_err(|e| e.to_string())?;
    model
        .add_node_with_id(
            id.clone(),
            &root,
            ModelNode::new("Drawing", ModelNodeKind::Part(ModelPart::new(mesh))),
        )
        .map_err(|e| e.to_string())?;
    model
        .add_texture(
            &id,
            ModelTexture {
                encoding: TextureEncoding::Png,
                alpha: TextureAlpha::Straight,
                data: data.into(),
            },
            &mut SeededHex::new(1),
        )
        .map_err(|e| e.to_string())?;
    Ok(model)
}

impl Workbench {
    fn drawing_bytes(&self, session: SessionId) -> Option<Vec<u8>> {
        self.host().character_jobs().drawing(session).ok().flatten()
    }

    /// The character job has a drawing to compare with.
    pub(crate) fn has_drawing(&self, session: SessionId) -> bool {
        let Some(replica) = self.replica(session) else {
            return false;
        };
        let state = &replica.panels.view.drawing;
        if let Some(known) = state.known.get() {
            return known;
        }
        let known = state.replica.is_some()
            || self.host().character_jobs().has(session).unwrap_or(false)
                && self.drawing_bytes(session).is_some();
        state.known.set(Some(known));
        known
    }

    /// The character job changed: its drawing is read again when next
    /// compared, unless Compare shows it now.
    pub(crate) fn drawing_changed(&mut self, session: SessionId) {
        let shown = self
            .comparing(session)
            .is_some_and(|(a, b)| a == Side::Drawing || b == Side::Drawing);
        if let Some(replica) = self.replica_mut(session) {
            let state = &mut replica.panels_mut().view.drawing;
            state.known.set(None);
            if !shown {
                state.replica = None;
            }
        }
    }

    /// Builds the drawing's side once.
    pub(crate) fn ensure_drawing(&mut self, session: SessionId) -> Result<(), Refusal> {
        let built = self
            .replica(session)
            .is_some_and(|r| r.panels.view.drawing.replica.is_some());
        if built {
            return Ok(());
        }
        let bytes = self
            .drawing_bytes(session)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_DRAWING))?;
        let model = drawing_model(&bytes).map_err(|why| {
            Refusal::new(
                ErrorCode::BadRequest,
                format!("The drawing could not be read: {why}"),
            )
        })?;
        let mut replica =
            Replica::picture(model, "Drawing", self.clock.clone(), self.changes.clone());
        self.show_view_on(&mut replica);
        let state = &mut self
            .replica_mut(session)
            .ok_or_else(|| crate::panels::official::no_session(session))?
            .panels_mut()
            .view
            .drawing;
        state.replica = Some(Box::new(replica));
        state.known.set(Some(true));
        Ok(())
    }

    /// The round's rest pose beside the brief's drawing, side by side, at
    /// the drawing's own size: one drawing pixel to a pixel of the screen,
    /// on the first place the rest check found to differ, else the
    /// drawing's middle. `version` is the round's, else Live.
    pub fn compare_with_drawing(
        &mut self,
        session: SessionId,
        version: Option<u64>,
    ) -> Result<(), Refusal> {
        self.ensure_drawing(session)?;
        let rest = version.map_or(Side::Live, Side::Version);
        if self.comparing(session) != Some((rest, Side::Drawing)) {
            self.compare(session, rest, Side::Drawing, CompareLayout::SideBySide)?;
        }
        if self
            .replica(session)
            .is_some_and(|r| r.panels.timeline.held.is_some())
        {
            self.release_clip(session)?;
        }
        for which in [super::view::Which::A, super::view::Which::B] {
            if let Some(side) = self.side_replica_mut(session, which) {
                side.reset_pose();
            }
        }
        let center = version
            .and_then(|v| self.checks_of(session, v))
            .and_then(|run| {
                let rest = run.rest.as_ref()?;
                let first = rest.problems.iter().find(|p| p.level != CheckLevel::Pass)?;
                Some([
                    (first.min[0] + first.max[0]) / 2.0,
                    (first.min[1] + first.max[1]) / 2.0,
                ])
            })
            .unwrap_or([0.0, 0.0]);
        let height = self
            .side_replica(session, super::view::Which::B)
            .map(|r| r.scene().lock().viewport()[1] as f32)
            .filter(|h| *h > 0.0)
            .unwrap_or(1024.0);
        self.put_view_camera(session, Camera { center, height });
        if let Some(compare) = self.comparing_mut(session) {
            compare.focus = super::view::Which::A;
        }
        self.changes.bump();
        Ok(())
    }
}
