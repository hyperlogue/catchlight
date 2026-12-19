//! What an author should know about a rig the auto-rig built, said in the
//! rig's reply.

use catchlight_core::{Model, ModelNodeKind, NodeId};

use crate::rig::arm_front;
use crate::rig::frame::SIDES;
use crate::rig::limbs;

/// One line for each thing about `model` an author would otherwise find
/// only by rendering it.
#[must_use]
pub fn notes(model: &Model) -> Vec<String> {
    let is_part = |id: &str| {
        NodeId::new(id).is_ok_and(|id| {
            model
                .node(&id)
                .is_some_and(|node| matches!(node.kind, ModelNodeKind::Part(_)))
        })
    };
    let mut out = Vec::new();
    let split: Vec<String> = limbs::arm_pieces()
        .map(|(_, piece)| piece)
        .filter(|piece| arm_front::copies(piece).iter().all(|copy| is_part(copy)))
        .collect();
    if let Some(piece) = split.first() {
        let [front, reach] = arm_front::copies(piece);
        out.push(format!(
            "Where the body covers an arm, each arm piece is drawn three times: \
             `{piece}` behind the body, `{front}` in front of it, which shows at \
             rest, and `{reach}`, which fades in as the arm reaches in; \
             `preview --keep {front}` shows one alone."
        ));
    }
    for side in SIDES {
        let whole = |name: &str| is_part(&format!("{name}-{side}"));
        if whole("hand") && !whole("forearm") && !whole("upper-arm") {
            let word = if side == "l" { "left" } else { "right" };
            out.push(format!(
                "Of the {word} arm only `hand-{side}` is a piece of its own, so only \
                 `wrist_{word}_bend` moves it and the rest is painted into the body; give \
                 `upper-arm-{side}`, `forearm-{side}` and `hand-{side}` layers to make the \
                 shoulder and elbow move."
            ));
        }
    }
    out
}
