//! Sweeping the selected param through its range, never authored
//! (`usePoseSweep` in `posing-panel.tsx`). The scene poses it at each
//! frame's time on the render thread, so the sweep moves as smoothly as the
//! viewport draws whatever the window costs to draw.

use std::time::Duration;

use catchlight_editor_protocol::ParamId;

use super::param_of;
use crate::modes::Mode;
use crate::replica::Replica;

/// How long the sweep takes to move one radian along its sine: a full
/// sweep is 2π of these (`usePoseSweep`).
pub const SWEEP_RADIAN: Duration = Duration::from_millis(1300);

#[derive(Debug)]
pub(super) struct Sweep {
    param: ParamId,
    /// Restored when the sweep stops.
    before: f32,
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
        self.panels.params.sweep = Some(Sweep {
            before: self.param_now(&param),
            param: param.id.clone(),
        });
        self.presence.pose_changed(self.now());
        self.drop_nudge();
        self.with_scene(|scene| scene.start_sweep(param.id, param.min, param.max));
    }

    /// Stops a sweep, putting its param back.
    pub fn stop_sweep(&mut self) {
        if let Some(sweep) = self.panels.params.sweep.take() {
            self.with_scene(crate::scene::Scene::stop_sweep);
            self.set_param(&sweep.param, sweep.before);
            self.changed();
        }
    }

    /// Stops the sweep when its param is no longer selected, is gone, a
    /// motion response takes it, or another mode than arrange holds the
    /// pose.
    pub(crate) fn check_sweep(&mut self) {
        let Some(sweep) = &self.panels.params.sweep else {
            return;
        };
        let keep = param_of(self, &sweep.param).is_some_and(|param| {
            self.selected_param() == Some(&param.id)
                && !self.param_held(&param)
                && self.mode() == Mode::Arrange
        });
        if !keep {
            self.stop_sweep();
        }
    }

    /// Whether a sweep runs, which the render thread poses.
    pub(crate) const fn sweeping(&self) -> bool {
        self.panels.params.sweep.is_some()
    }
}
