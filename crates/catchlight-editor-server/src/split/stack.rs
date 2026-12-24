//! Convert splitter artwork once at the editor boundary.
use std::fs;
use std::path::Path;

use catchlight_auto_rig::grid::Rgb8;
use catchlight_auto_rig::images;
use catchlight_auto_rig::{
    Character, Clothing, Options, Result, RigError, Stack, Step, with_clothing,
};
use serde_json::json;

use super::{SeeThrough, attachments, garments};

/// The attachments a folder's files make, by the index of the name each
/// takes: when the top of the folder holds `layers.json`, a layer folder,
/// that manifest as `layers` and every file beside it as `texture:<file>`;
/// else a See-through export's, as [`attachments`] names them.
pub fn folder_attachments(names: &[String]) -> Result<Vec<(String, usize)>> {
    let names: Vec<String> = names.iter().map(|name| name.replace('\\', "/")).collect();
    let split = |name: &str| -> (String, String) {
        match name.rsplit_once('/') {
            Some((folder, file)) => (folder.to_owned(), file.to_owned()),
            None => (String::new(), name.to_owned()),
        }
    };
    let files: Vec<(String, String)> = names.iter().map(|name| split(name)).collect();
    let depth = |folder: &str| folder.split('/').filter(|part| !part.is_empty()).count();
    let top = files.iter().map(|(folder, _)| depth(folder)).min();
    let Some(manifest) = (0..files.len())
        .find(|&index| files[index].1 == "layers.json" && Some(depth(&files[index].0)) == top)
    else {
        return attachments(&names);
    };
    let export = files.iter().any(|(_, file)| {
        let file = file.to_lowercase();
        file == "info.json" || (file.ends_with(".psd") && !file.ends_with("_depth.psd"))
    });
    if export {
        return Err(RigError::Source(
            "expected a layer folder with layers.json or a See-through export, not both".into(),
        ));
    }
    let folder = &files[manifest].0;
    let beside = files
        .iter()
        .enumerate()
        .filter(|&(index, (at, _))| at == folder && index != manifest)
        .map(|(index, (_, file))| (format!("texture:{file}"), index));
    Ok(std::iter::once(("layers".to_owned(), manifest))
        .chain(beside)
        .collect())
}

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

/// `character`, without the shade of its hair where `options` turn that off.
pub fn shaded(character: Character, options: Options) -> Character {
    if options.hair_shadow {
        character
    } else {
        character.without(Step::HairShadow)
    }
}

impl SeeThrough {
    fn prepared(&self, options: Options) -> Result<(Stack, Rgb8, Clothing)> {
        let mut layers = self.layers()?;
        let picture = layers.drawing();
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
        let character = Character::from_stack(stack, picture)?.with_clothing(clothing);
        Ok(shaded(character, options))
    }

    pub fn write_stack(&self, dir: &Path) -> Result<()> {
        let (stack, picture, clothing) = self.prepared(Options::default())?;
        fs::create_dir_all(dir)?;
        fs::write(dir.join("drawing.png"), images::encode_rgb_png(&picture)?)?;
        let mut layers = Vec::new();
        for (i, layer) in stack.layers.into_iter().enumerate() {
            let file = format!("{i:02}.png");
            fs::write(dir.join(&file), images::encode_png(&layer.image)?)?;
            let mut entry = json!({"name":layer.name,"tag":layer.tag,"file":file,"place":layer.place,
              "opacity":layer.opacity,"blend":layer.blend,"masks":layer.masks});
            if let Some((original, cleaned)) = clothing.get(&layer.name)
                && cleaned == &layer.image
                && original.alpha() == layer.image.alpha()
            {
                let original_file = format!("{i:02}-drawn.png");
                fs::write(dir.join(&original_file), images::encode_png(original)?)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn named(names: &[&str]) -> Result<Vec<(String, String)>> {
        let names: Vec<String> = names.iter().map(|&name| name.to_owned()).collect();
        Ok(folder_attachments(&names)?
            .into_iter()
            .map(|(attachment, index)| (attachment, names[index].clone()))
            .collect())
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|&(a, b)| (a.to_owned(), b.to_owned()))
            .collect()
    }

    #[test]
    fn a_layer_folder_takes_its_manifest_and_every_file_beside_it() {
        assert_eq!(
            named(&[
                "lan/00.png",
                "lan/drawing.png",
                "lan/layers.json",
                "lan/old/layers.json",
                "lan/old/00.png",
            ])
            .unwrap(),
            pairs(&[
                ("layers", "lan/layers.json"),
                ("texture:00.png", "lan/00.png"),
                ("texture:drawing.png", "lan/drawing.png"),
            ])
        );
        assert_eq!(
            named(&["girl/optimized/info.json", "girl/optimized/face.png"]).unwrap(),
            pairs(&[
                ("info", "girl/optimized/info.json"),
                ("texture:face", "girl/optimized/face.png"),
            ]),
            "a See-through export is sorted as before"
        );
        assert!(named(&["lan/layers.json", "lan/optimized/info.json"]).is_err());
        assert!(named(&["lan/layers.json", "lan/girl.psd"]).is_err());
    }
}
