//! The rules that turn a field's draft into a committed value, kept apart
//! from the elements so tests reach them.

/// What leaving a draft does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Commit<T> {
    /// Tell the owner about this value.
    Report(T),
    /// Put the owner's value back and say nothing.
    Revert,
}

/// A changed, non-blank text commits trimmed, as the web's `TextField`.
pub fn commit_text(draft: &str, committed: &str) -> Commit<String> {
    let trimmed = draft.trim();
    if trimmed.is_empty() || draft == committed {
        Commit::Revert
    } else {
        Commit::Report(trimmed.to_owned())
    }
}

/// What a number field accepts.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NumberRules {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub integer: bool,
}

/// The number `draft` spells if the rules accept it.
pub fn parse_number(draft: &str, rules: NumberRules) -> Option<f64> {
    let draft = draft.trim();
    if draft.is_empty() {
        return None;
    }
    let next: f64 = draft.parse().ok()?;
    let accepted = next.is_finite()
        && (!rules.integer || next.fract() == 0.0)
        && rules.min.is_none_or(|min| next >= min)
        && rules.max.is_none_or(|max| next <= max);
    accepted.then_some(next)
}

/// A valid number that differs from the owner's commits; anything else
/// reverts, so a blur with no change reports nothing.
pub fn commit_number(draft: &str, value: f64, rules: NumberRules) -> Commit<f64> {
    match parse_number(draft, rules) {
        Some(next) if next != value => Commit::Report(next),
        _ => Commit::Revert,
    }
}

/// `from` moved `steps` steps of `step`, onto a multiple of `step` from
/// the minimum, or from zero without one, and within the bounds, as an
/// HTML number input's `stepUp`.
pub fn stepped(from: f64, steps: f64, step: f64, rules: NumberRules) -> f64 {
    let base = rules.min.unwrap_or(0.0);
    let next = base + ((from + steps * step - base) / step).round() * step;
    let next = rules.max.map_or(next, |max| {
        if next > max {
            // The largest multiple at or below the maximum.
            base + ((max - base) / step).floor() * step
        } else {
            next
        }
    });
    rules.min.map_or(next, |min| next.max(min))
}

/// How a number field shows `value`: three decimals at most, as the web's
/// `round`.
pub fn format_number(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    // JavaScript prints negative zero as "0".
    if rounded == 0.0 {
        return "0".to_owned();
    }
    rounded.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANY: NumberRules = NumberRules {
        min: None,
        max: None,
        integer: false,
    };

    #[test]
    fn a_text_commits_when_it_changed_and_is_not_blank() {
        assert_eq!(commit_text(" arm ", "head"), Commit::Report("arm".into()));
        assert_eq!(commit_text("head", "head"), Commit::Revert);
        assert_eq!(commit_text("   ", "head"), Commit::Revert);
        assert_eq!(commit_text("", "head"), Commit::Revert);
    }

    #[test]
    fn numbers_parse_as_the_web_reads_them() {
        assert_eq!(parse_number(" 1.5 ", ANY), Some(1.5));
        assert_eq!(parse_number("-.5", ANY), Some(-0.5));
        assert_eq!(parse_number("1e3", ANY), Some(1000.0));
        assert_eq!(parse_number("", ANY), None);
        assert_eq!(parse_number("abc", ANY), None);
        assert_eq!(parse_number("inf", ANY), None);
        assert_eq!(parse_number("NaN", ANY), None);
    }

    #[test]
    fn rules_bound_and_round_numbers() {
        let grid = NumberRules {
            min: Some(2.0),
            max: Some(128.0),
            integer: true,
        };
        assert_eq!(parse_number("2", grid), Some(2.0));
        assert_eq!(parse_number("128", grid), Some(128.0));
        assert_eq!(parse_number("1", grid), None);
        assert_eq!(parse_number("129", grid), None);
        assert_eq!(parse_number("4.5", grid), None);
    }

    #[test]
    fn only_a_valid_change_commits() {
        assert_eq!(commit_number("3", 2.0, ANY), Commit::Report(3.0));
        assert_eq!(commit_number("2", 2.0, ANY), Commit::Revert);
        assert_eq!(commit_number("2.000", 2.0, ANY), Commit::Revert);
        assert_eq!(commit_number("x", 2.0, ANY), Commit::Revert);
    }

    #[test]
    fn a_step_lands_on_its_multiples_within_the_bounds() {
        assert_eq!(stepped(0.5, 1.0, 0.25, ANY), 0.75);
        assert_eq!(stepped(0.6, 1.0, 0.25, ANY), 0.75, "off the grid snaps");
        assert_eq!(stepped(0.5, -3.0, 0.25, ANY), -0.25);
        let weight = NumberRules {
            min: Some(0.0),
            max: Some(1.0),
            integer: false,
        };
        assert_eq!(stepped(0.9, 10.0, 0.1, weight), 1.0);
        assert_eq!(stepped(0.1, -10.0, 0.1, weight), 0.0);
        let odd = NumberRules {
            min: Some(1.0),
            max: Some(10.0),
            integer: true,
        };
        assert_eq!(
            stepped(1.0, 1.0, 2.0, odd),
            3.0,
            "multiples count from the minimum"
        );
        assert_eq!(stepped(9.0, 1.0, 2.0, odd), 9.0, "11 is past the maximum");
    }

    #[test]
    fn numbers_show_three_decimals_at_most() {
        assert_eq!(format_number(1.23456), "1.235");
        assert_eq!(format_number(12.0), "12");
        assert_eq!(format_number(-0.0001), "0");
        assert_eq!(format_number(-2.5), "-2.5");
    }
}
