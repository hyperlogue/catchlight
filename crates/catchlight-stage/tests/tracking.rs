use std::time::{Duration, Instant};

use catchlight_stage::camera::{Frames, RgbFrame};
use catchlight_stage::show::SharedInputs;
use catchlight_stage::tracking::{Status, Tracking};

/// The same picture over and over, at a camera's pace, `count` times.
struct Still {
    picture: RgbFrame,
    left: usize,
}

impl Frames for Still {
    fn next(&mut self, frame: &mut RgbFrame) -> Result<Option<()>, String> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        std::thread::sleep(Duration::from_millis(10));
        frame.clone_from(&self.picture);
        Ok(Some(()))
    }
}

fn wait_for(tracking: &Tracking, wanted: impl Fn(&Status) -> bool) -> Status {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = tracking.status();
        if wanted(&status) || Instant::now() > deadline {
            return status;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn frames_without_a_face_say_so_and_pose_nothing() {
    let inputs = SharedInputs::default();
    let picture = RgbFrame {
        width: 320,
        height: 240,
        pixels: vec![0; 320 * 240 * 3],
    };
    let tracking = Tracking::start(
        move || Ok(Still { picture, left: 50 }),
        SharedInputs::clone(&inputs),
        true,
    );
    assert_eq!(
        wait_for(&tracking, |s| *s != Status::Starting),
        Status::NoFace
    );
    assert_eq!(
        wait_for(&tracking, |s| *s == Status::Stopped),
        Status::Stopped
    );
    assert!(inputs.lock().unwrap().controls.is_empty());
}

#[test]
fn a_source_that_cannot_open_fails_with_its_reason() {
    let tracking = Tracking::start(
        || Err::<Still, _>("no camera".to_owned()),
        SharedInputs::default(),
        true,
    );
    let status = wait_for(&tracking, |s| matches!(s, Status::Failed(_)));
    assert_eq!(status, Status::Failed("no camera".into()));
}

#[test]
#[ignore = "needs portrait.jpg from https://storage.googleapis.com/mediapipe-assets/ in \
            $CATCHLIGHT_TRACKING_SAMPLES"]
fn a_face_in_the_frames_poses_the_show_until_tracking_stops() {
    let dir = std::env::var("CATCHLIGHT_TRACKING_SAMPLES").expect("the samples are named");
    let portrait = image::open(format!("{dir}/portrait.jpg"))
        .unwrap()
        .to_rgb8();
    let picture = RgbFrame {
        width: portrait.width(),
        height: portrait.height(),
        pixels: portrait.into_raw(),
    };
    let inputs = SharedInputs::default();
    let tracking = Tracking::start(
        move || {
            Ok(Still {
                picture,
                left: usize::MAX,
            })
        },
        SharedInputs::clone(&inputs),
        true,
    );
    assert_eq!(
        wait_for(&tracking, |s| *s == Status::Tracking),
        Status::Tracking
    );
    // The portrait smiles broadly.
    let smile = inputs.lock().unwrap().controls.get("mouth_smile");
    assert!(
        smile.is_some_and(|smile| smile > 0.5),
        "the smile reads {smile:?}"
    );

    drop(tracking);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !inputs.lock().unwrap().controls.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(inputs.lock().unwrap().controls.is_empty());
}
