//! The names that say what a layer shows.

pub const CANONICAL: [&str; 47] = [
    "back hair",
    "front hair",
    "side hair",
    "hair",
    "head",
    "face",
    "neck",
    "neckwear",
    "topwear",
    "handwear",
    "bottomwear",
    "legwear",
    "footwear",
    "tail",
    "wings",
    "objects",
    "headwear",
    "eyewear",
    "earwear",
    "nose",
    "mouth",
    "eyewhite-l",
    "eyewhite-r",
    "irides-l",
    "irides-r",
    "eyelash-l",
    "eyelash-r",
    "eyebrow-l",
    "eyebrow-r",
    "eye-gloss-l",
    "eye-gloss-r",
    "eye-close-l",
    "eye-close-r",
    "eyelid-top-l",
    "eyelid-top-r",
    "eyelid-bottom-l",
    "eyelid-bottom-r",
    "eyelid-bottom2-l",
    "eyelid-bottom2-r",
    "ears-l",
    "ears-r",
    "handwear-l",
    "handwear-r",
    "legwear-l",
    "legwear-r",
    "footwear-l",
    "footwear-r",
];

const GENERATED: [&str; 39] = [
    "trouser-r",
    "trouser-l",
    "hair-shadow",
    "face-shadow",
    "bottomwear-shadow",
    "eyelash-shadow-l",
    "eyelash-shadow-r",
    "eyelash-shut-l",
    "eyelash-shut-r",
    "eyelash-shut-below-l",
    "eyelash-shut-below-r",
    "eyelash-shut-above-l",
    "eyelash-shut-above-r",
    "eye-aperture-l",
    "eye-aperture-r",
    "mouth-cavity",
    "mouth-rim",
    "mouth-teeth",
    "mouth-tongue",
    "mouth-upper",
    "mouth-lower",
    "mouth-under-shadow",
    "mouth-contact-stroke",
    "eyelash-bottom-l",
    "eyelash-bottom-r",
    "eyelid-crease-l",
    "eyelid-crease-r",
    "eyelid-crease-shut-l",
    "eyelid-crease-shut-r",
    "eyelid-smile-l",
    "eyelid-smile-r",
    "blush-l",
    "blush-r",
    "blush-deep-l",
    "blush-deep-r",
    "front-hair-gloss",
    "back-hair-gloss",
    "side-hair-gloss",
    "hair-gloss",
];

const CAST_SHADOW: &str = "-cast-shadow";

/// The shade that hair casts.
pub const HAIR_SHADOW: &str = "hair-shadow";

/// The name of the piece that [`cut::hair`](crate::cut::hair) paints behind the
/// strands, for where they part. Its tag is `back hair`.
pub const HAIR_FILL: &str = "hair fill";

/// Whether it is the gloss on hair, such as `front-hair-gloss`.
#[must_use]
pub fn is_hair_gloss(tag: &str) -> bool {
    tag.ends_with("hair-gloss")
}

/// Every tag but a garment's cast shadow.
pub(crate) fn standard() -> impl Iterator<Item = &'static str> {
    CANONICAL.into_iter().chain(GENERATED)
}

#[must_use]
pub fn is_garment(tag: &str) -> bool {
    matches!(tag, "trouser-l" | "trouser-r") || (tag.contains("wear") && CANONICAL.contains(&tag))
}

#[must_use]
pub fn is_body_garment(tag: &str) -> bool {
    tag.contains("wear") && tag != "eyewear" && CANONICAL.contains(&tag)
}

#[must_use]
pub fn garment_shadow(tag: &str) -> Option<&str> {
    tag.strip_suffix(CAST_SHADOW)
        .filter(|garment| is_garment(garment))
}

/// Of [`GENERATED`], the pieces the rig cuts from a layer rather than
/// paints itself.
const CUT: [&str; 7] = [
    "trouser-l",
    "trouser-r",
    "eyelash-bottom-l",
    "eyelash-bottom-r",
    "mouth-upper",
    "mouth-lower",
    "mouth-rim",
];

/// Whether the rig paints a part named `name` itself, cut from no layer:
/// a shadow, gloss, blush, crease or the mouth's inside, or a copy of one
/// named after it, such as `face-shadow-chest`.
#[must_use]
pub fn is_painted_by_rig(name: &str) -> bool {
    let painted = |name: &str| {
        let tag = norm(name);
        (GENERATED.contains(&tag.as_str()) && !CUT.contains(&tag.as_str()))
            || garment_shadow(&tag).is_some()
    };
    painted(name) || name.match_indices('-').any(|(at, _)| painted(&name[..at]))
}

/// Whether `name` means what is called `own`, also with a dash for each space.
pub(crate) fn means(name: &str, own: &str) -> bool {
    own == name || own.replace(' ', "-") == name
}

pub(crate) fn fold(name: &str) -> String {
    name.split(|c: char| matches!(c, '-' | '_') || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[must_use]
pub fn norm(name: &str) -> String {
    let folded = fold(name);
    if let Some(tag) = standard().find(|tag| fold(tag) == folded) {
        return tag.to_owned();
    }
    if let Some(garment) = folded.strip_suffix(" cast shadow")
        && let Some(tag) = standard().find(|tag| is_garment(tag) && fold(tag) == garment)
    {
        return format!("{tag}{CAST_SHADOW}");
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rig_paints_shadows_and_their_copies_and_cuts_the_rest() {
        for name in [
            "face-shadow",
            "face-shadow-chest",
            "topwear-cast-shadow-front-l",
            "front-hair-gloss",
        ] {
            assert!(is_painted_by_rig(name), "{name}");
        }
        for name in ["face", "neck", "mouth-upper", "trouser-l", "hand-l-front"] {
            assert!(!is_painted_by_rig(name), "{name}");
        }
    }

    #[test]
    fn names_fold_to_their_tag() {
        assert_eq!(norm("Front_Hair"), "front hair");
        assert_eq!(norm("eye gloss  L"), "eye-gloss-l");
        assert_eq!(norm("TROUSER r cast-shadow"), "trouser-r-cast-shadow");
        assert_eq!(norm("Magic Wand"), "magic wand");
    }

    #[test]
    fn shadows_name_their_garment() {
        assert_eq!(garment_shadow("topwear-cast-shadow"), Some("topwear"));
        assert_eq!(garment_shadow("face-cast-shadow"), None);
    }
}
