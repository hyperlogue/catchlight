//! The seam in front of the paid image models that split a drawing and draw
//! expression art.

use catchlight_editor_protocol::{
    Command, ErrorCode, ExpressionArtKind, ImageService, Reply, Request,
};
use catchlight_editor_server::{Attachments, Editor, NamedBytes, SplitBody, SplitStep};

use crate::workbench::Refusal;

/// Splits drawings and draws expression pictures. Every call may cost
/// money. Tests stand in for it; nothing else should.
pub trait ArtDrawer: Send + Sync + std::fmt::Debug {
    /// The picture as PNG bytes, or why there is none: the host's code, and
    /// a message that never carries an API key.
    fn draw(
        &self,
        host: &Editor,
        art: ExpressionArtKind,
        service: ImageService,
        artwork: Attachments,
    ) -> Result<Vec<u8>, Refusal>;

    /// The layers Gemini splits `drawing` into, as the attachments a
    /// See-through `session_create` takes, or why there are none, worded as
    /// [`Self::draw`]'s. `step` is told each step before it runs, and stops
    /// the split with `false`, which is `Ok(None)`. The body's layers come
    /// from `kept` when it holds them, and are put there once paid for.
    fn split(
        &self,
        host: &Editor,
        drawing: &[u8],
        kept: &mut Option<SplitBody>,
        step: &mut dyn FnMut(SplitStep) -> bool,
    ) -> Result<Option<NamedBytes>, Refusal>;
}

/// The host's own image models: `expression_art_draw`, which reads the key
/// the person saved or the service's key variable, and the host's split,
/// which reads the saved Gemini key.
#[derive(Debug, Default, Clone, Copy)]
pub struct HostDrawer;

impl ArtDrawer for HostDrawer {
    fn draw(
        &self,
        host: &Editor,
        art: ExpressionArtKind,
        service: ImageService,
        artwork: Attachments,
    ) -> Result<Vec<u8>, Refusal> {
        let request = Request {
            id: 0,
            command: Command::ExpressionArtDraw {
                art,
                service: Some(service),
            },
        };
        match host.handle_with(request, artwork) {
            (Reply::Ok { .. }, Some(payload)) => Ok(payload.bytes),
            (Reply::Ok { .. }, None) => Err(Refusal::new(
                ErrorCode::BadRequest,
                "the drawing came back empty",
            )),
            (Reply::Err { code, message, .. }, _) => Err(Refusal::new(code, message)),
            (Reply::Event(_), _) => Err(Refusal::new(
                ErrorCode::BadRequest,
                "the host answered with an event",
            )),
        }
    }

    fn split(
        &self,
        host: &Editor,
        drawing: &[u8],
        kept: &mut Option<SplitBody>,
        step: &mut dyn FnMut(SplitStep) -> bool,
    ) -> Result<Option<NamedBytes>, Refusal> {
        host.split_drawing(drawing, kept, step)
            .map_err(|error| Refusal::new(error.code(), error.to_string()))
    }
}
