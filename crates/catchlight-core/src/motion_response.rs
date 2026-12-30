//! A scalar driver follows a linear target on each input interval. The unclipped
//! followed value feeds children; only the lag relative to the target drives art.

use serde::{Deserialize, Serialize};

use crate::{NodeId, ParamId, SlotId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MotionResponse {
    pub inputs: Vec<ResponseInput>,
    pub period_s: f32,
    pub damping_ratio: f32,
    pub output_param: Option<ParamId>,
}

impl Default for MotionResponse {
    fn default() -> Self {
        Self {
            inputs: Vec::new(),
            period_s: 0.4,
            damping_ratio: 0.7,
            output_param: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ResponseInput {
    pub source: ResponseSource,
    pub gain: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case", try_from = "WrittenSource")]
pub enum ResponseSource {
    PoseParam {
        param: ParamId,
    },
    PartSlot {
        part: NodeId,
        slot: SlotId,
        angle_deg: f32,
        reference_length: f32,
    },
    Parent,
}

#[derive(Deserialize)]
struct WrittenSource {
    kind: SourceKind,
    param: Option<ParamId>,
    part: Option<NodeId>,
    slot: Option<SlotId>,
    angle_deg: Option<f32>,
    reference_length: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum SourceKind {
    PoseParam,
    PartSlot,
    Parent,
}

impl TryFrom<WrittenSource> for ResponseSource {
    type Error = &'static str;

    fn try_from(written: WrittenSource) -> Result<Self, Self::Error> {
        const MISSING: &str = "the source of a response misses a field";
        Ok(match written.kind {
            SourceKind::PoseParam => Self::PoseParam {
                param: written.param.ok_or(MISSING)?,
            },
            SourceKind::PartSlot => Self::PartSlot {
                part: written.part.ok_or(MISSING)?,
                slot: written.slot.ok_or(MISSING)?,
                angle_deg: written.angle_deg.ok_or(MISSING)?,
                reference_length: written.reference_length.ok_or(MISSING)?,
            },
            SourceKind::Parent => Self::Parent,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SpringState {
    pub x: f64,
    pub velocity: f64,
}

/// A damped spring over one length of time, solved in closed form.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SpringStep {
    omega: f64,
    damping: f64,
    dt: f64,
    /// What becomes of a displacement and of a velocity: their decayed cosine,
    /// and their decayed sine over the damped frequency.
    c: f64,
    s: f64,
}

impl SpringStep {
    pub fn new(omega: f64, damping: f64, dt: f64) -> Self {
        let a = omega * damping;
        let (c, s) = if damping < 1.0 {
            let b = omega * (1.0 - damping * damping).sqrt();
            let decay = (-a * dt).exp();
            (decay * (b * dt).cos(), decay * (b * dt).sin() / b)
        } else if damping == 1.0 {
            let decay = (-a * dt).exp();
            (decay, dt * decay)
        } else {
            let b = omega * (damping * damping - 1.0).sqrt();
            let slow = (-omega / (damping + b / omega) * dt).exp();
            let fast = (-(a + b) * dt).exp();
            (
                (slow + fast) * 0.5,
                slow * -(-2.0 * b * dt).exp_m1() / (2.0 * b),
            )
        };
        Self {
            omega,
            damping,
            dt,
            c,
            s,
        }
    }

    pub const fn dt(&self) -> f64 {
        self.dt
    }

    /// Moves `state` on while its target goes from `start` to `end`.
    pub fn advance(&self, state: &mut SpringState, start: f64, end: f64) {
        // Relative to a linearly moving target the forcing vanishes, which
        // leaves the homogeneous damped oscillator.
        let slope = (end - start) / self.dt;
        let e = state.x - start;
        let u = state.velocity - slope;
        let a = self.omega * self.damping;
        state.x = end + self.c * e + self.s * (u + a * e);
        state.velocity = slope + self.c * u - self.s * (a * u + self.omega * self.omega * e);
    }
}
