//! How a strand swings. A chain of springs bends it from its root down, each
//! set off by how the piece above it moves, and gravity keeps it hanging as
//! the head tilts. A strand that branches off another one hangs from it.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fmt;
use std::sync::Arc;

use catchlight_core::formats::clm::{ClmNode, ClmNodeKind, ClmSlot, ClmStructure, ClmTransform};
use catchlight_core::{
    ModelError, MotionResponse, NodeId, ParamId, ResponseInput, ResponseSource, SlotId,
};
use glam::DVec2;

use super::ribbon::Line;
use crate::error::{Result, RigError};
use crate::ops::math::smoothstep;
use crate::rig::frame::Anchors;
use crate::rig::tree::{Axis, Deform, Field, Param, param_id};

/// How readily something swings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Feel {
    /// The period of a strand one face width long, in seconds. A longer one
    /// swings slower by the root of its length, as a pendulum does.
    pub period: f64,
    /// The least and the greatest period of any strand.
    pub periods: [f64; 2],
    /// The damping of the first spring and of those below it.
    pub damping: [f64; 2],
    /// How strongly it trails what moves it.
    pub trail: f64,
    /// How strongly it swings out in a turn of the head.
    pub turn: f64,
    /// The sine of the widest bend.
    pub limit: f64,
    /// How far a nod or a bounce draws it out or together.
    pub lift: f64,
}

impl Feel {
    /// What the strands of the default cut have.
    pub const HAIR: Self = Self {
        period: 0.62,
        periods: [0.36, 1.05],
        damping: [0.42, 0.52],
        trail: 0.62,
        turn: 0.12,
        limit: 0.55,
        lift: 0.8,
    };
    /// What loose cloth has. It is wide and light, so the air slows it.
    pub const CLOTH: Self = Self {
        period: 0.74,
        periods: [0.42, 1.25],
        damping: [0.5, 0.6],
        trail: 0.5,
        turn: 0.0,
        limit: 0.4,
        lift: 0.4,
    };
}

/// How far the periods of like strands lie apart, so that each keeps its own
/// time.
const VARY: f64 = 0.14;
/// The most that a strand is drawn out or together.
const LIFT_LIMIT: f64 = 0.09;
const LIFT_DAMPING: f64 = 0.5;
/// How far a long strand turns back towards the ground as the head tilts.
const HANG: f64 = 0.75;
/// How much of the swing is lost at an end held behind the clothes.
const TUCKED: f64 = 0.6;

/// A control that tilts the head, and where it takes each place at its
/// largest.
#[derive(Clone)]
pub struct Tilt<'a> {
    pub param: Param,
    pub pose: Arc<dyn Fn(DVec2) -> DVec2 + Send + Sync + 'a>,
}

impl fmt::Debug for Tilt<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Tilt");
        out.field("param", &self.param).finish_non_exhaustive()
    }
}

/// How much of its swing each place takes.
pub type Share<'a> = Arc<dyn Fn(DVec2) -> f64 + Send + Sync + 'a>;

/// A [`Share`] that a caller gave.
#[derive(Clone)]
pub struct Held(pub Share<'static>);

impl fmt::Debug for Held {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Held").finish_non_exhaustive()
    }
}

/// A strand that holds another, that far along its line in pixels.
#[derive(Debug, Clone)]
pub struct Hold {
    pub from: Arc<Swing>,
    pub at: f64,
}

impl Hold {
    /// Where `from` passes `p`, short of its very end.
    #[must_use]
    pub fn new(from: Arc<Swing>, p: DVec2) -> Self {
        let at = from.line.along(p).clamp(0.0, 0.95 * from.line.length());
        Self { from, at }
    }
}

/// What a strand swings by: springs that bend it from its root down, and
/// gravity.
#[derive(Debug, Clone)]
pub struct Swing {
    /// Starts the names of its params.
    pub(crate) key: String,
    pub(crate) number: usize,
    pub(crate) line: Arc<Line>,
    /// The width of the face in pixels.
    pub(crate) face: f64,
    /// Away from the middle of the head.
    pub outward: DVec2,
    /// How far its lower part is held by the clothes it lies on or behind, from
    /// 0 to 1.
    pub rests: f64,
    /// Whether its lower part is held behind the clothes.
    pub tucked: bool,
    /// What it branches off from.
    pub trunk: Option<Hold>,
    /// What its end lies under.
    pub caught: Option<Hold>,
    pub feel: Feel,
    /// Whether it is wide against its length, as a hem is.
    pub sheet: bool,
}

/// What a param does to a strand: where it takes each place, and the angle it
/// turns the line by at each distance along it.
struct Motion<'a> {
    axis: Axis,
    field: Field<'a>,
    turn: Arc<dyn Fn(f64, f64) -> f64 + Send + Sync + 'a>,
}

impl<'a> Motion<'a> {
    /// Both at once.
    fn with(self, other: Self) -> Self {
        let (one, two) = (self.field, other.field);
        let (turn, more) = (self.turn, other.turn);
        Self {
            axis: self.axis,
            field: Arc::new(move |points, v| {
                let both = one(points, v).into_iter().zip(two(points, v));
                both.zip(points).map(|((a, b), p)| a + b - p).collect()
            }),
            turn: Arc::new(move |v, along| turn(v, along) + more(v, along)),
        }
    }
}

/// How far an end that is caught moves with what holds it, along a strand
/// from 0 to 1.
fn caught(at: f64) -> f64 {
    smoothstep((at - 0.4) / 0.55)
}

/// The slot each spring of the strands follows.
pub type Followed = BTreeMap<String, ResponseSource>;

impl Swing {
    /// What hangs along `guide`, from its root to its tip in the drawing. The
    /// names of its params start with `key`, so no other may have that. Things
    /// with different numbers swing in different time.
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        number: usize,
        guide: &[DVec2],
        a: &Anchors,
        feel: Feel,
    ) -> Self {
        let tip = guide.last().copied().unwrap_or_default();
        Self {
            key: key.into(),
            number,
            line: Arc::new(Line::new(guide)),
            face: a.face.w(),
            outward: DVec2::X * (a.roll.to_aligned(tip).x - a.axis),
            rests: 0.0,
            tucked: false,
            trunk: None,
            caught: None,
            feel,
            sheet: false,
        }
    }

    /// The length in face widths.
    fn size(&self) -> f64 {
        self.line.length() / self.face
    }

    /// How many springs bend it.
    #[must_use]
    pub fn joints(&self) -> usize {
        match self.size() {
            ..0.6 => 2,
            ..1.5 => 3,
            _ => 4,
        }
    }

    fn link(&self) -> f64 {
        self.line.length() / self.joints() as f64
    }

    /// Whether every number that a caller can set is finite.
    pub(super) fn is_finite(&self) -> bool {
        let Feel {
            period,
            periods,
            damping,
            trail,
            turn,
            limit,
            lift,
        } = self.feel;
        let holds = [&self.trunk, &self.caught].into_iter().flatten();
        let own = [self.rests, period, trail, turn, limit, lift].into_iter();
        let mut all = own.chain(periods).chain(damping);
        all.all(f64::is_finite)
            && self.outward.is_finite()
            && self.line.length().is_finite()
            && holds.map(|hold| hold.at).all(f64::is_finite)
    }

    fn period(&self) -> f64 {
        let [one, other] = self.feel.periods;
        let own = self.feel.period * self.size().sqrt();
        let own = own.max(one.min(other)).min(one.max(other));
        // Golden steps never put two neighbours close together.
        let place = (self.number as f64 * 0.618_034).fract();
        own * (1.0 + VARY * (2.0 * place - 1.0))
    }

    /// The way across the strand, to the right where it hangs down.
    fn across(&self) -> DVec2 {
        let down = self.line.chord();
        DVec2::new(down.y, -down.x)
    }

    fn param(&self, what: &str, limit: f64) -> Param {
        Param {
            id: format!("{}_{what}", self.key).into(),
            min: -limit,
            max: limit,
            default: 0.0,
        }
    }

    /// The param that bends it at `joint`, counted from 0 at its root.
    #[must_use]
    pub fn bend_param(&self, joint: usize) -> Param {
        let limit = self.feel.limit / self.joints() as f64;
        self.param(&format!("bend_{}", joint + 1), limit)
    }

    fn lift_param(&self) -> Param {
        self.param("lift", LIFT_LIMIT)
    }

    /// How it goes where its line turns by an angle at each distance along it.
    fn bent(&self) -> impl Fn(&[DVec2], &dyn Fn(f64) -> f64) -> Vec<DVec2> + Send + Sync + use<> {
        let (line, sheet) = (Arc::clone(&self.line), self.sheet);
        move |points, angle| {
            if sheet {
                line.slid(points, angle)
            } else {
                line.bent(points, angle)
            }
        }
    }

    /// How far its own first spring has taken over from what it hangs from.
    fn taken(&self, along: f64) -> f64 {
        smoothstep(along / self.link())
    }

    /// What moves the strand's own mesh, as far as `share` lets it.
    pub(crate) fn deforms<'a>(
        &self,
        tilts: &[Tilt<'a>],
        share: Option<&Share<'a>>,
    ) -> Vec<Deform<'a>> {
        let tilts = tilts.iter().filter_map(|tilt| self.hang(tilt));
        let all = tilts.chain(self.motions());
        let deform = |motion: Motion<'a>| {
            let field = motion.field;
            let share = share.cloned();
            Deform::new([motion.axis], move |points, v| {
                let moved = field(points, v);
                let Some(share) = &share else { return moved };
                let moved = moved.into_iter().zip(points);
                moved.map(|(q, p)| p.lerp(q, share(*p))).collect()
            })
        };
        all.map(deform).collect()
    }

    /// How much of its own motion each place takes: less behind the clothes,
    /// and none at an end that is caught.
    fn loose(&self, along: f64) -> f64 {
        let at = along / self.line.length();
        let tucked = if self.tucked { TUCKED } else { 0.0 };
        let caught = self.caught.as_ref().map_or(0.0, |_| caught(at));
        (1.0 - tucked * smoothstep((at - 0.25) / 0.6)) * (1.0 - caught)
    }

    fn motions<'a>(&self) -> Vec<Motion<'a>> {
        let above = self.trunk.iter().flat_map(|trunk| {
            let motions = trunk.from.motions().into_iter();
            motions.filter_map(|motion| self.carried(trunk.at, &motion))
        });
        let own = (0..self.joints()).map(|joint| self.bend(joint));
        let own = above.chain([self.lift()]).chain(own);
        let mut all: Vec<_> = own.map(|motion| self.loosened(motion)).collect();
        let ends = self.caught.iter().flat_map(|by| by.from.motions());
        for motion in ends.filter_map(|motion| self.dragged(&motion)) {
            let same = |own: &Motion<'a>| own.axis.param.id == motion.axis.param.id;
            match all.iter().position(same) {
                Some(at) => {
                    let own = all.swap_remove(at);
                    all.push(own.with(motion));
                }
                None => all.push(motion),
            }
        }
        all
    }

    fn loosened<'a>(&self, motion: Motion<'a>) -> Motion<'a> {
        if !self.tucked && self.caught.is_none() {
            return motion;
        }
        let Motion { axis, field, turn } = motion;
        let (own, line) = (self.clone(), Arc::clone(&self.line));
        let share = move |along: f64| own.loose(along);
        let held = share.clone();
        Motion {
            axis,
            field: Arc::new(move |points, v| {
                let moved = field(points, v).into_iter().zip(points);
                moved
                    .map(|(q, p)| p.lerp(q, share(line.along(*p))))
                    .collect()
            }),
            turn: Arc::new(move |v, along| turn(v, along) * held(along)),
        }
    }

    /// How a motion of what its end lies under takes that end along.
    fn dragged<'a>(&self, motion: &Motion<'a>) -> Option<Motion<'a>> {
        let end = self.line.at(self.line.length());
        let field = Arc::clone(&motion.field);
        let shift = move |v: f64| field(&[end], &[v])[0] - end;
        if shift(motion.axis.param.max).length() < 0.05 {
            return None;
        }
        let line = Arc::clone(&self.line);
        Some(Motion {
            axis: motion.axis.clone(),
            field: Arc::new(move |points, v| {
                let shift = shift(v[0]);
                let share = |p: DVec2| caught(line.along(p) / line.length());
                points.iter().map(|&p| p + share(p) * shift).collect()
            }),
            turn: Arc::new(|_, _| 0.0),
        })
    }

    /// How a motion of the trunk takes this strand along: as the trunk moves
    /// and turns where the strand leaves it. The turn fades out as far as the
    /// strand's own first spring takes over.
    fn carried<'a>(&self, at: f64, motion: &Motion<'a>) -> Option<Motion<'a>> {
        let root = self.line.at(0.0);
        let (field, turn) = (Arc::clone(&motion.field), Arc::clone(&motion.turn));
        let start = move |v: f64| field(&[root], &[v])[0] - root;
        let most = motion.axis.param.max;
        if start(most).length() < 0.05 && turn(most, at).abs() < 1e-3 {
            return None;
        }
        let own = self.clone();
        let turned = Arc::new(move |v: f64, along: f64| turn(v, at) * (1.0 - own.taken(along)));
        let (bent, angle) = (self.bent(), Arc::clone(&turned));
        Some(Motion {
            axis: motion.axis.clone(),
            field: Arc::new(move |points, v| {
                let start = start(v[0]);
                let bent = bent(points, &|along| angle(v[0], along));
                bent.into_iter().map(|p| p + start).collect()
            }),
            turn: turned,
        })
    }

    /// How gravity turns it as the head tilts.
    fn hang<'a>(&self, tilt: &Tilt<'a>) -> Option<Motion<'a>> {
        let own = self.hangs(tilt);
        let Some(by) = &self.caught else { return own };
        let (own, line) = (own?, Arc::clone(&self.line));
        let Motion { axis, field, turn } = own;
        let length = line.length();
        let own = Motion {
            axis,
            field: Arc::new(move |points, v| {
                let moved = field(points, v).into_iter().zip(points);
                let share = |p: DVec2| 1.0 - caught(line.along(p) / length);
                moved.map(|(q, p)| p.lerp(q, share(*p))).collect()
            }),
            turn: Arc::new(move |v, along| turn(v, along) * (1.0 - caught(along / length))),
        };
        let end = by.from.hang(tilt).and_then(|motion| self.dragged(&motion));
        Some(match end {
            Some(end) => own.with(end),
            None => own,
        })
    }

    /// A tilt turns the root with the head, and gravity turns the rest back.
    fn hangs<'a>(&self, tilt: &Tilt<'a>) -> Option<Motion<'a>> {
        const STEP: f64 = 4.0;
        // A pose cannot place what is no number.
        self.line.length().is_finite().then_some(())?;
        let Param { min, max, .. } = tilt.param;
        let turned = |&p: &DVec2| {
            let [above, below] = [-STEP, STEP].map(|y| (tilt.pose)(p + DVec2::Y * y));
            DVec2::Y.angle_to(below - above)
        };
        let turned: Vec<_> = self.line.points().iter().map(turned).collect();
        let above = self.trunk.as_ref().and_then(|trunk| {
            let motion = trunk.from.hang(tilt)?;
            Some((trunk.at, motion))
        });
        if above.is_none() && turned.iter().all(|turn| turn.abs() < 1e-3) {
            return None;
        }
        let length = self.line.length();
        let size = self.size() + above.as_ref().map_or(0.0, |(at, _)| at / self.face);
        let back = -HANG * size / (size + 0.6) * (1.0 - self.rests);
        let step = length / (turned.len() - 1) as f64;
        let root = self.line.at(0.0);
        let (from, held) = above.map_or((None, None), |(at, motion)| {
            let Motion { field, turn, .. } = motion;
            (Some(field), Some(move |v: f64| turn(v, at)))
        });
        let angle = Arc::new(move |v: f64, along: f64| {
            let turn = turned[((along / step).round().max(0.0) as usize).min(turned.len() - 1)];
            let free = smoothstep(along / (0.45 * length));
            let held = held.as_ref().map_or(0.0, |held| held(v));
            held * (1.0 - free) + v / max * back * turn * free
        });
        let (bent, turn) = (self.bent(), Arc::clone(&angle));
        Some(Motion {
            axis: Axis::new(&tilt.param, [min, 0.0, max]),
            field: Arc::new(move |points, v| {
                let start = from
                    .as_ref()
                    .map_or(DVec2::ZERO, |f| f(&[root], v)[0] - root);
                let bent = bent(points, &|along| turn(v[0], along));
                bent.into_iter().map(|p| p + start).collect()
            }),
            turn: angle,
        })
    }

    /// It lengthens or shortens, and a shorter one stands off outwards.
    fn lift<'a>(&self) -> Motion<'a> {
        let param = self.lift_param();
        let (line, down) = (Arc::clone(&self.line), self.line.chord());
        let across = self.across();
        let outward = across * across.dot(self.outward).signum();
        Motion {
            axis: Axis::new(&param, [param.min, 0.0, param.max]),
            field: Arc::new(move |points, v| {
                let moved = points.iter().map(|&p| {
                    let at = (line.along(p) / line.length()).clamp(0.0, 1.1);
                    let way = at.powf(1.3) * down - 0.55 * at * at * outward;
                    p + v[0] * line.length() * way
                });
                moved.collect()
            }),
            turn: Arc::new(|_, _| 0.0),
        }
    }

    fn bend<'a>(&self, joint: usize) -> Motion<'a> {
        let joints = self.joints();
        let link = self.link();
        // The bend of a joint is full in the middle of its own link.
        let middle = move |joint: usize| (joint as f64 + 0.5) * link;
        let own = self.clone();
        let weight = move |along: f64| {
            let above = if joint == 0 {
                own.taken(along)
            } else {
                ((along - middle(joint - 1)) / link).clamp(0.0, 1.0)
            };
            let below = if joint + 1 < joints {
                (1.0 - (along - middle(joint)) / link).clamp(0.0, 1.0)
            } else {
                1.0
            };
            above * below
        };
        let param = self.bend_param(joint);
        let Param { min, max, .. } = param;
        let turn = Arc::new(move |v: f64, along: f64| {
            // The canvas has its y down, so a turn to the right is negative.
            -(v * joints as f64).clamp(-0.95, 0.95).asin() * weight(along)
        });
        let (bent, angle) = (self.bent(), Arc::clone(&turn));
        Motion {
            axis: Axis::new(&param, [min, min / 2.0, 0.0, max / 2.0, max]),
            field: Arc::new(move |points, v| bent(points, &|along| angle(v[0], along))),
            turn,
        }
    }

    /// Adds the springs under `parent`, or under the spring of the trunk it
    /// branches off from. `parts` are the strand's own rows in the document
    /// with their vertices on the canvas.
    pub(crate) fn install(
        &self,
        doc: &mut ClmStructure,
        parent: &NodeId,
        parts: &[(usize, Vec<DVec2>)],
        followed: &mut Followed,
    ) -> Result<()> {
        let length = self.line.length();
        let mut source = |along: f64, way: DVec2| {
            let (part, slot) = slot(doc, parts, self.line.at(along))
                .ok_or_else(|| RigError::Rig(format!("{} has no mesh", self.key)))??;
            Ok::<_, RigError>(ResponseSource::PartSlot {
                part,
                slot,
                angle_deg: (-way.y).atan2(way.x).to_degrees() as f32,
                reference_length: length as f32,
            })
        };
        let across = self.across();
        let joints = self.joints();
        let lift = source(0.6 * length, self.line.chord())?;
        let sources = (1..=joints)
            .map(|joint| source(joint as f64 / joints as f64 * length, across))
            .collect::<Result<Vec<_>>>()?;
        let period = self.period();
        let lift = vec![input(lift, self.feel.lift)];
        let output = self.lift_param();
        respond(doc, parent, &output, lift, 0.8 * period, LIFT_DAMPING)?;
        let mut above = parent.clone();
        // What the spring above follows, and its length against this one.
        let mut before: Option<(ResponseSource, f64)> = None;
        if let Some(trunk) = &self.trunk {
            let from = &trunk.from;
            let joint = ((trunk.at / from.link()) as usize).min(from.joints() - 1);
            let param = from.bend_param(joint);
            if let Some(source) = followed.get(param.id.as_ref()) {
                above = response_id(&param)?;
                before = Some((source.clone(), from.line.length() / length));
            }
        }
        for (joint, source) in sources.into_iter().enumerate() {
            let own = input(source.clone(), self.feel.trail);
            let inputs = if let Some((before, scale)) = before {
                // Only what it moves more than the joint above.
                let above = input(before, -self.feel.trail * scale);
                vec![input(ResponseSource::Parent, scale), own, above]
            } else if self.feel.turn > 0.0 {
                let turn = self.feel.turn * self.face * PI / 180.0 / length * across.x;
                let param = ParamId::new("head_yaw").map_err(ModelError::from)?;
                vec![own, input(ResponseSource::PoseParam { param }, turn)]
            } else {
                vec![own]
            };
            let damping = self.feel.damping[joint.min(1)];
            let output = self.bend_param(joint);
            above = respond(doc, &above, &output, inputs, period, damping)?;
            followed.insert(output.id.to_string(), source.clone());
            before = Some((source, 1.0));
        }
        Ok(())
    }
}

/// A slot at the vertex nearest to `p`.
fn slot(
    doc: &mut ClmStructure,
    parts: &[(usize, Vec<DVec2>)],
    p: DVec2,
) -> Option<Result<(NodeId, SlotId)>> {
    let vertices = parts.iter().flat_map(|(part, verts)| {
        let gaps = verts.iter().map(|q| p.distance_squared(*q));
        gaps.enumerate().map(move |(i, gap)| (gap, *part, i))
    });
    let (_, part, vertex) = vertices.min_by(|a, b| a.0.total_cmp(&b.0))?;
    let id = match SlotId::new(format!("swing-{vertex}")) {
        Ok(id) => id,
        Err(error) => return Some(Err(ModelError::from(error).into())),
    };
    let row = &mut doc.nodes[part];
    if let ClmNodeKind::Part(part) = &mut row.kind
        && part.slots.iter().all(|slot| slot.id != id)
    {
        part.slots.push(ClmSlot {
            id: id.clone(),
            vertex: Some(vertex as u32),
        });
    }
    Some(Ok((row.id.clone(), id)))
}

const fn input(source: ResponseSource, gain: f64) -> ResponseInput {
    ResponseInput {
        source,
        gain: gain as f32,
    }
}

fn response_id(output: &Param) -> Result<NodeId> {
    Ok(NodeId::new(format!("motion/{}", output.id)).map_err(ModelError::from)?)
}

fn respond(
    doc: &mut ClmStructure,
    parent: &NodeId,
    output: &Param,
    inputs: Vec<ResponseInput>,
    period: f64,
    damping: f64,
) -> Result<NodeId> {
    let id = response_id(output)?;
    doc.nodes.push(ClmNode {
        id: id.clone(),
        parent: Some(parent.clone()),
        name: output.id.to_string(),
        enabled: true,
        z_order: 0.0,
        transform: ClmTransform::default(),
        lock_to_root: false,
        kind: ClmNodeKind::MotionResponse(MotionResponse {
            inputs,
            period_s: period as f32,
            damping_ratio: damping as f32,
            output_param: Some(param_id(output)?),
        }),
    });
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A strand hanging straight down from `root` on a face 100 pixels wide.
    fn strand(number: usize, root: DVec2, length: f64) -> Swing {
        let guide = (0..=20).map(|i| root + DVec2::Y * length * f64::from(i) / 20.0);
        Swing {
            key: format!("lock_{number}"),
            number,
            line: Arc::new(Line::new(&guide.collect::<Vec<_>>())),
            face: 100.0,
            outward: DVec2::X,
            rests: 0.0,
            tucked: false,
            trunk: None,
            caught: None,
            feel: Feel::HAIR,
            sheet: false,
        }
    }

    /// How far the spring called `param` at its limit moves the places that
    /// far along the strand.
    fn moved(swing: &Swing, param: &str, along: &[f64]) -> Vec<DVec2> {
        let motions = swing.motions();
        let motion = motions.iter().find(|m| m.axis.param.id == param).unwrap();
        let points: Vec<_> = along.iter().map(|&at| swing.line.at(at)).collect();
        let moved = (motion.field)(&points, &[motion.axis.param.max]);
        moved.into_iter().zip(points).map(|(q, p)| q - p).collect()
    }

    /// The head tilting about `root` by 15 degrees.
    fn tilt<'a>(root: DVec2) -> Tilt<'a> {
        Tilt {
            param: Param {
                id: "head_roll".into(),
                min: -30.0,
                max: 30.0,
                default: 0.0,
            },
            pose: Arc::new(move |p| root + DVec2::from_angle(0.26).rotate(p - root)),
        }
    }

    #[test]
    fn each_spring_bends_the_strand_from_its_own_joint_down() {
        let swing = strand(1, DVec2::new(20.0, 10.0), 90.0);
        assert_eq!(swing.joints(), 3);
        let along = [0.0, 15.0, 45.0, 90.0];
        let [first, second, third] =
            [1, 2, 3].map(|i| moved(&swing, &format!("lock_1_bend_{i}"), &along));
        let still = |moved: &[DVec2]| moved.iter().all(|d| d.length() < 0.5);
        assert!(first[0].length() < 1e-9 && first[3].x > 8.0, "{first:?}");
        assert!(still(&second[..2]) && second[3].x > 5.0, "{second:?}");
        assert!(still(&third[..3]) && third[3].x > 2.0, "{third:?}");
        // Each turns its part as a whole, without stretching it.
        assert!((swing.line.at(90.0) + first[3]).distance(DVec2::new(20.0, 10.0)) > 88.0);
    }

    #[test]
    fn neighbours_keep_their_own_time_and_longer_strands_a_slower_one() {
        let period = |number, length| strand(number, DVec2::ZERO, length).period();
        for number in 1..12 {
            let (own, next) = (period(number, 90.0), period(number + 1, 90.0));
            assert!((own / next - 1.0).abs() > 0.05, "{number}: {own} {next}");
        }
        assert!(period(1, 160.0) > 1.3 * period(1, 80.0));
    }

    #[test]
    fn the_bounds_of_a_period_go_either_way_round() {
        for length in [10.0, 90.0, 900.0] {
            let mut swing = strand(1, DVec2::ZERO, length);
            let period = swing.period();
            swing.feel.periods.reverse();
            assert_eq!(swing.period(), period);
        }
    }

    #[test]
    fn gravity_turns_a_strand_back_as_the_head_tilts_but_not_one_that_rests() {
        let root = DVec2::new(20.0, 10.0);
        let (tilt, mut swing) = (tilt(root), strand(1, root, 150.0));
        let hang = |swing: &Swing| {
            let points = [root, root + DVec2::Y * 150.0];
            let motion = swing.hang(&tilt).unwrap();
            let hung = (motion.field)(&points, &[30.0]);
            [0, 1].map(|i| hung[i] - points[i])
        };
        let with_head = (tilt.pose)(root + DVec2::Y * 150.0).x - root.x;
        let [top, tip] = hang(&swing);
        assert!(top.length() < 1e-9);
        assert!(tip.x * with_head < 0.0 && tip.x.abs() > 0.3 * with_head.abs());
        swing.rests = 1.0;
        assert!(hang(&swing)[1].length() < 1e-9);
    }

    #[test]
    fn a_branch_goes_with_its_trunk_and_a_caught_end_with_what_holds_it() {
        let trunk = Arc::new(strand(1, DVec2::ZERO, 120.0));
        let hold = |at| Hold {
            from: Arc::clone(&trunk),
            at,
        };
        let there = moved(&trunk, "lock_1_bend_1", &[60.0])[0];
        assert!(there.length() > 2.0);

        let mut branch = strand(2, DVec2::new(0.0, 60.0), 50.0);
        branch.trunk = Some(hold(60.0));
        let root = moved(&branch, "lock_1_bend_1", &[0.0])[0];
        assert!(root.distance(there) < 1e-6, "{root} {there}");

        let mut held = strand(3, DVec2::new(40.0, 0.0), 70.0);
        held.line = Arc::new(Line::new(&[DVec2::new(40.0, 0.0), DVec2::new(0.0, 60.0)]));
        held.caught = Some(hold(60.0));
        let ends = [0.0, held.line.length()];
        let [root, end] = [0, 1].map(|i| moved(&held, "lock_1_bend_1", &ends)[i]);
        assert!(root.length() < 1e-9 && end.distance(there) < 1e-6);
        let end = moved(&held, "lock_3_bend_1", &ends)[1];
        assert!(end.length() < 1e-6, "{end}");
    }
}
