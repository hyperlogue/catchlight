//! A render thread waits on a replica's scene until a frame is wanted.

mod common;

use std::time::Duration;

use catchlight_editor_protocol::Camera;

use common::{Bench, add_param, gated};

#[test]
fn a_render_thread_wakes_when_the_ui_poses_and_sleeps_otherwise() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let session = bench.workbench.new_session().unwrap();
    let param = add_param(&mut bench.workbench, session);
    let scene = bench.workbench.replica(session).unwrap().scene().clone();

    assert!(
        scene.wait_for_frame(Duration::ZERO).is_some(),
        "a new scene wants its first frame"
    );
    assert!(
        scene.wait_for_frame(Duration::from_millis(10)).is_none(),
        "nothing changed since"
    );

    let render = std::thread::spawn({
        let scene = scene.clone();
        move || {
            let frame = scene.wait_for_frame(Duration::from_secs(20)).unwrap();
            frame.camera().height
        }
    });
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_camera(Camera {
        center: [0.0, 0.0],
        height: 640.0,
    });
    assert_eq!(render.join().unwrap(), 640.0);

    replica.set_param(&param, 0.5);
    let mut frame = scene.wait_for_frame(Duration::ZERO).unwrap();
    frame.set_moving(true);
    drop(frame);
    assert!(
        scene.wait_for_frame(Duration::ZERO).is_some(),
        "a moving puppet keeps drawing"
    );
}
