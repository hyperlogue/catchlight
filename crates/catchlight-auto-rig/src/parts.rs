//! The standard labels of a layer folder: which names a piece may take, the
//! tag each gives it, and the pieces no rig can do without.

use std::collections::BTreeSet;

use crate::rig::frame::SIDES;
use crate::rig::layers::Layer;
use crate::rig::whole_limb::LIMBS;
use crate::{Result, RigError, tags};

/// Pieces not named by their tag, and the tag each takes. `*` is a side, `l`
/// or `r`.
const PIECES: [(&str, &str); 17] = [
    ("fringe", "front hair"),
    ("front-hair", "front hair"),
    ("ponytail", "back hair"),
    ("back-hair", "back hair"),
    ("side-hair-*", "side hair"),
    ("torso", "topwear"),
    ("collar-back", "collar-back"),
    ("arm-*", "topwear"),
    ("upper-arm-*", "topwear"),
    ("forearm-*", "topwear"),
    ("hand-*", "handwear-*"),
    ("pelvis", "bottomwear"),
    ("leg-*", "trouser-*"),
    ("thigh-*", "trouser-*"),
    ("shin-*", "trouser-*"),
    ("foot-*", "footwear-*"),
    ("neck-shadow", "face-shadow"),
];

/// The pieces of an eye that blinks and looks.
const EYE: [&str; 3] = ["eyewhite", "irides", "eyelash"];

/// `pattern` for each side it has.
fn sides(pattern: &str) -> Vec<String> {
    if pattern.contains('*') {
        SIDES.map(|side| pattern.replace('*', side)).to_vec()
    } else {
        vec![pattern.to_owned()]
    }
}

/// The tag a piece named `name` takes when none is given: the garment a
/// named piece is cut from, or the name itself.
#[must_use]
pub fn default_tag(name: &str) -> String {
    PIECES
        .iter()
        .flat_map(|(piece, tag)| SIDES.map(|side| [piece, tag].map(|s| s.replace('*', side))))
        .find(|[piece, _]| piece == name)
        .map_or_else(|| name.to_owned(), |[_, tag]| tag)
}

/// A garment's tag covers several pieces, so it names none of them.
fn is_piece_tag(tag: &str) -> bool {
    !tags::is_garment(tag) || matches!(tag, "headwear" | "eyewear" | "earwear" | "neckwear")
}

/// Every name that needs no `tag`.
fn names() -> BTreeSet<String> {
    PIECES
        .iter()
        .flat_map(|(name, _)| sides(name))
        .chain(
            tags::standard()
                .filter(|tag| is_piece_tag(tag))
                .map(str::to_owned),
        )
        .collect()
}

fn is_tag(tag: &str) -> bool {
    tag == "collar-back"
        || tags::garment_shadow(tag).is_some()
        || tags::standard().any(|t| t == tag)
}

/// How many letters apart two labels are, case and separators aside.
fn distance(a: &str, b: &str) -> usize {
    let [a, b] = [a, b].map(|s| tags::fold(s).chars().collect::<Vec<_>>());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let swap = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = swap.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// The standard label `name` is most likely a slip for.
fn closest<'a>(name: &str, labels: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    labels
        .map(|label| (distance(name, label), label))
        .min()
        .filter(|&(apart, label)| 3 * apart <= label.len())
        .map(|(_, label)| label)
}

fn given(layers: &[Layer], label: &str) -> bool {
    layers.iter().any(|l| {
        l.name == label || l.tag == label || (label == "mouth" && l.tag.starts_with("mouth-"))
    })
}

/// What an eye given without all its pieces cannot do.
fn eye_note(layers: &[Layer], side: &str) -> Option<String> {
    let names = EYE.map(|piece| format!("{piece}-{side}"));
    let missing: Vec<String> = names
        .iter()
        .filter(|name| !given(layers, name))
        .map(|name| format!("`{name}`"))
        .collect();
    let [white, iris, _] = names.each_ref().map(|name| given(layers, name));
    let loss = match (missing.len(), white, iris) {
        (0, ..) => return None,
        (3, ..) => "that eye is taken as hidden",
        (_, false, _) => "that eye follows the head but cannot blink or look",
        (_, true, false) => "that eye blinks but has nothing to look with",
        (_, true, true) => "that eye looks and shuts, but without a line where it shuts",
    };
    Some(format!("No {}: {loss}.", missing.join(", ")))
}

/// Refuse a folder whose labels the rig would misread, naming everything
/// wrong with it at once.
pub fn check(layers: &[Layer]) -> Result<()> {
    let mut problems = misread(layers, |_| true);
    if !given(layers, "face") {
        problems.push("missing face".to_owned());
    }
    refuse(&problems)
}

/// The same for the labels of those that are `new` among the layers.
pub fn check_new(layers: &[Layer], new: impl Fn(&Layer) -> bool) -> Result<()> {
    refuse(&misread(layers, new))
}

fn refuse(problems: &[String]) -> Result<()> {
    if problems.is_empty() {
        Ok(())
    } else {
        Err(RigError::Source(problems.join("; ")))
    }
}

/// What the rig would misread of the layers that are `new`, and the limbs given
/// twice.
fn misread(layers: &[Layer], new: impl Fn(&Layer) -> bool) -> Vec<String> {
    let names = names();
    let piece = |name: String| layers.iter().find(|l| l.name == name);
    let mut problems = Vec::new();
    for layer in layers.iter().filter(|&layer| new(layer)) {
        let (name, tag) = (&layer.name, &layer.tag);
        if !is_piece_tag(name) && tags::standard().any(|t| t == name) {
            problems.push(format!(
                "{name} is a garment tag, supply named torso, pelvis and limb pieces"
            ));
        } else if *tag != default_tag(name) || names.contains(name) {
            if !is_tag(tag) {
                let meant = closest(tag, tags::standard())
                    .map_or_else(String::new, |tag| format!(", did you mean {tag}?"));
                problems.push(format!("{name} has the unknown tag {tag}{meant}"));
            }
        } else if !is_tag(tag) {
            let meant = closest(name, names.iter().map(String::as_str)).map_or_else(
                || "give it a standard name or a `tag`, such as objects".to_owned(),
                |name| format!("did you mean {name}?"),
            );
            problems.push(format!("{name} is no standard part, {meant}"));
        }
    }
    for limb in &LIMBS {
        for side in SIDES {
            let whole = piece(format!("{}-{side}", limb.whole));
            for part in &limb.pieces[..2] {
                let both = whole.zip(piece(format!("{part}-{side}")));
                if let Some((whole, part)) = both.filter(|(a, b)| new(a) || new(b)) {
                    let [whole, part] = [&whole.name, &part.name];
                    problems.push(format!("{whole} already covers {part}, give one of them"));
                }
            }
        }
    }
    problems
}

/// What the author gave up by leaving an optional part out or giving a limb
/// in fewer pieces.
#[must_use]
pub fn notes(layers: &[Layer]) -> Vec<String> {
    let piece = |name: &str| layers.iter().find(|l| l.name == name);
    let body = [
        ("mouth", "opens and shapes the mouth"),
        ("neck", "joins the head to the body"),
        ("torso", "carries the chest and shoulders"),
    ];
    let mut missing: Vec<String> = body
        .into_iter()
        .filter(|(label, _)| !given(layers, label))
        .map(|(label, role)| format!("`{label}` {role}"))
        .collect();
    let brows = sides("eyebrow-*").into_iter();
    missing.extend(
        brows
            .filter(|brow| piece(brow).is_none())
            .map(|brow| format!("`{brow}` moves the brow")),
    );
    let mut cut = Vec::new();
    for limb in &LIMBS {
        for side in SIDES {
            let names = limb.pieces.map(|name| format!("{name}-{side}"));
            let given = names.each_ref().map(|name| piece(name));
            // A lone hand has a note of its own.
            if limb.whole == "arm" && matches!(given, [None, None, Some(_)]) {
                continue;
            }
            for ((name, layer), control) in names.iter().zip(given).zip(limb.controls(side)) {
                match layer {
                    None => missing.push(format!("`{name}` drives `{control}`")),
                    Some(layer) if layer.cut => cut.push(format!("`{control}`")),
                    Some(_) => {}
                }
            }
        }
    }
    let mut out: Vec<String> = SIDES
        .into_iter()
        .filter_map(|side| eye_note(layers, side))
        .collect();
    if !missing.is_empty() {
        out.push(format!("Parts not given: {}.", missing.join(", ")));
    }
    if !cut.is_empty() {
        out.push(format!(
            "Limbs given whole were cut at their joints, with little hidden paint under the \
             cuts, so these bend only slightly: {}. Give the limb in three pieces for the full \
             bend.",
            cut.join(", ")
        ));
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::grid::Rgba8;

    fn layers(names: &[&str]) -> Vec<Layer> {
        let image = Rgba8::new(2, 2, [90, 90, 90, 255]);
        names
            .iter()
            .map(|&name| Layer::new(name, [0.0, 0.0, 2.0, 2.0], image.clone()))
            .collect()
    }

    /// `layers` with each part of a plain head and body they lack, empty.
    pub fn complete(mut layers: Vec<Layer>) -> Vec<Layer> {
        for name in WHOLE {
            if !layers.iter().any(|l| l.name == name) {
                let clear = Rgba8::new(2, 2, [0; 4]);
                layers.push(Layer::new(name, [0.0, 0.0, 2.0, 2.0], clear));
            }
        }
        layers
    }

    const WHOLE: [&str; 10] = [
        "neck",
        "torso",
        "face",
        "mouth",
        "eyewhite-l",
        "eyewhite-r",
        "irides-l",
        "irides-r",
        "eyelash-l",
        "eyelash-r",
    ];

    #[test]
    fn a_face_alone_is_enough_and_the_notes_say_what_the_rest_would_do() {
        let face = layers(&["face"]);
        check(&face).unwrap();
        let said = notes(&face).join(" ");
        for part in ["`mouth` opens", "`neck` joins", "`torso` carries"] {
            assert!(said.contains(part), "{said}");
        }
        assert!(!notes(&layers(&WHOLE)).join(" ").contains("`torso`"));
        let error = check(&layers(&WHOLE[3..])).unwrap_err().to_string();
        assert!(error.contains("missing face"), "{error}");
    }

    #[test]
    fn the_notes_say_what_an_eye_short_of_a_piece_cannot_do() {
        let said = |pieces: &[&str]| {
            let given =
                layers(&[&["face", "eyewhite-r", "irides-r", "eyelash-r"], pieces].concat());
            check(&given).unwrap();
            notes(&given).remove(0)
        };
        for (pieces, note) in [
            (
                &[][..],
                "No `eyewhite-l`, `irides-l`, `eyelash-l`: that eye is taken as hidden.",
            ),
            (&["irides-l"], "cannot blink or look"),
            (&["eyelash-l"], "cannot blink or look"),
            (
                &["eyewhite-l", "eyelash-l"],
                "No `irides-l`: that eye blinks",
            ),
            (
                &["eyewhite-l", "irides-l"],
                "No `eyelash-l`: that eye looks and shuts",
            ),
        ] {
            let said = said(pieces);
            assert!(said.contains(note), "{said}");
        }
        assert!(said(&["eyewhite-l", "irides-l", "eyelash-l"]).starts_with("Parts not given"));
    }

    #[test]
    fn a_misspelled_label_is_refused_with_the_one_it_was_meant_for() {
        let mut given = layers(&WHOLE);
        given.extend(layers(&["Fore Arm_L", "eyebrw-r", "sword"]));
        let error = check(&given).unwrap_err().to_string();
        for part in [
            "did you mean forearm-l?",
            "did you mean eyebrow-r?",
            "sword is no standard part, give it a standard name",
        ] {
            assert!(error.contains(part), "{error}");
        }
        let sword = given.last_mut().unwrap();
        sword.tag = "objects".into();
        check(&given[WHOLE.len() + 2..]).unwrap_err();
        let mut given = layers(&WHOLE);
        given.extend(layers(&["sword"]));
        given.last_mut().unwrap().tag = "objects".into();
        check(&given).unwrap();
        given.last_mut().unwrap().tag = "object".into();
        let error = check(&given).unwrap_err().to_string();
        assert!(
            error.contains("sword has the unknown tag object, did you mean objects?"),
            "{error}"
        );
    }

    #[test]
    fn a_limb_takes_one_two_or_three_pieces_but_no_paint_twice() {
        for arm in [
            &["arm-l"][..],
            &["arm-l", "hand-l"],
            &["upper-arm-l", "forearm-l", "hand-l"],
        ] {
            check(&layers(&[&WHOLE, arm].concat())).unwrap();
        }
        let error = check(&layers(
            &[&WHOLE[..], &["arm-l", "forearm-l", "leg-r", "thigh-r"]].concat(),
        ))
        .unwrap_err()
        .to_string();
        assert!(error.contains("arm-l already covers forearm-l"), "{error}");
        assert!(error.contains("leg-r already covers thigh-r"), "{error}");
    }

    #[test]
    fn the_notes_name_the_controls_missing_and_those_of_a_cut_joint() {
        let arm = ["eyebrow-l", "upper-arm-l", "forearm-l", "hand-l", "hand-r"];
        let mut given = layers(&[&WHOLE, &arm[..]].concat());
        given[WHOLE.len() + 2].cut = true;
        let [missing, cut] = &notes(&given)[..] else {
            panic!("two notes");
        };
        assert!(missing.contains("`eyebrow-r`"), "{missing}");
        assert!(
            missing.contains("`shin-l` drives `knee_left_bend`"),
            "{missing}"
        );
        assert!(!missing.contains("arm"), "{missing}");
        assert!(cut.contains("slightly: `elbow_left_bend`."), "{cut}");
    }

    #[test]
    fn the_readme_lists_every_label() {
        let readme = include_str!("../README.md");
        let sided = |label: String| {
            let stem = label
                .strip_suffix("-l")
                .or_else(|| label.strip_suffix("-r"));
            stem.map_or_else(|| label.clone(), |stem| format!("{stem}-*"))
        };
        let missing: Vec<String> = names()
            .into_iter()
            .map(sided)
            .filter(|label| !readme.contains(&format!("`{label}`")))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
