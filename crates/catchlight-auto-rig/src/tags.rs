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

const GENERATED: [&str; 29] = [
    "trouser-r",
    "trouser-l",
    "hair-shadow",
    "face-shadow",
    "bottomwear-shadow",
    "eyelash-shadow-l",
    "eyelash-shadow-r",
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
