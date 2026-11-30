use catchlight_core::Model;

use crate::error::Result;
use crate::expressions::{enhance, reference};
use crate::image_edit::ImageEditor;
use crate::rig::build::{Rig, document};
use crate::rig::frame;
use crate::rig::layers::{Stack, with_chest_shadow_join, with_neck_under_face, with_side_face};
use crate::see_through::SeeThrough;

#[derive(Debug, Clone, Default)]
pub struct ExpressionArt<'a> {
    pub mouth_sheet: Option<Vec<u8>>,
    pub closed_eyes: Option<Vec<u8>>,
    pub editor: Option<&'a dyn ImageEditor>,
}

impl ExpressionArt<'_> {
    const fn is_empty(&self) -> bool {
        self.mouth_sheet.is_none() && self.closed_eyes.is_none() && self.editor.is_none()
    }
}

pub fn build_model(source: &SeeThrough, art: &ExpressionArt<'_>) -> Result<Model> {
    let mut layers = source.layers()?;
    let picture = (!art.is_empty()).then(|| reference(&layers));
    crate::repair(&mut layers);
    let stack = Stack::from_layers(&layers);
    let guides = match picture {
        Some(picture) => Some(enhance(
            &stack,
            &frame::measure(&stack)?,
            &picture,
            art.editor,
            art.mouth_sheet.as_deref(),
            art.closed_eyes.as_deref(),
        )?),
        None => None,
    };
    let stack = with_neck_under_face(with_chest_shadow_join(with_side_face(stack)));
    let rig = Rig::new(&stack, guides.as_ref())?;
    Ok(Model::from_clm_file(&document(&rig)?)?)
}
