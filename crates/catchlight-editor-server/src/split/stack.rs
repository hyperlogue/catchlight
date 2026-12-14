//! Convert splitter artwork once at the editor boundary.
use std::fs;
use std::path::Path;

use catchlight_auto_rig::grid::Rgb8;
use catchlight_auto_rig::ops::pil;
use catchlight_auto_rig::rig::layers::Stack;
use catchlight_auto_rig::{Character, Clothing, Options, Result, expressions, with_clothing};
use serde_json::json;

use super::{SeeThrough, garments};

fn piece(name: &str) -> &str {
    match name {
        "topwear" => "torso",
        "bottomwear" => "pelvis",
        "handwear-l" => "hand-l",
        "handwear-r" => "hand-r",
        "trouser-l" | "legwear-l" => "thigh-l",
        "trouser-r" | "legwear-r" => "thigh-r",
        "footwear-l" => "foot-l",
        "footwear-r" => "foot-r",
        "legwear" => "skirt",
        "footwear" => "shoes",
        "handwear" => "gloves",
        _ => name,
    }
}

impl SeeThrough {
    fn prepared(&self, options: Options) -> Result<(Stack, Rgb8, Clothing)> {
        let mut layers = self.layers()?;
        let picture = expressions::reference(&layers);
        let clothing = with_clothing(&mut layers, options)
            .into_iter()
            .map(|(name, pair)| (piece(&name).to_owned(), pair))
            .collect();
        let mut stack = garments::separate(&Stack::from_layers(&layers));
        for layer in &mut stack.layers {
            layer.name = piece(&layer.name).to_owned();
            for mask in &mut layer.masks {
                *mask = piece(mask).to_owned();
            }
        }
        Ok((stack, picture, clothing))
    }

    pub(crate) fn character(&self, options: Options) -> Result<Character> {
        let (stack, picture, clothing) = self.prepared(options)?;
        Ok(Character::from_stack(stack, picture, options.tune_hair)?.with_clothing(clothing))
    }

    pub fn write_stack(&self, dir: &Path) -> Result<()> {
        let (stack, picture, clothing) = self.prepared(Options::default())?;
        fs::create_dir_all(dir)?;
        fs::write(dir.join("drawing.png"), pil::encode_rgb_png(&picture)?)?;
        let mut layers = Vec::new();
        for (i, layer) in stack.layers.into_iter().enumerate() {
            let file = format!("{i:02}.png");
            fs::write(dir.join(&file), pil::encode_png(&layer.image)?)?;
            let mut entry = json!({"name":layer.name,"tag":layer.tag,"file":file,"place":layer.place,
              "opacity":layer.opacity,"blend":layer.blend,"masks":layer.masks});
            if let Some((original, cleaned)) = clothing.get(&layer.name)
                && cleaned == &layer.image
                && original.alpha() == layer.image.alpha()
            {
                let original_file = format!("{i:02}-drawn.png");
                fs::write(dir.join(&original_file), pil::encode_png(original)?)?;
                entry["drawn"] = json!(original_file);
            }
            layers.push(entry);
        }
        let manifest =
            json!({"drawing":"drawing.png","world":[picture.w(),picture.h()],"layers":layers});
        fs::write(
            dir.join("layers.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        Ok(())
    }
}
