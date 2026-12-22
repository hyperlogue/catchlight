use super::expr::{self, Curve, Hole};
use super::expression_guides::{MouthGuide, MouthName};
use super::frame::Anchors;
use super::layers::Stack;
use super::{expression_art, mouth_art};
use crate::error::Result;
use crate::pictures::OwnLine;

pub fn draw(
    stack: &Stack,
    anchors: &Anchors,
    guide: Option<&MouthGuide>,
) -> Result<(Stack, Option<Hole>)> {
    let Some((guide, bounds)) = guide.zip(anchors.mouth.as_ref()) else {
        return mouth_art::prepare(stack, anchors, None, None);
    };
    let roll = &anchors.roll;
    let (lips, cavity) = (stack.get("mouth"), stack.get("mouth-cavity"));
    let closed = lips.filter(|_| expr::mouth_hole(lips, cavity, roll, bounds).is_none());
    let own = closed.and_then(|lip| OwnLine::measure(lip, roll));
    let open = Some(&guide[MouthName::Open]);
    let ends = own.as_ref().map(|line| line.ends);
    let (drawn, mut outline) = mouth_art::prepare(stack, anchors, open, ends)?;
    let Some(hole) = &mut outline else {
        return Ok((drawn, outline));
    };
    hole.seam_ink = own.as_ref().map(|line| line.below);
    let drawn_line = || Curve::new(&guide[MouthName::Closed].upper);
    hole.seam_curve = Some(own.map_or_else(drawn_line, |line| line.curve));
    let drawn = expression_art::mouth(drawn, roll, hole, guide, closed)?;
    Ok((drawn, outline))
}
