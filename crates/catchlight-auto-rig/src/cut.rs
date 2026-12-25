//! The steps that take a [`Rig`] apart, in the order in which
//! [`Character::rig`](crate::Character::rig) takes them. Each finds what it
//! needs in the rig and is taken once at most. To do one in another way, leave
//! it out and do yours in its place.

use crate::Rig;
use crate::rig::body::{Lean, Role};
use crate::rig::hair::{Cutting, Hair};
use crate::rig::{arm_front, cloth as garments, hair_shadow as shades, posture};
use crate::step::{LeftOut, Step};

type Cut = fn(&mut Rig);

/// Every step but those that were `left_out`.
pub(crate) fn all(rig: &mut Rig, left_out: LeftOut) {
    let steps: [(Option<Step>, Cut); 6] = [
        (Some(Step::ArmOrder), arms),
        (Some(Step::HairStrands), hair),
        (None, limbs),
        (Some(Step::Cloth), cloth),
        (Some(Step::HairGloss), gloss),
        (Some(Step::HairShadow), hair_shadow),
    ];
    for (step, cut) in steps {
        if step.is_none_or(|step| !left_out.has(step)) {
            cut(rig);
        }
    }
}

/// Splits each arm that the body covers in part, so that it can pass in front.
pub fn arms(rig: &mut Rig) {
    let body = &rig.body;
    let seam = |side: &str| body.arms.get(side)?.seam.as_ref();
    rig.arms = arm_front::split(&mut rig.stack, seam);
}

/// Cuts the hair into a part that rests on the skull and
/// [strands](Rig::strands) that swing.
pub fn hair(rig: &mut Rig) {
    let hair = Hair::read(&rig.stack, &rig.anchors, rig.hair_strands.as_ref());
    let Cutting { strands, touch } = hair.cut(&mut rig.stack, &rig.anchors);
    (rig.strands, rig.touch) = (strands, touch);
}

/// Cuts the arms, and what the hands hold, out of a body drawn in one piece.
/// Without a map of its parts it does nothing.
pub fn limbs(rig: &mut Rig) {
    if let Some(posture) = &rig.posture {
        posture.cut(&mut rig.stack);
    }
}

/// Cuts the cloth that a map marks as loose out of its garment, to swing.
pub fn cloth(rig: &mut Rig) {
    let body = &rig.body;
    let lean = Lean {
        roll: rig.tuning.body_roll_degrees,
        ..Lean::default()
    };
    let moves = |p| body.posed(&[p], lean, Role::Torso)[0].distance(p);
    let torn = rig.posture.as_ref().map(|_| posture::CAPE_OVER);
    let (maps, torn) = (&rig.cloth_sway, torn.as_slice());
    rig.cloth = garments::cut(&mut rig.stack, maps, torn, &rig.anchors, moves);
}

/// Takes the ring of gloss off the front hair and lays it over the hair, to
/// slide and shine.
pub fn gloss(rig: &mut Rig) {
    if let Some(ring) = rig.ring.take() {
        ring.lift(&mut rig.stack, &rig.anchors);
    }
}

/// Lays the shade that hair casts over what it falls on, to go with the hair.
pub fn hair_shadow(rig: &mut Rig) {
    shades::lay(&mut rig.stack, std::mem::take(&mut rig.shades));
}
