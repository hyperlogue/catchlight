//! Strands that touch take each other along, so that they part at their tips
//! and not in the middle of the hair.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::Strand;
use super::sway::{Share, Swing, Tilt};
use super::view::{BLEND, CELLS, Seam, View, cell};
use crate::grid::{Gray, Grid, Mask, Window};
use crate::ops::cv::{self, Border};
use crate::ops::math::{smoothstep, smoothstep_f32};
use crate::ops::{filter::Edge, par, sample};
use crate::rig::tree::Deform;

/// The least that is worth a binding: the share of a place, and how far it
/// moves in face widths.
const SHARE: f64 = 0.03;
const MOVES: f64 = 0.0015;
/// Hair is stiff along itself. What moves a place on a strand is the mean over
/// this far up and down from there, in this many steps each way.
const STIFF: f64 = 0.3;
const STEPS: i32 = 5;
/// How far beside its own hair a strand still goes by what lies there.
const BESIDE: f64 = 0.03;
/// How far from its root on hair of another layer fully takes a strand along.
const ROOT: f64 = 0.3;

#[derive(Debug, Clone)]
struct Near {
    name: String,
    /// The layer it was cut from.
    layer: String,
    swing: Arc<Swing>,
    window: Window,
    /// How much of each place in `window` it is.
    share: Gray,
    /// The nearest place there where it shows, if it does.
    shows: Option<Grid<(usize, usize)>>,
}

/// The strands that swing, and where each of them is.
#[derive(Debug, Clone)]
pub struct Touch {
    origin: DVec2,
    step: f64,
    face: f64,
    strands: Vec<Near>,
    /// How much of each place is strands of each layer, also those that rest.
    layers: BTreeMap<String, Gray>,
    /// How far the strands around it part.
    parted: Gray,
    /// How far it turns with the hair behind the head, and how far hair that
    /// does so goes with the hair in front beside it.
    rear: Gray,
    fore: Gray,
    seams: Vec<Seam>,
}

impl Touch {
    pub fn of(view: &View, strands: &[Strand], face: f64) -> Self {
        let sigma = BLEND * CELLS;
        let blur = |of: &Mask| cv::gaussian_blur(&of.to_gray(), sigma, Border::Reflect101);
        let numbers: Vec<_> = (0..strands.len()).collect();
        let near = par::map(&numbers, |&i| {
            let strand = &strands[i];
            let swing = Arc::clone(strand.swing.as_ref()?);
            let own = view.owner.map(|&owner| owner == Some(i));
            // One that nothing shows of still moves.
            let window = own.bounds().unwrap_or(Window {
                y0: 0,
                y1: 1,
                x0: 0,
                x1: 1,
            });
            let window = window.grown((3.0 * sigma) as usize, own.shape());
            let own = own.crop(window);
            Some(Near {
                name: strand.name.clone(),
                layer: strand.source().to_owned(),
                swing,
                window,
                share: blur(&own),
                shows: own.any().then(|| sample::nearest(&own.not()).1),
            })
        });
        let mut layers = BTreeMap::new();
        for layer in strands.iter().map(Strand::source) {
            layers.entry(layer.to_owned()).or_insert_with(|| {
                let own = |i: usize| strands[i].source() == layer;
                blur(&view.owner.map(|owner| owner.is_some_and(own)))
            });
        }
        let fore = blur(&view.bare).zip(&view.rear, |&bare, &rear| {
            smoothstep_f32(2.0 * bare) * smoothstep_f32(2.0 * (1.0 - rear))
        });
        Self {
            origin: view.origin,
            step: view.step,
            face,
            strands: near.into_iter().flatten().collect(),
            layers,
            parted: view.parted.clone(),
            rear: view.rear.clone(),
            fore,
            seams: view.seams.clone(),
        }
    }

    /// The same with the swings of `now`, unless more than these sets them apart
    /// from `of`, the strands that it was made of.
    pub fn with_swings(mut self: Arc<Self>, of: &[Strand], now: &[Strand]) -> Option<Arc<Self>> {
        let alike = |(a, b): (&Strand, &Strand)| {
            a.name == b.name && a.parts == b.parts && a.ends == b.ends && a.swings() == b.swings()
        };
        if of.len() != now.len() || !of.iter().zip(now).all(alike) {
            return None;
        }
        let swings = now.iter().filter_map(|strand| strand.swing.as_ref());
        let strands = &mut Arc::make_mut(&mut self).strands;
        for (near, swing) in strands.iter_mut().zip(swings) {
            near.swing = Arc::clone(swing);
        }
        Some(self)
    }

    /// Where the hair meets in view.
    pub fn seams(&self) -> &[Seam] {
        &self.seams
    }

    fn at(&self, of: &Gray, p: DVec2) -> f64 {
        let at = cell(p, self.origin, self.step);
        sample::at(of, at.y, at.x, Edge::Nearest)
    }

    fn named(&self, name: &str) -> Option<usize> {
        self.strands.iter().position(|near| near.name == name)
    }

    /// How far hair behind the head stays with the hair in front of it at `p`,
    /// where it would lay the background open.
    pub fn fore(&self, p: DVec2) -> f64 {
        self.at(&self.fore, p)
    }

    /// How far `p` of a strand, or of the sheet behind them all, turns with the
    /// hair behind the head.
    pub fn rear(&self, strand: Option<&Strand>, p: DVec2) -> f64 {
        let Some(strand) = strand else {
            return self.at(&self.rear, p);
        };
        let fore = self.named(&strand.name).map_or_else(
            || self.fore(p),
            |i| {
                let spots = self.along(&self.strands[i], p).into_iter();
                spots.map(|(q, weight)| weight * self.fore(q)).sum()
            },
        );
        strand.rear(p) * (1.0 - fore)
    }

    /// The places on `near` that tell what moves `p` on it, and how much each
    /// of them counts.
    fn along(&self, near: &Near, p: DVec2) -> Vec<(DVec2, f64)> {
        let Some(shows) = &near.shows else {
            return Vec::new();
        };
        let beside = near.swing.line.beside(p);
        let steps = (1 - STEPS..STEPS).map(|step| f64::from(step) / f64::from(STEPS));
        let spots = steps.map(|far| {
            let q = beside(far * STIFF * self.face);
            (self.shown(near, shows, q), (1.0 - far * far).powi(2))
        });
        let mut spots: Vec<_> = spots.collect();
        let all: f64 = spots.iter().map(|(_, weight)| weight).sum();
        spots.iter_mut().for_each(|(_, weight)| *weight /= all);
        spots
    }

    /// The place nearest to `p` on the hair that shows of `near`, or a little
    /// beside it.
    fn shown(&self, near: &Near, shows: &Grid<(usize, usize)>, p: DVec2) -> DVec2 {
        let corner = dvec2(near.window.x0 as f64, near.window.y0 as f64);
        let last = dvec2(shows.w() as f64, shows.h() as f64) - 1.0;
        let at = (cell(p, self.origin, self.step) - corner).round();
        let at = at.clamp(DVec2::ZERO, last);
        let at = (at.y as usize, at.x as usize);
        let (y, x) = shows[at];
        if (y, x) == at {
            return p;
        }
        let q = self.origin + (corner + dvec2(x as f64, y as f64) + 0.5) * self.step;
        q + (p - q).clamp_length_max(BESIDE * self.face)
    }

    /// How much of the place `p` a strand is.
    fn share(&self, near: &Near, p: DVec2) -> f64 {
        let Near { window, share, .. } = near;
        let corner = dvec2(window.x0 as f64, window.y0 as f64);
        let last = dvec2(self.parted.w() as f64, self.parted.h() as f64) - 1.0;
        let at = cell(p, self.origin, self.step).clamp(DVec2::ZERO, last) - corner;
        let size = dvec2(share.w() as f64, share.h() as f64);
        if at.cmpgt(DVec2::NEG_ONE).all() && at.cmplt(size).all() {
            sample::at(share, at.y, at.x, Edge::Nearest)
        } else {
            0.0
        }
    }

    /// How much of the motion of each strand `p` has that lies on the strand
    /// `on`, or on the sheet behind them all. A strand keeps what those that are
    /// `gone` would take from it.
    fn shares(&self, on: Option<usize>, gone: &[usize], p: DVec2) -> Vec<f64> {
        let Some(on) = on else {
            return self
                .strands
                .iter()
                .map(|near| self.share(near, p))
                .collect();
        };
        let own = &self.strands[on];
        // Where it grows from hair that rests, nothing pulls it off that.
        let free = smoothstep(own.swing.line.along(p) / (ROOT * self.face));
        let gives = |layer: &str| if layer == own.layer { 1.0 } else { free };
        let mut shares = vec![0.0; self.strands.len()];
        let mut left = 1.0;
        for (q, weight) in self.along(own, p) {
            let layers = self.layers.iter();
            let layers = layers.map(|(layer, share)| (gives(layer), self.at(share, q)));
            let (held, all) = layers.fold((0.0, 0.0), |(held, all), (gives, share)| {
                (held + gives * share, all + share)
            });
            let drag = weight * (1.0 - self.at(&self.parted, q)) / all.max(0.05);
            for (share, near) in shares.iter_mut().zip(&self.strands) {
                *share += drag * gives(&near.layer) * self.share(near, q);
            }
            left -= drag * (held - self.share(own, q)).max(0.0);
        }
        let gone: f64 = gone.iter().map(|&i| shares[i]).sum();
        shares[on] = left + gone;
        shares
    }

    /// What moves `points` of the strand called `name` with it and with those
    /// around it, or those of the sheet behind them all. `tilts` tells how a
    /// strand tilts that is still there, and `sway` how far each place of a
    /// layer swings.
    pub fn deforms<'a>(
        self: &Arc<Self>,
        name: Option<&str>,
        tilts: impl Fn(&str) -> Option<Vec<Tilt<'a>>>,
        sway: impl Fn(&str) -> Option<Share<'a>>,
        points: &[DVec2],
    ) -> Vec<Deform<'a>> {
        let on = name.and_then(|name| self.named(name));
        let tilts = self.strands.iter().map(|near| tilts(&near.name));
        let tilts: Vec<_> = tilts.collect();
        let gone = (0..tilts.len()).filter(|&i| tilts[i].is_none());
        let gone: Arc<[usize]> = gone.collect();
        let key = |p: DVec2| p.to_array().map(f64::to_bits);
        let shares = points.iter().map(|&p| (key(p), self.shares(on, &gone, p)));
        let shares: Arc<HashMap<_, _>> = Arc::new(shares.collect());
        let mut found = BTreeMap::<String, Vec<Deform<'a>>>::new();
        for (i, (near, tilts)) in self.strands.iter().zip(tilts).enumerate() {
            let Some(tilts) = tilts else { continue };
            let own = on == Some(i);
            if !own && shares.values().all(|shares| shares[i] < SHARE) {
                continue;
            }
            // Hair that is held is not taken along either.
            let held = on.map_or(near, |on| &self.strands[on]);
            let (touch, shares, sway) = (Arc::clone(self), Arc::clone(&shares), sway(&held.layer));
            let gone = Arc::clone(&gone);
            let share: Share<'a> = Arc::new(move |p| {
                let known = shares.get(&key(p)).map(|shares| shares[i]);
                let share = known.unwrap_or_else(|| touch.shares(on, &gone, p)[i]);
                share * sway.as_ref().map_or(1.0, |sway| sway(p))
            });
            for deform in near.swing.deforms(&tilts, Some(&share)) {
                let param = &deform.axes[0].param;
                let far = [param.min, param.max].map(|end| {
                    let moved = (deform.field)(points, &[end]).into_iter().zip(points);
                    moved.fold(0.0, |far, (q, p)| p.distance(q).max(far))
                });
                if own || far[0].max(far[1]) > MOVES * self.face {
                    let id = param.id.to_string();
                    found.entry(id).or_default().push(deform);
                }
            }
        }
        found.into_values().map(together).collect()
    }
}

/// One deform that does what all of `deforms` do, which follow one parameter.
fn together(mut deforms: Vec<Deform<'_>>) -> Deform<'_> {
    if deforms.len() == 1 {
        return deforms.swap_remove(0);
    }
    let axes = deforms[0].axes.clone();
    Deform::new(axes, move |points, v| {
        let mut out = points.to_vec();
        for deform in &deforms {
            let moved = (deform.field)(points, v).into_iter().zip(points);
            for (out, (q, p)) in out.iter_mut().zip(moved) {
                *out += q - p;
            }
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::super::ribbon::Line;
    use super::super::sway::Feel;
    use super::*;
    use crate::rig::layers::HairPiece;

    /// A strand on a face 100 pixels wide that hangs straight down.
    fn hanging(name: &str, root: DVec2, length: f64) -> Strand {
        let line = Line::new(&[root, root + DVec2::Y * length]);
        let swing = Swing {
            key: name.replace(' ', "_"),
            number: 1,
            line: Arc::new(line.clone()),
            face: 100.0,
            outward: DVec2::X,
            rests: 0.0,
            tucked: false,
            trunk: None,
            caught: None,
            feel: Feel::HAIR,
            sheet: false,
        };
        Strand {
            name: name.to_owned(),
            piece: HairPiece::Front,
            number: 1,
            parts: Vec::new(),
            line,
            ends: [0.0; 2],
            swing: Some(Arc::new(swing)),
        }
    }

    /// `strands` with nothing drawn between them, each where `owner` says.
    fn touching(strands: &[Strand], owner: impl Fn(usize, usize) -> Option<usize>) -> Arc<Touch> {
        let (h, w) = (200, 120);
        let view = View {
            origin: DVec2::ZERO,
            step: 1.0,
            found: Grid::new(h, w, None),
            nearest: Grid::from_fn(h, w, |y, x| (y, x)),
            owner: Grid::from_fn(h, w, owner),
            own: Grid::new(h, w, 1.0),
            other: Grid::new(h, w, 0.0),
            inside: Grid::new(h, w, 50.0),
            rear: Grid::new(h, w, 0.0),
            bare: Grid::new(h, w, false),
            parted: Grid::new(h, w, 0.0),
            seams: Vec::new(),
        };
        Arc::new(Touch::of(&view, strands, 100.0))
    }

    #[test]
    fn a_strand_bends_evenly_past_the_tip_of_a_shorter_one() {
        let strands = [
            hanging("hair strand 1", dvec2(50.0, 0.0), 200.0),
            hanging("hair strand 2", dvec2(70.0, 0.0), 100.0),
        ];
        let touch = touching(&strands, |y, x| match x {
            60.. if y < 100 => Some(1),
            _ => Some(0),
        });
        let taken = [40, 80, 90, 100, 110, 120, 160].map(|y| {
            let shares = touch.shares(Some(0), &[], dvec2(58.0, f64::from(y)));
            assert!((shares[0] + shares[1] - 1.0).abs() < 0.01);
            shares[1]
        });
        assert!(taken[0] > 0.3 && taken[6] < 0.02, "{taken:?}");
        let steps = taken[1..6].windows(2);
        assert!(steps.clone().all(|pair| pair[0] > pair[1]), "{taken:?}");
        assert!(
            steps.clone().all(|pair| pair[0] - pair[1] < 0.12),
            "{taken:?}"
        );
    }

    #[test]
    fn what_a_mesh_has_beside_its_strand_goes_with_that() {
        let strands = [
            hanging("hair strand 1", dvec2(10.0, 0.0), 200.0),
            hanging("hair strand 2", dvec2(60.0, 0.0), 200.0),
        ];
        let touch = touching(&strands, |_, x| Some(usize::from(x >= 20)));
        for (own, p) in [(0, [-20.0, 100.0]), (0, [50.0, 100.0]), (1, [140.0, 100.0])] {
            let shares = touch.shares(Some(own), &[], p.into());
            assert!(shares[own] > 0.3, "{p:?} {shares:?}");
        }
    }

    #[test]
    fn hair_of_another_layer_pulls_no_strand_off_its_root() {
        let roots = [dvec2(50.0, 60.0), dvec2(70.0, 0.0)];
        let pull = |other: &str, y: f64| {
            let strands = [
                hanging("back hair strand 1", roots[0], 140.0),
                hanging(other, roots[1], 200.0),
            ];
            let touch = touching(&strands, |_, x| Some(usize::from(x >= 60)));
            touch.shares(Some(0), &[], dvec2(58.0, y))[1]
        };
        assert!(pull("back hair strand 2", 66.0) > 0.3);
        assert!(pull("front hair strand 1", 66.0) < 0.1);
        assert!(pull("front hair strand 1", 110.0) > 0.3);
    }

    #[test]
    fn free_hair_does_not_take_along_hair_that_is_held() {
        let strands = [
            hanging("back hair strand 1", dvec2(50.0, 0.0), 200.0),
            hanging("front hair strand 1", dvec2(70.0, 0.0), 200.0),
        ];
        let touch = touching(&strands, |_, x| Some(usize::from(x >= 60)));
        let held = |layer: &str| -> Option<Share<'_>> {
            (layer == "back hair").then(|| Arc::new(|_| 0.0) as Share<'_>)
        };
        let far = |strand: &str, sway: &dyn Fn(&str) -> Option<Share<'static>>| {
            let p = dvec2(
                if strand == strands[0].name {
                    58.0
                } else {
                    62.0
                },
                150.0,
            );
            let deforms = touch.deforms(Some(strand), |_| Some(Vec::new()), sway, &[p]);
            let ends = deforms.iter().map(|deform| [deform.axes[0].param.max]);
            let moved = deforms
                .iter()
                .zip(ends)
                .map(|(deform, end)| (deform.field)(&[p], &end)[0]);
            moved.map(|q| q.distance(p)).sum::<f64>()
        };
        let [back, front] = [0, 1].map(|i| &*strands[i].name);
        assert!(far(back, &|_| None) > 5.0);
        assert!(far(back, &held) < 1e-9);
        assert!((far(front, &held) - far(front, &|_| None)).abs() < 1e-9);
    }

    #[test]
    fn a_strand_beside_one_that_is_gone_moves_as_if_it_were_alone() {
        let strands = [
            hanging("hair strand 1", dvec2(50.0, 0.0), 200.0),
            hanging("hair strand 2", dvec2(70.0, 0.0), 200.0),
        ];
        let touch = touching(&strands, |_, x| Some(usize::from(x >= 60)));
        let [name, gone] = [0, 1].map(|i| &*strands[i].name);
        let points = [dvec2(58.0, 150.0)];
        let moved = |deforms: Vec<Deform<'_>>| {
            let moved = deforms.iter().map(|deform| {
                let param = &deform.axes[0].param;
                (
                    param.id.to_string(),
                    (deform.field)(&points, &[param.max])[0],
                )
            });
            moved.collect::<BTreeMap<_, _>>()
        };
        let beside = |gone: &str| {
            let tilts = |strand: &str| (strand != gone).then(Vec::new);
            moved(touch.deforms(Some(name), tilts, |_| None, &points))
        };
        let alone = moved(strands[0].swing().unwrap().deforms(&[], None));
        assert!(beside("").len() > alone.len());
        let beside = beside(gone);
        assert!(beside.keys().eq(alone.keys()));
        for (p, q) in beside.values().zip(alone.values()) {
            assert!(p.distance(*q) < 1e-3, "{p} {q}");
        }
    }

    #[test]
    fn a_strand_that_nothing_shows_of_still_swings() {
        let strands = [
            hanging("hair strand 1", dvec2(50.0, 0.0), 100.0),
            hanging("hair strand 2", dvec2(50.0, 0.0), 200.0),
        ];
        let touch = touching(&strands, |_, _| Some(1));
        let points = [dvec2(50.0, 90.0)];
        let moved = touch.deforms(
            Some("hair strand 1"),
            |_| Some(Vec::new()),
            |_| None,
            &points,
        );
        assert!(moved.len() >= 3);
    }
}
