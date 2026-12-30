//! The values a puppet's params have: what was posed, what drivers claim.

use std::collections::HashMap;
use std::sync::Arc;

use smallvec::SmallVec;

use crate::components::NodeIdx;
use crate::id::ParamId;
use crate::model::Pose;
use crate::sorted_map::SortedMap;

/// A param as the bake holds it.
#[derive(Debug, Clone)]
pub(super) struct BakedParam {
    pub(super) id: ParamId,
    pub(super) limits: ParamLimits,
    /// A motion response of the model has it as its output.
    pub(super) reserved: bool,
}

/// A param's range and default as the puppet's bake holds them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamLimits {
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

/// `weight` is authority, at or above zero: 0 asserts nothing, 1 fully
/// specifies the value, larger weights only matter relative to other claims.
#[derive(Debug, Clone, Copy)]
struct Contribution {
    source: NodeIdx,
    value: f32,
    weight: f32,
}

/// One param's value.
#[derive(Debug, Clone, Default)]
struct Slot {
    /// `None` reads the param's default.
    posed: Option<f32>,
    /// In claim order, so that the sum of them is reproducible.
    claims: SmallVec<[Contribution; 1]>,
}

impl Slot {
    /// An order-independent weighted mean: there is no principled ordering
    /// between a caller's pose and a driver's write.
    fn resolved(&self, default: f32) -> f32 {
        let base = self.posed.unwrap_or(default);
        if self.claims.is_empty() {
            return base;
        }
        let (mut total, mut sum) = (0.0, 0.0);
        for claim in &self.claims {
            total += claim.weight;
            sum += claim.value * claim.weight;
        }
        if total <= 0.0 {
            base
        } else if total < 1.0 {
            sum + base * (1.0 - total)
        } else {
            sum / total
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Params {
    baked: Arc<Vec<BakedParam>>,
    slot_of: Arc<HashMap<ParamId, u32>>,
    slots: Vec<Slot>,
    /// Values posed for params this model does not have; promoted by the next
    /// rebake that gives the Id a slot.
    overflow: SortedMap<ParamId, f32>,
    /// Moves with every change to a value.
    generation: u64,
}

impl Params {
    /// Goes over to the params of another bake, taking the pose along by Id.
    /// Claims are left behind.
    pub(super) fn rebake(
        &mut self,
        baked: Arc<Vec<BakedParam>>,
        slot_of: Arc<HashMap<ParamId, u32>>,
    ) {
        let slots = vec![Slot::default(); baked.len()];
        let before = std::mem::replace(
            self,
            Self {
                baked,
                slot_of,
                slots,
                overflow: SortedMap::new(),
                generation: self.generation.wrapping_add(1),
            },
        );
        let posed = before.baked.iter().zip(before.slots);
        let posed = posed.filter_map(|(param, slot)| Some((param.id.clone(), slot.posed?)));
        for (id, value) in posed.chain(before.overflow) {
            self.set(&id, value);
        }
    }

    pub(super) fn len(&self) -> usize {
        self.baked.len()
    }

    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = &ParamId> {
        self.baked.iter().map(|p| &p.id)
    }

    pub(super) fn slot(&self, id: &ParamId) -> Option<u32> {
        self.slot_of.get(id).copied()
    }

    pub(super) fn limits(&self, slot: u32) -> ParamLimits {
        self.baked[slot as usize].limits
    }

    pub(super) fn is_reserved(&self, slot: u32) -> bool {
        self.baked[slot as usize].reserved
    }

    /// A value's position in its param's range, `0..=1`.
    pub(super) fn normalized(&self, slot: u32, value: f32) -> f32 {
        let limits = self.limits(slot);
        crate::interpolate::normalize(value, limits.min, limits.max)
    }

    /// The posed value, or else the default, without what drivers claim.
    pub(super) fn base(&self, slot: u32) -> f32 {
        let posed = self.slots[slot as usize].posed;
        posed.unwrap_or_else(|| self.limits(slot).default)
    }

    pub(super) fn resolved(&self, slot: u32) -> f32 {
        self.slots[slot as usize].resolved(self.limits(slot).default)
    }

    /// `None` when nothing posed it.
    pub(super) fn posed(&self, id: &ParamId) -> Option<f32> {
        match self.slot(id) {
            Some(slot) => self.slots[slot as usize].posed,
            None => self.overflow.get(id).copied(),
        }
    }

    /// `None` when nothing posed or claims it.
    pub(super) fn value(&self, id: &ParamId) -> Option<f32> {
        match self.slot(id) {
            Some(slot) if !self.slots[slot as usize].claims.is_empty() => Some(self.resolved(slot)),
            _ => self.posed(id),
        }
    }

    pub(super) fn set(&mut self, id: &ParamId, value: f32) {
        if !value.is_finite() {
            return;
        }
        match self.slot(id) {
            Some(slot) => self.pose(slot, Some(value)),
            None => {
                if self.overflow.get(id) != Some(&value) {
                    self.overflow.insert(id.clone(), value);
                    self.touch();
                }
            }
        }
    }

    pub(super) fn clear(&mut self, id: &ParamId) {
        match self.slot(id) {
            Some(slot) => self.pose(slot, None),
            None => {
                if self.overflow.remove(id).is_some() {
                    self.touch();
                }
            }
        }
    }

    fn pose(&mut self, slot: u32, value: Option<f32>) {
        let posed = &mut self.slots[slot as usize].posed;
        if *posed != value {
            *posed = value;
            self.touch();
        }
    }

    /// Restore every param to its default, then apply `pose` as an overlay.
    pub(super) fn apply(&mut self, pose: &Pose) {
        for slot in 0..self.baked.len() as u32 {
            let param = &self.baked[slot as usize];
            let value = pose.get(&param.id).unwrap_or(param.limits.default);
            self.pose(slot, Some(value));
        }
        for (id, value) in pose.iter() {
            if self.slot(id).is_none() {
                self.set(id, value);
            }
        }
    }

    /// Takes the posed values another set has for `slots` of the same bake.
    pub(super) fn copy_posed(&mut self, from: &Self, slots: &[u32]) {
        for &slot in slots {
            self.pose(slot, from.slots[slot as usize].posed);
        }
    }

    /// The pose alone: no claims, and reserved params at their defaults, which
    /// a caller may have posed all the same.
    pub(super) fn only_posed(&self) -> Self {
        let mut posed = self.clone();
        for (slot, param) in posed.slots.iter_mut().zip(self.baked.iter()) {
            slot.claims.clear();
            slot.posed = slot.posed.filter(|_| !param.reserved);
        }
        posed.touch();
        posed
    }

    /// Replaces `source`'s previous claim. Returns whether the resolved value
    /// moved.
    pub(super) fn contribute(
        &mut self,
        slot: u32,
        source: NodeIdx,
        value: f32,
        weight: f32,
    ) -> bool {
        let claim = Contribution {
            source,
            value,
            weight,
        };
        let before = self.resolved(slot);
        let claims = &mut self.slots[slot as usize].claims;
        match claims.iter_mut().find(|held| held.source == source) {
            Some(held) => *held = claim,
            None => claims.push(claim),
        }
        let moved = before != self.resolved(slot);
        if moved {
            self.touch();
        }
        moved
    }

    pub(super) fn drop_claims(&mut self) {
        if self.slots.iter().any(|slot| !slot.claims.is_empty()) {
            for slot in &mut self.slots {
                slot.claims.clear();
            }
            self.touch();
        }
    }

    const fn touch(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    #[cfg(test)]
    pub(super) fn forget(&mut self, id: &ParamId) {
        Arc::make_mut(&mut self.slot_of).remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: NodeIdx = NodeIdx(1);
    const B: NodeIdx = NodeIdx(2);

    fn one_param() -> (Params, ParamId) {
        let id = ParamId::new("aim").unwrap();
        let baked = BakedParam {
            id: id.clone(),
            limits: ParamLimits {
                min: -10.0,
                max: 10.0,
                default: 0.0,
            },
            reserved: false,
        };
        let mut params = Params::default();
        params.rebake(
            Arc::new(vec![baked]),
            Arc::new(HashMap::from([(id.clone(), 0)])),
        );
        (params, id)
    }

    #[test]
    fn a_value_that_is_not_a_number_is_ignored() {
        let (mut params, id) = one_param();
        let unbaked = ParamId::new("unbaked").unwrap();
        params.set(&id, 0.25);
        params.set(&unbaked, 0.75);
        let generation = params.generation();
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            params.set(&id, bad);
            params.set(&unbaked, bad);
        }
        assert_eq!(params.value(&id), Some(0.25));
        assert_eq!(params.value(&unbaked), Some(0.75));
        assert_eq!(params.generation(), generation, "nothing to refold");
    }

    #[test]
    fn two_claims_on_one_slot_average() {
        let (mut params, id) = one_param();
        params.set(&id, 4.0);
        assert!(params.contribute(0, A, 0.0, 1.0));
        assert_eq!(params.value(&id), Some(0.0), "one full claim wins");
        assert!(params.contribute(0, B, 1.0, 1.0));
        assert_eq!(
            params.value(&id),
            Some(0.5),
            "two full claims meet in the middle rather than the later winning",
        );
        assert!(params.contribute(0, B, 1.0, 0.0));
        assert_eq!(params.value(&id), Some(0.0));
    }

    #[test]
    fn a_claim_below_full_weight_leaves_the_rest_to_the_pose() {
        let (mut params, id) = one_param();
        params.set(&id, 4.0);
        params.contribute(0, A, 0.0, 0.25);
        assert_eq!(params.value(&id), Some(3.0));
    }

    #[test]
    fn a_claim_made_twice_counts_once() {
        let (mut params, id) = one_param();
        assert!(params.contribute(0, A, 2.0, 1.0));
        assert!(params.contribute(0, A, 6.0, 1.0));
        assert_eq!(params.value(&id), Some(6.0));
        assert!(!params.contribute(0, A, 6.0, 1.0), "the value did not move");
    }

    #[test]
    fn dropped_claims_leave_the_pose() {
        let (mut params, id) = one_param();
        params.set(&id, 3.0);
        params.contribute(0, A, 0.0, 1.0);
        params.contribute(0, B, 1.0, 1.0);
        params.drop_claims();
        assert_eq!(params.value(&id), Some(3.0));
        params.contribute(0, B, 1.0, 1.0);
        assert_eq!(
            params.value(&id),
            Some(1.0),
            "a dropped claim does not blend into the next one",
        );
    }

    #[test]
    fn a_rebake_takes_the_pose_along_and_leaves_the_claims() {
        let (mut params, id) = one_param();
        let later = ParamId::new("later").unwrap();
        params.set(&id, 3.0);
        params.set(&later, 7.0);
        params.contribute(0, A, 0.0, 1.0);
        let baked = [&later, &id].map(|id| BakedParam {
            id: id.clone(),
            limits: params.limits(0),
            reserved: false,
        });
        let slot_of = HashMap::from([(later.clone(), 0), (id.clone(), 1)]);
        params.rebake(Arc::new(baked.to_vec()), Arc::new(slot_of));
        assert_eq!((params.resolved(0), params.resolved(1)), (7.0, 3.0));
    }
}
