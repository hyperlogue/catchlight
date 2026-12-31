use std::fmt;
use std::str::FromStr;

/// A step that [`Character::without`](crate::Character::without) leaves out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    NeckShadow,
    FarEar,
    BackHair,
    Blush,
    ShutLash,
    ArmOrder,
    HairStrands,
    HairShadow,
    HairGloss,
    Cloth,
    Visemes,
    Emotions,
    Thinning,
    Tuning,
}

impl Step {
    /// In the order they are taken.
    pub const ALL: [Self; 14] = [
        Self::NeckShadow,
        Self::FarEar,
        Self::BackHair,
        Self::Blush,
        Self::ShutLash,
        Self::ArmOrder,
        Self::HairStrands,
        Self::HairShadow,
        Self::HairGloss,
        Self::Cloth,
        Self::Visemes,
        Self::Emotions,
        Self::Thinning,
        Self::Tuning,
    ];

    const fn described(self) -> (&'static str, &'static str) {
        match self {
            Self::NeckShadow => (
                "neck-shadow",
                "let the chin's shadow on the neck follow the jaw",
            ),
            Self::FarEar => ("far-ear", "paint the ear that a turned head hides"),
            Self::BackHair => ("back-hair", "paint back hair where other pieces hide it"),
            Self::Blush => ("blush", "give a face drawn without a blush one to show"),
            Self::ShutLash => ("shut-lash", "paint the lash and crease of a shut eye"),
            Self::ArmOrder => ("arm-order", "let the arms pass in front of the body"),
            Self::HairStrands => ("hair-strands", "cut the hair into strands that swing"),
            Self::HairShadow => ("hair-shadow", "let the shade the hair casts go with it"),
            Self::HairGloss => ("hair-gloss", "let the gloss slide over the front hair"),
            Self::Cloth => ("cloth", "let loose cloth swing where a map marks it"),
            Self::Visemes => ("visemes", "write the mouth shapes of speech"),
            Self::Emotions => ("emotions", "write the standard emotions"),
            Self::Thinning => ("thinning", "drop the vertices no motion needs"),
            Self::Tuning => ("tuning", "add a Project's choices, such as hair swing"),
        }
    }

    /// What [`FromStr`] reads and [`Display`](fmt::Display) writes.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.described().0
    }

    /// What it does, in one line.
    #[must_use]
    pub const fn description(self) -> &'static str {
        self.described().1
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl FromStr for Step {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        let mut steps = Self::ALL.into_iter();
        steps.find(|step| step.name() == name).ok_or_else(|| {
            let known = Self::ALL.map(Self::name).join(", ");
            format!("there is no step {name:?}, only {known}")
        })
    }
}

/// The steps a caller left out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut([bool; Step::ALL.len()]);

impl LeftOut {
    pub const fn add(&mut self, step: Step) {
        self.0[step as usize] = true;
    }

    pub const fn has(&self, step: Step) -> bool {
        self.0[step as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_is_read_by_the_name_it_is_written_with() {
        for (at, step) in Step::ALL.into_iter().enumerate() {
            assert_eq!(step as usize, at);
            assert_eq!(step.to_string().parse(), Ok(step));
        }
        let error = "face".parse::<Step>().unwrap_err();
        assert!(error.contains("no step \"face\"") && error.contains("hair-strands"));
    }
}
