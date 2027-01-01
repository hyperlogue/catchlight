//! The skin of the face and what lies on it, the ears, and the shadow of the
//! jaw.

use glam::{DVec2, dvec2};

use super::eyes::cheek_raise;
use super::turn::{PITCH_KEYS, yaw_keys};
use super::{Builder, ENDS, HEAD_PITCH, HEAD_YAW, Rig, UNIT, nodes};
use crate::error::Result;
use crate::ops::math::{linspace, smoothstep};
use crate::rig::expr::mouth_expression_strength;
use crate::rig::jaw_shadow::{self, light};
use crate::rig::layers::{
    FACE_COVER, FACE_LINE, FACE_OUT, HAIR_TIPS, HEADBACK, Layer, REST_BLUSH, Rect, rest_blush,
};
use crate::rig::mouth;
use crate::rig::mouth_art::is_mouth;
use crate::rig::parts::{Detail, PartMesh, lattice};
use crate::rig::skull::On;
use crate::rig::tree::{Axis, Deform, Fade, Group, Node, Param, Part};

const FACE_BLUSH: Param = Param::new("blush", 0.0, 1.0, REST_BLUSH);
const JAW_DROP: f64 = 0.15;
pub(super) const FACE_TAGS: [&str; 3] = ["face", "face-shadow", "head"];
const FEATURE_TAGS: [&str; 8] = [
    "irides", "eye-", "eyewhite", "eyelash", "eyelid", "eyebrow", "mouth", "nose",
];

/// How the line along a cheek leaves as the side of the head behind it comes
/// into view, where only the outer stroke on the skull should show. The
/// handoff lies close to the front, before the two strokes are far enough
/// apart to read as parallel lines. On a head drawn past the front it lies
/// close to the drawing.
fn cheek_fade(rig: &Rig, right: bool) -> Fade<'_> {
    const HANDOFF: f64 = 3.0;
    let side = if right { 1.0 } else { -1.0 };
    let shown = move |yaw: f64| side * rig.look(&[yaw, 0.0]).yaw.to_degrees();
    let from = shown(0.0).max(0.0);
    let handoff = [from, from + HANDOFF].map(|degrees| rig.slider(side * degrees.to_radians()));
    let axis = yaw_keys(&[HEAD_YAW.min, HEAD_YAW.max], handoff);
    Fade::new([axis], move |v| {
        1.0 - ((shown(v[0]) - from) / HANDOFF).clamp(0.0, 1.0)
    })
}

fn blush_fade<'a>(layer: &Layer) -> Fade<'a> {
    let rest = REST_BLUSH;
    let at_rest = rest_blush(&layer.tag, &layer.image);
    let through_rest = [Axis::new(&FACE_BLUSH, [0.0, rest, 1.0])];
    if at_rest == 0.0 {
        Fade::new(through_rest, move |v| {
            ((v[0] - rest) / (1.0 - rest)).max(0.0)
        })
    } else if at_rest == rest {
        Fade::new([Axis::new(&FACE_BLUSH, UNIT)], |v| v[0])
    } else {
        Fade::new(through_rest, move |v| (v[0] / rest).min(1.0))
    }
}

impl Rig {
    fn jaw_drop(&self, p: DVec2, distance: f64) -> f64 {
        let a = &self.anchors;
        let down = smoothstep((p.y - a.mouth_y) / (a.chin_y - a.mouth_y).max(1e-6));
        distance * down * (-((p.x - a.cx) / (0.9 * a.rx)).powi(2)).exp()
    }

    fn cheek_lift(&self, p: DVec2, sign: f64) -> DVec2 {
        let a = &self.anchors;
        let cheek = dvec2(a.cx + sign * 0.6 * a.rx, a.mouth_y - 0.1 * a.rx);
        let d = (p - cheek) / (0.4 * a.rx);
        (-d.length_squared()).exp() * dvec2(sign * 0.015 * a.rx, -0.025 * a.rx)
    }
}

impl<'a> Builder<'a> {
    fn mouth(&mut self) -> Option<Group<'a>> {
        let bounds = self.a.mouth?;
        let members = self.take_where(Detail::Feature, is_mouth);
        let children = match &self.rig.mouth {
            Some(mouth) => mouth.rig(members, self.a.chin_y),
            None => nodes(members),
        };
        let turned =
            self.turned(move |rig, look| rig.skull.turned_flat(&bounds, look, On::Feature));
        // Below the chin the head's grids follow the hair that hangs there, and a
        // wide open mouth reaches as far.
        Some(Group {
            guide_rows: vec![self.a.chin_y],
            ..Group::new("Mouth", [turned], (1, 1), children)
        })
    }

    pub(super) fn features(&mut self, skin: &mut [Node<'a>]) -> Result<Vec<Group<'a>>> {
        let mut out = Vec::new();
        for side in ["r", "l"] {
            out.extend(self.eye(side, skin)?);
        }
        for side in ["r", "l"] {
            out.extend(self.brow(side));
        }
        out.extend(self.mouth());
        if self.a.nose.is_some() {
            let nose = self.take(Detail::Skin, &["nose"]);
            out.push(self.nose(nose));
        }
        let glasses = nodes(self.take(Detail::Feature, &["eyewear"]));
        if !glasses.is_empty() {
            out.push(self.feature_group(On::Glasses, "Eyewear", (6, 3), glasses));
        }
        let faint = self.take_where(Detail::Feature, |layer| {
            FEATURE_TAGS.iter().any(|tag| layer.tag.starts_with(tag))
        });
        for part in faint {
            let on = match &*part.layer.tag {
                tag if tag.starts_with("eyebrow") => On::Brow,
                "nose" => On::Nose,
                _ => On::Feature,
            };
            let name = format!("Faint {}", part.layer.name);
            out.push(self.feature_group(on, name, (3, 3), vec![part.into()]));
        }
        Ok(out)
    }

    /// `nose` on a grid with a row at the ends of each piece of its paint.
    fn nose(&self, nose: Vec<Part<'a>>) -> Group<'a> {
        let (rig, roll) = (self.rig, self.a.roll);
        let turned = self.turned(move |rig, look| move |p| rig.skull.nose(p, look));
        let bounds = Rect::union_all(nose.iter().map(|part| Some(part.bounds(&roll))));
        let Some(bounds) = bounds else {
            return Group::new("Nose", [turned], (3, 4), nodes(nose));
        };
        let far = bounds.pad(0.02, 0.02);
        let mut rows = [linspace(far.y0, far.y1, 9), rig.skull.nose_rows()].concat();
        rows.retain(|y| (far.y0..=far.y1).contains(y));
        rows.sort_by(f64::total_cmp);
        rows.dedup_by(|a, b| (*a - *b).abs() < 1e-3 * far.h());
        let across = linspace(far.x0, far.x1, 5);
        let place = |&y: &f64| across.iter().map(move |&x| roll.to_canvas(dvec2(x, y)));
        let verts: Vec<_> = rows.iter().flat_map(place).collect();
        let columns = across.len();
        let cells = (1..rows.len()).flat_map(|row| (1..columns).map(move |x| row * columns + x));
        let tris = cells.flat_map(|at| {
            let [a, b, c] = [at - columns - 1, at - columns, at - 1];
            [[a, b, at], [a, at, c]]
        });
        Group {
            mesh: Some((verts, tris.collect())),
            ..Group::new("Nose", [turned], Group::TRIANGLE, nodes(nose))
        }
    }

    pub(super) fn ears(&mut self) -> Vec<Group<'a>> {
        let mut out = Vec::new();
        for (side, ear) in &self.a.ears {
            let members = self.take_side(Detail::Skin, &["ears", "earwear"], side);
            let name = format!("Ear {}", side.to_uppercase());
            let turned = self.turned(move |rig, look| rig.skull.ear(ear, look));
            out.push(Group::new(name, [turned], Group::TRIANGLE, nodes(members)));
        }
        out
    }

    pub(super) fn jaw_shadow(&mut self) -> Option<Group<'a>> {
        let layer = self.stack.get("face-shadow")?;
        if !layer.masks.iter().any(|name| name == "neck") || self.stack.get("neck").is_none() {
            return None;
        }
        let rig = self.rig;
        let light_at = move |look| light(rig.nodded(look));
        let opening = rig.mouth.as_ref().map(|mouth| {
            let (jaw, roll) = (rig.skull.jaw_over(), self.a.roll);
            let distance = JAW_DROP * mouth.hole.height();
            Deform::each([Axis::new(&mouth::OPEN, UNIT)], move |p, v| {
                let drop = v[0] * rig.jaw_drop(roll.to_aligned(jaw(p)), distance);
                roll.to_canvas(roll.to_aligned(p) + dvec2(0.0, drop))
            })
        });
        let moved = self.turned(move |rig, look| rig.skull.cast(look, light_at(look).length));
        // In a straight neck column the projection is affine in height.
        // Keep enough columns to carry the tip of a sharply inked jaw.
        let [x, y, w, h] = layer.place;
        let (verts, uvs, tris) = lattice(&Rect::new(x, y, x + w, y + h), 40, 6, &[]);
        self.claimed.insert(&layer.name);
        let mesh = PartMesh { verts, uvs, tris };
        // The first half of a nod down brings the copy over the chest in.
        let fade = |leaves: bool, enters: bool| {
            Fade::new([Axis::new(&HEAD_PITCH, PITCH_KEYS)], move |v| {
                let down = (-v[0] / PITCH_KEYS[3]).clamp(0.0, 1.0);
                let shown = match (leaves, enters) {
                    (true, _) => 1.0 - down,
                    (_, true) => down,
                    _ => 1.0,
                };
                shown * light_at(rig.look(&[0.0, v[0]])).opacity
            })
        };
        let chest = self.stack.get(jaw_shadow::CHEST).map(|copy| {
            self.claimed.insert(&copy.name);
            let mut part = Part::new(copy, mesh.clone());
            part.deforms.extend(opening.clone());
            part.fades.push(fade(false, true));
            part
        });
        let mut part = Part::new(layer, mesh);
        part.deforms.extend(opening);
        let yields = chest
            .as_ref()
            .is_some_and(|chest| chest.layer.masks.iter().any(|mask| mask == "neck"));
        part.fades.push(fade(yields, false));
        Some(Group::new(
            "Jaw Shadow",
            [moved],
            (40, 6),
            nodes(std::iter::once(part).chain(chest).collect()),
        ))
    }

    pub(super) fn face(&mut self) -> Group<'a> {
        let blushes = ["blush-l", "blush-r", "blush-deep-l", "blush-deep-r"];
        let mut blush = self.take(Detail::Skin, &blushes);
        for part in &mut blush {
            part.fades.push(blush_fade(part.layer));
        }
        let mut lines = self.take_where(Detail::Skin, |layer| layer.tag.starts_with(FACE_LINE));
        for part in &mut lines {
            if part.layer.tag.contains(FACE_COVER) {
                let right = part.layer.tag.ends_with('r');
                part.fades.push(cheek_fade(self.rig, right));
            }
        }
        let mut members = self.take(Detail::Skin, &FACE_TAGS);
        members.append(&mut lines);
        members.append(&mut blush);
        members.extend(self.take(Detail::Skin, &[FACE_OUT]));
        let rig = self.rig;
        for mut tips in self.take(Detail::Skin, &[HAIR_TIPS]) {
            tips.fades.push(Fade::new([rig.yaw_axis()], move |v| {
                1.0 - rig.skull.evened(rig.look(&[v[0], 0.0]).yaw)
            }));
            members.push(tips);
        }
        let carried = self.on_skin();
        for part in &mut members {
            part.deforms.extend(carried.iter().cloned());
        }
        self.skin_group(On::Skin, "Face", members)
    }

    fn on_skin(&self) -> Vec<Deform<'a>> {
        let rig = self.rig;
        let mut out = Vec::new();
        if let Some(mouth) = &rig.mouth {
            let drop = JAW_DROP * mouth.hole.height();
            out.push(self.aligned([Axis::new(&mouth::OPEN, UNIT)], move |p, v| {
                dvec2(p.x, p.y + v[0] * rig.jaw_drop(p, drop))
            }));
            let axes = [
                Axis::new(&mouth::FORM, ENDS),
                Axis::new(&mouth::OPEN, [0.0, 0.5, 1.0]),
            ];
            out.push(self.aligned(axes, move |p, v| {
                let lift = rig.cheek_lift(p, -1.0) + rig.cheek_lift(p, 1.0);
                p + v[0].max(0.0) * mouth_expression_strength(v[1]) * lift
            }));
        }
        for &side in self.a.eyes.keys() {
            let sign = if side == "l" { 1.0 } else { -1.0 };
            let axis = [Axis::new(&cheek_raise(side), UNIT)];
            out.push(self.aligned(axis, move |p, v| {
                let a = &rig.anchors;
                let own = smoothstep(sign * (p.x - a.cx) / (0.3 * a.rx));
                p + v[0] * own * rig.cheek_lift(p, sign)
            }));
            out.extend(self.cheek_pulled(side));
        }
        out
    }

    pub(super) fn headback(&mut self) -> Option<Group<'a>> {
        let part = self.part(self.stack.get(HEADBACK)?, Detail::Skin);
        Some(self.skin_group(On::HeadSide, "Head Side", vec![part]))
    }
}

#[cfg(test)]
mod tests {

    use catchlight_core::{Model as Loaded, NodeId, ParamId, Puppet};

    use super::*;
    use crate::rig::build::document;
    use crate::rig::build::tests::{Posed, character, solid};
    use crate::rig::build::{Given, Tuning};
    use crate::rig::expression_guides::ExpressionGuides;
    use crate::rig::frame::measure;
    use crate::rig::frame::tests::portrait;
    use crate::rig::layers::Stack;
    use crate::rig::material::bind;

    /// The rig of `stack` as if its head were drawn turned by `yaw` degrees.
    fn turned(stack: &Stack, yaw: f64) -> Rig {
        let mut anchors = measure(stack).unwrap();
        anchors.facing = yaw.to_radians();
        Rig::measured(stack, anchors, Tuning::default(), &Given::default()).unwrap()
    }

    fn facing(yaw: f64) -> Rig {
        turned(&character(), yaw)
    }

    #[test]
    fn ends_of_locks_on_a_cheek_drawn_turned_go_as_it_comes_to_the_front() {
        let mut layers = character().layers;
        layers.insert(2, solid(HAIR_TIPS, [106.0, 100.0, 10.0, 20.0]));
        let stack = Stack::new(character().world, layers);
        for yaw in [-20.0, 20.0] {
            let rig = turned(&stack, yaw);
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let mut puppet = Puppet::new(&model);
            let tips = puppet.node_idx(&NodeId::new(HAIR_TIPS).unwrap()).unwrap();
            let mut shown = |degrees: f64| {
                let to = rig.slider(degrees.to_radians()) as f32;
                puppet.set_param_value(&ParamId::new("head_yaw").unwrap(), to);
                puppet.tick(&model, 1.0 / 60.0);
                puppet.opacity(tips).unwrap()
            };
            assert_eq!(shown(yaw), 1.0);
            assert!((0.2..0.8).contains(&shown(0.5 * yaw)));
            assert!(shown(0.0) < 1e-3 && shown(-0.3 * yaw) < 1e-3, "{yaw}");
        }
    }

    #[test]
    fn a_turn_keeps_the_mouth_at_its_place_on_the_face() {
        for drawn in [0.0, 20.0] {
            let posed = Posed::of(&facing(drawn));
            let mouth = |pose: &[_]| {
                let verts = posed.shape("mouth-contact-stroke", pose).1;
                verts.iter().sum::<DVec2>() / verts.len() as f64
            };
            let rest = mouth(&[]);
            for yaw in [-30.0, -15.0, 15.0, 30.0] {
                for pitch in [-30.0, 0.0, 30.0] {
                    let pose = [("head_yaw", yaw), ("head_pitch", pitch)];
                    let face = posed.place(&pose, "face", rest);
                    let off = mouth(&pose).distance(face);
                    assert!(
                        face.distance(rest) > 6.0 && off < 0.2,
                        "{drawn} {pose:?} {off}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_mouth_stays_on_the_skin_as_the_head_tilts_and_the_body_moves() {
        let mut layers = character().layers;
        layers.extend([
            solid("mouth-teeth", [138., 124., 24., 5.]),
            solid("mouth-tongue", [142., 130., 16., 5.]),
        ]);
        let stack = Stack::new(portrait().world, layers);
        let sheet = crate::mouthsheet::tests::atlas();
        let guides = ExpressionGuides {
            mouth: Some(crate::mouthsheet::read(&sheet).unwrap().mouth),
        };
        for guides in [None, Some(&guides)] {
            let rig = Rig::new(&stack, guides).unwrap();
            let posed = Posed::of(&rig);
            let pieces = rig.stack.layers.iter().filter(|layer| is_mouth(layer));
            let pieces: Vec<&str> = pieces.map(|layer| &*layer.name).collect();
            assert!(pieces.contains(&"mouth-teeth") && pieces.contains(&"mouth-tongue"));
            let (tris, skin) = posed.shape("face", &[]);
            for pose in [
                [("head_roll", 30.0), ("body_roll", 0.0)],
                [("head_roll", 0.0), ("body_roll", 10.0)],
                [("body_yaw", -30.0), ("body_move_y", 1.0)],
            ] {
                let moved = posed.shape("face", &pose).1;
                for piece in &pieces {
                    let rest = posed.shape(piece, &[]).1;
                    let under = bind(&skin, &tris, &rest).evaluate(&moved);
                    let pairs = under.iter().zip(posed.shape(piece, &pose).1).zip(&rest);
                    for ((under, at), p) in pairs.filter(|(_, p)| p.y < rig.anchors.chin_y) {
                        let off = under.map_or(0.0, |under| at.distance(under));
                        assert!(off < 0.5, "{pose:?} {piece} {p} {off}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_line_along_a_cheek_stays_up_to_the_front_and_leaves_past_it() {
        for drawn in [0.0, 20.0] {
            let rig = facing(drawn);
            for (right, side) in [(false, -1.0), (true, 1.0)] {
                let fade = cheek_fade(&rig, right);
                let at = |degrees: f64| (fade.value)(&[rig.slider(side * degrees.to_radians())]);
                let last = f64::max(side * drawn, 0.0);
                for degrees in [-15.0, -1.0, last - 0.1] {
                    assert_eq!(at(degrees), 1.0, "{drawn} {side} {degrees}");
                }
                assert!((at(last + 1.5) - 0.5).abs() < 0.01, "{drawn} {side}");
                assert!(at(last + 3.1) == 0.0, "{drawn} {side}");
                assert_eq!((fade.value)(&[0.0]), 1.0);
                let keys = &fade.axes[0].keys;
                assert!(keys.is_sorted() && keys[0] == -30.0 && keys[keys.len() - 1] == 30.0);
            }
        }
    }

    #[test]
    fn speaking_slides_the_teeth_without_stretching_them_even_when_turned() {
        use crate::rigmeasure::geometry;

        let mut layers = character().layers;
        layers.push(solid("mouth-teeth", [138., 124., 24., 5.]));
        let stack = Stack::new(portrait().world, layers);
        let sheet = crate::mouthsheet::tests::atlas();
        let guides = ExpressionGuides {
            mouth: Some(crate::mouthsheet::read(&sheet).unwrap().mouth),
        };
        for guide in [None, Some(&guides)] {
            let rig = Rig::new(&stack, guide).unwrap();
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let teeth = NodeId::new("mouth-teeth").unwrap();
            let controls = [
                "head_yaw",
                "head_pitch",
                "head_roll",
                "mouth_open",
                "mouth_smile",
                "mouth_width",
                "mouth_funnel",
                "mouth_press",
                "teeth_upper_raise",
                "speech_weight",
            ]
            .map(|name| ParamId::new(name).unwrap());
            let pose = |values: [f64; 10]| {
                let params = controls.iter().zip(values).collect::<Vec<_>>();
                geometry(&model, &params, [&teeth])
                    .unwrap()
                    .remove(&teeth)
                    .unwrap()
            };
            // A drawn row bends, but each column of it slides as one piece.
            let ahead = pose([0., 0., 0., 0.77, 0., 0., 0., 0., 0., 0.]);
            let together =
                |i: usize, j: usize| guide.is_none() || (ahead[i].x - ahead[j].x).abs() < 1e-3;
            for [y, p, r] in [[0., 0., 0.], [-30., 30., -30.], [30., -25., 20.]] {
                let open = pose([y, p, r, 0.77, 0., 0., 0., 0., 0., 0.]);
                let round = pose([y, p, r, 0.77, 0., 0., 1.78, 0., 0., 0.]);
                assert!(guide.is_some() || round[0].y > open[0].y + 0.5);
                for moved in [
                    round,
                    pose([y, p, r, 0.3, 1., -1., 2., -0.6, 1., 1.]),
                    pose([y, p, r, 0.5, -1., -0.7, 1.7, 1., 1., 1.]),
                    pose([y, p, r, 0.5, -1., 1., 0.5, 0.5, -0.7, 0.4]),
                ] {
                    let slides: Vec<DVec2> = open.iter().zip(&moved).map(|(a, b)| b - a).collect();
                    let mut pairs = 0;
                    for (j, slide) in slides.iter().enumerate() {
                        for (i, other) in slides[..j].iter().enumerate() {
                            if together(i, j) {
                                pairs += 1;
                                let off = slide.distance(*other);
                                assert!(off < 0.02, "{y} {p} {r} {i} {j} {off}");
                            }
                        }
                    }
                    assert!(pairs > 5);
                }
            }
        }
    }

    #[test]
    fn the_neck_cast_follows_the_speaking_jaw_at_each_column() {
        let mut stack = character();
        let mut shadow = solid("face-shadow", [132.0, 145.0, 36.0, 28.0]);
        shadow.blend = crate::layers::Blend::Multiply;
        shadow.masks.push("neck".to_owned());
        stack.layers.push(shadow);
        let stack = Stack::new(stack.world, stack.layers);
        let rig = Rig::new(&stack, None).unwrap();
        let mut builder = Builder::new(&rig);
        let cast = builder.jaw_shadow().unwrap();
        let Node::Part(part) = &cast.children[0] else {
            unreachable!()
        };
        let speech = &part.deforms[0];
        let at = [
            dvec2(150.0, 152.0),
            dvec2(150.0, 171.0),
            dvec2(172.0, 152.0),
        ];
        assert_eq!((speech.field)(&at, &[0.0]), at);
        let open = (speech.field)(&at, &[1.0]);
        let drop = open[0].y - at[0].y;
        assert!(drop > 0.5);
        assert!((open[1].y - at[1].y - drop).abs() < 1e-9);
        assert!(open[2].y - at[2].y < drop);
    }
}
