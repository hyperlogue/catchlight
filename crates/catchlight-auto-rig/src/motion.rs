//! What moves the pieces of a [`Rig`]: a tree of groups and parts, with the
//! functions that carry each point of the drawing. [`Rig::motion`] makes it,
//! and [`Motion::model`] samples it into a model.
//!
//! A part is called after its piece. The groups are called as follows, and a
//! character has those that it has pieces for:
//!
//! - `Body` holds all the others.
//! - `Torso Roll Pitch` holds `Torso Yaw Breath`, which carries the torso and
//!   the legs. `Planted Feet` is around both. The `Head Carriage`, the `Left
//!   Arm` and the `Right Arm` have two such groups of their own. So do the
//!   arms, the `Left Hand`, the `Right Hand`, both `Hands` and the `Cape` that
//!   were cut out of a body drawn in one piece, with one called `Left Arm
//!   Planted` and the like around them.
//! - `Head` and `Hair Behind` lie in the head carriage.
//! - `Hair`, `Face`, `Head Side`, `Jaw Shadow`, `Headwear`, `Eyewear`, `Nose`, `Mouth`,
//!   and `Eye L`, `Brow L`, `Ear L` and the same with an `R` lie in the head.
//!   There is no `Hair` where none hangs below the shoulders.
//! - `shoulder l pivot`, `elbow l pivot` and the like turn the limbs.

use std::collections::BTreeMap;
use std::sync::Arc;

use catchlight_core::Model;
use catchlight_core::formats::clm::{ClmFile, ClmNode, ClmStructure};

pub use crate::rig::body::Lean;
pub use crate::rig::build::{
    BODY_MOVE_X, BODY_MOVE_Y, BODY_PITCH, BODY_ROLL, BODY_YAW, HEAD_PITCH, HEAD_ROLL, HEAD_YAW,
    SHOULDER_LEFT_LIFT, SHOULDER_RIGHT_LIFT,
};
pub use crate::rig::hair::{Feel, Hold, Swing};
pub use crate::rig::parts::PartMesh;
pub use crate::rig::response::Trail;
pub use crate::rig::skull::{Look, On};
pub use crate::rig::tree::{Axis, Deform, Fade, Group, Node, Param, Part, Weld, poses};

use crate::clm::{self, NodeKind};
use crate::error::{Result, RigError};
use crate::ops::par;
use crate::rig::build::masks::masks;
use crate::rig::hair::Followed;
use crate::rig::tree::{self, flatten, to_canvas};
use crate::rig::{compact, layers::Stack};
use crate::{Rig, Timings};

/// All that moves a [`Rig`], to change before it becomes a model.
#[derive(Debug, Clone)]
pub struct Motion<'a> {
    rig: &'a Rig,
    /// The group that carries all pieces.
    pub root: Group<'a>,
    /// The seams that must not open.
    pub welds: Vec<Weld>,
    /// The springs, each after those of what it hangs from.
    pub springs: Vec<Spring>,
    /// The params that trail behind others.
    pub trails: Vec<Trail>,
}

/// Parts that swing by springs of their own.
#[derive(Debug, Clone)]
pub struct Spring {
    /// The names of their pieces.
    pub parts: Vec<String>,
    /// What bends them. It adds the springs alone: the parts need its
    /// [deforms](Rig::swings) too.
    pub swing: Arc<Swing>,
}

impl<'a> Motion<'a> {
    pub(crate) const fn new(
        rig: &'a Rig,
        root: Group<'a>,
        welds: Vec<Weld>,
        springs: Vec<Spring>,
        trails: Vec<Trail>,
    ) -> Self {
        Self {
            rig,
            root,
            welds,
            springs,
            trails,
        }
    }

    /// The group called `name`.
    pub fn group(&mut self, name: &str) -> Option<&mut Group<'a>> {
        if self.root.name == name {
            return Some(&mut self.root);
        }
        let own = |node: &Node<'_>| matches!(node, Node::Group(group) if group.name == name);
        match find(&mut self.root, &own)? {
            Node::Group(group) => Some(group),
            Node::Part(_) => None,
        }
    }

    /// The part that shows the piece called `piece`.
    pub fn part(&mut self, piece: &str) -> Option<&mut Part<'a>> {
        let own = |node: &Node<'_>| matches!(node, Node::Part(part) if part.layer.name == piece);
        match find(&mut self.root, &own)? {
            Node::Part(part) => Some(part),
            Node::Group(_) => None,
        }
    }

    /// Takes a group or a part out, to change what carries it or to put
    /// another in its place. Each piece needs a part in the end. To drop one,
    /// use [`Rig::edit_pieces`].
    pub fn take(&mut self, name: &str) -> Option<Node<'a>> {
        take(&mut self.root, name)
    }
}

fn find<'s, 'a>(
    group: &'s mut Group<'a>,
    wanted: &impl Fn(&Node<'a>) -> bool,
) -> Option<&'s mut Node<'a>> {
    for child in &mut group.children {
        if wanted(child) {
            return Some(child);
        }
        if let Node::Group(group) = child
            && let Some(found) = find(group, wanted)
        {
            return Some(found);
        }
    }
    None
}

fn take<'a>(group: &mut Group<'a>, name: &str) -> Option<Node<'a>> {
    let own = |child: &Node<'_>| match child {
        Node::Group(group) => group.name == name,
        Node::Part(part) => part.layer.name == name,
    };
    if let Some(at) = group.children.iter().position(own) {
        return Some(group.children.remove(at));
    }
    group.children.iter_mut().find_map(|child| match child {
        Node::Group(group) => take(group, name),
        Node::Part(_) => None,
    })
}

impl Motion<'_> {
    /// The model that draws the pieces and moves them. [`crate::finish`] adds
    /// what it still lacks, such as the standard controls.
    pub fn model(&self) -> Result<Model> {
        let file = self.file()?;
        let mut timing = Timings::start();
        let model = Model::from_clm_file(&file)?;
        timing.stage("model loading");
        Ok(model)
    }

    pub(crate) fn file(&self) -> Result<ClmFile> {
        let (rig, stack) = (self.rig, &self.rig.stack);
        let (model, textures) = par::join(
            || {
                let mut timing = Timings::start();
                let model = self.sampled();
                timing.stage("mesh and binding construction");
                model
            },
            || {
                let mut timing = Timings::start();
                let textures = par::map(&stack.layers, |layer| compact::png(&layer.image));
                timing.stage("texture compression");
                textures
            },
        );
        let mut timing = Timings::start();
        let mut model = model?;
        let mut textures = textures.into_iter().collect::<Result<Vec<_>>>()?;
        if let Some(fit) = &rig.body.pitch_fit {
            fit.shade(&mut model, stack, &rig.cloth, &mut textures)?;
        }
        let mut doc = model.structure()?;
        self.install_springs(&mut doc, &model)?;
        let file = clm::file(doc, textures)?;
        timing.stage("model encoding");
        Ok(file)
    }

    fn sampled(&self) -> Result<tree::Model> {
        let stack = &self.rig.stack;
        check(&self.root, stack, &mut BTreeMap::new())?;
        let mut model = flatten(&self.root, stack)?;
        model.welds.clone_from(&self.welds);
        masks(&mut model, stack)?;
        Ok(model)
    }

    fn install_springs(&self, doc: &mut ClmStructure, model: &tree::Model) -> Result<()> {
        let world = self.rig.stack.world;
        let mut followed = Followed::new();
        for Spring { parts, swing } in &self.springs {
            let mut found = Vec::with_capacity(parts.len());
            for name in parts {
                let mut nodes = model.nodes.iter().enumerate();
                let part = nodes.find_map(|(at, node)| match &node.kind {
                    NodeKind::Part(part) if node.name == *name => Some((at, node.parent?, part)),
                    _ => None,
                });
                found.push(part.ok_or_else(|| refused(name, "has no part to swing"))?);
            }
            found.sort_unstable_by_key(|&(at, ..)| at);
            let &(_, parent, _) = found
                .first()
                .ok_or_else(|| refused(&swing.key, "swings no part"))?;
            let parent = doc.nodes[parent].id.clone();
            let verts = found.into_iter().map(|(at, _, part)| {
                let verts = part.mesh.verts.iter();
                (at, verts.map(|&p| to_canvas(p, world)).collect())
            });
            swing.install(doc, &parent, &verts.collect::<Vec<_>>(), &mut followed)?;
        }
        let root = |node: &&ClmNode| node.name == self.root.name;
        let Some(root) = doc.nodes.iter().find(root).map(|node| node.id.clone()) else {
            return Ok(());
        };
        let mut trails = self.trails.iter();
        trails.try_for_each(|trail| trail.install(doc, &root))
    }
}

fn refused(name: &str, why: &str) -> RigError {
    RigError::Rig(format!("{name} {why}"))
}

/// Refuses what no model can hold.
fn check<'s>(
    group: &'s Group<'_>,
    stack: &Stack,
    params: &mut BTreeMap<&'s str, &'s Param>,
) -> Result<()> {
    if group.mesh.as_ref().is_some_and(|mesh| mesh.0.is_empty()) {
        return Err(refused(&group.name, "has no vertices"));
    }
    let deforms = group.deforms.iter().map(|deform| &*deform.axes);
    check_axes(&group.name, deforms, params)?;
    for child in &group.children {
        match child {
            Node::Group(group) => check(group, stack, params)?,
            Node::Part(part) => {
                let name = &part.layer.name;
                let own = stack.layers.get(part.layer.rank);
                if own.is_none_or(|own| own.name != *name) {
                    return Err(refused(name, "is no piece of the rig"));
                }
                if part.mesh.verts.is_empty() {
                    return Err(refused(name, "has no vertices"));
                }
                let deforms = part.deforms.iter().map(|deform| &*deform.axes);
                let fades = part.fades.iter().map(|fade| &*fade.axes);
                check_axes(name, deforms.chain(fades), params)?;
            }
        }
    }
    Ok(())
}

fn check_axes<'s>(
    name: &str,
    all: impl Iterator<Item = &'s [Axis]>,
    params: &mut BTreeMap<&'s str, &'s Param>,
) -> Result<()> {
    for axes in all {
        // As the model stores them, keys that all but meet are the same.
        let rise = |axis: &Axis| {
            let keys = axis.positions();
            !keys.is_empty() && keys.is_sorted_by(|a, b| a < b)
        };
        if !matches!(axes.len(), 1 | 2) || !axes.iter().all(rise) {
            return Err(refused(name, "needs one or two axes with keys that rise"));
        }
        for Axis { param, .. } in axes {
            let before = params.insert(&param.id, param);
            if before.is_some_and(|before| before != param) {
                return Err(refused(name, &format!("gives {} another range", param.id)));
            }
        }
    }
    Ok(())
}
