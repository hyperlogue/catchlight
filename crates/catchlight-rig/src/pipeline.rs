use catchlight_core::Model;

use crate::error::Result;
use crate::expressions::{enhance, reference};
use crate::image_edit::ImageEditor;
use crate::rig::build::{Rig, document};
use crate::rig::fits::{fit_hair, fit_mouth};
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
    let mut model = Model::from_clm_file(&document(&rig)?)?;
    let drawn = guides.as_ref().and_then(|guides| guides.mouth.as_ref());
    fit_mouth(&mut model, drawn.zip(rig.mouth_hole()))?;
    fit_hair(&mut model)?;
    Ok(model)
}

#[cfg(test)]
mod tests {
    use catchlight_core::ParamId;
    use catchlight_extension_expressions::{Expressions, Group, Target};

    use super::*;
    use crate::expressions::tests::character;
    use crate::mouthsheet::tests::atlas;
    use crate::ops::pil;
    use crate::see_through::Export;

    fn export() -> SeeThrough {
        let mut stack = character();
        stack.layers.retain(|layer| !layer.name.contains("hair"));
        let mut parts = serde_json::Map::new();
        let mut images = std::collections::BTreeMap::new();
        let count = stack.layers.len() as f64;
        for (index, layer) in stack.layers.iter().enumerate() {
            let [x, y, w, h] = layer.place.map(|v| v as i32);
            let depth = 1.0 - index as f64 / count;
            let info = serde_json::json!({ "xyxy": [x, y, x + w, y + h], "depth_median": depth });
            parts.insert(layer.name.clone(), info);
            images.insert(layer.name.clone(), pil::encode_png(&layer.image).unwrap());
        }
        let size = [stack.world.y as usize, stack.world.x as usize];
        let info = serde_json::json!({ "parts": parts, "frame_size": size });
        SeeThrough {
            export: Export::Optimized {
                info: info.to_string().into_bytes(),
                images,
            },
            drawing: None,
            head: None,
        }
    }

    #[test]
    fn a_mouth_sheet_gives_the_model_visemes() {
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
            ..ExpressionArt::default()
        };
        let model = build_model(&export(), &art).unwrap();
        let expressions = model.extension::<Expressions>().unwrap();
        assert_eq!(expressions.count(Group::Viseme), 21);
        let value = |viseme: &str, param: &str| {
            let param = Target::Param(ParamId::new(param).unwrap());
            let settings = expressions.get(Group::Viseme, viseme).unwrap().settings;
            settings
                .iter()
                .find(|set| set.target == param)
                .unwrap()
                .value
        };
        assert!(value("aa", "mouth_open") > value("pp", "mouth_open"));
        assert!(value("uw", "mouth_funnel") > value("aa", "mouth_funnel"));
        assert!(value("ss", "teeth_upper_height") < value("aa", "teeth_upper_height"));

        let again = build_model(&export(), &art).unwrap();
        assert_eq!(model.to_clm_bytes().unwrap(), again.to_clm_bytes().unwrap());
    }

    #[test]
    fn a_model_without_art_has_no_visemes() {
        let model = build_model(&export(), &ExpressionArt::default()).unwrap();
        assert!(model.extension::<Expressions>().is_err());
    }
}
