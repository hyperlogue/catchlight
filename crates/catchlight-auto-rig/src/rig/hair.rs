//! Cuts each layer of hair into a cap that rests on the skull and strands
//! that hang from it, each with a mesh and springs of its own. Lengths are in
//! face widths unless they say otherwise.

mod borders;
mod draft;
mod fill;
mod flap;
mod given;
mod outline;
mod paint;
pub(super) mod paths;
mod ribbon;
mod shade;
mod sheet;
mod split;
mod stacking;
mod sway;
mod ties;
mod touch;
mod view;
mod zones;

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DVec2, dvec2};

pub use ribbon::Line;
pub(super) use sheet::{FACE, Sheet, Strokes, body, face_and_ears};
pub use sway::{Feel, Followed, Held, Hold, Share, Swing, Tilt};
pub use touch::Touch;
pub use view::{Seam, Side};

use self::draft::{BOTTOM, Draft, REAR, TOP};
use self::given::Given;
use self::paint::{Painter, Patch};
use self::shade::Shade;
use self::sheet::{Cover, Head};
use self::split::Split;
use self::stacking::Hang;
use self::ties::Ties;
use self::view::View;
use super::ear_pieces::over;
use super::frame::Anchors;
use super::layers::{
    FACE_LINE, HAIR_TIPS, HEADBACK, HairPiece, Layer, STRAND, Stack, premultiplied,
};
use super::parts::PartMesh;
use crate::error::{Result, RigError};
use crate::grid::{Grid, Mask, Rgba8};
use crate::layers::{Blend, Place, onto};
use crate::ops::math::smoothstep;
use crate::ops::{morph, par, resample, sample};
use crate::tags::HAIR_FILL;

/// What it costs to go sideways to the hair, and over ink, in pixels a pixel.
const ACROSS: f64 = 12.0;
const INK: f64 = 70.0;
/// Texels per canvas pixel the pieces are painted with at most. They overlap,
/// and take twice the room of the drawing.
const DENSITY: f64 = 4.0;
/// How firmly hair that lies on the clothes keeps its place as the head tilts.
const RESTS: f64 = 0.75;
/// How far above its end hair at the back comes off the head, against how far
/// it ends below the mouth.
const NAPE: f64 = 1.6;

/// The distance to the nearest set pixel, or infinity where there is none.
fn far_from(targets: &Mask) -> Grid<f64> {
    if targets.any() {
        sample::distance(&targets.not())
    } else {
        Grid::new(targets.h(), targets.w(), f64::INFINITY)
    }
}

fn grown(mask: &Mask, by: usize) -> Mask {
    morph::dilate(mask, &morph::square(3), by)
}

/// What is left of `mask` once strands up to `2 * reach` wide are gone.
fn opened(mask: &Mask, reach: usize) -> Mask {
    morph::open(mask, &morph::ellipse(reach.max(1)), 1)
}

/// How far along a line each of its points lies.
fn line_lengths(points: &[DVec2]) -> Vec<f64> {
    let mut length = 0.0;
    let steps = points.windows(2).map(|pair| {
        length += pair[0].distance(pair[1]);
        length
    });
    std::iter::once(0.0)
        .chain(steps)
        .take(points.len())
        .collect()
}

/// A strand of hair, painted on pieces of its own.
#[derive(Debug, Clone)]
pub struct Strand {
    pub(super) name: String,
    /// The kind of hair it was cut from, and its number there.
    pub(super) piece: HairPiece,
    number: usize,
    pub(super) parts: Vec<String>,
    /// Along all of it.
    line: Line,
    /// How far its upper and its lower end turn with the hair behind the
    /// head.
    pub(super) ends: [f64; 2],
    /// Missing where it rests against the head.
    pub(super) swing: Option<Arc<Swing>>,
}

impl Strand {
    /// Hair of `layer` that was painted on the pieces called `parts`, front to
    /// back, along `guide` from its root to its tip. The pieces have the tag of
    /// `layer`, and no other strand of that kind of hair has `number`. It rests
    /// on the head until it is told to [swing](Self::swinging).
    #[must_use]
    pub fn new(layer: &Layer, number: usize, parts: Vec<String>, guide: &[DVec2]) -> Self {
        let piece = HairPiece::of(layer).unwrap_or(HairPiece::Front);
        let behind = f64::from(u8::from(!piece.front()));
        Self {
            name: format!("{}{STRAND}{number}", layer.name),
            piece,
            number,
            parts,
            line: Line::new(guide),
            ends: [behind; 2],
            swing: None,
        }
    }

    /// How far its upper and its lower end turn with the hair behind the head,
    /// from 0 to 1. Back hair does so in full, unless told otherwise.
    #[must_use]
    pub const fn behind(mut self, ends: [f64; 2]) -> Self {
        self.ends = ends;
        self
    }

    /// Lets it swing by springs of its own, as readily as `feel` says. Hair that
    /// hangs [behind](Self::behind) the head is held down to the nape, so say
    /// that first.
    #[must_use]
    pub fn swinging(mut self, a: &Anchors, feel: Feel) -> Self {
        let behind = self.ends.iter().any(|&end| end > 0.5);
        let swing = self.hanging(self.line.points(), behind, a, feel);
        self.swing = Some(Arc::new(swing));
        self
    }

    /// What it swings by along its `guide`.
    fn hanging(&self, guide: &[DVec2], behind: bool, a: &Anchors, feel: Feel) -> Swing {
        let held = self.piece == HairPiece::Back || self.piece.front() && behind;
        let from = if held { leaves(guide, a) } else { 0 };
        let key = format!("{}_strand_{}", self.piece.key(), self.number);
        Swing::new(key, self.number, &guide[from..], a, feel)
    }

    /// Such as `front hair strand 2`, after the layer it was cut from.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The name of that layer.
    pub(super) fn source(&self) -> &str {
        let name = self.name.split_once(STRAND);
        name.map_or(&self.name, |(layer, _)| layer)
    }

    /// The names of its pieces, from front to back.
    #[must_use]
    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    /// From its root to its tip, in pixels of the drawing.
    #[must_use]
    pub fn length(&self) -> f64 {
        self.line.length()
    }

    /// Whether it swings, or rests against the head.
    #[must_use]
    pub const fn swings(&self) -> bool {
        self.swing.is_some()
    }

    /// What it swings by, if it does.
    #[must_use]
    pub fn swing(&self) -> Option<&Swing> {
        self.swing.as_deref()
    }

    /// The same, to change how it hangs.
    pub fn swing_mut(&mut self) -> Option<&mut Swing> {
        self.swing.as_mut().map(Arc::make_mut)
    }

    /// Refuses one that swings by what is no number.
    pub(super) fn check(&self) -> Result<()> {
        if self.swing().is_none_or(Swing::is_finite) {
            return Ok(());
        }
        Err(RigError::Rig(format!(
            "{} swings by numbers that are not finite",
            self.name
        )))
    }

    /// Refuses one that has nothing in `stack` to swing.
    fn check_pieces(&self, stack: &Stack) -> Result<()> {
        let refused = |why: &str| Err(RigError::Rig(format!("{} has no {why}", self.name)));
        if !self.length().is_normal() {
            return refused("length");
        }
        if self.parts.is_empty() {
            return refused("pieces");
        }
        let shows = |layer: &Layer| {
            HairPiece::of(layer).is_some() && layer.image.data().iter().any(|pixel| pixel[3] > 0)
        };
        for part in &self.parts {
            if !stack.piece(part).is_some_and(shows) {
                return refused(&format!("painted piece of hair called {part}"));
            }
        }
        Ok(())
    }

    /// How far `p` turns with the hair behind the head.
    pub(super) fn rear(&self, p: DVec2) -> f64 {
        let [upper, lower] = self.ends;
        if upper == lower {
            return upper;
        }
        let along = self.line.along(p) / self.line.length();
        upper + (lower - upper) * smoothstep((along - 0.15) / 0.6)
    }

    /// Whether it hangs behind the head, or goes behind the clothes.
    pub(super) fn hangs_behind(&self) -> bool {
        !self.piece.front() || self.swing.as_ref().is_some_and(|swing| swing.tucked)
    }

    pub(super) fn mesh(&self, layer: &Layer, draped: bool) -> Option<PartMesh> {
        let swing = self.swing.as_ref()?;
        Some(ribbon::mesh(layer, &self.line, swing.face, draped))
    }
}

/// Lets each strand hang from those before it as they are now. One that is not
/// there holds nothing.
pub fn linked(mut strands: Vec<Strand>) -> Vec<Strand> {
    for at in 0..strands.len() {
        let (before, own) = strands.split_at_mut(at);
        let now = |hold: Option<Hold>| {
            let Hold { from, at } = hold?;
            let mut swings = before.iter().filter_map(|strand| strand.swing.as_ref());
            let from = Arc::clone(swings.find(|swing| swing.key == from.key)?);
            Some(Hold { from, at })
        };
        if let Some(swing) = own[0].swing_mut() {
            swing.trunk = now(swing.trunk.take());
            swing.caught = now(swing.caught.take());
        }
    }
    strands
}

/// How strands take each other along that [`Hair::cut`] did not make, from where
/// their pieces show.
pub fn touching(strands: &[Strand], stack: &Stack, face: f64) -> Result<Option<Arc<Touch>>> {
    if strands.is_empty() {
        return Ok(None);
    }
    for strand in strands {
        strand.check_pieces(stack)?;
    }
    let owner = |layer: &Layer| strands.iter().position(|s| s.parts.contains(&layer.name));
    let hair = stack.layers.iter().map(|layer| (layer, owner(layer)));
    let hair = hair.filter(|(l, own)| own.is_some() || is_strands(l) && l.name != HAIR_FILL);
    let (hair, owners): (Vec<_>, Vec<_>) = hair.unzip();
    let shows = |at: usize, p: DVec2| {
        let [r, g, b, a] = hair[at].pixel(p)?;
        (a > 127).then(|| (owners[at], [r, g, b].map(|v| f32::from(v) / 255.0)))
    };
    // Where a caller cut the hair counts as a drawn line.
    let view = View::of(stack, &hair, strands, face, shows, |_, _, _| view::LINED);
    Ok(view.map(|view| Arc::new(Touch::of(&view, strands, face))))
}

/// The mesh of something narrow that swings.
pub fn strand_mesh(layer: &Layer, swing: &Swing) -> PartMesh {
    ribbon::mesh(layer, &swing.line, swing.face, false)
}

fn is_strands(layer: &Layer) -> bool {
    HairPiece::of(layer).is_some()
        && !layer.tag.contains("shadow")
        && layer.opacity >= 1.0
        && layer.blend == Blend::Normal
        && layer.masks.is_empty()
}

/// `layer` with no more detail than its pieces can use.
fn thinned(layer: &Layer) -> Layer {
    let texels = layer.texels_per_unit();
    let shape = (dvec2(layer.place[2], layer.place[3]) * texels.min(DVec2::splat(DENSITY))).ceil();
    let shape = (shape.y as usize, shape.x as usize);
    if shape == layer.image.shape() {
        return layer.clone();
    }
    let paint = layer.image.par_map(|pixel| {
        let [r, g, b, a] = pixel.map(f32::from);
        [r * a, g * a, b * a, a]
    });
    let image = resample::shrink(&paint, shape).par_map(|&[r, g, b, a]| {
        let share = a.max(1e-3);
        [r / share, g / share, b / share, a].map(|v| (v + 0.5) as u8)
    });
    Layer {
        masks: Vec::new(),
        ..layer.showing(layer.place, image)
    }
}

/// The lowest layers of the head and of the neck in the drawing. Hair behind
/// them goes right under these.
struct Places {
    head: usize,
    neck: usize,
}

impl Places {
    fn of(stack: &Stack) -> Self {
        let lowest = |fits: fn(&str) -> bool| stack.layers.iter().position(|l| fits(&l.tag));
        let head = lowest(|tag| tag == "face" || tag == HEADBACK || tag.starts_with("ears"));
        let neck = lowest(|tag| tag == "neck" || tag == "collar-back");
        let neck = neck.or_else(|| body(stack).first().map(|clothes| clothes.rank));
        let head = head.unwrap_or(0);
        Self {
            head,
            neck: neck.unwrap_or(head).min(head),
        }
    }
}

/// A layer of hair split into locks.
struct Part {
    rank: usize,
    layer: Layer,
    sheet: Sheet,
    strokes: Strokes,
    split: Split,
    hangs: BTreeMap<u32, Hang>,
    /// Its locks from back to front.
    order: Vec<u32>,
}

/// What one layer of hair is painted as.
struct Paints {
    pieces: Vec<paint::Piece>,
    laps: Option<Patch>,
    temples: Option<Patch>,
    /// Where the skin shows between locks above an ear.
    specks: Option<Patch>,
}

/// The hair of a character, cut up.
#[derive(Default)]
pub struct Cutting {
    pub strands: Vec<Strand>,
    /// Missing without any.
    pub touch: Option<Arc<Touch>>,
}

fn is_front(layer: &Layer) -> bool {
    HairPiece::of(layer).is_some_and(HairPiece::front)
}

/// The hair of a character, read but not cut yet.
pub struct Hair {
    parts: Vec<Part>,
    head: Head,
}

impl Hair {
    /// `strands` colours the locks that must not be cut apart.
    pub fn read(stack: &Stack, a: &Anchors, strands: Option<&Rgba8>) -> Self {
        let given = strands.map(|picture| Given::read(picture, stack.world));
        let face = a.face.w();
        let found: Vec<_> = stack.layers.iter().filter(|l| is_strands(l)).collect();
        let found = par::map(&found, |layer| {
            let thin = thinned(layer);
            let sheet = Sheet::read(&thin, face);
            (layer.rank, thin, sheet)
        });
        let fronts = found.iter().filter(|(_, layer, _)| is_front(layer));
        let head = Head::of(a, face, fronts.map(|(.., sheet)| sheet));
        let locks = par::map(&found, |(_, layer, sheet)| {
            let front = is_front(layer);
            let (strokes, cover) = par::join(
                || Strokes::of(sheet),
                || front.then(|| Cover::read(stack, sheet)),
            );
            let given = given.as_ref().map(|given| given.on(stack, layer, sheet));
            let (cover, given) = (cover.as_ref(), given.as_ref());
            let split = Split::of(sheet, &strokes, &head, front, cover, given);
            let (hangs, order) = stacking::read(&split, sheet, &strokes);
            (strokes, split, hangs, order)
        });
        let parts = found.into_iter().zip(locks).map(
            |((rank, layer, sheet), (strokes, split, hangs, order))| Part {
                rank,
                layer,
                sheet,
                strokes,
                split,
                hangs,
                order,
            },
        );
        Self {
            parts: parts.collect(),
            head,
        }
    }

    /// Puts strands in the place of its layers in `stack`. Laid over each
    /// other the pieces still give the drawing.
    pub fn cut(mut self, stack: &mut Stack, a: &Anchors) -> Cutting {
        let face = a.face.w();
        let places = Places::of(stack);
        for part in &mut self.parts {
            let edge = part.split.zones.over_cut();
            let lined = outline::with_line(stack, &part.layer, part.rank, &part.sheet, &edge);
            if let Some(lined) = lined {
                part.layer = lined;
            }
        }
        let (drafts, shade) = self.drafts(stack, &places);
        let mut paints = self.painted(stack, &drafts, shade.as_ref(), a.aside());
        let mut loose = Vec::new();
        for (part, paints) in self.parts.iter().zip(&mut paints) {
            if a.aside() {
                let tips = paints.laps.as_mut().and_then(|laps| tips_of(stack, laps));
                let specks = paints.specks.take().map(|specks| skin_at(stack, specks));
                for (kind, patch) in [("tips", tips), ("specks", specks)] {
                    let name = stack.unused(&format!("{} {kind}", part.layer.name));
                    loose.extend(patch.map(|Patch { place, image }| Layer {
                        tag: HAIR_TIPS.to_owned(),
                        rank: part.rank,
                        ..Layer::new(name, place, image)
                    }));
                }
            }
            paint_skin(stack, part.rank, paints);
        }

        let hangs: Vec<_> = self.parts.iter().map(|part| &part.hangs).collect();
        let ties = Ties::read(&hangs, &drafts, face);
        let (mut strands, names) = named(&self.parts, &ties, &body(stack), a);
        let hair: Vec<_> = self.parts.iter().map(|part| &part.layer).collect();
        let shows = |at: usize, p: DVec2| {
            let (lock, rgb) = drafts[at].paint_at(p)?;
            let lock = u32::try_from(lock).ok();
            Some((lock.and_then(|lock| names[at].get(&lock).copied()), rgb))
        };
        let parts = |at: usize, p: DVec2, out: DVec2| view::lined(&drafts[at], p, out);
        let view = View::of(stack, &hair, &strands, face, shows, parts);
        let (touch, sheet) = view.map_or((None, None), |view| {
            let (touch, sheet) = par::join(
                || Touch::of(&view, &strands, face),
                || fill::sheet(&view, &strands),
            );
            (Some(Arc::new(touch)), sheet)
        });

        let mut pieces = Pieces::default();
        for ((part, paints), names) in self.parts.iter().zip(paints).zip(&names) {
            pieces.add(part, paints.pieces, names, &mut strands);
        }
        for layer in loose {
            pieces.tops.entry(layer.rank).or_default().insert(0, layer);
        }
        strands.retain(|strand| !strand.parts.is_empty());
        pieces.arrange(stack, &places, sheet);
        Cutting { strands, touch }
    }

    /// Each layer laid out in cells over the ones below it, and the shade that
    /// was drawn on the hair behind the head. That hair is brought to one
    /// shade.
    fn drafts(&mut self, stack: &Stack, places: &Places) -> (Vec<Draft>, Option<Shade>) {
        let head = &self.head;
        let plans = par::map(&self.parts, |part| Draft::laid_out(stack, part, head));
        let mut drafts = Vec::with_capacity(plans.len());
        for (part, plan) in self.parts.iter_mut().zip(plans) {
            let over = [places.head, places.neck].map(|place| part.rank >= place);
            let draft = plan.over(stack, part, head, &drafts, over);
            drafts.push(draft);
        }
        let shade = Shade::read(&drafts);
        if let Some(shade) = &shade {
            for (part, draft) in self.parts.iter_mut().zip(&mut drafts) {
                if !draft.front {
                    shade.dim(draft, &mut part.layer.image, &self.head);
                }
            }
        }
        (drafts, shade)
    }

    fn painted(
        &self,
        stack: &Stack,
        drafts: &[Draft],
        shade: Option<&Shade>,
        aside: bool,
    ) -> Vec<Paints> {
        let parts: Vec<_> = self.parts.iter().zip(drafts).collect();
        par::map(&parts, |(part, draft)| {
            let painter = Painter::new(draft, &part.layer, shade);
            let temples = || painter.temples(stack, &self.head, aside);
            let [temples, specks] = is_front(&part.layer).then(temples).unwrap_or_default();
            Paints {
                pieces: painter.pieces(&part.hangs, &part.order),
                laps: painter.laps(),
                temples,
                specks,
            }
        })
    }
}

/// The sheets of the face's skin.
fn face(stack: &Stack) -> impl Iterator<Item = &Layer> {
    let layers = stack.layers.iter();
    layers.filter(|layer| layer.tag == "face" || layer.tag.starts_with(FACE_LINE))
}

/// Takes what lies on the face off `laps`.
fn tips_of(stack: &Stack, laps: &mut Patch) -> Option<Patch> {
    let [x, y, w, h] = laps.place;
    let (rows, columns) = laps.image.shape();
    let step = dvec2(w / columns as f64, h / rows as f64);
    let face: Vec<_> = face(stack).collect();
    let mut tips = Rgba8::new(rows, columns, [0; 4]);
    for (row, column, tip) in tips.cells_mut() {
        let p = dvec2(x, y) + dvec2(column as f64 + 0.5, row as f64 + 0.5) * step;
        let pixel = &mut laps.image[(row, column)];
        let open = |layer: &&Layer| 1.0 - layer.sample(p);
        if pixel[3] > 0 && face.iter().map(open).product::<f64>() < 0.03 {
            *tip = std::mem::take(pixel);
        }
    }
    let any = tips.data().iter().any(|pixel| pixel[3] > 0);
    any.then_some(Patch {
        place: laps.place,
        image: tips,
    })
}

/// The skin of the face at `specks`.
fn skin_at(stack: &Stack, Patch { place, image }: Patch) -> Patch {
    let read = |layer: &Layer| {
        let paint = premultiplied(&layer.image);
        onto(&paint, layer.place, place, image.shape())
    };
    let skin: Vec<_> = face(stack).map(read).collect();
    let image = image.like(|at| {
        let [r, g, b, a] = skin
            .iter()
            .fold([0.0; 4], |below, top| over(top[at], below));
        let full = a.max(1e-3);
        let alpha = a * f32::from(image[at][3]) / 255.0;
        [r / full, g / full, b / full, alpha].map(|v| (255.0 * v + 0.5) as u8)
    });
    Patch { place, image }
}

/// Paints on the skin under a layer of hair what stays there as it moves.
fn paint_skin(stack: &mut Stack, rank: usize, paints: &Paints) {
    if let Some(laps) = &paints.laps {
        lay_on(stack, rank, laps);
    }
    if let Some(temples) = &paints.temples {
        let skin = stack.layers.iter_mut().filter(|layer| {
            let tag = layer.tag.as_str();
            tag == "face" || tag == HEADBACK || tag.starts_with(FACE_LINE)
        });
        skin.for_each(|layer| paint_on(layer, temples.place, &temples.image));
    }
}

/// The pieces of all layers of hair.
#[derive(Default)]
struct Pieces {
    /// Those that go under the head or the neck, by their level.
    under: BTreeMap<u8, Vec<Layer>>,
    /// Those that stay in the place of their layer, by its rank.
    tops: BTreeMap<usize, Vec<Layer>>,
    /// The names of the ones that each layer was cut into.
    names: BTreeMap<String, Vec<String>>,
}

impl Pieces {
    /// Names each piece after its strand, which gets to know it.
    fn add(
        &mut self,
        part: &Part,
        pieces: Vec<paint::Piece>,
        places: &BTreeMap<u32, usize>,
        strands: &mut [Strand],
    ) {
        let source = &part.layer;
        let mut tops = Vec::new();
        for piece in pieces {
            let name = match piece.lock {
                None => source.name.clone(),
                Some(lock) => {
                    let strand = &mut strands[places[&lock]];
                    let place = ["", " behind", " under"][usize::from(piece.level)];
                    let name = format!("{}{place}", strand.name);
                    strand.parts.insert(0, name.clone());
                    name
                }
            };
            let names = self.names.entry(source.name.clone()).or_default();
            names.push(name.clone());
            let Patch { place, image } = piece.patch;
            let layer = Layer {
                tag: source.tag.clone(),
                ..Layer::new(name, place, image)
            };
            if piece.level == TOP {
                tops.push(layer);
            } else {
                self.under.entry(piece.level).or_default().push(layer);
            }
        }
        self.tops.insert(part.rank, tops);
    }

    /// Puts the pieces in the place of their layers, those behind the head or
    /// the neck right under them, and `sheet` under all of it.
    fn arrange(mut self, stack: &mut Stack, places: &Places, mut sheet: Option<Layer>) {
        let lowest = self.tops.keys().copied().fold(places.neck, usize::min);
        let mut layers = Vec::new();
        for (at, layer) in std::mem::take(&mut stack.layers).into_iter().enumerate() {
            if at == lowest {
                layers.extend(sheet.take());
            }
            for (level, place) in [(BOTTOM, places.neck), (REAR, places.head)] {
                if at == place {
                    layers.extend(self.under.remove(&level).into_iter().flatten());
                }
            }
            match self.tops.remove(&at) {
                Some(pieces) => layers.extend(pieces),
                None => layers.push(layer),
            }
        }
        *stack = Stack::new(stack.world, layers);
        // What was drawn within a layer of hair now lies within all its pieces.
        for layer in &mut stack.layers {
            let masks = std::mem::take(&mut layer.masks).into_iter();
            let names = |mask| self.names.get(&mask).cloned().unwrap_or_else(|| vec![mask]);
            layer.masks = masks.flat_map(names).collect();
        }
    }
}

/// The strands of all layers, numbered from left to right on each, and the
/// place of each lock among them. What holds a strand comes before it.
fn named(
    parts: &[Part],
    ties: &Ties,
    clothes: &[&Layer],
    a: &Anchors,
) -> (Vec<Strand>, Vec<BTreeMap<u32, usize>>) {
    let face = a.face.w();
    let rests = |hang: &Hang| {
        if hang.tucked {
            return 1.0;
        }
        let lower = &hang.guide[hang.guide.len() / 2..];
        let on = |p: DVec2| clothes.iter().any(|layer| layer.sample(p) > 0.5);
        let near = |p: DVec2| {
            [-0.15, 0.0, 0.15]
                .iter()
                .any(|x| on(p + DVec2::X * x * face))
        };
        RESTS * lower.iter().filter(|p| near(**p)).count() as f64 / lower.len() as f64
    };
    let mut counts = BTreeMap::new();
    let mut open = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        let Some(piece) = HairPiece::of(&part.layer) else {
            continue;
        };
        let mut order: Vec<_> = part.hangs.iter().collect();
        let middle = |hang: &Hang| hang.guide[hang.guide.len() / 2].x;
        order.sort_by(|a, b| middle(a.1).total_cmp(&middle(b.1)));
        let count = counts.entry(piece).or_insert(0);
        for (&name, hang) in order {
            *count += 1;
            open.push(((at, name), hang, piece, *count));
        }
    }
    let mut strands: Vec<Strand> = Vec::with_capacity(open.len());
    let mut names = vec![BTreeMap::new(); parts.len()];
    while !open.is_empty() {
        let waits = |lock: &ties::Lock| open.iter().any(|(other, ..)| other == lock);
        let (later, now): (Vec<_>, Vec<_>) = open.iter().partition(|(lock, ..)| {
            let by = [ties.trunks.get(lock), ties.catches.get(lock)];
            by.into_iter().flatten().any(waits)
        });
        for (lock, hang, piece, number) in now {
            let first = hang.guide[0];
            let end = hang.guide[hang.guide.len() - 1];
            let strand = |by: Option<&ties::Lock>| -> Option<&Strand> {
                let &(layer, name) = by?;
                strands.get(*names[layer].get(&name)?)
            };
            let held = |by: Option<&ties::Lock>, p: DVec2| {
                let from = strand(by)?.swing.as_ref()?;
                Some(Hold::new(Arc::clone(from), p))
            };
            let trunk = ties.trunks.get(&lock);
            let share = |rear: bool| f64::from(u8::from(rear));
            // The part of a strand on another layer turns as that one does
            // where it goes on from there.
            let above = trunk.filter(|(layer, _)| *layer != lock.0);
            let above = strand(above).map(|trunk| trunk.rear(first)).or_else(|| {
                let top = HairPiece::of(&parts[*ties.tops.get(&lock)?].layer)?;
                Some(share(!top.front()))
            });
            // An end that lies on another strand stays with it.
            let below = strand(ties.catches.get(&lock)).map(|by| by.rear(end));
            let layer = &parts[lock.0].layer;
            let strand = Strand::new(layer, number, Vec::new(), &hang.guide);
            let behind = hang.behind || hang.ends_behind;
            let swing = Swing {
                rests: rests(hang),
                tucked: hang.tucked,
                trunk: held(trunk, first),
                caught: held(ties.catches.get(&lock), end),
                ..strand.hanging(&hang.guide, behind, a, Feel::HAIR)
            };
            let strand = Strand {
                ends: [
                    above.unwrap_or_else(|| share(!piece.front() || hang.behind)),
                    below.unwrap_or_else(|| share(!piece.front() || hang.ends_behind)),
                ],
                swing: (!hang.still).then(|| Arc::new(swing)),
                ..strand
            };
            names[lock.0].insert(lock.1, strands.len());
            strands.push(strand);
        }
        open = later;
    }
    (strands, names)
}

/// The point of its guide from which on a strand at the back of the head hangs
/// free. Hair grows down to the nape there, so one that ends close to it is
/// held almost to its end.
fn leaves(guide: &[DVec2], a: &Anchors) -> usize {
    let face = a.face.w();
    let height = |p: DVec2| a.roll.to_aligned(p).y;
    let end = height(guide[guide.len() - 1]);
    let free = (NAPE * (end - a.mouth_y)).max(0.2 * face);
    let start = (end - free).max(a.eye_y);
    if end - start < 0.15 * face {
        return 0;
    }
    let above = guide.iter().rposition(|&p| height(p) < start);
    above.map_or(0, |at| at.min(guide.len() - 2))
}

/// Paints `patch` on what shows under it below `rank`, down to the first
/// layer that hides the rest.
fn lay_on(stack: &mut Stack, rank: usize, patch: &Patch) {
    let mut image = patch.image.clone();
    let (h, w) = image.shape();
    let step = dvec2(patch.place[2] / w as f64, patch.place[3] / h as f64);
    let corner = dvec2(patch.place[0], patch.place[1]);
    let mut shows = Grid::new(h, w, 1.0);
    let below = stack.layers.iter_mut().rev();
    let below = below.filter(|l| l.rank < rank && l.opacity >= 1.0 && l.blend == Blend::Normal);
    for layer in below.filter(|l| l.masks.is_empty() && HairPiece::of(l).is_none()) {
        if layer.window(patch.place).is_none() {
            continue;
        }
        paint_on(layer, patch.place, &image);
        for (y, x, shows) in shows.cells_mut() {
            if image[(y, x)][3] > 0 {
                let p = corner + dvec2(x as f64 + 0.5, y as f64 + 0.5) * step;
                *shows *= 1.0 - layer.sample(p);
                if *shows < 0.03 {
                    image[(y, x)] = [0; 4];
                }
            }
        }
    }
}

/// Paints `image` on what a layer covers already.
fn paint_on(layer: &mut Layer, from: Place, image: &Rgba8) {
    let Some((window, place)) = layer.window(from) else {
        return;
    };
    let paint = onto(&premultiplied(image), from, place, (window.h(), window.w()));
    for (y, x, &[r, g, b, a]) in paint.cells() {
        if a > 0.0 {
            let pixel = &mut layer.image[window.at((y, x))];
            for (own, new) in pixel.iter_mut().zip([r, g, b]) {
                *own = (f32::from(*own) * (1.0 - a) + 255.0 * new + 0.5) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use catchlight_core::{Model, ParamId, Puppet};

    use super::*;
    use crate::rig::build;
    use crate::rig::fixture::Points;
    use crate::rig::frame::{self, tests::portrait};
    use crate::rig::hair_sway::Map;

    const HAIR: [u8; 4] = [130, 95, 75, 255];
    const LIT: [u8; 4] = [230, 180, 150, 255];
    const INK: [u8; 4] = [40, 25, 20, 255];

    /// A layer of locks, each along a line from its root to its tip and that
    /// wide at most, with an inked outline. Later ones lie over earlier ones.
    fn locks(name: &str, place: Place, locks: &[(&[[f64; 2]], f64)]) -> Layer {
        let line = |(points, width): &(&[[f64; 2]], f64)| {
            let points: Vec<_> = points.iter().map(|&p| DVec2::from(p)).collect();
            (Line::new(&points), 0.5 * width)
        };
        let lines: Vec<_> = locks.iter().map(line).collect();
        let (h, w) = (2 * place[3] as usize, 2 * place[2] as usize);
        let image = Rgba8::from_fn(h, w, |y, x| {
            let p = dvec2(place[0], place[1]) + 0.5 * dvec2(x as f64 + 0.5, y as f64 + 0.5);
            let deep = |(line, half): &(Line, f64)| {
                let along = line.along(p);
                let at = along / line.length();
                let half = half * (1.0 - at.clamp(0.0, 1.0).powi(3)).sqrt();
                let deep = half - p.distance(line.at(along));
                ((0.0..1.0).contains(&at) && deep > 0.0).then_some(deep)
            };
            let top = lines.iter().rev().find_map(deep);
            top.map_or([0; 4], |deep| if deep < 1.2 { INK } else { HAIR })
        });
        Layer::new(name, place, image)
    }

    /// The portrait with `hair` before it.
    fn with(hair: Layer) -> Stack {
        let mut stack = portrait();
        stack.layers.push(hair);
        Stack::new(stack.world, stack.layers)
    }

    fn fringe() -> Stack {
        let hair: [(&[[f64; 2]], f64); 5] = [
            (&[[150.0, 20.0], [100.0, 50.0], [98.0, 105.0]], 30.0),
            (&[[150.0, 20.0], [200.0, 50.0], [202.0, 105.0]], 30.0),
            (&[[150.0, 20.0], [125.0, 45.0], [125.0, 95.0]], 28.0),
            (&[[150.0, 20.0], [175.0, 45.0], [175.0, 95.0]], 28.0),
            (&[[150.0, 20.0], [150.0, 45.0], [151.0, 90.0]], 28.0),
        ];
        with(locks("front hair", [80.0, 10.0, 140.0, 120.0], &hair))
    }

    /// Hair over the face that is cut off along the jaw.
    fn cut_along_the_jaw() -> Stack {
        let hair = Rgba8::from_fn(130, 140, |y, x| {
            let jaw = dvec2((x as f64 - 69.5) / 50.0, (y as f64 - 69.5) / 60.0);
            match (y, x) {
                (0..40, _) => HAIR,
                (40..125, 80..140) if jaw.length() >= 1.0 => HAIR,
                _ => [0; 4],
            }
        });
        with(Layer::new("front hair", [80.0, 30.0, 140.0, 130.0], hair))
    }

    /// Hair beside a cheek, cut off along its line, over hair that is painted
    /// in full light where the face hides it.
    fn cut_along_the_cheek() -> Stack {
        let hair = Rgba8::from_fn(90, 130, |y, x| {
            let skin = dvec2((x as f64 - 64.5) / 50.0, (y as f64 - 69.5) / 60.0);
            let tip = 60.0 - 2.0 * (y as f64 - 60.0).max(0.0);
            match (y, x) {
                (0..30, _) => HAIR,
                (30..90, 0..60) if skin.length() >= 1.0 && (x as f64) < tip => HAIR,
                _ => [0; 4],
            }
        });
        let mut stack = with(Layer::new("front hair", [85.0, 30.0, 130.0, 90.0], hair));
        for layer in &mut stack.layers {
            let (h, w) = layer.image.shape();
            if layer.tag == "face" {
                for (y, x, pixel) in layer.image.cells_mut() {
                    let half = dvec2(w as f64, h as f64) / 2.0;
                    let p = (dvec2(x as f64, y as f64) + 0.5 - half) / half;
                    if p.length() > 0.96 {
                        pixel[..3].copy_from_slice(&INK[..3]);
                    }
                }
            } else if layer.tag == "back hair" {
                *layer = Layer::new(
                    "back hair",
                    layer.place,
                    Rgba8::from_fn(h, w, |y, x| {
                        let p = dvec2((x as f64 - 64.5) / 46.0, (y as f64 - 79.5) / 56.0);
                        if p.length() < 1.0 { LIT } else { HAIR }
                    }),
                );
            }
        }
        stack
    }

    struct Sample {
        before: Stack,
        after: Stack,
        strands: Vec<Strand>,
        touch: Arc<Touch>,
    }

    fn cutting(before: Stack, picture: Option<&Rgba8>) -> Sample {
        cutting_turned(before, picture, 0.0)
    }

    /// The same for a head drawn turned by `yaw` degrees.
    fn cutting_turned(before: Stack, picture: Option<&Rgba8>, yaw: f64) -> Sample {
        let mut after = before.clone();
        let mut anchors = frame::measure(&before).unwrap();
        anchors.facing = yaw.to_radians();
        let Cutting { strands, touch } =
            Hair::read(&before, &anchors, picture).cut(&mut after, &anchors);
        Sample {
            before,
            after,
            strands,
            touch: touch.unwrap(),
        }
    }

    static FRINGE: LazyLock<Sample> = LazyLock::new(|| {
        let mut stack = fringe();
        let shine = Rgba8::new(10, 20, [255, 255, 255, 40]);
        let mut shine = Layer::new("front hair gloss", [140.0, 60.0, 20.0, 10.0], shine);
        shine.masks = vec!["front hair".to_owned(), "face".to_owned()];
        stack.layers.push(shine);
        cutting(Stack::new(stack.world, stack.layers), None)
    });
    static JAW: LazyLock<Sample> = LazyLock::new(|| cutting(cut_along_the_jaw(), None));
    static CHEEK: LazyLock<Sample> = LazyLock::new(|| cutting(cut_along_the_cheek(), None));

    impl Sample {
        fn layer(&self, name: &str) -> &Layer {
            let mut layers = self.after.layers.iter();
            layers.find(|l| l.name == name).unwrap()
        }

        /// The strand seen at `p`.
        fn strand(&self, p: [f64; 2]) -> &Strand {
            let mut layers = self.after.layers.iter().rev();
            let top = layers.find(|l| l.masks.is_empty() && l.sample(p.into()) > 0.5);
            let top = &top.unwrap().name;
            let found = self.strands.iter().find(|s| s.parts.contains(top));
            found.unwrap_or_else(|| panic!("{top} is seen at {p:?}"))
        }

        /// How much of `strand` is painted at `p`, whatever lies over it.
        fn painted(&self, strand: &Strand, p: [f64; 2]) -> f64 {
            let parts = strand.parts.iter().map(|part| self.layer(part));
            parts.map(|l| l.sample(p.into())).fold(0.0, f64::max)
        }
    }

    /// The colour of `stack` at `p` over a green ground.
    fn seen(stack: &Stack, p: DVec2) -> [f64; 3] {
        let mut under = [0.0, 1.0, 0.0];
        for layer in &stack.layers {
            let at = layer.to_texel(p);
            if at.cmpge(DVec2::ZERO).all() && at.cmplt(layer.size()).all() {
                let pixel = layer.image[(at.y as usize, at.x as usize)];
                let [r, g, b, a] = pixel.map(|v| f64::from(v) / 255.0);
                under = std::array::from_fn(|i| under[i] + a * ([r, g, b][i] - under[i]));
            }
        }
        under
    }

    #[test]
    fn the_pieces_laid_over_each_other_give_the_drawing_back() {
        for cutting in [&*FRINGE, &*JAW, &*CHEEK] {
            let (mut sum, mut most) = (0.0, 0.0_f64);
            for (y, x) in (40..1000).flat_map(|y| (300..950).map(move |x| (y, x))) {
                let p = dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5) / 4.0;
                let [a, b] = [&cutting.before, &cutting.after].map(|stack| seen(stack, p));
                let off = (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f64::max);
                (sum, most) = (sum + off, most.max(off));
            }
            assert!(sum < 20.0 && most < 0.2, "{sum} {most}");
        }
    }

    #[test]
    fn hair_cut_off_along_a_cheek_takes_a_copy_of_its_line_along() {
        let lock = CHEEK.strand([92.0, 100.0]);
        assert_eq!(lock.ends, [0.0; 2]);
        let edge = dvec2(101.0, 100.5);
        let [skin, hair] = [CHEEK.layer("face"), CHEEK.layer(&lock.parts[0])];
        assert!(skin.sample(edge) > 0.9 && hair.sample(edge) > 0.9);
        let at = hair.to_texel(edge);
        assert_eq!(hair.image[(at.y as usize, at.x as usize)], INK);
    }

    #[test]
    fn what_is_painted_of_a_lock_on_the_cheek_gets_a_sheet_of_its_own() {
        // The cheek begins at 100.
        let mut laps = Patch {
            place: [90.0, 96.0, 30.0, 10.0],
            image: Rgba8::new(10, 30, HAIR),
        };
        let tips = tips_of(&portrait(), &mut laps).unwrap();
        let [tips, laps] = [tips, laps].map(|patch| Layer::new("", patch.place, patch.image));
        for (x, on_cheek) in [(95.0, false), (110.0, true)] {
            let at = dvec2(x, 101.0);
            let [on, beside] = [tips.sample(at), laps.sample(at)];
            assert_eq!([on, beside], if on_cheek { [1.0, 0.0] } else { [0.0, 1.0] });
        }
    }

    #[test]
    fn hair_on_the_skin_goes_on_under_the_lock_it_is_parted_from() {
        let stack = cut_along_the_cheek();
        let anchors = frame::measure(&stack).unwrap();
        let mut hair = Hair::read(&stack, &anchors, None);
        let (mut drafts, _) = hair.drafts(&stack, &Places::of(&stack));
        let at = hair.parts.iter().position(|part| is_front(&part.layer));
        let (part, draft) = (&hair.parts[at.unwrap()], &mut drafts[at.unwrap()]);
        // What lies below 100 is on the skin.
        let (h, w) = draft.laps.shape();
        let low = Mask::from_fn(h, w, |y, x| {
            let p = draft.middle((y, x));
            (90.0..95.0).contains(&p.x) && p.y > 100.0
        });
        draft.laps = low;
        let laps = Painter::new(draft, &part.layer, None).laps().unwrap();
        let laps = Layer::new("", laps.place, laps.image);
        for (cells, painted) in [(-5.0, 1.0), (1.0, 1.0), (5.0, 0.0)] {
            let p = dvec2(92.5, 100.0 - cells * draft.step.y);
            assert_eq!(laps.sample(p), painted, "{cells}");
        }
    }

    #[test]
    fn hair_beside_an_ear_that_the_cheek_hides_lies_over_its_top_only() {
        let before = |ear: Option<[f64; 4]>, high, low| {
            let mut stack = cut_along_the_cheek();
            let face = stack.position("face").unwrap();
            if let Some(place) = ear {
                let size = (place[3] as usize, place[2] as usize);
                let ear = Layer::new("ears-r", place, Rgba8::new(size.0, size.1, LIT));
                stack.layers.insert(face, ear);
            }
            let cut = cutting(Stack::new(stack.world, stack.layers), None);
            let face = cut.layer("face").rank;
            [high, low].map(|p: [f64; 2]| {
                let mut layers = cut.after.layers.iter().rev();
                let top = layers.find(|l| l.masks.is_empty() && l.sample(p.into()) > 0.5);
                top.unwrap().rank > face
            })
        };
        let [high, low] = [[96.0, 84.0], [96.0, 106.0]];
        assert_eq!(
            before(Some([106.0, 82.0, 14.0, 30.0]), high, low),
            [true, false]
        );
        assert_eq!(before(None, high, low), [true, true]);
    }

    #[test]
    fn hair_beside_a_cheek_keeps_beside_it_as_the_head_turns() {
        let rig = build::Rig::new(&cut_along_the_cheek(), None).unwrap();
        let model = model(&rig);
        let points = [94.0, 104.0].map(|x| dvec2(x - 150.0, 200.0 - 112.0));
        let on = |part, i| Points::on(&model, part, &[points[i]]).unwrap();
        let (hair, skin) = (on("front-hair-strand-1", 0), on("face", 1));
        let yaw = ParamId::new("head_yaw").unwrap();
        for turn in [-30.0, 30.0] {
            let [hair, skin] = [&hair, &skin].map(|p| p.posed(&model, &[(&yaw, turn)]).unwrap()[0]);
            let apart = skin.x - hair.x;
            assert!((apart - 10.0).abs() < 5.0, "{turn} {apart}");
        }
    }

    #[test]
    fn hair_out_of_sight_at_the_back_takes_the_tone_of_what_shows() {
        let p = dvec2(150.0, 140.0);
        let mut back = CHEEK.after.layers.iter().filter(|l| l.tag == "back hair");
        let hidden = back.find(|l| l.sample(p) > 0.9).unwrap();
        let at = hidden.to_texel(p);
        let colour = hidden.image[(at.y as usize, at.x as usize)];
        assert!((0..3).all(|i| colour[i] < HAIR[i]), "{colour:?}");
    }

    #[test]
    fn each_lock_of_a_fringe_is_a_strand_that_goes_on_under_the_next() {
        let ends = [98.0, 125.0, 151.0, 175.0, 202.0].map(|x| [x, 86.0]);
        let strands = ends.map(|end| FRINGE.strand(end));
        for (i, strand) in strands.iter().enumerate() {
            assert_eq!(strand.name, format!("front hair strand {}", i + 1));
            assert_eq!(strand.ends, [0.0; 2]);
            assert!(strand.swing.is_some());
        }
        // Where two of them part, both are painted, and only there.
        for (x, left, right) in [(138.0, 1, 2), (162.0, 2, 3)] {
            for i in [left, right] {
                assert!(FRINGE.painted(strands[i], [x, 52.0]) > 0.9, "{x} {i}");
            }
        }
        assert!(FRINGE.painted(strands[1], ends[2]) < 0.05);
        assert!(FRINGE.painted(strands[2], ends[1]) < 0.05);
    }

    #[test]
    fn hair_cut_off_along_the_jaw_goes_on_behind_the_face() {
        // The jaw is 38 pixels off the middle there.
        let lock = JAW.strand([196.0, 140.0]);
        assert_eq!(lock.ends[1], 1.0);
        let inside = [180.0, 140.0];
        let before = JAW.before.get("front hair").unwrap();
        assert!(before.sample(inside.into()) < 0.05);
        assert!(JAW.painted(lock, inside) > 0.9);
        let face = JAW.layer("face").rank;
        let mut parts = lock.parts.iter().map(|part| JAW.layer(part));
        assert!(parts.all(|l| l.rank < face || l.sample(inside.into()) < 0.05));
    }

    #[test]
    fn hair_drawn_to_its_tip_over_the_neck_goes_on_beneath_itself_no_farther() {
        let line = [
            [190.0, 40.0],
            [200.0, 110.0],
            [193.0, 145.0],
            [174.0, 170.0],
        ];
        let mut hair = locks("front hair", [140.0, 20.0, 80.0, 170.0], &[(&line, 24.0)]);
        let at = |x: usize, y: usize| dvec2(140.0, 20.0) + 0.5 * dvec2(x as f64, y as f64);
        for (y, x, pixel) in hair.image.cells_mut() {
            let out = (at(x, y) - dvec2(150.0, 100.0)) / dvec2(50.0, 60.0);
            if out.length() < 1.0 && y > 120 {
                *pixel = [0; 4];
            }
        }
        let mut stack = with(hair);
        let neck = Rgba8::new(80, 60, [230, 190, 170, 255]);
        let neck = Layer::new("neck", [120.0, 120.0, 60.0, 80.0], neck);
        stack.layers.insert(stack.position("face").unwrap(), neck);
        let cut = cutting(Stack::new(stack.world, stack.layers), None);
        let mut parts = cut.strand([192.0, 140.0]).parts.iter();
        let under = cut.layer(parts.find(|part| part.ends_with("under")).unwrap());
        let drawn = cut.before.get("front hair").unwrap();
        // The jaw hides what lies higher.
        let mut low = under.solid_points(0.5).into_iter().filter(|p| p.y > 150.0);
        let around = [-2.0, 0.0, 2.0];
        let near = |p: DVec2| {
            let mut steps = around.iter().flat_map(|&x| around.map(|y| dvec2(x, y)));
            steps.any(|step| drawn.sample(p + step) > 0.5)
        };
        assert!(low.clone().count() > 100 && low.all(near));
    }

    #[test]
    fn hair_that_the_clothes_cut_off_but_for_a_tongue_of_it_goes_beneath_them() {
        let line = [[190.0, 40.0], [200.0, 110.0], [200.0, 220.0]];
        let lies_over = |tongue: f64| {
            let mut hair = locks("front hair", [140.0, 20.0, 90.0, 170.0], &[(&line, 44.0)]);
            for (y, x, pixel) in hair.image.cells_mut() {
                let p = dvec2(140.0, 20.0) + 0.5 * dvec2(x as f64, y as f64);
                let jaw = (p - dvec2(150.0, 100.0)) / dvec2(50.0, 60.0);
                let cut_off = p.y > 149.0 && (p.x - 200.0).abs() > tongue;
                if jaw.length() < 1.0 && y > 120 || cut_off || p.y > 160.0 {
                    *pixel = [0; 4];
                }
            }
            let mut stack = with(hair);
            let torso = Rgba8::new(80, 200, [40, 60, 90, 255]);
            let torso = Layer::new("torso", [50.0, 150.0, 200.0, 80.0], torso);
            stack.layers.insert(stack.position("face").unwrap(), torso);
            let cut = cutting(Stack::new(stack.world, stack.layers), None);
            let parts = &cut.strand([200.0, 140.0]).parts;
            // The figure has no neck.
            let under = parts.iter().find(|part| part.ends_with("under"));
            let ranks = [under.unwrap(), "torso"].map(|name| cut.layer(name).rank);
            assert!(ranks[0] < ranks[1]);
            parts.iter().any(|part| part.ends_with("behind"))
        };
        assert!(lies_over(30.0));
        assert!(!lies_over(0.75));
    }

    #[test]
    fn what_was_drawn_within_a_layer_of_hair_lies_within_all_its_pieces() {
        let masks = &FRINGE.layer("front hair gloss").masks;
        let pieces = FRINGE.after.layers.iter();
        let pieces: Vec<_> = pieces
            .filter(|l| l.masks.is_empty() && l.source() == "front hair")
            .map(|l| &l.name)
            .collect();
        assert_eq!(pieces.len(), 6);
        assert!(pieces.iter().all(|piece| masks.contains(piece)));
        assert_eq!((masks.len(), masks.last().unwrap().as_str()), (7, "face"));
    }

    #[test]
    fn a_darker_sheet_lies_behind_hair_that_swings_and_never_at_the_crown() {
        let mut hair = JAW.after.layers.iter();
        let sheet = hair.find(|l| HairPiece::of(l).is_some()).unwrap();
        assert_eq!(sheet.name, HAIR_FILL);
        let at = |x: f64, y: f64| sheet.sample(dvec2(x, y));
        assert!(at(190.0, 110.0) > 0.9 && at(150.0, 40.0) == 0.0);
        let texel = sheet.to_texel(dvec2(190.0, 110.0));
        let colour = sheet.image[(texel.y as usize, texel.x as usize)];
        assert!((0..3).all(|i| colour[i] < HAIR[i]), "{colour:?}");
    }

    #[test]
    fn a_picture_of_the_locks_keeps_each_of_them_whole() {
        // It has the second and the third lock as one, and is a bit off.
        let picture = Rgba8::from_fn(800, 600, |_, x| match x / 2 {
            0..110 => [255, 0, 0, 255],
            110..166 => [0, 0, 255, 255],
            166..192 => [0, 255, 0, 255],
            _ => [255, 0, 255, 255],
        });
        let cutting = cutting(fringe(), Some(&picture));
        let ends = [98.0, 125.0, 151.0, 175.0, 202.0];
        let names = ends.map(|x| &cutting.strand([x, 86.0]).name);
        assert!(names[1] == names[2] && names[0] != names[1] && names[2] != names[3]);
    }

    #[test]
    fn hair_behind_the_head_stays_with_the_front_only_where_it_would_leave_a_gap() {
        let back = FRINGE.strand([88.0, 150.0]);
        assert_eq!(back.ends, [1.0; 2]);
        let rear = |x: f64, y: f64| FRINGE.touch.rear(Some(back), dvec2(x, y));
        // It shows for 5 pixels between the first lock and the background.
        assert!(rear(87.0, 90.0) < 0.5);
        assert!(rear(87.0, 150.0) > 0.95 && rear(112.0, 80.0) > 0.9);
        // So does what is no strand.
        let fore = [[87.0, 90.0], [87.0, 150.0], [112.0, 80.0]];
        let fore = fore.map(|p| FRINGE.touch.fore(p.into()));
        assert!(
            fore[0] > 0.5 && fore[1] < 0.05 && fore[2] < 0.05,
            "{fore:?}"
        );
    }

    #[test]
    fn skin_above_an_ear_takes_the_tone_of_the_lock_over_it() {
        let mut stack = fringe();
        let at = stack.position("face").unwrap();
        let line = stack.layers[at].clone();
        let line = Layer {
            tag: "face-line-l".to_owned(),
            ..Layer::new("face-line-l", line.place, line.image)
        };
        stack.layers.insert(at + 1, line);
        // The skin shows through a speck between two locks as well.
        let speck = dvec2(197.5, 84.5);
        let hair = stack.position("front hair").unwrap();
        let at = stack.layers[hair].to_texel(speck);
        let image = stack.layers[hair].image.like(|(y, x)| {
            let off = dvec2(x as f64 + 0.5, y as f64 + 0.5) - at;
            let shown = stack.layers[hair].image[(y, x)];
            if off.abs().max_element() < 1.1 {
                [0; 4]
            } else {
                shown
            }
        });
        stack.layers[hair].repaint(image);
        let stack = Stack::new(stack.world, stack.layers);
        let skin = [230, 190, 170];
        for turned in [false, true] {
            let yaw = if turned { 20.0 } else { 0.0 };
            let cut = cutting_turned(stack.clone(), None, yaw);
            for name in ["face", "face-line-l"] {
                let layer = cut.layer(name);
                let colour = |x: f64, y: f64| {
                    let at = layer.to_texel(dvec2(x, y));
                    let [r, g, b, _] = layer.image[(at.y as usize, at.x as usize)];
                    [r, g, b]
                };
                let haired = |colour: [u8; 3]| (0..3).all(|i| colour[i] < HAIR[i]);
                assert!(haired(colour(196.5, 78.5)), "{name}");
                let bare = colour(speck.x, speck.y);
                assert!(if turned { haired(bare) } else { bare == skin });
                // The lock slides over the skin between that and the cheek.
                assert_eq!([colour(191.0, 78.5), colour(183.0, 98.5)], [skin; 2]);
            }
            // It goes as a head drawn turned comes to the front.
            let mut loose = cut.after.layers.iter().filter(|l| l.tag == HAIR_TIPS);
            assert_eq!(loose.any(|l| l.sample(speck) > 0.9), turned);
            assert!((0..3).all(|i| {
                let [own, drawn] = [&cut.after, &cut.before].map(|stack| seen(stack, speck)[i]);
                (own - drawn).abs() < 0.02
            }));
        }
    }

    #[test]
    fn hair_at_the_back_is_held_down_to_the_nape() {
        let a = frame::measure(&portrait()).unwrap();
        let from = |end: usize| {
            let guide: Vec<_> = (60..=end).map(|y| dvec2(100.0, y as f64)).collect();
            guide[leaves(&guide, &a)].y
        };
        // A long strand from the eyes on, a shorter one from above the mouth,
        // and one that ends there as a whole.
        assert_eq!([220, 150, 105].map(from), [95.0, 121.0, 60.0]);
    }

    #[test]
    fn a_strand_hangs_from_what_holds_it_as_that_is_now() {
        let a = frame::measure(&portrait()).unwrap();
        let hair = fringe().get("front hair").unwrap().clone();
        let strand = |number, x| {
            let guide = [dvec2(x, 30.0), dvec2(x, 90.0)];
            Strand::new(&hair, number, Vec::new(), &guide).swinging(&a, Feel::HAIR)
        };
        let [mut trunk, mut branch] = [strand(1, 100.0), strand(2, 110.0)];
        let from = Arc::clone(trunk.swing.as_ref().unwrap());
        branch.swing_mut().unwrap().trunk = Some(Hold::new(from, dvec2(100.0, 50.0)));
        trunk.swing_mut().unwrap().feel.limit = 0.1;
        let alone = linked(vec![branch.clone()]);
        assert!(alone[0].swing().unwrap().trunk.is_none());
        let both = linked(vec![trunk, branch]);
        let held = both[1].swing().unwrap().trunk.as_ref().unwrap();
        assert!(Arc::ptr_eq(&held.from, both[0].swing.as_ref().unwrap()));
    }

    #[test]
    fn a_strand_that_shows_what_is_below_it_swings_too() {
        let mut stack = fringe();
        stack.layers.retain(|layer| layer.tag != "back hair");
        let a = frame::measure(&stack).unwrap();
        let hair = stack.position("front hair").unwrap();
        stack.layers[hair].opacity = 0.9;
        let guide = [dvec2(150.0, 30.0), dvec2(150.0, 90.0)];
        let parts = vec!["front hair".to_owned()];
        let strand = Strand::new(&stack.layers[hair], 1, parts, &guide);
        let strands = [strand.swinging(&a, Feel::HAIR)];
        let touch = touching(&strands, &stack, a.face.w()).unwrap().unwrap();
        let name = Some(strands[0].name());
        let bends = touch.deforms(name, |_| Some(Vec::new()), |_| None, &[guide[1]]);
        assert!(bends.len() >= 3);
    }

    static RIG: LazyLock<build::Rig> = LazyLock::new(|| build::Rig::new(&fringe(), None).unwrap());

    fn model(rig: &build::Rig) -> Model {
        Model::from_clm_file(&build::document(rig).unwrap()).unwrap()
    }

    #[test]
    fn the_strands_of_a_fringe_swing_on_in_their_own_time_and_come_to_rest() {
        let model = model(&RIG);
        let mut puppet = Puppet::new(&model);
        puppet.tick(&model, 0.0);
        let id = |name: &str| ParamId::new(name).unwrap();
        let yaw = id("head_yaw");
        let bends = [1, 2, 3, 4, 5].map(|i| id(&format!("front_hair_strand_{i}_bend_1")));
        let mut swings = [const { Vec::new() }; 5];
        for frame in 0..300 {
            puppet.set_param_value(&yaw, 20.0 * (frame as f32 / 12.0).min(1.0));
            puppet.tick(&model, 1.0 / 60.0);
            for (swing, bend) in swings.iter_mut().zip(&bends) {
                swing.push(puppet.param_value(bend).unwrap());
            }
        }
        let halves = swings.each_ref().map(|swing| {
            let far = |part: &[f32]| part.iter().fold(0.0_f32, |far, v| far.max(v.abs()));
            assert!(far(swing) > 0.03 && far(&swing[120..]) < 0.03 * far(swing));
            let turns: Vec<_> = (20..120)
                .filter(|&i| swing[i] * swing[i - 1] < 0.0)
                .collect();
            (turns[4] - turns[0]) as f64 / 4.0
        });
        for pair in halves.windows(2) {
            assert!((pair[0] - pair[1]).abs() > 0.4, "{halves:?}");
        }
    }

    /// How far the first spring of a strand moves a place on another one,
    /// against one on itself, given the number of each and the place.
    fn along(rig: &build::Rig, own: (usize, [f64; 2]), other: (usize, [f64; 2])) -> f64 {
        let model = model(rig);
        let id = ParamId::new(format!("front_hair_strand_{}_bend_1", own.0)).unwrap();
        let [own, other] = [own, other].map(|(strand, [x, y])| {
            let p = [dvec2(x - 150.0, 200.0 - y)];
            let part = format!("front-hair-strand-{strand}");
            let hair = Points::on(&model, &part, &p).unwrap();
            hair.posed(&model, &[(&id, 0.1)]).unwrap()[0].distance(p[0])
        });
        other / own
    }

    #[test]
    fn strands_that_touch_part_along_a_line_but_not_before_the_background() {
        let hair: [(&[[f64; 2]], f64); 4] = [
            (
                &[[150.0, 20.0], [70.0, 45.0], [50.0, 90.0], [48.0, 170.0]],
                11.0,
            ),
            (
                &[[150.0, 20.0], [78.0, 45.0], [57.0, 90.0], [57.0, 185.0]],
                11.0,
            ),
            (&[[130.0, 20.0], [130.0, 130.0]], 28.0),
            (&[[152.0, 20.0], [152.0, 130.0]], 28.0),
        ];
        let stack = with(locks("front hair", [30.0, 10.0, 160.0, 180.0], &hair));
        let rig = build::Rig::new(&stack, None).unwrap();
        let before_the_ground = along(&rig, (1, [50.0, 110.0]), (2, [53.0, 110.0]));
        let along_a_line = along(&rig, (3, [139.0, 88.0]), (4, [143.0, 88.0]));
        let at_the_tips = along(&rig, (3, [130.0, 122.0]), (4, [150.0, 122.0]));
        assert!(before_the_ground > 0.75);
        assert!((0.15..0.6).contains(&along_a_line) && at_the_tips < 0.1);
    }

    #[test]
    fn hair_a_map_paints_black_keeps_still_however_its_springs_move() {
        let points = [98.0, 125.0, 151.0, 175.0, 202.0].map(|x| dvec2(x - 150.0, 114.0));
        let moved = |rig: &build::Rig| {
            let model = model(rig);
            let hair = Points::on(&model, "front-hair", &points).unwrap();
            let params: Vec<_> = Puppet::new(&model).param_ids().cloned().collect();
            let springs = params
                .iter()
                .filter(|id| id.as_str().starts_with("front_hair_"));
            let pose: Vec<_> = springs.map(|id| (id, 0.05)).collect();
            assert!(pose.len() >= 15);
            let moved = hair.posed(&model, &pose).unwrap();
            let far = moved.iter().zip(&points).map(|(p, q)| p.distance(*q));
            far.fold((f64::INFINITY, 0.0_f64), |(low, high), v| {
                (low.min(v), high.max(v))
            })
        };
        let (least, _) = moved(&RIG);
        assert!(least > 0.2, "{least}");
        let mut held = RIG.clone();
        let black = Rgba8::new(24, 28, [0, 0, 0, 255]);
        let layer = fringe();
        let map = Map::new(layer.get("front hair").unwrap(), &black, held.anchors.rx);
        held.hair_sway.insert("front hair".to_owned(), map);
        let (_, most) = moved(&held);
        assert!(most < 0.01, "{most}");
    }

    #[test]
    fn hair_a_map_paints_black_turns_with_the_skin_under_it() {
        let place = |x: f64| dvec2(x - 150.0, 125.0);
        let over = [125.0, 151.0, 175.0].map(place);
        let turned = |black: bool| {
            let mut rig = RIG.clone();
            let layer = fringe();
            let layer = layer.get("front hair").unwrap();
            let sheet = |grey| Rgba8::new(24, 28, [grey, grey, grey, 255]);
            let radius = rig.anchors.rx;
            let depth = crate::rig::hair_depth::Guide::new(layer, &sheet(220), radius);
            rig.hair_depth.insert("front hair".to_owned(), depth);
            if black {
                let map = Map::new(layer, &sheet(0), radius);
                rig.hair_sway.insert("front hair".to_owned(), map);
            }
            let model = model(&rig);
            let [yaw, pitch] = ["head_yaw", "head_pitch"].map(|id| ParamId::new(id).unwrap());
            let posed = |stem: &str, points: &[DVec2]| {
                let on = Points::on(&model, stem, points).unwrap();
                on.posed(&model, &[(&yaw, 24.0), (&pitch, 10.0)]).unwrap()
            };
            let slid = posed("front-hair", &over)
                .into_iter()
                .zip(posed("face", &over));
            let slid = slid.map(|(hair, skin)| hair.distance(skin));
            let beside = posed("front-hair", &[place(89.0)])[0];
            (slid.fold(0.0_f64, f64::max), beside)
        };
        let ((free, beside), (held, still_beside)) = (turned(false), turned(true));
        assert!(free > 2.0 && held < 0.5, "{free} {held}");
        // No skin shows at the outline of the head.
        let beside = beside.distance(still_beside);
        assert!(beside < 1.5, "{beside}");
    }
}
