//! The skin of the face and what lies on it, the ears, and the shadow of the
//! jaw.

use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::eyes::cheek_raise;
use super::turn::{PITCH_KEYS, YAW_KEYS, turn_axes};
use super::{Builder, ENDS, HEAD_PITCH, HEAD_YAW, Rig, UNIT, nodes};
use crate::error::Result;
use crate::ops::math::smoothstep;
use crate::rig::expr::mouth_expression_strength;
use crate::rig::fields::{self, Feature};
use crate::rig::head_track::Follow;
use crate::rig::jaw_shadow::{self, Jaw};
use crate::rig::layers::{
    FACE_COVER, FACE_LINE, FACE_OUT, HEADBACK, Layer, REST_BLUSH, Rect, rest_blush,
};
use crate::rig::mouth;
use crate::rig::mouth_art::is_mouth;
use crate::rig::neck::NECK_RESPONSE;
use crate::rig::parts::{Detail, PartMesh, lattice};
use crate::rig::tree::{Axis, Deform, Fade, Group, Node, Param, Part};

const FACE_BLUSH: Param = Param::new("blush", 0.0, 1.0, REST_BLUSH);
const JAW_DROP: f64 = 0.15;
pub(super) const FACE_TAGS: [&str; 3] = ["face", "face-shadow", "head"];
const FEATURE_TAGS: [&str; 8] = [
    "irides", "eye-", "eyewhite", "eyelash", "eyelid", "eyebrow", "mouth", "nose",
];

// Once the temple separates from the face, only the outer stroke on the
// skull should show. Sample the handoff close to neutral, before the two
// strokes are far enough apart to read as parallel lines.
fn cheek_fade(right: bool, degrees: f64) -> Fade<'static> {
    let direction = if right { 1.0 } else { -1.0 };
    let width = 3.0;
    let key = (HEAD_YAW.max * width / degrees.abs()).clamp(1.0, 15.0);
    let axis = [Axis::new(&HEAD_YAW, [-30.0, -key, 0.0, key, 30.0])];
    Fade::new(axis, move |v| {
        let angle = direction * degrees * v[0] / HEAD_YAW.max;
        1.0 - (angle / width).clamp(0.0, 1.0)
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
        self.a.mouth?;
        let members = self.take_where(Detail::Feature, is_mouth);
        let children = match &self.rig.mouth {
            Some(mouth) => vec![mouth.rig(members).into()],
            None => nodes(members),
        };
        Some(self.feature_group(Feature::Mouth, "Mouth", (4, 3), children))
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
            let nose = nodes(self.take(Detail::Skin, &["nose"]));
            out.push(self.feature_group(Feature::Nose, "Nose", (3, 4), nose));
        }
        let glasses = nodes(self.take(Detail::Feature, &["eyewear"]));
        if !glasses.is_empty() {
            out.push(self.feature_group(Feature::Eye, "Eyewear", (6, 3), glasses));
        }
        let faint = self.take_where(Detail::Feature, |layer| {
            FEATURE_TAGS.iter().any(|tag| layer.tag.starts_with(tag))
        });
        for part in faint {
            let kinds = [
                ("eyebrow", Feature::Brow),
                ("mouth", Feature::Mouth),
                ("nose", Feature::Nose),
            ];
            let kind = kinds.iter().find(|k| part.layer.tag.starts_with(k.0));
            let kind = kind.map_or(Feature::Eye, |k| k.1);
            let name = format!("Faint {}", part.layer.name);
            out.push(self.feature_group(kind, name, (3, 3), vec![part.into()]));
        }
        Ok(out)
    }

    pub(super) fn ears(&mut self) -> Vec<Group<'a>> {
        let mut out = Vec::new();
        for (side, ear) in &self.a.ears {
            let members = self.take_side(Detail::Skin, &["ears", "earwear"], side);
            let name = format!("Ear {}", side.to_uppercase());
            let rig = self.rig;
            let turned = Deform::aligned(self.a.roll, turn_axes(), move |points, v| {
                let (yaw, pitch) = rig.angles(v);
                let frame = rig.turned_ear(ear, yaw, pitch);
                points.iter().map(|&p| frame.transform_point2(p)).collect()
            });
            out.push(Group::new(name, [turned], (3, 3), nodes(members)));
        }
        out
    }

    pub(super) fn jaw_shadow(&mut self) -> Option<Group<'a>> {
        let layer = self.stack.get("face-shadow")?;
        if !layer.masks.iter().any(|name| name == "neck") || self.stack.get("neck").is_none() {
            return None;
        }
        let jaw = Jaw::measure(self.stack.get("face")?, self.a)?;
        let jaw = Arc::new(jaw);
        let rig = self.rig;
        let light = rig.cast;
        let cast_at = move |pitch| light.at(NECK_RESPONSE * pitch);
        let opening = rig.mouth.as_ref().map(|mouth| {
            let jaw = Arc::clone(&jaw);
            let distance = JAW_DROP * mouth.hole.height();
            self.aligned([Axis::new(&mouth::OPEN, UNIT)], move |p, v| {
                let caster = dvec2(p.x, jaw.height(p.x));
                dvec2(p.x, p.y + v[0] * rig.jaw_drop(caster, distance))
            })
        });
        let moved = Deform::aligned(self.a.roll, turn_axes(), move |points, v| {
            let (yaw, pitch) = rig.angles(v);
            if yaw == 0.0 && pitch == 0.0 {
                return points.to_vec();
            }
            let follow = |p| p + rig.shell(p, yaw, pitch);
            jaw.project(points, follow, cast_at(pitch).depth)
        });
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
                shown * cast_at(rig.angles(&[0.0, v[0]]).1).opacity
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
        if yields || cast_at(1.0).opacity < 0.999 || cast_at(-1.0).opacity < 0.999 {
            part.fades.push(fade(yields, false));
        }
        Some(Group::new(
            "Jaw Shadow",
            [moved],
            (40, 6),
            nodes(std::iter::once(part).chain(chest).collect()),
        ))
    }

    // Fit both sides of the skull in their shared rest frame. Fade the
    // compression to zero slope before reaching any of the facial features.
    fn fit_forehead(&self, part: &mut Part<'_>) {
        let Some(track) = &self.rig.track else { return };
        let a = self.a;
        for p in &mut part.mesh.verts {
            let q = a.roll.to_aligned(*p);
            let offset = track.forehead.offset(a, q) * self.tuning.head_track;
            if offset != DVec2::ZERO {
                *p = a.roll.to_canvas(q + offset);
            }
        }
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
                let end = if right { HEAD_YAW.max } else { HEAD_YAW.min };
                let turned = self.rig.angles(&[end, 0.0]).0.abs();
                part.fades
                    .push(cheek_fade(right, self.tuning.turn_degrees * turned));
            }
        }
        let mut members = self.take(Detail::Skin, &FACE_TAGS);
        members.append(&mut lines);
        members.append(&mut blush);
        for mut mask in self.take(Detail::Skin, &[FACE_OUT]) {
            // Clip just inside the stroke so the sclera cannot erase its ink.
            let rig = self.rig;
            mask.deforms
                .push(self.aligned([Axis::new(&HEAD_YAW, YAW_KEYS)], move |p, v| {
                    let (yaw, _) = rig.angles(&[v[0], 0.0]);
                    p + dvec2(rig.temple(p, yaw) / 3.0, 0.0)
                }));
            members.push(mask);
        }
        let carried = self.on_skin();
        for part in &mut members {
            self.fit_forehead(part);
            part.deforms.extend(carried.iter().cloned());
        }
        let scalp = self.rig.scalp();
        let turned = self.turned(move |_, p, yaw, pitch| scalp(p, yaw, pitch));
        // Fine enough that the jaw's line bends as smoothly as the field
        // moving it.
        Group::new("Face", [turned], (48, 48), nodes(members))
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
        }
        out
    }

    pub(super) fn headback(&mut self) -> Option<Group<'a>> {
        let mut part = self.part(self.stack.get(HEADBACK)?, Detail::Skin);
        self.fit_forehead(&mut part);
        let turned = self.tracked(Follow::Ball, fields::ball);
        Some(Group::new(
            "Head Side",
            [turned],
            (24, 24),
            vec![part.into()],
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use catchlight_core::{Model as Loaded, NodeId, ParamId};

    use super::*;
    use crate::grid::Grid;
    use crate::rig::build::document;
    use crate::rig::build::tests::{character, solid};
    use crate::rig::expression_guides::ExpressionGuides;
    use crate::rig::frame::tests::portrait;
    use crate::rig::layers::Stack;

    #[test]
    fn the_inner_cheek_stroke_releases_before_the_first_half_turn() {
        for right in [true, false] {
            let sign = if right { 1.0 } else { -1.0 };
            let fade = cheek_fade(right, 21.6);
            let keys = &fade.axes[0].keys;
            let release = keys[3];
            assert!(0.0 < release && release < 15.0);
            let at = |yaw| (fade.value)(&[sign * yaw]);
            assert_eq!([at(-30.0), at(0.0), at(30.0)], [1.0, 1.0, 0.0]);
            assert!((at(0.5 * release) - 0.5).abs() < 1e-9);
            assert!(at(release) < 1e-9);
            assert_eq!((cheek_fade(right, 0.0).value)(&[sign * 30.0]), 1.0);
        }
    }

    #[test]
    fn speaking_slides_the_tooth_row_as_one_piece_even_when_turned() {
        use crate::rigmeasure::geometry;

        let mut layers = character().layers;
        layers.push(solid("mouth-teeth", [138., 124., 24., 5.]));
        let stack = Stack::new(portrait().world, layers);
        let sheet = crate::mouthsheet::tests::atlas();
        let guides = ExpressionGuides {
            mouth: Some(crate::mouthsheet::read(&sheet).unwrap().mouth),
            closed_eyes: None,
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
            for [y, p, r] in [[0., 0., 0.], [-30., 30., -30.], [30., -25., 20.]] {
                let open = pose([y, p, r, 0.77, 0., 0., 0., 0., 0., 0.]);
                let round = pose([y, p, r, 0.77, 0., 0., 1.78, 0., 0., 0.]);
                assert!(round[0].y > open[0].y + 0.5);
                for moved in [
                    round,
                    pose([y, p, r, 0.3, 1., -1., 2., -0.6, 1., 1.]),
                    pose([y, p, r, 0.5, -1., -0.7, 1.7, 1., 1., 1.]),
                    pose([y, p, r, 0.5, -1., 1., 0.5, 0.5, -0.7, 0.4]),
                ] {
                    let slide = moved[0] - open[0];
                    for (&a, &b) in open.iter().zip(&moved) {
                        assert!(
                            (b - a).distance(slide) < 0.001,
                            "{y} {p} {r} {a} {b} {slide}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_middle_drawing_fits_both_skull_surfaces_without_scaling_the_hair_or_features() {
        use crate::headgraph::Silhouette;
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rig::layers::with_side_face;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = character();
        let fringe = stack.position("front hair").unwrap();
        stack.layers[fringe].opacity = 0.95;
        let stack = with_side_face(stack);
        let fitted = |crop: usize| {
            let rig = Rig::new(&stack, None).unwrap();
            let marks = rest(&rig.anchors);
            let poses = views(&rig.anchors, &marks, &rig.tuning);
            let mask = Grid::from_fn(200, 300, |y, x| {
                let u = (x as f64 + 0.5 - 150.) / 45.;
                let v = ((y + crop) as f64 + 0.5 - 105.) / 55.;
                u * u + v * v < 1.
            });
            let front = Silhouette::new(&mask, DVec2::X, dvec2(0., -(crop as f64)));
            let mut track = crate::rig::head_track::track(
                &rig.anchors,
                &marks,
                &poses,
                Some(&front),
                &rig.tuning,
            )
            .unwrap();
            track.fit_forehead(&rig.anchors, stack.get("face").unwrap(), &front);
            Loaded::from_clm_file(&document(&rig.with_track(Some(track))).unwrap()).unwrap()
        };
        let (whole, clipped) = (fitted(0), fitted(50));
        let parts = ["face", "headback", "eyebrow-r", "irides-l", "front-hair"]
            .map(|s| NodeId::new(s).unwrap());
        let before = geometry(&clipped, &[], &parts).unwrap();
        let after = geometry(&whole, &[], &parts).unwrap();
        for part in &parts[..2] {
            let tip = dvec2(0., 159.);
            let temple = dvec2(29., 148.);
            let probe = bind(
                &before[part],
                &mesh(&clipped, part).unwrap().tris,
                &[tip, temple],
            );
            let p = probe.evaluate(&after[part]);
            assert!((p[0].unwrap().y - 150.).abs() < 1.5, "{part} {p:?}");
            assert!((22.0..27.5).contains(&p[1].unwrap().x), "{part} {p:?}");
        }
        for part in &parts[2..] {
            assert_eq!(before[part], after[part]);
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
        let mut builder = Builder {
            rig: &rig,
            a: &rig.anchors,
            tuning: &rig.tuning,
            stack: &rig.stack,
            claimed: BTreeSet::new(),
        };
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
