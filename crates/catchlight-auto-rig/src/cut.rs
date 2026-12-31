//! The steps that take a [`Rig`] apart, in the order in which
//! [`Character::rig`](crate::Character::rig) takes them. Each finds what it
//! needs in the rig and is taken once at most. To do one in another way, leave
//! it out and do yours in its place, with [`Rig::edit_pieces`] and, for hair,
//! [`Rig::set_strands`].

use crate::Rig;
use crate::rig::body::Lean;
use crate::rig::hair::{Cutting, Hair};
use crate::rig::{
    arm_front, blush as paint, cloth as garments, hair_shadow as shades, lash_paint, lid_paint,
    posture,
};
use crate::step::{LeftOut, Step};

type Cut = fn(&mut Rig);

/// Every step but those that were `left_out`.
pub(crate) fn all(rig: &mut Rig, left_out: LeftOut) {
    let steps: [(Option<Step>, Cut); 8] = [
        (Some(Step::Blush), blush),
        (Some(Step::ShutLash), shut_lash),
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

/// Lays a blush over each cheek of a face that has none on a layer of its own.
/// It is hidden until the `blush` control brings it out.
pub fn blush(rig: &mut Rig) {
    rig.recut(|stack, rig| paint::add(stack, &rig.anchors));
}

/// Paints the lash of each eye once more as it lies when shut, with the colours
/// and the hairs of the open one. It takes over as the lids meet. So does a clean
/// copy of the crease above it, and the lower lid gets an edge for when the eye
/// smiles.
pub fn shut_lash(rig: &mut Rig) {
    rig.recut(|stack, rig| {
        lash_paint::add(stack, &rig.anchors);
        lid_paint::add(stack, &rig.anchors);
    });
}

/// Splits each arm that the body covers in part, so that it can pass in front.
pub fn arms(rig: &mut Rig) {
    rig.arms = rig.recut(|stack, rig| {
        let arms = &rig.body.arms;
        arm_front::split(stack, |side| arms.get(side)?.seam.as_ref())
    });
}

/// Cuts the hair into a part that rests on the skull and
/// [strands](Rig::strands) that swing.
pub fn hair(rig: &mut Rig) {
    let Cutting { strands, touch } = rig.recut(|stack, rig| {
        let hair = Hair::read(stack, &rig.anchors, rig.hair_strands.as_ref());
        hair.cut(stack, &rig.anchors)
    });
    (rig.strands, rig.touch) = (strands, touch);
}

/// Cuts the arms, and what the hands hold, out of a body drawn in one piece.
/// Without a map of its parts it does nothing.
pub fn limbs(rig: &mut Rig) {
    rig.recut(|stack, rig| {
        if let Some(posture) = &rig.posture {
            posture.cut(stack);
        }
    });
}

/// Cuts the cloth that a map marks as loose out of its garment, to swing.
pub fn cloth(rig: &mut Rig) {
    rig.cloth = rig.recut(|stack, rig| {
        let lean = Lean {
            roll: rig.tuning.body_roll_degrees,
            ..Lean::default()
        };
        let moves = |p| rig.on_body(&[p], lean)[0].distance(p);
        let torn = rig.posture.as_ref().map(|_| posture::CAPE_OVER);
        let (maps, torn) = (&rig.cloth_sway, torn.as_slice());
        garments::cut(stack, maps, torn, &rig.anchors, moves)
    });
}

/// Takes the ring of gloss off the front hair and lays it over the hair, to
/// slide and shine.
pub fn gloss(rig: &mut Rig) {
    if let Some(ring) = rig.ring.take() {
        rig.recut(|stack, rig| ring.lift(stack, &rig.anchors));
    }
}

/// Lays the shade that hair casts over what it falls on, to go with the hair.
pub fn hair_shadow(rig: &mut Rig) {
    let found = std::mem::take(&mut rig.shades);
    rig.recut(|stack, _| shades::lay(stack, found));
}
