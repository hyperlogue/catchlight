//! Plays a model: its puppet posed by live inputs, a clip and a voice, or a
//! clip seeked to any frame. Nothing here edits a model or knows about a
//! browser.

pub mod composition;
mod coverage;
mod hit;
mod playback;
mod readout;
mod seek;
mod wav;
pub use coverage::{Coverage, NO_PART, Paint, PartPoints, Raster, part_points};
pub use hit::{HitArea, HitTester, Touch, TouchedPart};
pub use playback::{HeardVoice, LiveInputValues, ParamInfo, Playback, Playing, drawn_bounds};
pub use readout::{DrawOrder, MotionResponseSample};
pub use seek::ClipSeek;
pub use wav::{Voice, WavError, read_wav, write_wav};

// A native host shares a playback between its UI and render threads.
const _: () = {
    const fn send<T: Send>() {}
    send::<Playback>();
    send::<HitTester>();
    send::<ClipSeek>();
    send::<Paint>();
};
