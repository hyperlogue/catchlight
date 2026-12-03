//! Sweeping the selected param through its range, never authored
//! (`usePoseSweep` in `posing-panel.tsx`).

use std::time::{Duration, Instant};

use catchlight_editor_protocol::ParamId;

use super::param_of;
use crate::modes::Mode;
use crate::replica::Replica;

/// How long the sweep takes to move one radian along its sine: a full
/// sweep is 2π of these (`usePoseSweep`).
pub const SWEEP_RADIAN: Duration = Duration::from_millis(1300);

/// The sweep poses at about the rate a display refreshes.
pub const SWEEP_FRAME: Duration = Duration::from_micros(16_667);

#[derive(Debug)]
pub(super) struct Sweep {
    param: ParamId,
    /// Restored when the sweep stops.
    before: f32,
    started: Instant,
    next: Instant,
}

impl Replica {
    /// Starts sweeping the selected param, or stops the sweep and puts the
    /// param back where it was. A param a running motion response holds is
    /// never swept.
    pub fn toggle_sweep(&mut self) {
        if self.panels.params.sweep.is_some() {
            self.stop_sweep();
            return;
        }
        let Some(param) = self.selected_param().and_then(|id| param_of(self, id)) else {
            return;
        };
        if self.param_held(&param) || self.mode() != Mode::Arrange {
            return;
        }
        let now = self.now();
        self.panels.params.sweep = Some(Sweep {
            before: self.param_now(&param),
            param: param.id,
            started: now,
            next: now,
        });
        self.advance_sweep();
    }

    /// Stops a sweep, putting its param back.
    pub fn stop_sweep(&mut self) {
        if let Some(sweep) = self.panels.params.sweep.take() {
            self.set_param(&sweep.param, sweep.before);
            self.changed();
        }
    }

    /// When the sweep next poses.
    pub(crate) fn sweep_due(&self) -> Option<Instant> {
        self.panels.params.sweep.as_ref().map(|sweep| sweep.next)
    }

    /// Poses the swept param if a step is due. The sweep stops when its
    /// param is no longer selected, is gone, a motion response takes it, or
    /// another mode than arrange holds the pose.
    pub(crate) fn advance_sweep(&mut self) {
        let Some(sweep) = &self.panels.params.sweep else {
            return;
        };
        let param = param_of(self, &sweep.param);
        let keep = param.as_ref().filter(|param| {
            self.selected_param() == Some(&param.id)
                && !self.param_held(param)
                && self.mode() == Mode::Arrange
        });
        let Some(param) = keep.cloned() else {
            self.stop_sweep();
            return;
        };
        let now = self.now();
        if now < sweep.next {
            return;
        }
        let phase = now.duration_since(sweep.started).as_secs_f64() / SWEEP_RADIAN.as_secs_f64();
        #[expect(clippy::cast_possible_truncation, reason = "a pose is an f32")]
        let along = ((phase.sin() + 1.0) * 0.5) as f32;
        self.set_param(&param.id, param.min + along * (param.max - param.min));
        if let Some(sweep) = &mut self.panels.params.sweep {
            sweep.next = now + SWEEP_FRAME;
        }
    }
}
