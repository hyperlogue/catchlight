//! Plays a model: its puppet posed by live inputs, a clip and a voice. Nothing
//! here edits a model or knows about a browser.

mod hit;
mod playback;
mod readout;
pub use hit::{HitArea, HitTester, Touch, TouchedPart};
pub use playback::{HeardVoice, LiveInputValues, ParamInfo, Playback, Playing};
pub use readout::{DrawOrder, MotionResponseSample, PartSample};

// A native host shares a playback between its UI and render threads.
const _: () = {
    const fn send<T: Send>() {}
    send::<Playback>();
    send::<HitTester>();
};
