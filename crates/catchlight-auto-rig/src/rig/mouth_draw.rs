use super::expr::{self, Curve, Hole};
use super::expression_art::{self, RestLip};
use super::expression_guides::{ClosedFrom, MouthGuide, MouthName};
use super::frame::Anchors;
use super::layers::Stack;
use super::mouth_art;
use crate::error::Result;
use crate::pictures::OwnLine;

/// The stack with a mouth that opens, and the hole that it opens to. `share` tells how
/// far its closed lips go from the drawn ones to a picture of their own.
pub fn draw(
    stack: &Stack,
    anchors: &Anchors,
    guide: Option<&MouthGuide>,
    share: f64,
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
    let half_line = 0.5 * guide.art.line_width / guide.art.reference_width * hole.span();
    let ink = own.as_ref().map(|line| line.below);
    hole.seam_ink = Some(ink.unwrap_or([half_line; 33]));
    let drawn_line = || Curve::new(&guide[MouthName::Closed].upper);
    // Without a picture of a closed mouth, the drawing's is that even where it is open.
    let from = guide.art.closed_from;
    let rest = lips.filter(|_| closed.is_some() || from == ClosedFrom::Drawing);
    let rest = rest.map(|layer| RestLip {
        layer,
        lined: own.is_some(),
    });
    hole.seam_curve = Some(own.map_or_else(drawn_line, |line| line.curve));
    let share = if from == ClosedFrom::Picture {
        share
    } else {
        0.0
    };
    let mut drawn = expression_art::mouth(drawn, roll, hole, guide, rest, share)?;
    if guide.art.lip.is_some() {
        hole.lip_gain = expression_art::condense_lip(&mut drawn);
    }
    Ok((drawn, outline))
}
