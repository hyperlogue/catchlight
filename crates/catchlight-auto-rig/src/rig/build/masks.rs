//! What clips each part.

use std::collections::BTreeMap;

use catchlight_core::MaskMode;

use crate::clm::NodeKind;
use crate::error::{Result, RigError};
use crate::rig::frame::SIDES;
use crate::rig::layers::{FACE_OUT, FEATURES, Stack};
use crate::rig::tree::Model;

pub(super) fn masks(model: &mut Model, stack: &Stack) -> Result<()> {
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    let names: Vec<String> = model.nodes.iter().map(|node| node.name.clone()).collect();
    for (i, name) in names.iter().enumerate() {
        if matches!(model.nodes[i].kind, NodeKind::Part(_)) {
            index.insert(name, i);
        }
    }
    for layer in &stack.layers {
        let mut sources: Vec<&str> = layer.masks.iter().map(String::as_str).collect();
        if sources.is_empty()
            && let Some((kind, side)) = layer.tag.rsplit_once('-')
            && matches!(kind, "irides" | "eye-gloss")
            && SIDES.contains(&side)
        {
            let opening = ["eye-aperture", "eyewhite"]
                .iter()
                .find_map(|kind| stack.get(&format!("{kind}-{side}")));
            sources.extend(opening.map(|opening| &*opening.name));
        }
        let mut found = Vec::with_capacity(sources.len() + 1);
        for source in sources {
            match index.get(source) {
                Some(&i) if source != layer.name => found.push((i, MaskMode::Mask)),
                _ => {
                    let name = &layer.name;
                    let message = format!("invalid mask source for {name}: {source}");
                    return Err(RigError::Rig(message));
                }
            }
        }
        // The painted face itself occludes an ear stacked behind it. A
        // second, hard stencil there cuts a staircase across the soft joint.
        if matches!(layer.tag.as_str(), "ears-l" | "ears-r")
            && stack.get("face").is_some_and(|face| layer.rank > face.rank)
            && found.is_empty()
            && let Some(&outside) = index.get(FACE_OUT)
        {
            found.push((outside, MaskMode::Mask));
        }
        if let Some(&outside) = index.get(FACE_OUT)
            && FEATURES
                .iter()
                .any(|feature| layer.tag.starts_with(feature))
            && layer.opacity > 0.0
        {
            found.push((outside, MaskMode::DodgeMask));
        }
        let node = index.get(&*layer.name).map(|&i| &mut model.nodes[i].kind);
        let Some(NodeKind::Part(part)) = node else {
            let message = format!("{} has no place in the rig", layer.name);
            return Err(RigError::Rig(message));
        };
        part.masks = found;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::build::nodes;
    use crate::rig::build::tests::{character, solid};
    use crate::rig::frame::{measure, tests::portrait};
    use crate::rig::parts::painted_grid;
    use crate::rig::side_face::with_side_face;
    use crate::rig::tree::{Group, Part, flatten};

    #[test]
    fn the_face_clips_the_eye_and_the_ear_in_front_on_opposite_sides() {
        let mut layers = character().layers;
        layers.insert(0, solid("ears-r", [94.0, 90.0, 10.0, 20.0]));
        let stack = Stack::new(portrait().world, layers);
        let drawn = measure(&stack).unwrap();
        let stack = with_side_face(stack, &drawn, true);
        let parts = stack
            .layers
            .iter()
            .map(|layer| Part::new(layer, painted_grid(layer, 48)));
        let body = Group::new("Body", [], (1, 1), nodes(parts.collect()));
        let mut model = flatten(&body, &stack).unwrap();
        masks(&mut model, &stack).unwrap();
        for (name, expected) in [
            ("ears-r", None),
            ("ears-l", Some(MaskMode::Mask)),
            ("eyewhite-r", Some(MaskMode::DodgeMask)),
            ("irides-l", Some(MaskMode::DodgeMask)),
            ("eyelash-r", Some(MaskMode::DodgeMask)),
        ] {
            let node = model.nodes.iter().find(|n| n.name == name).unwrap();
            let NodeKind::Part(part) = &node.kind else {
                panic!()
            };
            assert_eq!(
                part.masks
                    .iter()
                    .find_map(|&(i, mode)| (model.nodes[i].name == FACE_OUT).then_some(mode)),
                expected,
                "{name}",
            );
        }
    }

    #[test]
    fn a_mask_must_name_another_layer_in_the_model() {
        for (source, fine) in [("face", true), ("missing", false), ("nose", false)] {
            let mut stack = portrait();
            let nose = stack.position("nose").unwrap();
            stack.layers[nose].masks = vec![source.to_owned()];
            let parts = stack
                .layers
                .iter()
                .map(|layer| Part::new(layer, painted_grid(layer, 48)));
            let body = Group::new("Body", [], (1, 1), nodes(parts.collect()));
            let mut model = flatten(&body, &stack).unwrap();
            assert_eq!(masks(&mut model, &stack).is_ok(), fine, "{source}");
        }
    }
}
