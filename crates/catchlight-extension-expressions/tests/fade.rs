//! Expressions easing in and out.

use catchlight_extension_expressions::{Fades, Weights};

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn an_expression_eases_to_its_weight_and_stays() {
    let mut fades = Fades::default();
    fades.show("happy", 0.8, 0.4, None);
    assert!(close(fades.weight("happy"), 0.0));
    assert!(fades.step(0.2));
    assert!(
        close(fades.weight("happy"), 0.4),
        "halfway in time and in weight"
    );
    assert!(fades.step(0.1));
    assert!(fades.weight("happy") > 0.6, "slowing as it arrives");
    assert!(!fades.step(0.5), "arrived, with nothing left to do");
    assert!(close(fades.weight("happy"), 0.8));
    assert!(!fades.is_empty());
}

#[test]
fn showing_another_eases_the_first_out_from_where_it_was() {
    let mut fades = Fades::default();
    fades.show("happy", 1.0, 0.4, None);
    fades.step(0.2);
    fades.show("sad", 1.0, 0.4, None);
    assert!(
        close(fades.weight("happy"), 0.5),
        "no jump as it turns back"
    );
    fades.step(0.2);
    assert!(close(fades.weight("happy"), 0.25));
    assert!(close(fades.weight("sad"), 0.5));
    assert!(!fades.step(0.2));
    assert!(close(fades.weight("happy"), 0.0));
    assert!(close(fades.weight("sad"), 1.0));

    fades.clear(0.0);
    assert!(fades.is_empty());
}

#[test]
fn a_held_expression_eases_out_by_itself() {
    let mut fades = Fades::default();
    fades.show("surprised", 1.0, 0.2, Some(1.0));
    assert!(fades.step(0.2));
    assert!(close(fades.weight("surprised"), 1.0));
    assert!(fades.step(0.9), "still waiting to ease out");
    assert!(close(fades.weight("surprised"), 1.0));
    assert!(fades.step(0.2));
    assert!(
        close(fades.weight("surprised"), 0.5),
        "0.1 s into the ease out"
    );
    assert!(!fades.step(0.1));
    assert!(fades.is_empty());
}

#[test]
fn a_fade_raises_a_weight_and_never_lowers_one() {
    let mut fades = Fades::default();
    fades.show("happy", 0.5, 0.0, None);
    fades.show("angry", f32::NAN, 0.0, None);
    assert!(
        close(fades.weight("happy"), 0.5),
        "a NaN weight changes nothing"
    );

    let mut weights: Weights = [("happy", 0.2), ("sad", 0.3)].into_iter().collect();
    fades.raise(&mut weights);
    assert_eq!(weights.get("happy"), Some(0.5));
    assert_eq!(weights.get("sad"), Some(0.3));

    let mut weights: Weights = std::iter::once(("happy", 0.9)).collect();
    fades.raise(&mut weights);
    assert_eq!(weights.get("happy"), Some(0.9));
}
