use super::expr::{self, Curve, Hole};
use super::expression_guides::{MouthGuide, MouthName};
use super::frame::Anchors;
use super::layers::Stack;
use super::{expression_art, mouth_art};
use crate::error::Result;

pub fn draw(
    stack: &Stack,
    anchors: &Anchors,
    guide: Option<&MouthGuide>,
) -> Result<(Stack, Option<Hole>)> {
    let open = guide.map(|guide| &guide[MouthName::Open]);
    let (drawn, mut outline) = mouth_art::prepare(stack, anchors, open)?;
    let (Some(guide), Some(hole), Some(bounds)) = (guide, &mut outline, &anchors.mouth) else {
        return Ok((drawn, outline));
    };
    hole.seam_curve = Some(Curve::new(&guide[MouthName::Closed].upper));
    let (lips, cavity) = (stack.get("mouth"), stack.get("mouth-cavity"));
    let open = expr::mouth_hole(lips, cavity, &anchors.roll, bounds).is_some();
    let drawn = expression_art::mouth(drawn, &anchors.roll, hole, guide, lips.filter(|_| !open))?;
    Ok((drawn, outline))
}
