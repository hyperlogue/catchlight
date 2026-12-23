//! Which strand holds which, over all the layers of hair. One strand of the
//! drawing may lie on two layers, one part on each.

use std::collections::BTreeMap;

use glam::DVec2;

use super::draft::Draft;
use super::line_lengths;
use super::stacking::Hang;

/// The layer of a lock and its name there.
pub type Lock = (usize, u32);

/// How far past the end of a strand its next part may begin.
const GAP: usize = 8;

#[derive(Debug, Default)]
pub struct Ties {
    /// What each branches off from.
    pub trunks: BTreeMap<Lock, Lock>,
    /// What holds the end of each.
    pub catches: BTreeMap<Lock, Lock>,
    /// The layer a lock comes from whose upper end goes on in hair that
    /// rests.
    pub tops: BTreeMap<Lock, usize>,
}

impl Ties {
    /// `face` is the width of the face in pixels of the canvas.
    pub fn read(hangs: &[&BTreeMap<u32, Hang>], drafts: &[Draft], face: f64) -> Self {
        let mut ties = Self::default();
        let locks = || {
            let layers = hangs.iter().enumerate();
            layers.flat_map(|(layer, hangs)| hangs.iter().map(move |(&name, h)| ((layer, name), h)))
        };
        for (lock, hang) in locks() {
            let own = |name: Option<u32>| Some((lock.0, name?));
            ties.trunks.extend(own(hang.trunk).map(|by| (lock, by)));
            ties.catches.extend(own(hang.caught).map(|by| (lock, by)));
        }
        let still = |(layer, name): Lock| hangs[layer].get(&name).is_none_or(|hang| hang.still);
        for (lock, hang) in locks() {
            if hang.still || ties.trunks.contains_key(&lock) {
                continue;
            }
            // Its line begins out of sight.
            let along = line_lengths(&hang.guide);
            let first = along.partition_point(|&at| at < hang.hidden * face);
            let first = first.min(hang.guide.len() - 2);
            let below = along.partition_point(|&at| at < along[first] + 0.06 * face);
            let (p, q) = (
                hang.guide[first],
                hang.guide[below.min(hang.guide.len() - 1)],
            );
            match goes_on(drafts, lock.0, p, (p - q).normalize_or_zero(), face) {
                Some((layer, Some(name))) if !still((layer, name)) => {
                    if !ties.hangs_from((layer, name), lock) {
                        ties.trunks.insert(lock, (layer, name));
                    }
                }
                Some((layer, _)) => _ = ties.tops.insert(lock, layer),
                None => {}
            }
        }
        for (lock, hang) in locks() {
            if hang.still || ties.catches.contains_key(&lock) {
                continue;
            }
            let along = line_lengths(&hang.guide);
            let last = hang.guide.len() - 1;
            let above = along.partition_point(|&at| at < along[last] - 0.06 * face);
            let (p, q) = (hang.guide[last], hang.guide[above.min(last - 1)]);
            let on = goes_on(drafts, lock.0, p, (p - q).normalize_or_zero(), face);
            if let Some((layer, Some(name))) = on
                && hangs[layer].contains_key(&name)
                && !ties.hangs_from((layer, name), lock)
            {
                ties.catches.insert(lock, (layer, name));
            }
        }
        ties
    }

    /// Whether `lock` moves with `with`, over however many others.
    fn hangs_from(&self, lock: Lock, with: Lock) -> bool {
        let (mut open, mut seen) = (vec![lock], Vec::new());
        while let Some(at) = open.pop() {
            if at == with {
                return true;
            }
            if !seen.contains(&at) {
                seen.push(at);
                open.extend(self.trunks.get(&at));
                open.extend(self.catches.get(&at));
            }
        }
        false
    }
}

/// The other layer in which the hair that ends at `p` goes on along `way`, and
/// the lock there unless it is hair that rests.
fn goes_on(
    drafts: &[Draft],
    layer: usize,
    p: DVec2,
    way: DVec2,
    face: f64,
) -> Option<(usize, Option<u32>)> {
    for step in 1..=GAP {
        let q = p + way * 0.01 * step as f64 * face;
        if drafts[layer].lock_at(q).is_some() {
            continue;
        }
        for (other, draft) in drafts.iter().enumerate().rev() {
            // Skin comes between hair in front and hair at the back.
            let skin = [&drafts[layer], draft].iter().any(|draft| draft.on_skin(q));
            if skin && draft.front != drafts[layer].front {
                continue;
            }
            // Where both are painted neither goes on in the other.
            let apart = || draft.lock_at(p - way * 0.03 * face).is_none();
            if other != layer
                && let Some(name) = draft.lock_at(q)
                && apart()
            {
                return Some((other, u32::try_from(name).ok()));
            }
        }
    }
    None
}
