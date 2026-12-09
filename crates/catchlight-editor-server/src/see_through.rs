//! Rigging See-through layers, and drawing their expression art.

use catchlight_auto_rig::{
    ArtRequest, Character, Drawing, Export, ExpressionArt, Options, RigError, SeeThrough,
};
use catchlight_core::Model;
use catchlight_editor_protocol::*;

use crate::lifecycle::{check_source_attachments, required_attachment};
use crate::{Attachments, EditorError};

fn refused(error: &RigError) -> EditorError {
    EditorError::BadRequest(error.to_string())
}

fn layers(attachments: &mut Attachments) -> Result<SeeThrough, EditorError> {
    let export = match attachments.take("info") {
        Some(info) => Export::Optimized {
            info,
            images: attachments.take_family("texture").into_iter().collect(),
        },
        None => Export::Psd(required_attachment(attachments, "psd")?),
    };
    Ok(SeeThrough {
        export,
        drawing: attachments.take("drawing"),
        head: attachments.take("head"),
    })
}

pub fn rig_see_through(
    options: Option<RigOptions>,
    attachments: &mut Attachments,
) -> Result<Model, EditorError> {
    let source = layers(attachments)?;
    let art = ExpressionArt {
        mouth_sheet: attachments.take("mouth_sheet"),
        closed_eyes: attachments.take("closed_eyes"),
    };
    let options = options.map_or_else(Options::default, |options| Options {
        blush: options.blush,
        hair_shadow: options.hair_shadow,
        clothing_shadows: options.clothing_shadows,
        tune_hair: options.tune_hair,
    });
    catchlight_auto_rig::build_model(&source, &art, options).map_err(|error| refused(&error))
}

pub type ArtRequests = Vec<(ExpressionArtKind, Result<ArtRequest, EditorError>)>;

/// What [`Command::ExpressionArtDraw`] asks an image model for, for each kind
/// of art, from its attachments.
pub fn expression_art_requests(mut attachments: Attachments) -> Result<ArtRequests, EditorError> {
    check_source_attachments(
        Some(&SessionSource::SeeThrough { options: None }),
        &attachments,
    )?;
    let character = Character::new(&layers(&mut attachments)?, Options::default())
        .map_err(|error| refused(&error))?;
    let request = |drawing, missing: &str| {
        let found = character
            .request(drawing)
            .map_err(|error| refused(&error))?;
        found.ok_or_else(|| {
            EditorError::BadRequest(format!("this character has no {missing} to draw from"))
        })
    };
    Ok(vec![
        (
            ExpressionArtKind::MouthSheet,
            request(Drawing::MouthSheet, "mouth"),
        ),
        (
            ExpressionArtKind::ClosedEyes,
            request(Drawing::ClosedEyes, "pair of open eyes"),
        ),
    ])
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::session::Captured;
    use crate::{Editor, ImageModel, ImageModelChange, ImageService, Payload};

    impl Editor {
        fn image_model(&self) -> Result<&ImageModel, EditorError> {
            self.image_model.as_ref().ok_or_else(|| {
                EditorError::BadRequest("this editor has nowhere to keep an image model".to_owned())
            })
        }

        pub(crate) fn image_model_status(&self) -> Result<Captured<ResponseBody>, EditorError> {
            Ok(Captured::unscoped(self.image_model()?.status()?))
        }

        pub(crate) fn change_image_model(
            &self,
            model: Option<String>,
            remove_key: bool,
            attachments: &mut Attachments,
        ) -> Result<Captured<ResponseBody>, EditorError> {
            let key = attachments.take("openai_key").map(String::from_utf8);
            let key = key
                .transpose()
                .map_err(|_| EditorError::BadRequest("that is not an OpenAI API key".to_owned()))?;
            self.image_model()?.change(ImageModelChange {
                model,
                key,
                remove_key,
                ..ImageModelChange::default()
            })?;
            self.image_model_status()
        }

        pub(crate) fn draw_expression_art(
            &self,
            art: ExpressionArtKind,
            attachments: &mut Attachments,
            payload: &mut Option<Payload>,
        ) -> Result<Captured<ResponseBody>, EditorError> {
            let editor = self.image_model()?.editor(ImageService::OpenAi, None);
            let editor = editor.map_err(|error| refused(&error))?;
            let requests = expression_art_requests(std::mem::take(attachments))?;
            let request = requests.into_iter().find(|(kind, _)| *kind == art);
            let (_, request) = request.ok_or_else(|| {
                EditorError::BadRequest("that expression art cannot be drawn".to_owned())
            })?;
            let request = request?;
            *payload = Some(Payload {
                content_type: "image/png",
                bytes: request.draw(&*editor).map_err(|error| refused(&error))?,
            });
            Ok(Captured::unscoped(ResponseBody::ExpressionArt { art }))
        }
    }
}
