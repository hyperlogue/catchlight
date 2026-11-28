#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test aborts on a broken fixture"
)]

//! The tracker against `MediaPipe`'s own face landmarker on its sample
//! portraits. `fixtures/mediapipe.json` holds what `mediapipe` 0.10 returns
//! for each, in image mode with one face.

use catchlight_extension_humanoid::ARKIT_BLEND_SHAPES;
use catchlight_tracking::{Face, FaceTracker, Frame};
use glam::Mat3;

const SAMPLES: &str = "CATCHLIGHT_TRACKING_SAMPLES";

fn sample(name: &str) -> image::RgbImage {
    let dir = std::env::var(SAMPLES).expect("CATCHLIGHT_TRACKING_SAMPLES names the samples");
    image::open(format!("{dir}/{name}"))
        .expect("the sample decodes")
        .to_rgb8()
}

fn track(tracker: &mut FaceTracker, image: &image::RgbImage, seconds: f64) -> Option<Face> {
    let frame = Frame::new(image.width(), image.height(), image).unwrap();
    tracker.track(&frame, seconds).unwrap()
}

#[test]
fn a_frame_without_a_face_tracks_nothing() {
    let mut tracker = FaceTracker::new().unwrap();
    let black = image::RgbImage::new(320, 240);
    assert_eq!(track(&mut tracker, &black, 0.0), None);
}

#[test]
#[ignore = "needs portrait.jpg, portrait_rotated.jpg and business-person.png from \
            https://storage.googleapis.com/mediapipe-assets/ in $CATCHLIGHT_TRACKING_SAMPLES"]
fn blend_shapes_and_head_pose_match_mediapipe() {
    let reference: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/mediapipe.json")).unwrap();
    let mut tracker = FaceTracker::new().unwrap();
    for (name, want) in reference.as_object().unwrap() {
        tracker.reset();
        let face = track(&mut tracker, &sample(name), 0.0).expect("the portrait has a face");

        for (shape, want) in want["blend_shapes"].as_object().unwrap() {
            let want = want.as_f64().unwrap() as f32;
            let got = face.blend_shape(shape);
            assert!(
                (got - want).abs() < 0.02,
                "{name}: {shape} is {got}, not {want}"
            );
        }
        assert_eq!(face.blend_shape("tongueOut"), 0.0);
        assert_eq!(face.blend_shapes.len(), ARKIT_BLEND_SHAPES.len());

        let cell = |row: usize, col: usize| want["matrix"][row][col].as_f64().unwrap() as f32;
        let rotation =
            Mat3::from_cols_array_2d(&[0, 1, 2].map(|col| [0, 1, 2].map(|row| cell(row, col))));
        let head = face.head.expect("the portrait's head has a pose");
        // MediaPipe stretches depth by the frame's aspect as a face rolls
        // toward lying sideways, so a rolled head agrees less closely.
        let upright = head.roll().abs() < 0.5;
        let tolerance = if upright { 0.01 } else { 0.1 };
        assert!(
            head.rotation.abs_diff_eq(rotation, tolerance),
            "{name}: turned {:?}, not {rotation:?}",
            head.rotation
        );
        let distance = (head.translation.z - cell(2, 3)).abs();
        assert!(
            distance < if upright { 0.5 } else { 3.0 },
            "{name}: {distance} cm off in depth"
        );
    }
}

#[test]
#[ignore = "needs portrait.jpg from https://storage.googleapis.com/mediapipe-assets/ in \
            $CATCHLIGHT_TRACKING_SAMPLES"]
fn a_lost_face_is_found_again() {
    let portrait = sample("portrait.jpg");
    let black = image::RgbImage::new(portrait.width(), portrait.height());
    let mut tracker = FaceTracker::new().unwrap();

    let first = track(&mut tracker, &portrait, 0.0).unwrap();
    let followed = track(&mut tracker, &portrait, 1.0 / 30.0).unwrap();
    let drift = first
        .landmarks
        .iter()
        .zip(&followed.landmarks)
        .map(|(a, b)| (*a - *b).truncate().length())
        .fold(0.0, f32::max);
    assert!(drift < 2.0, "following a still face moved it {drift} px");

    assert_eq!(track(&mut tracker, &black, 2.0 / 30.0), None);
    assert!(track(&mut tracker, &portrait, 3.0 / 30.0).is_some());
}
