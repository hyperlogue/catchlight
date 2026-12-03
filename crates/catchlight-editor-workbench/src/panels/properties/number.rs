//! What a number field accepts when it commits (`NumberField` in
//! `controls.tsx`, `NumberInput` in `inspector.tsx`).

/// A number field's limits.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NumberRule {
    pub min: Option<f32>,
    pub max: Option<f32>,
    /// Whole numbers only.
    pub integer: bool,
}

impl NumberRule {
    pub const ANY: Self = Self {
        min: None,
        max: None,
        integer: false,
    };

    /// Opacity, a mask threshold and colour channels.
    pub const UNIT: Self = Self::between(0.0, 1.0);

    #[must_use]
    pub const fn between(min: f32, max: f32) -> Self {
        Self {
            min: Some(min),
            max: Some(max),
            integer: false,
        }
    }

    #[must_use]
    pub const fn at_least(min: f32) -> Self {
        Self {
            min: Some(min),
            max: None,
            integer: false,
        }
    }

    #[must_use]
    pub const fn whole(min: f32, max: f32) -> Self {
        Self {
            min: Some(min),
            max: Some(max),
            integer: true,
        }
    }

    /// The value `text` commits over `current`, or `None` when it is no
    /// edit: blank, not a number, outside the limits, or the value already
    /// held or shown.
    #[must_use]
    pub fn accept(self, text: &str, current: f32) -> Option<f32> {
        let next = parse(text)?;
        if self.integer && next.fract() != 0.0 {
            return None;
        }
        if self.min.is_some_and(|min| next < f64::from(min))
            || self.max.is_some_and(|max| next > f64::from(max))
        {
            return None;
        }
        let current = f64::from(current);
        if next == current || next == rounded(current) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a field's value is an f32 in the model"
        )]
        Some(next as f32)
    }

    /// Whether `text` would be refused as it stands, so a field can mark it.
    #[must_use]
    pub fn invalid(self, text: &str) -> bool {
        parse(text).is_none_or(|next| {
            (self.integer && next.fract() != 0.0)
                || self.min.is_some_and(|min| next < f64::from(min))
                || self.max.is_some_and(|max| next > f64::from(max))
        })
    }
}

fn parse(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<f64>().ok().filter(|next| next.is_finite())
}

/// Three decimals, as every field shows its value (`round` in
/// `controls.tsx`).
fn rounded(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// A value as a field shows it: at most three decimals.
#[must_use]
pub fn shown(value: f32) -> String {
    let value = rounded(f64::from(value));
    // `-0` reads as a sign error.
    let value = if value == 0.0 { 0.0 } else { value };
    format!("{value}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_takes_only_a_changed_number_within_its_limits() {
        let rule = NumberRule::between(0.0, 1.0);
        assert_eq!(rule.accept("0.25", 0.5), Some(0.25));
        assert_eq!(rule.accept(" 0.5 ", 0.5), None, "unchanged");
        assert_eq!(rule.accept("", 0.5), None);
        assert_eq!(rule.accept("half", 0.5), None);
        assert_eq!(rule.accept("1.5", 0.5), None);
        assert_eq!(rule.accept("inf", 0.5), None);
        assert_eq!(
            NumberRule::ANY.accept("0.123", 0.123_4),
            None,
            "the shown value"
        );
        assert_eq!(NumberRule::whole(0.0, 9.0).accept("2.5", 1.0), None);
        assert_eq!(NumberRule::whole(0.0, 9.0).accept("2", 1.0), Some(2.0));
    }

    #[test]
    fn a_value_shows_three_decimals_at_most() {
        assert_eq!(shown(0.5), "0.5");
        assert_eq!(shown(1.0), "1");
        assert_eq!(shown(0.123_456), "0.123");
        assert_eq!(shown(-0.000_1), "0");
    }
}
