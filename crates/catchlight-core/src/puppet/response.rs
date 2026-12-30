//! Motion responses. The parent input is the only edge between springs, so
//! cuts propagate in tree order; long intervals subdivide the whole cascade
//! together so a child sees both parent endpoints on the same substep.
use std::sync::Arc;

use super::Puppet;
use super::sampler::{Point, Sampler, Watched, watch};
use crate::motion_response::{SpringState, SpringStep};
use crate::{Model, ModelNodeKind, MotionResponse, NodeId, NodeIdx, ResponseSource, Vec2};

#[derive(Clone, Debug, serde::Serialize)]
pub struct ResponseInputSample {
    pub source: ResponseSource,
    pub gain: f32,
    pub position: Option<[f32; 2]>,
    pub sample: Option<f64>,
    pub contribution: Option<f64>,
}

// Doc comments here become `render --schema` descriptions.
/// Time is supplied by the caller. Fixed stepping interpolates emitted art
/// by the accumulator fraction; dependency edges always read solver values.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ResponseClock {
    #[default]
    InputIntervals,
    /// A continuous 60 Hz timeline for playback and export. An interval over
    /// one minute is treated as a discontinuity to bound catch-up work.
    Fixed60,
}

/// Last completed sample, in the authored response's units.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct ResponseTrace {
    pub target: f64,
    pub followed: f64,
    pub velocity: f64,
    pub lag: f64,
    pub emitted: f32,
    pub active: bool,
}

#[derive(Clone)]
enum Source {
    Unavailable,
    Pose(u32),
    Slot { point: usize, direction: [f64; 2] },
    Parent(usize),
}

#[derive(Clone)]
struct Term {
    source: Source,
    gain: f64,
    previous: f64,
    current: f64,
    boundary: f64,
}

#[derive(Clone)]
struct Row {
    id: NodeId,
    node: NodeIdx,
    parent: Option<NodeId>,
    config: MotionResponse,
    terms: Vec<Term>,
    vertices: Vec<Option<u32>>,
    enabled: bool,
    output: Option<(u32, f32, f32)>,
    /// For the length of the last step, which most often is the next one's.
    spring: Option<SpringStep>,
    state: SpringState,
    before: f64,
    previous_lag: f64,
    trace: ResponseTrace,
    sampled: bool,
    moving: bool,
}

impl Row {
    fn step(&mut self, start: f64, end: f64, dt: f64) {
        let spring = match self.spring {
            Some(spring) if spring.dt() == dt => spring,
            _ => SpringStep::new(
                std::f64::consts::TAU / f64::from(self.config.period_s),
                f64::from(self.config.damping_ratio),
                dt,
            ),
        };
        self.spring = Some(spring);
        spring.advance(&mut self.state, start, end);
    }
}

#[derive(Clone, Default)]
pub(super) struct Responses {
    rows: Vec<Row>,
    clock: ResponseClock,
    remainder: f64,
    points: Vec<Point>,
    watched: Arc<Watched>,
    sampler: Lazy,
}

/// Built for the first sample; a clone builds its own.
#[derive(Default)]
struct Lazy(Option<Box<Sampler>>);

impl Clone for Lazy {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl Responses {
    pub(super) fn bake(puppet: &Puppet, model: &Model, previous: Self) -> Self {
        /// How many points to look through for the same one, so that a file
        /// with many loads as fast. One that is missed is only there twice.
        const LAST: usize = 64;
        let mut out = Self {
            clock: previous.clock,
            remainder: previous.remainder,
            ..Self::default()
        };
        let mut row_of_node = vec![None; puppet.len()];
        let mut retained: Vec<bool> = Vec::new();
        let mut old: Vec<_> = previous.rows.into_iter().map(Some).collect();
        let mut next_old = 0;
        for (slot, id) in puppet.id_of_node.iter().enumerate() {
            let Some(node) = model.node(id) else { continue };
            let ModelNodeKind::MotionResponse(config) = &node.kind else {
                continue;
            };
            let index = NodeIdx(slot as u32);
            if !puppet.activity.responses.contains(index.0) {
                continue;
            }
            let output = config.output_param.as_ref().and_then(|p| {
                let slot = puppet.params.slot(p)?;
                let limits = puppet.params.limits(slot);
                Some((slot, limits.min, limits.max))
            });
            let mut terms = Vec::new();
            let mut vertices = Vec::new();
            let mut keep = true;
            for input in &config.inputs {
                let source = match &input.source {
                    ResponseSource::PoseParam { param } => puppet
                        .params
                        .slot(param)
                        .map_or(Source::Unavailable, Source::Pose),
                    ResponseSource::Parent => {
                        let parent = puppet.frame.tree.get_parent(index);
                        if let Some(i) = parent.and_then(|p| row_of_node[p.0 as usize]) {
                            keep &= retained[i];
                            Source::Parent(i)
                        } else {
                            Source::Unavailable
                        }
                    }
                    ResponseSource::PartSlot {
                        part,
                        slot,
                        angle_deg,
                        reference_length,
                    } => {
                        let vertex = model
                            .slot(part, slot)
                            .and_then(super::super::model::Slot::vertex);
                        vertices.push(vertex);
                        if let Some(&part_node) = puppet.node_of_id.get(part) {
                            let known = |at: &usize| {
                                let point = &out.points[*at];
                                point.part == part_node && point.vertex == vertex
                            };
                            let all = 0..out.points.len();
                            let same = all.rev().take(LAST).find(known);
                            let point = same.unwrap_or_else(|| {
                                out.points.push(Point {
                                    part: part_node,
                                    vertex,
                                    position: None,
                                    params: Vec::new(),
                                });
                                out.points.len() - 1
                            });
                            let (s, c) = f64::from(*angle_deg).to_radians().sin_cos();
                            let len = f64::from(*reference_length);
                            Source::Slot {
                                point,
                                direction: [c / len, s / len],
                            }
                        } else {
                            Source::Unavailable
                        }
                    }
                };
                keep &= !matches!(source, Source::Unavailable);
                terms.push(Term {
                    source,
                    gain: input.gain.into(),
                    previous: 0.,
                    current: 0.,
                    boundary: 0.,
                });
            }
            let mut row = Row {
                id: id.clone(),
                node: index,
                parent: node.parent().cloned(),
                config: config.clone(),
                enabled: puppet.frame.nodes[slot].enabled,
                output,
                spring: None,
                terms,
                vertices,
                state: SpringState::default(),
                before: 0.,
                previous_lag: 0.,
                trace: ResponseTrace::default(),
                sampled: false,
                moving: false,
            };
            // Most follow each other as they did.
            let mut places = (next_old..old.len()).chain(0..next_old);
            let before = places.find(|at| old[*at].as_ref().is_some_and(|r| r.id == *id));
            next_old = before.map_or(next_old, |at| at + 1);
            let saved = before.and_then(|at| old[at].take()).filter(|r| {
                keep && r.config.inputs == config.inputs
                    && r.config.period_s == config.period_s
                    && r.config.damping_ratio == config.damping_ratio
                    && r.parent == row.parent
                    && r.vertices == row.vertices
                    && r.enabled == row.enabled
            });
            retained.push(saved.is_some());
            if let Some(r) = saved {
                row.state = r.state;
                row.trace = r.trace;
                row.previous_lag = r.previous_lag;
                row.sampled = r.sampled;
                row.moving = r.moving;
                for (term, old) in row.terms.iter_mut().zip(r.terms) {
                    term.current = old.current;
                    term.boundary = old.boundary;
                }
            }
            row_of_node[slot] = Some(out.rows.len());
            out.rows.push(row);
        }
        out.watched = Arc::new(watch(puppet, &mut out.points));
        out
    }

    pub(super) fn reset(&mut self) {
        self.remainder = 0.;
        for row in &mut self.rows {
            row.sampled = false;
            row.moving = false;
            row.trace = ResponseTrace::default();
        }
    }

    /// Independent springs keep both velocity and fixed-clock phase.
    pub(super) fn reset_changed_inputs(&mut self, jumps: &[u32]) {
        if jumps.is_empty() {
            return;
        }
        for i in 0..self.rows.len() {
            let affected = self.rows[i].terms.iter().any(|t| match t.source {
                Source::Pose(slot) => jumps.contains(&slot),
                Source::Slot { point, .. } => jumps
                    .iter()
                    .any(|p| self.points[point].params.binary_search(p).is_ok()),
                Source::Parent(parent) => !self.rows[parent].sampled,
                Source::Unavailable => false,
            });
            if affected {
                self.rows[i].sampled = false;
            }
        }
    }

    pub(super) fn set_scratch_deform(&mut self, id: NodeIdx, offsets: Option<&[Vec2]>) {
        if let Some(sampler) = &mut self.sampler.0 {
            sampler.set_scratch_deform(id, offsets);
        }
    }

    fn sample_points(&mut self, puppet: &Puppet, model: &Model) {
        if self.points.is_empty() {
            return;
        }
        let build = || Box::new(Sampler::new(puppet, model, &self.points, &self.watched));
        let sampler = self.sampler.0.get_or_insert_with(build);
        sampler.sample(puppet, &mut self.points);
    }

    fn step(&mut self, puppet: &mut Puppet, model: &Model, dt: f32, reset: bool) -> bool {
        self.sample_points(puppet, model);
        const STEP: f64 = 1.0 / 60.0;
        let dt = f64::from(dt);
        let fixed = self.clock == ResponseClock::Fixed60;
        // Bound exceptional gaps without resetting ordinary low-rate input.
        let max_interval = if fixed { 60. } else { 0.25 };
        let reset = reset || !(0.0..=max_interval).contains(&dt);
        let old_remainder = self.remainder;
        for row in &mut self.rows {
            for term in &mut row.terms {
                term.previous = term.current;
                term.current = match term.source {
                    Source::Unavailable => f64::NAN,
                    Source::Pose(slot) => f64::from(puppet.params.base(slot)),
                    Source::Slot {
                        point,
                        direction: [x, y],
                    } => self.points[point]
                        .position
                        .map_or(f64::NAN, |p| x * f64::from(p.x) + y * f64::from(p.y)),
                    Source::Parent(_) => 0.,
                };
                if reset || !row.sampled {
                    term.previous = term.current;
                    term.boundary = term.current;
                }
            }
        }
        let (steps, h) = if reset {
            self.remainder = 0.;
            (1, 0.)
        } else if fixed {
            let elapsed = old_remainder + dt;
            let n = (elapsed / STEP).floor() as u32;
            self.remainder = elapsed - f64::from(n) * STEP;
            (n, STEP)
        } else {
            let n = ((dt as f32) * 120.).ceil().clamp(1., 30.) as u32;
            (n, dt / f64::from(n))
        };
        // With no completed fixed interval, initialize newly introduced rows
        // at the current pose while leaving running springs at their boundary.
        for step in 0..steps.max(1) {
            let t1 = if steps == 0 || reset || dt == 0. {
                1.
            } else if fixed {
                ((f64::from(step + 1) * h - old_remainder) / dt).clamp(0., 1.)
            } else {
                f64::from(step + 1) / f64::from(steps)
            };
            for i in 0..self.rows.len() {
                let (parents, suffix) = self.rows.split_at_mut(i);
                let row = &mut suffix[0];
                let mut start = 0.;
                let mut end = 0.;
                let mut valid = row.enabled;
                if steps == 0 && row.sampled {
                    continue;
                }
                for term in &mut row.terms {
                    let (a, b) = match term.source {
                        Source::Parent(j) => {
                            valid &= parents[j].trace.active;
                            (parents[j].before, parents[j].state.x)
                        }
                        _ => {
                            let d = term.current - term.previous;
                            let start = term.boundary;
                            term.boundary = term.previous + t1 * d;
                            (start, term.boundary)
                        }
                    };
                    start += term.gain * a;
                    end += term.gain * b;
                }
                valid &= start.is_finite() && end.is_finite();
                if !valid {
                    row.sampled = false;
                    row.moving = false;
                    row.trace = ResponseTrace::default();
                    continue;
                }
                let initialize = reset || !row.sampled;
                row.previous_lag = if initialize { 0. } else { row.trace.lag };
                row.before = if initialize { end } else { row.state.x };
                if initialize {
                    row.state = SpringState {
                        x: end,
                        velocity: 0.,
                    };
                } else if h > 0. {
                    row.step(start, end, h);
                }
                row.sampled = true;
                row.moving = (row.state.x - end).abs() > 1e-7 || row.state.velocity.abs() > 1e-7;
                if !row.moving && start == end {
                    row.state = SpringState {
                        x: end,
                        velocity: 0.,
                    };
                }
                let lag = row.state.x - end;
                row.trace = ResponseTrace {
                    target: end,
                    followed: row.state.x,
                    velocity: row.state.velocity,
                    lag,
                    active: true,
                    emitted: row
                        .output
                        .map_or(0., |(_, min, max)| (lag as f32).clamp(min, max)),
                };
            }
        }
        let display = if fixed { self.remainder / STEP } else { 1. };
        for row in &mut self.rows {
            if let Some((slot, min, max)) = row.output {
                let lag = if row.trace.active {
                    row.previous_lag + (row.trace.lag - row.previous_lag) * display
                } else {
                    0.
                };
                row.trace.emitted = (lag as f32).clamp(min, max);
                puppet
                    .params
                    .contribute(slot, row.node, row.trace.emitted, 1.);
            }
        }
        self.rows.iter().any(|r| {
            r.moving
                || (fixed
                    && r.trace.active
                    && (r.previous_lag != r.trace.lag
                        || r.terms.iter().any(|t| t.current != t.boundary)))
        })
    }
}

impl Puppet {
    pub fn set_response_clock(&mut self, clock: ResponseClock) {
        if self.responses.clock != clock {
            self.responses.clock = clock;
            self.responses.reset();
        }
    }

    #[must_use]
    pub fn response_inputs(&self, id: &NodeId) -> Option<Vec<ResponseInputSample>> {
        let bank = &self.responses;
        let row = bank.rows.iter().find(|row| &row.id == id)?;
        Some(
            row.terms
                .iter()
                .zip(&row.config.inputs)
                .map(|(term, input)| {
                    let position = match term.source {
                        Source::Slot { point, .. } => {
                            bank.points[point].position.map(|p| p.to_array())
                        }
                        _ => None,
                    };
                    let sample = match term.source {
                        Source::Unavailable => None,
                        Source::Parent(j) => {
                            bank.rows[j].trace.active.then_some(bank.rows[j].state.x)
                        }
                        _ => term.boundary.is_finite().then_some(term.boundary),
                    };
                    ResponseInputSample {
                        source: input.source.clone(),
                        gain: input.gain,
                        position,
                        sample,
                        contribution: sample.map(|x| x * term.gain),
                    }
                })
                .collect(),
        )
    }

    #[must_use]
    pub fn response_trace(&self, id: &NodeId) -> Option<ResponseTrace> {
        self.responses
            .rows
            .iter()
            .find(|r| &r.id == id)
            .map(|r| r.trace)
    }
    pub(super) fn advance_responses(&mut self, model: &Model, dt: f32, reset: bool) -> bool {
        if !self.motion_responses_enabled || self.responses.rows.is_empty() {
            return false;
        }
        let mut bank = std::mem::take(&mut self.responses);
        let moving = bank.step(self, model, dt, reset);
        self.responses = bank;
        moving
    }
    pub fn reset_motion_responses(&mut self, model: &Model) {
        self.sync(model);
        self.advance_responses(model, 0., true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModelNode, ModelParam, Name, ParamId, ResponseInput};
    #[test]
    fn unresolved_sources_keep_their_authored_input_indices() {
        let mut model = Model::new();
        let root = model.root().unwrap().clone();
        let parent = NodeId::new("parent").unwrap();
        let child = NodeId::new("child").unwrap();
        for name in ["input", "output"] {
            model
                .add_param_with_id(
                    ParamId::new(name).unwrap(),
                    ModelParam::new(Name::truncated(name), -1., 1., 0.),
                )
                .unwrap();
        }
        model
            .add_node_with_id(
                parent.clone(),
                &root,
                ModelNode::new("parent", ModelNodeKind::MotionResponse(Default::default())),
            )
            .unwrap();
        let input = ParamId::new("input").unwrap();
        let output = ParamId::new("output").unwrap();
        let config = MotionResponse {
            inputs: vec![
                ResponseInput {
                    source: ResponseSource::Parent,
                    gain: 1.,
                },
                ResponseInput {
                    source: ResponseSource::PoseParam {
                        param: output.clone(),
                    },
                    gain: 2.,
                },
                ResponseInput {
                    source: ResponseSource::PoseParam {
                        param: input.clone(),
                    },
                    gain: 3.,
                },
            ],
            ..Default::default()
        };
        model
            .add_node_with_id(
                child.clone(),
                &parent,
                ModelNode::new("child", ModelNodeKind::MotionResponse(config)),
            )
            .unwrap();
        let mut puppet = Puppet::new(&model);
        let index = puppet.node_idx(&parent).unwrap();
        Arc::make_mut(&mut puppet.id_of_node)[index.0 as usize] = NodeId::new("missing").unwrap();
        puppet.params.forget(&output);
        puppet.responses = Responses::bake(&puppet, &model, Default::default());
        puppet.set_param_value(&input, 0.25);
        puppet.tick(&model, 1. / 60.);
        let samples = puppet.response_inputs(&child).unwrap();
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[0].sample, None);
        assert_eq!(samples[1].sample, None);
        assert_eq!(samples[2].contribution, Some(0.75));
        assert!(!puppet.response_trace(&child).unwrap().active);
    }
}
