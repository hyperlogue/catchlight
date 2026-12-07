use catchlight_core::Model;

use crate::error::Result;
use crate::expressions::{self, ArtRequest, Drawing, enhance, reference};
use crate::grid::Rgb8;
use crate::repair::Options;
use crate::rig::build::{Rig, document};
use crate::rig::fields::ModelTuning;
use crate::rig::fits::{fit_hair, fit_mouth};
use crate::rig::frame::{self, Anchors};
use crate::rig::layers::{Stack, with_chest_shadow_join, with_neck_under_face, with_side_face};
use crate::see_through::SeeThrough;

#[derive(Debug, Clone, Default)]
pub struct ExpressionArt {
    pub mouth_sheet: Option<Vec<u8>>,
    pub closed_eyes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct Character {
    picture: Rgb8,
    stack: Stack,
    anchors: Anchors,
    options: Options,
    tuning: ModelTuning,
}

impl Character {
    pub fn new(source: &SeeThrough, options: Options) -> Result<Self> {
        let mut layers = source.layers()?;
        let picture = reference(&layers);
        crate::repair(&mut layers, options);
        let stack = Stack::from_layers(&layers);
        let anchors = frame::measure(&stack)?;
        Ok(Self {
            picture,
            stack,
            anchors,
            options,
            tuning: ModelTuning::default(),
        })
    }

    /// Per-model motion overrides; the default keeps the legacy build byte-identical.
    #[must_use]
    pub const fn with_tuning(mut self, tuning: ModelTuning) -> Self {
        self.tuning = tuning;
        self
    }

    pub fn request(&self, drawing: Drawing) -> Result<Option<ArtRequest>> {
        expressions::request(drawing, &self.picture, &self.anchors)
    }

    pub fn build(self, art: &ExpressionArt) -> Result<Model> {
        let guides = enhance(
            &self.stack,
            &self.anchors,
            &self.picture,
            art.mouth_sheet.as_deref(),
            art.closed_eyes.as_deref(),
        )?;
        let stack = with_side_face(self.stack);
        let stack = with_neck_under_face(with_chest_shadow_join(stack));
        let rig = Rig::tuned(&stack, Some(&guides), &self.tuning)?;
        let mut model = Model::from_clm_file(&document(&rig)?)?;
        fit_mouth(&mut model, guides.mouth.as_ref().zip(rig.mouth_hole()))?;
        if self.options.tune_hair {
            fit_hair(&mut model)?;
        }
        crate::standard::author(&mut model)?;
        Ok(model)
    }
}

pub fn build_model(source: &SeeThrough, art: &ExpressionArt, options: Options) -> Result<Model> {
    Character::new(source, options)?.build(art)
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
        let model = build_model(&export(), &art, Options::default()).unwrap();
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
        assert!(value("ss", "teeth_upper_raise") < value("aa", "teeth_upper_raise"));

        let again = build_model(&export(), &art, Options::default()).unwrap();
        assert_eq!(model.to_clm_bytes().unwrap(), again.to_clm_bytes().unwrap());
    }

    /// What `catchlight-cli expression list` reports as warnings: the core's
    /// findings about refs the expressions use, then the group's own check.
    fn expression_warnings(model: &Model) -> Vec<String> {
        use catchlight_core::extension::Extension;
        let expressions = model.extension::<Expressions>().unwrap();
        let own = format!("{}/", Expressions::KEY);
        let mut out: Vec<String> = model
            .extension_warnings()
            .into_iter()
            .filter(|w| w.key.as_str() == Expressions::KEY)
            .map(|w| w.warning)
            .filter(|w| !w.code.starts_with(&own))
            .filter(|w| {
                w.subjects.is_empty()
                    || w.subjects
                        .iter()
                        .any(|r| expressions.uses(Group::Expression, r))
            })
            .map(|w| w.message)
            .collect();
        let own_check = expressions.check_group(Group::Expression, model);
        out.extend(own_check.into_iter().map(|w| w.message));
        out
    }

    #[test]
    fn a_build_maps_the_controls_and_sets_the_emotions() {
        use catchlight_extension_expressions::standard_emotions;
        use catchlight_extension_humanoid::Humanoid;
        let art = ExpressionArt {
            mouth_sheet: Some(pil::encode_rgb_png(&atlas()).unwrap()),
            ..ExpressionArt::default()
        };
        let model = build_model(&export(), &art, Options::default()).unwrap();
        let humanoid = model.extension::<Humanoid>().unwrap();
        let mut mapped: Vec<&str> = Vec::new();
        for (control, mapping) in humanoid.mappings() {
            assert_eq!(mapping.param.as_str(), control, "{control}");
            mapped.push(control);
        }
        mapped.sort_unstable();
        // The fixture has no brows, legs or closed-eye art, so their controls
        // stay unmapped.
        let wanted = [
            "blush",
            "body_move_x",
            "body_move_y",
            "body_pitch",
            "body_roll",
            "body_yaw",
            "cheek_left_raise",
            "cheek_right_raise",
            "eye_left_gaze_x",
            "eye_left_gaze_y",
            "eye_left_open",
            "eye_right_gaze_x",
            "eye_right_gaze_y",
            "eye_right_open",
            "head_pitch",
            "head_roll",
            "head_yaw",
            "lip_lower_drop",
            "mouth_funnel",
            "mouth_open",
            "mouth_press",
            "mouth_smile",
            "mouth_width",
            "teeth_upper_raise",
            "tongue_out",
        ];
        assert_eq!(mapped, wanted);
        let expressions = model.extension::<Expressions>().unwrap();
        let names: Vec<String> = expressions.all(Group::Expression).map(|e| e.name).collect();
        assert_eq!(names, ["happy", "angry", "sad", "relaxed", "surprised"]);
        for emotion in standard_emotions() {
            let got = expressions.get(Group::Expression, &emotion.name).unwrap();
            let wanted: Vec<_> = emotion
                .settings
                .into_iter()
                .filter(|s| matches!(&s.target, Target::Control(c) if mapped.contains(&c.as_str())))
                .collect();
            assert_eq!(got.settings, wanted, "{}", emotion.name);
        }
        assert_eq!(expression_warnings(&model), Vec::<String>::new());
        assert_eq!(expressions.count(Group::Viseme), 21);
    }

    #[test]
    fn a_model_without_art_has_no_visemes() {
        let model = build_model(&export(), &ExpressionArt::default(), Options::default()).unwrap();
        let expressions = model.extension::<Expressions>().unwrap();
        assert_eq!(expressions.count(Group::Viseme), 0);
        let names: Vec<String> = expressions.all(Group::Expression).map(|e| e.name).collect();
        // Without a mouth rig or brows, angry and surprised set nothing.
        assert_eq!(names, ["happy", "sad", "relaxed"]);
    }
}
