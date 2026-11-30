#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

use std::path::Path;

use catchlight_extension_animations::{Animations, Clip};
use catchlight_player_wasm::Playback;

fn lan() -> Playback {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/lan.clm");
    Playback::from_clm(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_file_is_posed_and_measured_without_an_editor() {
    let mut playback = lan();
    let [min_x, min_y, max_x, max_y] = playback.bounds().unwrap();
    assert!(min_x < max_x && min_y < max_y);
    assert!(playback.zone_bounds("full_body").is_some());
    assert!(playback.zone_bounds("no such zone").is_none());

    let params = playback.params();
    let param = params.iter().find(|p| p.min < p.max).unwrap();
    assert!(playback.set_param(param.id.as_str(), param.max));
    assert_eq!(playback.param_value(param.id.as_str()), Some(param.max));
    assert!(!playback.play("no such clip"));
}

#[test]
fn a_file_that_is_not_a_model_is_refused() {
    assert!(Playback::from_clm(b"not a model").is_err());
}

#[test]
fn a_held_puppet_stops_its_clip_and_keeps_its_own_pause() {
    let mut playback = Playback::new();
    let clip = Clip {
        name: "wave".to_owned(),
        timestep: 0.1,
        length: 11,
        lead_in: None,
        lead_out: None,
        lanes: Vec::new(),
    };
    playback.update_model(|model| {
        *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([clip]);
    });
    assert_eq!(playback.clips(), ["wave"]);
    assert!(playback.play("wave"));

    playback.set_motion_paused(true);
    assert!(playback.playing().is_some());
    playback.set_held(true);
    assert!(playback.playing().is_none());
    playback.set_held(false);
    assert!(playback.motion_paused() && !playback.motion_running());
}
