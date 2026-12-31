//! A character that looks about and blinks without being tracked.

use catchlight_core::Vec2;
use catchlight_extension_humanoid::{Blink, ControlValues, Gaze, HeadGaze, Humanoid};

fn posed(gaze: &Gaze) -> ControlValues {
    let mut controls = ControlValues::new();
    gaze.pose(&Humanoid::default(), &mut controls);
    controls
}

/// A model whose eyes hold their aim.
fn aiming() -> Humanoid {
    let mut humanoid = Humanoid::default();
    humanoid.set_head_gaze(Some(HeadGaze {
        yaw: [-0.5, 0.5],
        pitch: [-0.3, 0.3],
    }));
    humanoid
}

#[test]
fn the_eyes_dart_to_a_point_and_the_head_follows_part_of_the_way() {
    let mut gaze = Gaze::default();
    assert!(gaze.is_ahead());
    assert!(posed(&gaze).is_empty());

    gaze.look(Some(Vec2::new(1.0, -0.5)));
    assert!(gaze.step(0.06));
    let early = posed(&gaze);
    let eye = early.get("eye_left_gaze_x").unwrap();
    let head = early.get("head_yaw").unwrap();
    assert!(eye > 0.6, "the eyes are most of the way: {eye}");
    assert!(head < 0.15, "the head has barely started: {head}");
    assert_eq!(early.get("eye_right_gaze_x"), Some(eye));

    while gaze.step(1.0 / 60.0) {}
    let there = posed(&gaze);
    assert_eq!(there.get("eye_right_gaze_x"), Some(1.0));
    assert_eq!(there.get("eye_left_gaze_y"), Some(-0.5));
    assert!(there.get("head_yaw").unwrap() < 0.5);
    assert!(there.get("head_pitch").unwrap() < 0.0);
}

#[test]
fn eyes_that_hold_their_aim_look_no_farther_than_30_degrees_after_a_point() {
    let mut gaze = Gaze::default();
    gaze.look(Some(Vec2::new(1.0, -0.5)));
    while gaze.step(1.0 / 60.0) {}
    let mut there = ControlValues::new();
    gaze.pose(&aiming(), &mut there);
    let degrees = |name| (there.get(name).unwrap() * HeadGaze::FULL).round();
    assert_eq!(degrees("eye_left_gaze_x"), 30.0);
    assert_eq!(degrees("eye_right_gaze_y"), -15.0);
    for name in ["head_yaw", "head_pitch"] {
        assert_eq!(there.get(name), posed(&gaze).get(name), "{name}");
    }
}

#[test]
fn the_head_turns_as_far_after_the_eyes_as_it_is_told() {
    let turned = |amount: Option<f32>| {
        let mut gaze = Gaze::default();
        if let Some(amount) = amount {
            gaze.set_head_turn(amount);
        }
        gaze.look(Some(Vec2::new(1.0, -1.0)));
        while gaze.step(1.0 / 60.0) {}
        let there = posed(&gaze);
        assert_eq!(
            there.get("eye_left_gaze_x"),
            Some(1.0),
            "the eyes turn as far"
        );
        (
            there.get("head_yaw").unwrap(),
            there.get("head_pitch").unwrap(),
        )
    };
    let (yaw, pitch) = turned(None);
    assert_eq!(turned(Some(1.0)), (yaw, pitch));
    assert_eq!(turned(Some(f32::NAN)), (yaw, pitch));
    let (more_yaw, more_pitch) = turned(Some(1.5));
    assert!((more_yaw - yaw * 1.5).abs() < 1e-6 && (more_pitch - pitch * 1.5).abs() < 1e-6);
    assert_eq!(turned(Some(0.0)), (0.0, 0.0));
    assert_eq!(turned(Some(-2.0)), (0.0, 0.0));
    assert_eq!(
        turned(Some(100.0)),
        (1.0, -1.0),
        "no further than the head goes"
    );
}

#[test]
fn looking_ahead_again_eases_back_and_then_gives_nothing() {
    let mut gaze = Gaze::default();
    gaze.look(Some(Vec2::new(5.0, f32::NAN)));
    while gaze.step(1.0 / 60.0) {}
    assert_eq!(posed(&gaze).get("eye_left_gaze_x"), Some(1.0), "clamped");
    assert_eq!(posed(&gaze).get("eye_left_gaze_y"), Some(0.0));

    gaze.look(None);
    assert!(!gaze.is_ahead());
    assert!(gaze.step(1.0 / 60.0));
    assert!(posed(&gaze).get("eye_left_gaze_x").unwrap() < 1.0);
    while gaze.step(1.0 / 60.0) {}
    assert!(gaze.is_ahead());
    assert!(posed(&gaze).is_empty());
}

#[test]
fn a_gaze_and_a_blink_leave_alone_what_already_has_a_value() {
    let mut gaze = Gaze::default();
    gaze.look(Some(Vec2::ONE));
    gaze.step(1.0);
    let mut controls: ControlValues = [("head_yaw", -0.2), ("eye_left_open", 0.5)]
        .into_iter()
        .collect();
    gaze.pose(&Humanoid::default(), &mut controls);
    assert_eq!(controls.get("head_yaw"), Some(-0.2));
    assert!(controls.get("head_pitch").unwrap() > 0.0);

    let mut blink = Blink::new(1);
    while blink.closure() < 0.5 {
        blink.step(0.01);
    }
    blink.pose(&mut controls);
    assert_eq!(controls.get("eye_left_open"), Some(0.5));
    assert!(controls.get("eye_right_open").unwrap() <= -0.5);
}

#[test]
fn a_blink_shuts_and_opens_within_a_moment_at_uneven_intervals() {
    let mut blink = Blink::new(7);
    let mut controls = ControlValues::new();
    blink.pose(&mut controls);
    assert!(controls.is_empty(), "open eyes are left alone");

    let step = 0.005;
    let (mut starts, mut shut, mut time, mut was_open) = (Vec::new(), 0.0_f32, 0.0_f32, true);
    let mut longest = 0.0_f32;
    let mut began = 0.0;
    while time < 120.0 {
        blink.step(step);
        time += step;
        let open = blink.closure() == 0.0;
        if was_open && !open {
            starts.push(time);
            began = time;
        }
        if !was_open && open {
            longest = longest.max(time - began);
        }
        shut = shut.max(blink.closure());
        was_open = open;
    }
    assert!(shut > 0.9, "the lids meet: {shut}");
    assert!(longest < 0.4, "a blink is over in a moment: {longest}");
    let waits: Vec<f32> = starts.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(waits.len() > 15, "{} blinks in two minutes", starts.len());
    let (least, most) = waits
        .iter()
        .fold((f32::MAX, 0.0_f32), |(lo, hi), w| (lo.min(*w), hi.max(*w)));
    assert!(least > 1.5 && most < 6.5, "{least}..{most}");
    assert!(most - least > 1.0, "the intervals vary: {least}..{most}");
    assert_ne!(Blink::new(7), Blink::new(8));
}

#[test]
fn the_lids_ease_shut_stay_there_and_open_more_slowly() {
    let step = 0.001;
    let shut: Vec<f32> = (0..400)
        .map(|n| Blink::shut_after(n as f32 * step))
        .collect();
    let first = shut.iter().position(|c| *c == 1.0).unwrap();
    let last = shut.iter().rposition(|c| *c == 1.0).unwrap();
    let held = (last - first) as f32 * step;
    assert!(held >= 0.03, "shut for {held} s");
    let closing = first as f32 * step;
    let opening = Blink::SECONDS - last as f32 * step;
    assert!(opening > closing, "{closing} s to shut, {opening} to open");

    let frame = 1.0 / 60.0;
    for n in 0..first {
        let to = n as f32 * step;
        let moved = Blink::shut_after(to) - Blink::shut_after(to - frame);
        assert!(moved <= 0.35, "{moved} in the frame before {to} s");
    }
    for outside in [-0.1, 0.0, Blink::SECONDS, 1.0, f32::NAN] {
        assert_eq!(Blink::shut_after(outside), 0.0, "{outside}");
    }
}

#[test]
fn characters_seeded_by_a_count_do_not_blink_together() {
    let first_blink = |seed| {
        let mut blink = Blink::new(seed);
        let mut waited = 0.0_f32;
        while blink.closure() == 0.0 {
            blink.step(0.01);
            waited += 0.01;
        }
        waited
    };
    let firsts: Vec<f32> = (1..=8).map(first_blink).collect();
    for (at, first) in firsts.iter().enumerate() {
        for other in &firsts[at + 1..] {
            assert!((first - other).abs() > 0.05, "{firsts:?}");
        }
    }
    let (least, most) = firsts
        .iter()
        .fold((f32::MAX, 0.0_f32), |(lo, hi), w| (lo.min(*w), hi.max(*w)));
    assert!(
        most - least > 2.0,
        "the first blinks spread out: {firsts:?}"
    );
}

#[test]
fn a_tracked_gaze_counts_from_the_drawing_where_the_eyes_hold_their_aim() {
    let aimed = |humanoid: &Humanoid, seen: &[(&'static str, f32)]| {
        let mut controls: ControlValues = seen.iter().copied().collect();
        humanoid.aim_tracked(&mut controls);
        controls
    };
    // A head turned to its left and up under eyes that stay on the camera.
    let seen = [
        ("eye_left_gaze_x", -0.5),
        ("eye_right_gaze_x", -0.5),
        ("eye_right_gaze_y", -0.25),
        ("head_pitch", 0.25),
        ("head_yaw", 0.5),
    ];
    let fixed = Humanoid::default();
    assert_eq!(aimed(&fixed, &seen), seen.into_iter().collect());

    let humanoid = aiming();
    let on_camera = [
        ("eye_left_gaze_x", 0.0),
        ("eye_right_gaze_x", 0.0),
        ("eye_right_gaze_y", 0.0),
        ("head_pitch", 0.25),
        ("head_yaw", 0.5),
    ];
    assert_eq!(aimed(&humanoid, &seen), on_camera.into_iter().collect());
    // Its half turn and half look, 15 degrees each, make 30.
    let aside = aimed(&humanoid, &[("eye_left_gaze_x", 0.5), ("head_yaw", 0.5)]);
    let gaze = aside.get("eye_left_gaze_x").unwrap();
    assert!((gaze * HeadGaze::FULL - 30.0).abs() < 1e-4, "{gaze}");
    // Without a gaze there is nothing to change.
    let seen = [("head_yaw", 0.5)];
    assert_eq!(aimed(&humanoid, &seen), seen.into_iter().collect());
}
