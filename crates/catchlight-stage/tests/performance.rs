#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::{ModelFormat, ParamId, load_model};
use catchlight_extension_animations::LiveInputs;
use catchlight_extension_humanoid::authoring::{ControlNames, map};
use catchlight_stage::obs::Gpu;
use catchlight_stage::performance::Performance;
use catchlight_stage::preview::Preview;

fn gpu() -> Gpu {
    pollster::block_on(Gpu::open()).unwrap()
}

fn lan() -> catchlight_core::Model {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/models/lan.clm");
    load_model(&std::fs::read(path).unwrap(), ModelFormat::Clm).unwrap()
}

fn drawn(performance: &mut Performance, inputs: &LiveInputs) -> Vec<u8> {
    let mut pixels = Vec::new();
    performance.draw(1.0 / 60.0, inputs).unwrap();
    performance.read(&mut pixels).unwrap();
    pixels
}

#[test]
fn a_live_control_moves_the_drawn_puppet() {
    let mut model = lan();
    let yaw = ParamId::new("head_yaw").unwrap();
    map(
        &mut model,
        "head_yaw",
        &yaw,
        None,
        ControlNames::StandardOnly,
    )
    .unwrap();
    let gpu = gpu();
    let mut performance = Performance::new(model, &gpu.device, &gpu.queue, 256, 384).unwrap();

    let rest = drawn(&mut performance, &LiveInputs::default());
    assert_eq!(rest.len(), 256 * 384 * 4);
    // The model at rest fills the frame's height and leaves its corners clear.
    assert_eq!(rest[3], 0);
    assert!(rest.as_chunks::<4>().0.iter().any(|px| px[3] == 255));

    let mut inputs = LiveInputs::default();
    inputs.controls.set("head_yaw", 1.0);
    let turned = drawn(&mut performance, &inputs);
    assert_ne!(rest, turned);
}

#[test]
fn a_preview_is_the_frame_scaled_down_with_straight_alpha_and_blue_first() {
    let gpu = gpu();
    let mut performance = Performance::new(lan(), &gpu.device, &gpu.queue, 256, 384).unwrap();
    let frame = drawn(&mut performance, &LiveInputs::default());
    let (device, queue) = performance.gpu();
    let preview = Preview::new(device, queue, 128, 192);
    let small = preview.capture(performance.target()).unwrap();
    assert_eq!(small.len(), 128 * 192 * 4);

    // A flat patch of Lan's lilac cardigan, where scaling changes nothing:
    // more blue than green, and the same colour four pixels around.
    let at = |x: usize, y: usize| frame.as_chunks::<4>().0[y * 256 + x];
    let flat = |x: usize, y: usize| {
        let [r, g, b, a] = at(x, y);
        a == 255
            && b > g.saturating_add(20)
            && [(4, 0), (0, 4), (4, 4)].iter().all(|&(dx, dy)| {
                [at(x - dx, y - dy), at(x + dx, y + dy)]
                    .iter()
                    .all(|n| n[3] == 255 && n[0].abs_diff(r) < 6 && n[2].abs_diff(b) < 6)
            })
    };
    let (x, y) = (8..376)
        .flat_map(|y| (8..248).map(move |x| (x, y)))
        .find(|&(x, y)| flat(x, y))
        .expect("the cardigan has a flat patch");
    let [r, _, b, _] = at(x, y);
    let [first, _, third, alpha] = small.as_chunks::<4>().0[(y / 2) * 128 + x / 2];
    assert_eq!(alpha, 255);
    assert!(
        first.abs_diff(b) < 24 && third.abs_diff(r) < 24,
        "blue leads: {first} then {third}, from red {r} and blue {b}"
    );
    // The frame's corner is clear in both.
    assert_eq!(small[3], 0);
}
