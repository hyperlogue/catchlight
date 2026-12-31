//! What a person reads for a control, a part or a param, where an agent
//! reads its id: `head_yaw` as "Head turn", `upper-arm-r-front: in front of
//! the body` as "Right upper arm".

/// Each standard control as a person names it.
const CONTROL_LABELS: [(&str, &str); 49] = [
    ("head_yaw", "Head turn"),
    ("head_pitch", "Head nod"),
    ("head_roll", "Head tilt"),
    ("body_yaw", "Body turn"),
    ("body_pitch", "Body lean"),
    ("body_roll", "Body tilt"),
    ("body_move_x", "Body sideways"),
    ("body_move_y", "Body up and down"),
    ("leg_left_swing", "Left leg swing"),
    ("leg_right_swing", "Right leg swing"),
    ("knee_left_bend", "Left knee bend"),
    ("knee_right_bend", "Right knee bend"),
    ("ankle_left_bend", "Left ankle bend"),
    ("ankle_right_bend", "Right ankle bend"),
    ("shoulder_left_lift", "Left shoulder lift"),
    ("shoulder_right_lift", "Right shoulder lift"),
    ("shoulder_left_swing", "Left shoulder swing"),
    ("shoulder_right_swing", "Right shoulder swing"),
    ("elbow_left_bend", "Left elbow bend"),
    ("elbow_right_bend", "Right elbow bend"),
    ("wrist_left_bend", "Left wrist bend"),
    ("wrist_right_bend", "Right wrist bend"),
    ("eye_left_open", "Left eye open"),
    ("eye_right_open", "Right eye open"),
    ("eye_left_squint", "Left eye squint"),
    ("eye_right_squint", "Right eye squint"),
    ("eye_left_gaze_x", "Left eye look left–right"),
    ("eye_right_gaze_x", "Right eye look left–right"),
    ("eye_left_gaze_y", "Left eye look up–down"),
    ("eye_right_gaze_y", "Right eye look up–down"),
    ("eye_left_smile", "Left eye smile"),
    ("eye_right_smile", "Right eye smile"),
    ("brow_left_height", "Left brow height"),
    ("brow_right_height", "Right brow height"),
    ("brow_left_inner_height", "Left inner brow height"),
    ("brow_right_inner_height", "Right inner brow height"),
    ("cheek_left_raise", "Left cheek raise"),
    ("cheek_right_raise", "Right cheek raise"),
    ("cheek_puff", "Cheek puff"),
    ("blush", "Blush"),
    ("mouth_open", "Mouth open"),
    ("mouth_smile", "Smile"),
    ("mouth_width", "Mouth width"),
    ("mouth_funnel", "Mouth round"),
    ("mouth_press", "Lips pressed"),
    ("mouth_x", "Mouth sideways"),
    ("lip_lower_drop", "Lower lip drop"),
    ("teeth_upper_raise", "Upper teeth raise"),
    ("tongue_out", "Tongue out"),
];

/// Words a part's name says for a kind of part, and what a person calls it.
const PART_WORDS: [(&str, &str); 8] = [
    ("topwear", "top"),
    ("bottomwear", "bottoms"),
    ("footwear", "shoes"),
    ("handwear", "arm"),
    ("headwear", "hat"),
    ("irides", "iris"),
    ("eyewhite", "eye white"),
    ("headback", "back of the head"),
];

/// A control as a person names it: a standard control by its own label,
/// any other by [`param_label`].
#[must_use]
pub fn control_label(control: &str) -> String {
    CONTROL_LABELS
        .iter()
        .find(|(name, _)| *name == control)
        .map_or_else(|| param_label(control), |(_, label)| (*label).to_owned())
}

/// A part as a person names it, from its node's name, or the last `/`
/// segment of its id once the model no longer has the node: its side
/// first, without the agent's note after a `:`, the hair and motion
/// structure, or the words that tell the rig's copies of one part apart.
#[must_use]
pub fn part_label(name: &str) -> String {
    let name = name.split(':').next().unwrap_or_default().to_lowercase();
    let mut words: Vec<&str> = name
        .split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .collect();
    if words.first() == Some(&"mg") {
        words.remove(0);
    }
    let mut side = None;
    words.retain(|word| {
        let found = match *word {
            "l" | "left" => "Left",
            "r" | "right" => "Right",
            _ => return true,
        };
        side.get_or_insert(found);
        false
    });
    let structure = words.windows(2).position(|pair| {
        matches!(pair[0], "chain" | "strand" | "link" | "bend")
            && !pair[1].is_empty()
            && pair[1].chars().all(|c| c.is_ascii_digit())
    });
    if let Some(at) = structure {
        words.truncate(at);
    }
    while words.len() > 1 {
        match words.as_slice() {
            [.., "front" | "reach" | "z"] => {
                words.pop();
            }
            [_, .., "pitch", "forward" | "back"] => {
                words.truncate(words.len() - 2);
            }
            _ => break,
        }
    }
    let joined = words.join(" ").replace("cast shadow", "shadow");
    let said: Vec<&str> = joined
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(|word| {
            PART_WORDS
                .iter()
                .find(|(from, _)| *from == word)
                .map_or(word, |(_, to)| *to)
        })
        .collect();
    if said.is_empty() {
        return "A part".to_owned();
    }
    let said = said.join(" ");
    capitalized(&side.map_or_else(|| said.clone(), |side| format!("{side} {said}")))
}

/// A param as a person names it: a standard control by [`control_label`];
/// any other spaced out with its side first and nothing cut, so no two
/// params read the same.
#[must_use]
pub fn param_label(name: &str) -> String {
    if let Some((_, label)) = CONTROL_LABELS.iter().find(|(n, _)| *n == name) {
        return (*label).to_owned();
    }
    let mut words: Vec<&str> = name
        .split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .collect();
    let side = words
        .iter()
        .position(|w| w.eq_ignore_ascii_case("left") || w.eq_ignore_ascii_case("right"));
    if let Some(at) = side {
        let side = if words.remove(at).eq_ignore_ascii_case("left") {
            "Left"
        } else {
            "Right"
        };
        words.insert(0, side);
    }
    capitalized(&words.join(" "))
}

/// A label as it reads after other words, as in "Comment on right
/// forearm": its first letter lower-case.
#[must_use]
pub fn in_sentence(label: &str) -> String {
    let mut chars = label.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CONTROLS;

    #[test]
    fn every_standard_control_has_a_label() {
        for control in CONTROLS {
            assert!(
                CONTROL_LABELS.iter().any(|(name, _)| *name == control.name),
                "{} has no label",
                control.name
            );
        }
        assert_eq!(control_label("head_yaw"), "Head turn");
        assert_eq!(control_label("mouth_funnel"), "Mouth round");
        assert_eq!(
            control_label("brow_left_inner_height"),
            "Left inner brow height"
        );
        assert_eq!(
            control_label("eye_right_gaze_x"),
            "Right eye look left–right"
        );
        assert_eq!(control_label("hair_right_swing"), "Right hair swing");
    }

    #[test]
    fn a_part_reads_by_what_it_is_and_its_side() {
        let cases = [
            ("front hair", "Front hair"),
            ("hair-shadow", "Hair shadow"),
            (
                "upper-arm-r-front: in front of the body, shown at rest",
                "Right upper arm",
            ),
            (
                "upper-arm-r-reach: in front, fades in as the arm reaches in",
                "Right upper arm",
            ),
            (
                "upper-arm-l: behind the body, hidden at rest",
                "Left upper arm",
            ),
            ("forearm-r-front pitch forward", "Right forearm"),
            (
                "hand-l-front: in front of the body, shown at rest",
                "Left hand",
            ),
            ("foot-l", "Left foot"),
            ("mouth-rim-lower", "Mouth rim lower"),
            ("mouth-tongue-front", "Mouth tongue"),
            ("shoulder r pivot", "Right shoulder pivot"),
            ("Eye L", "Left eye"),
            ("Back Hair Strands", "Back hair strands"),
            ("topwear-cast-shadow-front-r", "Right top shadow"),
            ("trouser-l-cast-shadow-front-r", "Left trouser shadow"),
            ("irides-l", "Left iris"),
            ("handwear-l-cast-shadow", "Left arm shadow"),
            ("eyewhite-r", "Right eye white"),
            ("headback", "Back of the head"),
            ("front_hair_chain_1_link_1_z", "Front hair"),
            ("back_hair_strand_3_bend_4", "Back hair"),
            ("front_hair_lift", "Front hair lift"),
            ("Torso Roll Pitch", "Torso roll pitch"),
            ("mg-face", "Face"),
        ];
        for (name, label) in cases {
            assert_eq!(part_label(name), label, "{name}");
        }
        assert_eq!(part_label(""), "A part");
        assert_eq!(part_label("l: a note"), "A part");
    }

    #[test]
    fn a_label_after_other_words_starts_lower_case() {
        assert_eq!(in_sentence("Right forearm"), "right forearm");
        assert_eq!(in_sentence(""), "");
    }

    #[test]
    fn a_param_reads_whole_with_its_side_first() {
        assert_eq!(param_label("head_roll"), "Head tilt");
        assert_eq!(
            param_label("back_hair_strand_3_bend_4_z"),
            "Back hair strand 3 bend 4 z"
        );
        assert_eq!(param_label("sleeve-left-swing"), "Left sleeve swing");
        assert_eq!(param_label("front_hair_lift"), "Front hair lift");
    }
}
