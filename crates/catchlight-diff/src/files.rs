//! Two decoded model files compared item by item.

use std::collections::BTreeMap;

use catchlight_core::extension::{Extension, Payload, RawExtension, decode_as};
use catchlight_core::formats::clm::{
    ClmBinding, ClmExtension, ClmFile, ClmIndices, ClmMask, ClmMesh, ClmNode, ClmNodeKind,
    ClmParam, ClmPayload, ClmStructure, ClmTexture, ClmWeld,
};
use catchlight_extension_animations::{Animations, Clip};
use catchlight_extension_expressions::{Expression, Expressions, Group, Target};
use serde::Serialize;

use crate::{Change, Diff, Field, Kind, NONE, What};

/// Empty exactly when `a == b`.
#[must_use]
pub fn files(a: &ClmFile, b: &ClmFile) -> Diff {
    let mut out = Vec::new();
    let names = Names::of(a, b);

    compare(
        Kind::Node,
        node_kind,
        keyed(&a.doc.nodes, |n| n.id.to_string()),
        keyed(&b.doc.nodes, |n| n.id.to_string()),
        |n| Some(n.name.clone()),
        node_fields,
        &mut out,
    );
    compare(
        Kind::Param,
        |_| Kind::Param,
        keyed(&a.doc.params, |p| p.id.to_string()),
        keyed(&b.doc.params, |p| p.id.to_string()),
        |p| Some(p.name.clone()),
        param_fields,
        &mut out,
    );
    compare(
        Kind::Texture,
        |_| Kind::Texture,
        keyed(&a.textures, |t| t.id.to_string()),
        keyed(&b.textures, |t| t.id.to_string()),
        |t| names.painting(t.id.as_ref()),
        texture_fields,
        &mut out,
    );
    compare(
        Kind::Binding,
        |_| Kind::Binding,
        keyed(&a.doc.bindings, binding_key),
        keyed(&b.doc.bindings, binding_key),
        |binding| names.node(binding.node.as_str()),
        binding_fields,
        &mut out,
    );
    compare(
        Kind::Weld,
        |_| Kind::Weld,
        keyed(&a.doc.welds, weld_key),
        keyed(&b.doc.welds, weld_key),
        |weld| {
            Some(format!(
                "{} and {}",
                names.node(weld.a.as_str())?,
                names.node(weld.b.as_str())?
            ))
        },
        weld_fields,
        &mut out,
    );

    // Data this build cannot decode reads as none here, and still shows as
    // a changed extension.
    let (animations_a, animations_b) = (typed::<Animations>(a), typed::<Animations>(b));
    let clips = |animations: &Option<Animations>| {
        animations
            .as_ref()
            .map_or_default(|animations| animations.clips().collect::<Vec<_>>())
    };
    let (clips_a, clips_b) = (clips(&animations_a), clips(&animations_b));
    compare(
        Kind::Animation,
        |_| Kind::Animation,
        keyed(&clips_a, |clip| clip.name.clone()),
        keyed(&clips_b, |clip| clip.name.clone()),
        |_| None,
        animation_fields,
        &mut out,
    );

    let (expressions_a, expressions_b) = (typed::<Expressions>(a), typed::<Expressions>(b));
    for (group, kind) in [
        (Group::Expression, Kind::Expression),
        (Group::Viseme, Kind::Viseme),
    ] {
        let members = |expressions: &Option<Expressions>| {
            expressions
                .as_ref()
                .map_or_default(|expressions| expressions.all(group).collect::<Vec<_>>())
        };
        let (members_a, members_b) = (members(&expressions_a), members(&expressions_b));
        compare(
            kind,
            |_| kind,
            keyed(&members_a, |member| member.name.clone()),
            keyed(&members_b, |member| member.name.clone()),
            |_| None,
            expression_fields,
            &mut out,
        );
    }

    extensions(&a.doc, &b.doc, &mut out);

    if out.is_empty() && a != b {
        out.push(Change {
            kind: Kind::Model,
            item: None,
            name: None,
            what: What::Changed,
            fields: Vec::new(),
        });
    }
    let reads = |file: &ClmFile, key: &str, decoded: bool| {
        decoded || !file.doc.extensions.contains_key(key)
    };
    let read = [
        (
            Animations::KEY,
            animations_a.is_some(),
            animations_b.is_some(),
        ),
        (
            Expressions::KEY,
            expressions_a.is_some(),
            expressions_b.is_some(),
        ),
    ]
    .into_iter()
    .filter(|&(key, in_a, in_b)| reads(a, key, in_a) && reads(b, key, in_b))
    .map(|(key, ..)| key.to_owned())
    .collect();
    Diff { changes: out, read }
}

/// What a person calls the items a texture, binding or weld belongs to:
/// nodes by their names, the newer side's first.
struct Names {
    nodes: BTreeMap<String, String>,
    /// A texture's parts, by their names.
    paints: BTreeMap<String, Vec<String>>,
}

impl Names {
    fn of(a: &ClmFile, b: &ClmFile) -> Self {
        let mut names = Self {
            nodes: BTreeMap::new(),
            paints: BTreeMap::new(),
        };
        for file in [b, a] {
            for node in &file.doc.nodes {
                let name = node.name.trim();
                if name.is_empty() {
                    continue;
                }
                names
                    .nodes
                    .entry(node.id.to_string())
                    .or_insert_with(|| name.to_owned());
                if let ClmNodeKind::Part(part) = &node.kind
                    && let Some(texture) = &part.albedo
                {
                    let parts = names.paints.entry(texture.to_string()).or_default();
                    if !parts.iter().any(|p| p == name) {
                        parts.push(name.to_owned());
                    }
                }
            }
        }
        names
    }

    fn node(&self, id: &str) -> Option<String> {
        self.nodes.get(id).cloned()
    }

    /// The parts a texture paints, as in `Torso` or `Torso and Arm`.
    fn painting(&self, texture: &str) -> Option<String> {
        let parts = self.paints.get(texture)?;
        Some(match parts.as_slice() {
            [] => return None,
            [one] => one.clone(),
            [first, rest @ ..] if rest.len() == 1 => format!("{first} and {}", rest[0]),
            [first, rest @ ..] => format!("{first} and {} more", rest.len()),
        })
    }
}

/// A motion response node is one on either side.
const fn node_kind(node: &ClmNode) -> Kind {
    match node.kind {
        ClmNodeKind::MotionResponse(_) => Kind::MotionResponse,
        _ => Kind::Node,
    }
}

/// The maintained extension `T` as `file` stores it, decoded as a model's
/// typed read decodes it; `None` when it is absent or unreadable here.
fn typed<T: Extension>(file: &ClmFile) -> Option<T> {
    raw(file, T::KEY).and_then(|raw| decode_as::<T>(raw).ok())
}

fn raw(file: &ClmFile, key: &str) -> Option<RawExtension> {
    let ClmExtension::Maintained {
        version,
        refs,
        payload,
    } = file.doc.extensions.get(key)?
    else {
        return None;
    };
    let payload = match payload {
        ClmPayload::Json(json) => Payload::Json(json.clone()),
        ClmPayload::Bytes(_) => Payload::Bytes(
            file.extensions
                .iter()
                .find(|blob| blob.key.as_str() == key)?
                .data
                .as_slice()
                .into(),
        ),
    };
    Some(RawExtension {
        version: *version,
        refs: refs.clone(),
        payload,
    })
}

/// A duplicate key keeps the first element, so a hostile file is compared
/// rather than panicked on.
struct Keyed<'a, T> {
    by_key: BTreeMap<String, &'a T>,
    order: Vec<String>,
}

fn keyed<T>(items: &[T], key: impl Fn(&T) -> String) -> Keyed<'_, T> {
    let mut by_key = BTreeMap::new();
    let mut order = Vec::with_capacity(items.len());
    for item in items {
        let k = key(item);
        by_key.entry(k.clone()).or_insert(item);
        order.push(k);
    }
    Keyed { by_key, order }
}

type Fields = BTreeMap<String, String>;

/// `category` is what a reorder is reported as; `kind` is each item's own,
/// and `name` what a person calls it, if anything.
fn compare<T: PartialEq>(
    category: Kind,
    kind: impl Fn(&T) -> Kind,
    a: Keyed<'_, T>,
    b: Keyed<'_, T>,
    name: impl Fn(&T) -> Option<String>,
    fields: impl Fn(&T) -> Fields,
    out: &mut Vec<Change>,
) {
    let change = |kind, key: &String, item: &T, what, fields| Change {
        kind,
        item: Some(key.clone()),
        name: name(item),
        what,
        fields,
    };
    for (key, right) in &b.by_key {
        if !a.by_key.contains_key(key) {
            let listed = fields(right)
                .into_iter()
                .map(|(name, value)| Field {
                    name,
                    before: None,
                    after: Some(value),
                })
                .collect();
            out.push(change(kind(right), key, right, What::Added, listed));
        }
    }
    for (key, left) in &a.by_key {
        match b.by_key.get(key) {
            None => {
                let listed = fields(left)
                    .into_iter()
                    .map(|(name, value)| Field {
                        name,
                        before: Some(value),
                        after: None,
                    })
                    .collect();
                out.push(change(kind(left), key, left, What::Removed, listed));
            }
            Some(right) if left != right => {
                let own = if kind(right) == Kind::MotionResponse {
                    Kind::MotionResponse
                } else {
                    kind(left)
                };
                let (mut mine, mut mesh) = (Vec::new(), Vec::new());
                for field in field_diff(&fields(left), &fields(right)) {
                    match field.name.strip_prefix("mesh.") {
                        Some(name) if category == Kind::Node => mesh.push(Field {
                            name: name.to_owned(),
                            ..field
                        }),
                        _ => mine.push(field),
                    }
                }
                if !mine.is_empty() || mesh.is_empty() {
                    out.push(change(own, key, right, What::Changed, mine));
                }
                if !mesh.is_empty() {
                    out.push(change(Kind::Mesh, key, right, What::Changed, mesh));
                }
            }
            Some(_) => {}
        }
    }

    let shared = |k: &Keyed<'_, T>, other: &Keyed<'_, T>| -> Vec<String> {
        k.order
            .iter()
            .filter(|key| other.by_key.contains_key(*key))
            .cloned()
            .collect()
    };
    if shared(&a, &b) != shared(&b, &a) {
        out.push(Change {
            kind: category,
            item: None,
            name: None,
            what: What::Reordered,
            fields: Vec::new(),
        });
    }
}

fn field_diff(a: &Fields, b: &Fields) -> Vec<Field> {
    let mut out = Vec::new();
    for (field, before) in a {
        match b.get(field) {
            Some(after) if after == before => {}
            after => out.push(Field {
                name: field.clone(),
                before: Some(before.clone()),
                after: after.cloned(),
            }),
        }
    }
    for (field, after) in b {
        if !a.contains_key(field) {
            out.push(Field {
                name: field.clone(),
                before: None,
                after: Some(after.clone()),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn extensions(a: &ClmStructure, b: &ClmStructure, out: &mut Vec<Change>) {
    let change =
        |key: &str, what, before: Option<&ClmExtension>, after: Option<&ClmExtension>| Change {
            kind: Kind::Extension,
            item: Some(key.to_owned()),
            name: None,
            what,
            fields: vec![Field {
                name: "value".to_owned(),
                before: before.map(render),
                after: after.map(render),
            }],
        };
    for (key, before) in &a.extensions {
        match b.extensions.get(key) {
            None => out.push(change(key.as_str(), What::Removed, Some(before), None)),
            Some(after) if after != before => out.push(change(
                key.as_str(),
                What::Changed,
                Some(before),
                Some(after),
            )),
            Some(_) => {}
        }
    }
    for (key, after) in &b.extensions {
        if !a.extensions.contains_key(key) {
            out.push(change(key.as_str(), What::Added, None, Some(after)));
        }
    }
}

fn render(value: &ClmExtension) -> String {
    match value {
        ClmExtension::Json(json) => render_json(json),
        ClmExtension::Bytes(marker) => {
            format!("{} bytes, blake3 {}", marker.size, marker.hash)
        }
        ClmExtension::Maintained {
            version,
            refs,
            payload,
        } => {
            let payload = match payload {
                ClmPayload::Json(json) => render_json(json),
                ClmPayload::Bytes(marker) => {
                    format!("{} bytes, blake3 {}", marker.size, marker.hash)
                }
            };
            format!("version {version}, {} reference(s), {payload}", refs.len())
        }
    }
}

fn render_json(value: &serde_json::Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "<unrenderable>".to_string())
}

fn node_fields(n: &ClmNode) -> Fields {
    let mut f = Fields::new();
    f.insert(
        "parent".into(),
        n.parent
            .as_ref()
            .map_or_else(|| NONE.to_string(), |p| format!("{:?}", p.as_str())),
    );
    f.insert("name".into(), format!("{:?}", n.name));
    f.insert("enabled".into(), n.enabled.to_string());
    f.insert("z_order".into(), n.z_order.to_string());
    f.insert("lock_to_root".into(), n.lock_to_root.to_string());
    for (i, axis) in ["x", "y", "z"].iter().enumerate() {
        f.insert(
            format!("translation.{axis}"),
            n.transform.translation[i].to_string(),
        );
        f.insert(
            format!("rotation.{axis}"),
            n.transform.rotation[i].to_string(),
        );
    }
    for (i, axis) in ["x", "y"].iter().enumerate() {
        f.insert(format!("scale.{axis}"), n.transform.scale[i].to_string());
    }

    match &n.kind {
        ClmNodeKind::MotionResponse(r) => {
            f.insert("kind".into(), "MotionResponse".into());
            f.insert("period_s".into(), r.period_s.to_string());
            f.insert("damping_ratio".into(), r.damping_ratio.to_string());
            f.insert("inputs".into(), format!("{:?}", r.inputs));
            f.insert(
                "output_param".into(),
                r.output_param
                    .as_ref()
                    .map_or_else(|| NONE.into(), ToString::to_string),
            );
        }
        ClmNodeKind::Group => {
            f.insert("kind".into(), "Group".into());
        }
        ClmNodeKind::Part(p) => {
            f.insert("kind".into(), "Part".into());
            f.insert("opacity".into(), p.opacity.to_string());
            f.insert("blend_mode".into(), enum_name(&p.blend_mode));
            f.insert("mask_threshold".into(), p.mask_threshold.to_string());
            colours(&mut f, p.tint, p.screen_tint);
            f.insert(
                "albedo".into(),
                p.albedo
                    .as_ref()
                    .map_or_else(|| NONE.to_string(), |t| format!("{:?}", t.as_str())),
            );
            mesh(&mut f, &p.mesh);
            f.insert("masks".into(), masks(&p.masks));
            f.insert(
                "slots".into(),
                format!("{} slots, {}", p.slots.len(), digest(&p.slots)),
            );
        }
        ClmNodeKind::Composite(c) => {
            f.insert("kind".into(), "Composite".into());
            f.insert("opacity".into(), c.opacity.to_string());
            f.insert("blend_mode".into(), enum_name(&c.blend_mode));
            f.insert("mask_threshold".into(), c.mask_threshold.to_string());
            f.insert(
                "propagate_meshgroup".into(),
                c.propagate_meshgroup.to_string(),
            );
            colours(&mut f, c.tint, c.screen_tint);
            f.insert("masks".into(), masks(&c.masks));
        }
        ClmNodeKind::MeshGroup(g) => {
            f.insert("kind".into(), "MeshGroup".into());
            f.insert(
                "translate_children".into(),
                g.translate_children.to_string(),
            );
            mesh(&mut f, &g.mesh);
        }
    }
    f
}

fn colours(f: &mut Fields, tint: [f32; 3], screen_tint: [f32; 3]) {
    for (i, c) in ["r", "g", "b"].iter().enumerate() {
        f.insert(format!("tint.{c}"), tint[i].to_string());
        f.insert(format!("screen_tint.{c}"), screen_tint[i].to_string());
    }
}

fn masks(masks: &[ClmMask]) -> String {
    let rendered: Vec<String> = masks
        .iter()
        .map(|m| format!("{}:{}", m.source, m.mode.name()))
        .collect();
    format!("[{}]", rendered.join(", "))
}

fn mesh(f: &mut Fields, m: &ClmMesh) {
    f.insert(
        "mesh.verts".into(),
        format!("{} values, {}", m.verts.len(), digest(&m.verts)),
    );
    f.insert(
        "mesh.uvs".into(),
        format!("{} values, {}", m.uvs.len(), digest(&m.uvs)),
    );
    let (width, count) = match &m.indices {
        ClmIndices::U16(v) => ("u16", v.len()),
        ClmIndices::U32(v) => ("u32", v.len()),
    };
    f.insert(
        "mesh.indices".into(),
        format!("{width}, {count} values, {}", digest(&m.indices)),
    );
    f.insert(
        "mesh.origin".into(),
        format!("[{}, {}]", m.origin[0], m.origin[1]),
    );
}

fn param_fields(p: &ClmParam) -> Fields {
    let mut f = Fields::new();
    f.insert("name".into(), format!("{:?}", p.name));
    f.insert("min".into(), p.min.to_string());
    f.insert("max".into(), p.max.to_string());
    f.insert("default".into(), p.default.to_string());

    f
}

fn texture_fields(t: &ClmTexture) -> Fields {
    let mut f = Fields::new();
    f.insert("encoding".into(), enum_name(&t.encoding));
    f.insert("alpha".into(), enum_name(&t.alpha));
    f.insert(
        "data".into(),
        format!("{} bytes, h {:016x}", t.data.len(), fnv1a(&t.data)),
    );
    f
}

fn binding_key(b: &ClmBinding) -> String {
    let params: Vec<&str> = b
        .params
        .iter()
        .map(catchlight_core::ParamId::as_str)
        .collect();
    format!(
        "[{}] {:?} {}",
        params.join(", "),
        b.node.as_str(),
        b.values.target().name()
    )
}

fn binding_fields(b: &ClmBinding) -> Fields {
    let mut f = Fields::new();
    f.insert("key_positions".into(), format!("{:?}", b.key_positions));
    f.insert("interpolate_mode".into(), enum_name(&b.interpolate_mode));
    let cells = b
        .values
        .scalar_cells()
        .map(<[_]>::len)
        .or_else(|| b.values.deform_cells().map(<[_]>::len))
        .unwrap_or(0);
    f.insert(
        "cells".into(),
        format!("{cells} authored, {}", digest(&b.values)),
    );
    f
}

/// Unordered: swapping the two ends is not a change.
fn weld_key(w: &ClmWeld) -> String {
    let (a, b) = if w.a <= w.b {
        (&w.a, &w.b)
    } else {
        (&w.b, &w.a)
    };
    format!("{a} <-> {b}")
}

fn weld_fields(w: &ClmWeld) -> Fields {
    let mut f = Fields::new();
    f.insert("a".into(), w.a.to_string());
    f.insert("b".into(), w.b.to_string());
    f.insert(
        "pairs".into(),
        format!("{} pairs, {}", w.pairs.len(), digest(&w.pairs)),
    );
    f
}

fn animation_fields(a: &Clip) -> Fields {
    let frame = |f: Option<u32>| f.map_or_else(|| NONE.to_string(), |f| f.to_string());
    let mut f = Fields::new();
    f.insert("timestep".into(), a.timestep.to_string());
    f.insert("length".into(), a.length.to_string());
    f.insert("lead_in".into(), frame(a.lead_in));
    f.insert("lead_out".into(), frame(a.lead_out));
    for lane in &a.lanes {
        f.insert(
            format!("lane[{}]", lane.target),
            format!(
                "{}, {} keyframes, {}",
                enum_name(&lane.interpolation),
                lane.keyframes().len(),
                digest(&lane.keyframes())
            ),
        );
    }
    f
}

/// A setting per field, named by what it sets. Two settings of one target
/// leave the second out here, and their difference to `(differs)`.
fn expression_fields(e: &Expression) -> Fields {
    let mut f = Fields::new();
    for setting in &e.settings {
        let name = match &setting.target {
            Target::Control(control) => format!("control {control}"),
            Target::Param(param) => format!("param {param}"),
        };
        f.entry(name).or_insert_with(|| setting.value.to_string());
    }
    f
}

/// How serde names a unit variant on the wire.
pub fn enum_name<T: Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => "?".to_string(),
    }
}

/// For display only; never used to decide whether a value changed.
fn digest<T: Serialize>(v: &T) -> String {
    match serde_json::to_vec(v) {
        Ok(bytes) => format!("h {:016x}", fnv1a(&bytes)),
        Err(_) => "h (unrenderable)".to_string(),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
