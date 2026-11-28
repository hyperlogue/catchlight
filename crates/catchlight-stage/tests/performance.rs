#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use catchlight_core::{ModelFormat, ParamId, load_model};
use catchlight_extension_animations::LiveInputs;
use catchlight_extension_humanoid::authoring::{ControlNames, map};
use catchlight_stage::performance::Performance;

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
    let mut performance = Performance::new(model, 256, 384).unwrap();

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
