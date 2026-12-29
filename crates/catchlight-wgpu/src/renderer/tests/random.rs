use super::{composite, context, mask, masked, part, place, quad, tinted};
use crate::{DrawableInfo, MaskSourceData, MaskSources, RenderList, StencilMode};
use catchlight_core::{BlendMode, MaskMode};
use glam::{Mat4, Vec3, vec3};

/// The `SplitMix64` generator: a seed makes the same numbers on every machine.
struct Random(u64);

impl Random {
    fn below(&mut self, count: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((bits ^ (bits >> 31)) % count as u64) as usize
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    fn unit(&mut self) -> f32 {
        self.below(1 << 16) as f32 / (1 << 16) as f32
    }
}

/// Makes a list as a puppet would: a mesh has one place in it, and one part
/// draws it, but any number of drawables are masked by it.
struct Lists {
    random: Random,
    /// By slot. Some are off screen.
    places: Vec<Mat4>,
    undrawn: Vec<u32>,
    /// What masks the latest drawable; its neighbour often shares it.
    masks: MaskSources,
    list: RenderList,
}

impl Lists {
    fn make(seed: u64, meshes: u32) -> RenderList {
        let mut random = Random(seed);
        let mut place = || random.unit() * 2.6 - 1.3;
        let places = (0..meshes)
            .map(|_| Mat4::from_translation(vec3(place(), place(), 0.0)))
            .collect();
        let mut lists = Self {
            random,
            places,
            undrawn: (0..meshes).collect(),
            masks: MaskSources::new(),
            list: RenderList::default(),
        };
        lists.list.root_drawables = lists.canvas(2);
        lists.list
    }

    /// What one canvas shows, with composites up to `depth` deep.
    fn canvas(&mut self, depth: u32) -> Vec<DrawableInfo> {
        let count = 1 + self.random.below(8);
        (0..count).filter_map(|_| self.drawable(depth)).collect()
    }

    fn drawable(&mut self, depth: u32) -> Option<DrawableInfo> {
        let blend = if self.random.one_in(3) {
            BlendMode::ALL[self.random.below(BlendMode::ALL.len())]
        } else {
            BlendMode::Normal
        };
        let mut drawable = if depth > 0 && self.random.one_in(4) {
            let id = self.list.composite_children.len() as u32;
            self.list.set_children(id, Vec::new());
            let children = self.canvas(depth - 1);
            self.list.set_children(id, children);
            composite(id, 1.0, blend)
        } else {
            let slot = self.undrawn.pop()?;
            let mut part = part(slot, 0.0, blend);
            place(&mut part, self.places[slot as usize]);
            part
        };
        if self.random.one_in(3) {
            drawable.opacity = self.random.unit();
        }
        if self.random.one_in(3) {
            let mut channel = || self.random.unit();
            drawable = tinted(drawable, Vec3::new(channel(), channel(), channel()));
        }
        if self.random.one_in(2) {
            self.masks.clear();
        }
        while self.random.one_in(4) {
            let slot = self.random.below(self.places.len());
            let mode = [MaskMode::Mask, MaskMode::DodgeMask][self.random.below(2)];
            let mut source = mask(slot as u32, 0.0, mode);
            if let MaskSourceData::Part { transform, .. } = &mut source {
                *transform = self.places[slot];
            }
            self.masks.push(source);
        }
        Some(masked(drawable, &self.masks))
    }
}

#[test]
fn a_frame_looks_as_if_its_drawables_were_drawn_one_by_one() {
    const WHITE: Option<wgpu::Color> = Some(wgpu::Color::WHITE);
    let sizes = [0.2, 0.35, 0.5, 0.9, 1.6];
    let meshes: Vec<_> = sizes
        .iter()
        .flat_map(|&width| sizes.map(|height| quad(width, height)))
        .collect();
    let mut one_by_one = context(48, StencilMode::Auto, &meshes);
    let mut at_once = [StencilMode::Auto, StencilMode::Off].map(|s| context(48, s, &meshes));
    for seed in 0..50 {
        let list = Lists::make(seed, meshes.len() as u32);
        one_by_one.render(&RenderList::default(), WHITE);
        for drawable in &list.root_drawables {
            let alone = RenderList {
                root_drawables: vec![drawable.clone()],
                ..list.clone()
            };
            one_by_one.render(&alone, None);
        }
        let expected = one_by_one.read_rgba().unwrap();
        for ctx in &mut at_once {
            ctx.render(&list, WHITE);
            let pixels = ctx.read_rgba().unwrap();
            let off = pixels.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b));
            // The two kinds of mask do not round every pixel alike.
            assert!(off.max() <= Some(4), "list {seed}");
        }
    }
}
