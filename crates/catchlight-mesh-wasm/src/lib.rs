//! Renderer-independent playback. Hosts upload topology and textures once and
//! borrow the two frame buffers from WASM memory after each step.

use catchlight_core::{
    BlendMode, Mask, NodeIdx, NodeKind, Vec2,
    geometry::EvaluatedGeometry,
    load_budget::LoadBudget,
    texture::{EncodedTexture, PreppedTexture},
};
use catchlight_extension_expressions::{LIP_SYNC_VISEMES, LipSync, ShapeReader};
use catchlight_player::{DrawOrder, HitTester, Playback};
use serde::Serialize;
use wasm_bindgen::prelude::*;

fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Surface {
    Part {
        texture: u32,
        first: usize,
        count: usize,
    },
    Composite {
        mask_parts: Vec<u32>,
    },
}

#[derive(Debug, Serialize)]
struct Mesh {
    #[serde(flatten)]
    surface: Surface,
    blend: BlendMode,
    masks: Vec<(u32, &'static str)>,
    threshold: f32,
}

#[derive(Debug, Serialize)]
struct Layout {
    version: u32,
    bounds: [f32; 4],
    textures: Vec<[u32; 2]>,
    meshes: Vec<Option<Mesh>>,
}

/// One model and one independently controlled instance. Byte offsets are valid
/// until the next mutation or free. Reacquire memory.buffer after WASM calls.
#[wasm_bindgen]
#[derive(Debug)]
pub struct MeshPlayer {
    playback: Playback,
    hits: Option<HitTester>,
    layout: Layout,
    textures: Vec<PreppedTexture>,
    uvs: Vec<f32>,
    indices: Vec<u32>,
    order: DrawOrder,
    positions: Vec<f32>,
    draws: Vec<[f32; 9]>,
}

#[wasm_bindgen]
impl MeshPlayer {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8], max_texture_size: u32) -> Result<Self, String> {
        let playback = Playback::from_clm(bytes).map_err(|e| e.to_string())?;
        let bounds = playback.bounds().ok_or("no visible geometry")?;
        let (model, puppet) = playback.model_and_puppet();
        let active = puppet.render_textures();
        let encoded = active
            .iter()
            .map(|t| {
                let id = model
                    .texture_ids()
                    .get(t.0 as usize)
                    .ok_or("invalid texture index")?;
                model
                    .texture(id)
                    .map(EncodedTexture::from)
                    .ok_or("missing model texture")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut budget = LoadBudget::default();
        for texture in &encoded {
            texture.charge(&mut budget).map_err(|e| e.to_string())?;
        }
        let textures = encoded
            .iter()
            .map(|texture| texture.prepare(0, max_texture_size))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut layout = Layout {
            version: 2,
            bounds: [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y],
            textures: textures
                .iter()
                .map(|t| [t.texture.width, t.texture.height])
                .collect(),
            meshes: Vec::with_capacity(puppet.len()),
        };
        let mut uvs = Vec::new();
        let mut indices = Vec::new();
        for slot in 0..puppet.len() {
            if !puppet.is_evaluated(NodeIdx(slot as u32)) {
                layout.meshes.push(None);
                continue;
            }
            let node = puppet
                .get(NodeIdx(slot as u32))
                .ok_or("missing puppet node")?;
            let part = match &node.kind {
                NodeKind::Composite(group) => {
                    layout.meshes.push(Some(Mesh {
                        surface: Surface::Composite {
                            mask_parts: Vec::new(),
                        },
                        blend: group.blend_mode,
                        masks: group
                            .masks
                            .iter()
                            .map(|m| (m.source.0, m.mode.name()))
                            .collect(),
                        threshold: group.mask_threshold,
                    }));
                    continue;
                }
                NodeKind::Part(part) if part.albedo_texture.is_some() => part,
                _ => {
                    layout.meshes.push(None);
                    continue;
                }
            };
            if puppet
                .render_nodes()
                .binary_search_by_key(&(slot as u32), |n| n.0)
                .is_err()
            {
                layout.meshes.push(None);
                continue;
            }
            let index = part.albedo_texture.ok_or("missing texture")?.0;
            let texture = active
                .binary_search_by_key(&index, |t| t.0)
                .map_err(|_| "missing active texture")? as u32;
            let image = textures
                .get(texture as usize)
                .ok_or("invalid texture index")?;
            if image.texture.width.max(image.texture.height) > max_texture_size {
                return Err("model texture exceeds device limit".into());
            }
            let mesh = &part.mesh;
            let offset = u32::try_from(uvs.len() / 2).map_err(|_| "too many vertices")?;
            let first = indices.len();
            if mesh.uvs.len() != mesh.vertices.len() {
                return Err("incomplete mesh UVs".into());
            }
            for &uv in &mesh.uvs {
                uvs.extend(image.uv_crop.map_or(uv, |crop| crop.map(uv)).to_array());
            }
            indices.extend(mesh.indices.iter_u32().map(|index| index + offset));
            layout.meshes.push(Some(Mesh {
                surface: Surface::Part {
                    texture,
                    first,
                    count: indices.len() - first,
                },
                blend: part.blend_mode,
                masks: part
                    .masks
                    .iter()
                    .map(|Mask { source, mode }| (source.0, mode.name()))
                    .collect(),
                threshold: part.mask_threshold,
            }));
        }
        // Composite masks use the union of descendant silhouettes, including
        // hidden children. Only mask sources need a second traversal.
        let mut sources = vec![false; puppet.len()];
        for mesh in layout.meshes.iter().flatten() {
            for &(slot, _) in &mesh.masks {
                if !layout
                    .meshes
                    .get(slot as usize)
                    .is_some_and(Option::is_some)
                {
                    return Err("mask without a drawable source".into());
                }
                sources[slot as usize] = true;
            }
        }
        for (slot, mesh) in layout.meshes.iter_mut().enumerate() {
            if sources[slot]
                && let Some(Mesh {
                    surface: Surface::Composite { mask_parts },
                    ..
                }) = mesh
            {
                for id in puppet.tree().descendants(NodeIdx(slot as u32)) {
                    if matches!(puppet.get(id).map(|n| &n.kind), Some(NodeKind::Part(p)) if p.albedo_texture.is_some())
                    {
                        mask_parts.push(id.0);
                    }
                }
            }
        }
        Ok(Self {
            draws: Vec::with_capacity(puppet.len()),
            positions: Vec::with_capacity(uvs.len()),
            playback,
            hits: None,
            layout,
            textures,
            uvs,
            indices,
            order: DrawOrder::default(),
        })
    }

    pub fn layout(&self) -> Result<String, String> {
        serde_json::to_string(&self.layout).map_err(|e| e.to_string())
    }

    pub fn take_uvs(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.uvs)
    }

    pub fn take_indices(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.indices)
    }

    /// Premultiplied linear RGBA encoded for an sRGB texture.
    pub fn texture(&self, index: usize) -> Result<usize, String> {
        self.textures
            .get(index)
            .map(|t| t.texture.rgba.as_ptr() as usize)
            .ok_or_else(|| "unknown texture".into())
    }

    pub fn release_textures(&mut self) {
        self.textures.clear();
    }

    pub fn play(&mut self, clip: &str) -> bool {
        self.playback.play(clip)
    }

    pub fn clips(&self) -> Vec<String> {
        self.playback.clips()
    }

    pub fn playing(&self) -> bool {
        self.playback.playing().is_some()
    }

    pub fn stop(&mut self) {
        self.playback.stop();
    }

    pub fn blink(&mut self, enabled: bool) {
        self.playback.set_blinking(enabled);
    }

    pub fn motion(&mut self, enabled: bool) {
        self.playback.set_motion_paused(!enabled);
    }

    pub fn express(&mut self, name: &str, seconds: f32, weight: Option<f32>) -> bool {
        self.playback.express(
            (!name.is_empty()).then_some(name),
            weight.unwrap_or(1.0),
            seconds,
            None,
        )
    }

    pub fn look_at(&mut self, x: Option<f32>, y: Option<f32>) {
        self.playback
            .look_at(x.zip(y).map(|(x, y)| Vec2::new(x, y)));
    }

    pub fn head_turn(&mut self, amount: f32) {
        self.playback.set_head_turn(amount);
    }

    pub fn zone_bounds(&self, zone: &str) -> Option<Vec<f32>> {
        let bounds = self.playback.zone_bounds(zone)?;
        Some(vec![bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y])
    }

    /// Parts and body zones under a press, in model coordinates.
    pub fn touch(&mut self, x: f32, y: f32) -> Option<String> {
        let (model, puppet) = self.playback.model_and_puppet();
        let hits = self.hits.get_or_insert_with(|| {
            let mut hits = HitTester::new(10, 4);
            for t in puppet.render_textures() {
                hits.prepare(model, t.0 as usize);
            }
            hits
        });
        let touch = hits.touch(model, puppet, Vec2::new(x, y))?;
        serde_json::to_string(&touch).ok()
    }

    pub fn set_param(&mut self, id: &str, value: f32) -> bool {
        value.is_finite()
            && id
                .parse()
                .is_ok_and(|id| self.playback.set_param(&id, value))
    }

    pub fn control(&mut self, name: &str, value: Option<f32>) {
        self.playback.set_control(name, value);
    }

    pub fn controls(&self) -> Vec<String> {
        self.playback.controls()
    }

    pub fn expressions(&self) -> Vec<String> {
        self.playback.expressions()
    }

    pub fn expression_weight(&mut self, name: &str, weight: Option<f32>) {
        self.playback.set_expression_weight(name, weight);
    }

    pub fn params(&self) -> Result<String, String> {
        serde_json::to_string(&self.playback.params()).map_err(|e| e.to_string())
    }

    pub fn visemes(&self) -> Vec<String> {
        self.playback.visemes()
    }

    #[wasm_bindgen(js_name = lipSyncVisemes)]
    pub fn lip_sync_visemes(&self) -> Vec<String> {
        LIP_SYNC_VISEMES.map(String::from).to_vec()
    }

    /// Sets or releases one mouth shape for the next step.
    pub fn viseme(&mut self, name: &str, weight: Option<f32>) {
        self.playback.queue_viseme_weight(name, weight);
    }

    #[wasm_bindgen(js_name = pushVoice)]
    pub fn push_voice(&mut self, samples: &[f32], sample_rate: f32, reader: Option<String>) {
        let reader = match reader.as_deref() {
            None | Some("fitted") => ShapeReader::Fitted,
            Some("formants") => ShapeReader::Formants,
            Some(_) => return,
        };
        self.playback.push_voice(samples, sample_rate, reader);
    }

    #[wasm_bindgen(js_name = voiceLatency)]
    pub fn voice_latency(&self, sample_rate: f32) -> f32 {
        LipSync::latency(sample_rate.round().clamp(1.0, u32::MAX as f32) as u32)
    }

    pub fn voice(&self) -> Option<String> {
        serde_json::to_string(&self.playback.voice()?).ok()
    }

    #[wasm_bindgen(js_name = clearVoice)]
    pub fn clear_voice(&mut self) {
        self.playback.clear_voice();
    }

    /// Mask sources can be hidden or pass through, so they may have no draw packet.
    pub fn composite_mask_visible(&self, slot: u32) -> bool {
        let (_, puppet) = self.playback.model_and_puppet();
        matches!(puppet.get(NodeIdx(slot)).map(|n| &n.kind),
            Some(NodeKind::Composite(group)) if group.opacity > group.mask_threshold)
    }

    /// Number of back-to-front draw packets after advancing by dt seconds.
    pub fn step(&mut self, dt: f32) -> Result<usize, String> {
        if !dt.is_finite() || dt < 0.0 {
            return Err("invalid frame duration".into());
        }
        self.playback.tick(dt);
        let (model, puppet) = self.playback.model_and_puppet();
        let frame = EvaluatedGeometry::new(model, puppet).map_err(|e| e.to_string())?;
        self.positions.clear();
        for &idx in puppet.render_nodes().iter() {
            if !matches!(
                &self.layout.meshes[idx.0 as usize],
                Some(Mesh {
                    surface: Surface::Part { .. },
                    ..
                })
            ) {
                continue;
            }
            let id = puppet.node_id(idx).ok_or("missing mesh node")?;
            let mesh = frame.mesh(id).map_err(|e| e.to_string())?;
            self.positions
                .extend(mesh.vertices().flat_map(|v| [v.world.x, v.world.y]));
        }
        self.draws.clear();
        for (scope, idx) in self.order.evaluate(&self.playback) {
            let (opacity, tint, screen) = match puppet.get(idx).map(|n| &n.kind) {
                Some(NodeKind::Part(p)) => (p.opacity, p.tint, p.screen_tint),
                Some(NodeKind::Composite(c)) => (c.opacity, c.tint, c.screen_tint),
                _ => continue,
            };
            let [r, g, b] = tint.to_array().map(linear);
            let [sr, sg, sb] = screen.to_array().map(linear);
            self.draws.push([
                idx.0 as f32,
                opacity,
                r,
                g,
                b,
                sr,
                sg,
                sb,
                scope.map_or(-1., |id| id.0 as f32),
            ]);
        }
        Ok(self.draws.len())
    }

    /// Interleaved f32 world XY (Y up) in the same order as `take_uvs`.
    pub fn positions(&self) -> usize {
        self.positions.as_ptr() as usize
    }

    /// Nine f32s: slot, opacity, linear RGB tint and screen tint, then parent scope (-1 for root).
    pub fn draws(&self) -> usize {
        self.draws.as_ptr() as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::io::Result<Vec<u8>> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models");
        std::fs::read(root.join(format!("{name}.clm")))
    }

    #[test]
    fn disabled_art_needs_no_texture_decode_or_vertex_range()
    -> Result<(), Box<dyn std::error::Error>> {
        use catchlight_core::{
            Model, ModelNode, ModelNodeKind, ModelTexture, NodeId, TexId,
            formats::clm::{TextureAlpha, TextureEncoding},
        };
        let mut model = Model::from_clm_bytes(&fixture("two_param_grid")?)?;
        let mut player = MeshPlayer::new(&model.to_clm_bytes()?, 4096)?;
        let count = player.step(0.)?;
        let root = model.root().ok_or("missing root")?.clone();
        let id = NodeId::new("hidden")?;
        let mesh = model
            .nodes_in_order()
            .into_iter()
            .find_map(|id| model.node_mesh(&id).cloned())
            .ok_or("missing mesh")?;
        model.add_node_with_id(
            id.clone(),
            &root,
            ModelNode::new(
                "hidden",
                ModelNodeKind::Part(catchlight_core::ModelPart::new(mesh)),
            ),
        )?;
        model.update_node(&id, |n| n.enabled = false)?;
        model.add_texture_with_id(
            TexId::new("unreadable")?,
            &id,
            ModelTexture {
                data: vec![0, 1, 2].into(),
                alpha: TextureAlpha::Straight,
                encoding: TextureEncoding::Png,
            },
        )?;
        let mut with_room = MeshPlayer::new(&model.to_clm_bytes()?, 4096)?;
        assert_eq!(with_room.step(0.)?, count);
        assert_eq!(with_room.positions, player.positions);
        assert_eq!(with_room.layout.textures, player.layout.textures);
        assert_eq!(with_room.uvs, player.uvs);
        model.update_node(&id, |n| n.enabled = true)?;
        assert!(MeshPlayer::new(&model.to_clm_bytes()?, 4096).is_err());
        Ok(())
    }

    #[test]
    fn independent_instances_reuse_buffers_while_pose_and_opacity_change()
    -> Result<(), Box<dyn std::error::Error>> {
        let bytes = fixture("two_param_grid")?;
        let mut a = MeshPlayer::new(&bytes, 4096)?;
        let mut b = MeshPlayer::new(&bytes, 4096)?;
        assert_eq!(a.take_uvs().len(), 16);
        let indices = a.take_indices();
        assert_eq!(indices.len(), 12);
        assert!(indices[6..].iter().all(|i| (4..8).contains(i)));
        a.release_textures();
        assert!(a.texture(0).is_err());
        assert_eq!(a.step(0.)?, 2);
        let pointers = (a.positions(), a.draws());
        assert!(a.set_param("param-2", 10.));
        assert_eq!(a.step(0.016)?, 2);
        assert_eq!(b.step(0.016)?, 2);
        assert_eq!((a.positions(), a.draws()), pointers);
        assert_eq!(a.positions.len(), 16);
        assert_eq!(a.positions[8], 45.);
        assert_eq!(b.positions[8], 20.);
        assert_eq!(a.draws[0], [1., 0.25, 1., 1., 1., 0., 0., 0., -1.]);
        assert_eq!(b.draws[0][1], 1.);
        assert_eq!(a.draws[1][0], 2.);
        Ok(())
    }

    #[test]
    fn mask_slots_resolve_and_composite_children_keep_their_scope()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut player = MeshPlayer::new(&fixture("disk_masked_by_disk")?, 4096)?;
        let masks = player
            .layout
            .meshes
            .iter()
            .flatten()
            .flat_map(|m| &m.masks)
            .collect::<Vec<_>>();
        assert_eq!(masks.len(), 1);
        assert_eq!(masks[0].1, "mask");
        assert!(player.layout.meshes[masks[0].0 as usize].is_some());
        assert!(player.step(f32::NAN).is_err());
        let mut nested = MeshPlayer::new(&fixture("composite_blit_uniforms")?, 4096)?;
        let vertices = nested.take_uvs().len();
        nested.step(0.)?;
        assert_eq!(nested.positions.len(), vertices);
        assert!(nested.draws.iter().any(|d| d[8] >= 0. && d[1] == 0.7));
        for packet in &nested.draws {
            let parent = packet[8];
            if parent >= 0. {
                assert!(nested.draws.iter().any(|d| d[0] == parent));
            }
        }
        Ok(())
    }
}
