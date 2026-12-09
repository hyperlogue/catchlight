//! The seam in front of the paid image model that draws expression art.

use catchlight_editor_protocol::{Command, ExpressionArtKind, Reply, Request};
use catchlight_editor_server::{Attachments, Editor};

/// Draws one expression picture from a See-through export's artwork.
/// Every call may cost money. Tests stand in for it; nothing else should.
pub trait ArtDrawer: Send + Sync + std::fmt::Debug {
    /// The picture as PNG bytes, or why there is none, worded for a person.
    /// The message must never carry an API key.
    fn draw(
        &self,
        host: &Editor,
        art: ExpressionArtKind,
        artwork: Attachments,
    ) -> Result<Vec<u8>, String>;
}

/// The host's own image model, through `expression_art_draw`, which reads
/// the key the person saved or `OPENAI_API_KEY`.
#[derive(Debug, Default, Clone, Copy)]
pub struct HostDrawer;

impl ArtDrawer for HostDrawer {
    fn draw(
        &self,
        host: &Editor,
        art: ExpressionArtKind,
        artwork: Attachments,
    ) -> Result<Vec<u8>, String> {
        let request = Request {
            id: 0,
            command: Command::ExpressionArtDraw { art, service: None },
        };
        match host.handle_with(request, artwork) {
            (Reply::Ok { .. }, Some(payload)) => Ok(payload.bytes),
            (Reply::Ok { .. }, None) => Err("the drawing came back empty".to_owned()),
            (Reply::Err { message, .. }, _) => Err(message),
            (Reply::Event(_), _) => Err("the host answered with an event".to_owned()),
        }
    }
}
