//! Shared authoring controls. Both editors submit one revision-checked form
//! at a time. Only `SceneSet` and `CastUpdate` publish changes.
use crate::{EditorError, editor::lock, session::Session};
use catchlight_core::{BlendMode, Model, NodeId, SortedMap, extension::ExtensionError};
use catchlight_editor_protocol::{Command, SessionId};
use catchlight_extension_humanoid::Humanoid;
use catchlight_extension_scene::{Item, Layout, Scene};
use catchlight_project::Casts;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, EditorError>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    pub rev: u64,
    pub scene: String,
    pub models: BTreeMap<String, u64>,
    pub casts: Casts,
    pub subjects: Vec<String>,
    pub groups: Vec<Group>,
    pub notes: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub title: String,
    pub cast: Option<String>,
    pub notes: Vec<String>,
    pub forms: Vec<Form>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Form {
    pub title: String,
    pub path: String,
    pub op: String,
    pub fields: Vec<Field>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub label: String,
    pub value: String,
    pub json: bool,
    pub choices: Vec<String>,
}
fn field(name: &str, label: &str, value: impl Into<String>) -> Field {
    Field {
        name: name.into(),
        label: label.into(),
        value: value.into(),
        json: false,
        choices: vec![],
    }
}
fn literal(name: &str, label: &str, value: &Value) -> Field {
    Field {
        json: true,
        ..field(
            name,
            label,
            if value.is_null() {
                String::new()
            } else {
                value.to_string()
            },
        )
    }
}
fn choice(name: &str, label: &str, value: &str, choices: &[String]) -> Field {
    Field {
        choices: choices.to_vec(),
        ..field(name, label, value)
    }
}

impl Group {
    fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }
    fn form(&mut self, title: impl Into<String>, path: &str, op: &str, fields: Vec<Field>) {
        self.forms.push(Form {
            title: title.into(),
            path: path.into(),
            op: op.into(),
            fields,
        });
    }
    fn order(&mut self, path: &str, index: usize, len: usize, remove: bool) {
        if index > 0 {
            self.form("Move earlier", path, "up", vec![]);
        }
        if index + 1 < len {
            self.form("Move later", path, "down", vec![]);
        }
        if remove {
            self.form("Remove", path, "remove", vec![]);
        }
    }
    fn bindings(
        &mut self,
        path: &str,
        bindings: &Value,
        layers: &[String],
        node: Option<&NodeId>,
        defaults: bool,
        model: Option<&Model>,
    ) {
        let noun = if defaults { "optional zone" } else { "zone" };
        let dest = choice(
            "layer",
            "Layer",
            layers.first().map_or("", String::as_str),
            layers,
        );
        self.form(
            format!("Bind {noun}"),
            path,
            "append",
            vec![field("zone", "Zone key", ""), dest.clone()],
        );
        if !defaults {
            self.form(
                "Bind subtree",
                path,
                "append",
                vec![
                    field("node", "Node", node.map_or_default(ToString::to_string)),
                    dest,
                ],
            );
        }
        for (i, b) in rows(bindings) {
            let key = if let Some(z) = b["zone"].as_str() {
                self.zone(model, z, b["layer"].as_str().unwrap_or(""), noun);
                z
            } else {
                b["node"].as_str().unwrap_or("")
            };
            self.form(
                format!("Inherit · {key} → {}", b["layer"].as_str().unwrap_or("")),
                &format!("{path}/{i}"),
                "remove",
                vec![],
            );
        }
    }
    fn zone(&mut self, model: Option<&Model>, key: &str, layer: &str, noun: &str) {
        let roots = model
            .and_then(|m| m.extension::<Humanoid>().ok())
            .and_then(|h| h.zone(key))
            .filter(|roots| !roots.is_empty())
            .map_or_else(
                || "absent".into(),
                |v| {
                    v.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            );
        self.notes.push(format!("{noun} {key} → {layer} · {roots}"));
    }
}
fn rows(array: &Value) -> impl Iterator<Item = (usize, &Value)> {
    array.as_array().into_iter().flatten().enumerate()
}
fn transform(v: &Value) -> Vec<Field> {
    vec![
        literal("position", "Position [x, y]", &v["position"]),
        literal("height", "Height × reference", &v["height"]),
        literal("anchor", "Anchor [x, y] or JSON", &v["anchor"]),
        Field {
            json: true,
            ..choice(
                "flip_x",
                "Mirror",
                v["flip_x"]
                    .as_bool()
                    .map_or("", |b| if b { "true" } else { "false" }),
                &[String::new(), "true".into(), "false".into()],
            )
        },
    ]
}

fn layout(s: &Session) -> Result<Layout> {
    match s.model.extension::<Scene>() {
        Ok(scene) => Ok(scene.layout()),
        Err(ExtensionError::Missing) => Ok(Layout::default()),
        Err(e) => Err(EditorError::BadTarget(e.to_string())),
    }
}

pub(crate) fn panel(s: &Session, selection: Option<&NodeId>) -> Result<Panel> {
    let layout = layout(s)?;
    let mut out = Panel {
        rev: s.rev,
        scene: "scene".into(),
        models: BTreeMap::from([("scene".into(), s.rev)]),
        casts: Casts::default(),
        subjects: vec![],
        groups: vec![],
        notes: vec![],
    };
    let mut at = selection;
    while let Some(ancestor) = at.and_then(|id| s.model.node(id)) {
        if !ancestor.properties.enabled {
            out.notes.push(format!(
                "Enable {} to edit this node in the viewport.",
                ancestor.properties.name
            ));
            break;
        }
        at = ancestor.parent();
    }
    let mut mismatches = SortedMap::new();
    match layout.resolve(&s.model) {
        Ok(plan) => {
            mismatches = plan.mismatched_slots(&s.model);
            out.notes.extend(plan.warnings);
            if let Some(n) = selection
                && let Some(r) = plan.routes.get(n)
            {
                out.notes.push(format!("{n} → {} · {}", r.owner, r.layer));
            }
        }
        Err(e) => out.notes.push(e.to_string()),
    }
    let mut base = Group::new("Scene");
    base.form(
        "Reference height",
        "",
        "set",
        vec![literal(
            "reference_height",
            "World units",
            &json!(layout.reference_height),
        )],
    );
    base.form(
        "Add plane",
        "/planes",
        "plane",
        vec![
            field("id", "Plane ID", ""),
            literal("depth", "Depth", &json!(0)),
        ],
    );
    if layout
        .layers()
        .flat_map(|l| &l.items)
        .filter(|i| matches!(i, Item::Remainder { .. }))
        .count()
        != 1
    {
        base.form("Repair remainder", "", "repair_remainder", vec![]);
    }
    if s.model.extension::<Scene>().is_ok() {
        base.form("Remove scene layout", "", "clear", vec![]);
    }
    out.groups.push(base);
    let blends: Vec<_> = BlendMode::ALL.iter().map(|b| format!("{b:?}")).collect();
    for (p, plane) in layout.planes.iter().enumerate() {
        let path = format!("/planes/{p}");
        let names: Vec<_> = plane.layers.iter().map(|l| l.id.clone()).collect();
        let mut group = Group::new(format!("Plane · {} · depth {}", plane.id, plane.depth));
        group.notes.push(format!(
            "Motion {} · blur {}×",
            plane.effective_parallax(),
            plane.effective_blur()
        ));
        group.form(
            "Plane settings",
            &path,
            "set",
            vec![
                field("id", "Plane ID", &plane.id),
                literal("depth", "Depth", &json!(plane.depth)),
                literal(
                    "parallax_depth",
                    "Motion depth · blank inherits",
                    &json!(plane.parallax_depth),
                ),
                literal(
                    "blur_scale",
                    "Blur scale · blank inherits",
                    &json!(plane.blur_scale),
                ),
            ],
        );
        group.form(
            "Add layer",
            &format!("{path}/layers"),
            "layer",
            vec![
                field("id", "Layer ID", ""),
                field("name", "Display name", ""),
            ],
        );
        group.order(&path, p, layout.planes.len(), plane.layers.is_empty());
        out.groups.push(group);
        for (l, layer) in plane.layers.iter().enumerate() {
            let path = format!("{path}/layers/{l}");
            let mut group = Group::new(format!(
                "Layer · {}",
                layer.name.as_ref().unwrap_or(&layer.id)
            ));
            group.form(
                "Layer settings",
                &path,
                "set",
                vec![
                    field("id", "Layer ID", &layer.id),
                    field("name", "Display name", layer.name.as_deref().unwrap_or("")),
                ],
            );
            let items = format!("{path}/items");
            let make_blend =
                |mode: BlendMode| choice("blend_mode", "Blend", &format!("{mode:?}"), &blends);
            if let Some(node) = selection {
                group.form(
                    "Assign selected subtree",
                    &items,
                    "local",
                    vec![
                        field("id", "Item ID", node.to_string()),
                        field("node", "Node", node.to_string()),
                        make_blend(BlendMode::Normal),
                    ],
                );
            }
            group.form(
                "Add cast slot",
                &items,
                "slot",
                vec![
                    field("id", "Slot ID", ""),
                    field("name", "Display name", ""),
                    literal("position", "Position [x, y]", &json!([0, 0])),
                ],
            );
            group.order(&path, l, plane.layers.len(), layer.items.is_empty());
            out.groups.push(group);
            for (i, item) in layer.items.iter().enumerate() {
                let path = format!("{items}/{i}");
                let mut group = Group::new(format!("{} · {}", layer.id, item.id()));
                if let Item::Slot {
                    cast_slot: slot, ..
                } = item
                {
                    out.subjects.push(item.id().into());
                    let path = format!("{path}/cast_slot");
                    let data = json!(slot);
                    let mut fields = vec![field("name", "Display name", &slot.name)];
                    fields.extend(transform(&data));
                    group.form("Slot placement", &path, "set", fields);
                    let model = slot.default_occupant.as_ref().map(|_| &s.model);
                    group.bindings(
                        &format!("{path}/default_bindings"),
                        &data["default_bindings"],
                        &names,
                        None,
                        true,
                        model,
                    );
                    let occ = format!("{path}/default_occupant");
                    if let Some(o) = &slot.default_occupant {
                        group.notes.push(format!("Embedded · {}", o.node));
                        if let Some(t) = mismatches.get(item.id()) {
                            group.notes.push(
                                "The slot and embedded character differ in height or position."
                                    .into(),
                            );
                            group.form(
                                "Match slot to occupant",
                                &path,
                                "set",
                                vec![
                                    literal("position", "Rest anchor", &json!(t.position)),
                                    literal("height", "Relative height", &json!(t.height)),
                                ],
                            );
                        }
                        group.bindings(
                            &format!("{occ}/bindings"),
                            &data["default_occupant"]["bindings"],
                            &names,
                            selection,
                            false,
                            model,
                        );
                        group.form("Clear embedded occupant", &occ, "clear", vec![]);
                    } else if let Some(n) = selection {
                        group.form(
                            "Embed selection",
                            &occ,
                            "occupant",
                            vec![field("node", "Node", n.to_string())],
                        );
                    }
                } else {
                    group.form(
                        "Local artwork",
                        &path,
                        "set",
                        vec![make_blend(item.blend_mode())],
                    );
                    if let Item::Local { nodes, .. } = item {
                        group.form(
                            "Edit roots",
                            &path,
                            "set",
                            vec![literal("nodes", "Node IDs", &json!(nodes))],
                        );
                        group.notes.push(
                            nodes
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(", "),
                        );
                    } else {
                        group.notes.push("All unassigned artwork".into());
                    }
                }
                group.form(
                    "Move to layer",
                    &path,
                    "move",
                    vec![choice(
                        "layer",
                        "Layer",
                        &layer.id,
                        &layout.layers().map(|l| l.id.clone()).collect::<Vec<_>>(),
                    )],
                );
                group.order(
                    &path,
                    i,
                    layer.items.len(),
                    !matches!(item, Item::Remainder { .. }),
                );
                out.groups.push(group);
            }
        }
    }
    if let Some((project, id)) = &s.placed {
        let book = lock(&project.book);
        out.scene = id.as_str().into();
        out.models.clone_from(&book.revisions);
        out.casts.clone_from(&book.saved);
        out.cast_groups(&layout, &book.models);
    } else {
        out.notes
            .push("Save as a Project to add external characters and shots.".into());
    }
    Ok(out)
}
impl Panel {
    fn cast_groups(&mut self, layout: &Layout, models: &BTreeMap<String, Model>) {
        let mut create = Group::new("Project casts");
        let keys: Vec<_> = models.keys().cloned().collect();
        create
            .notes
            .push(format!("Scene {} · models {}", self.scene, keys.join(", ")));
        create.form(
            "Create cast",
            "",
            "new",
            vec![
                field("id", "Cast ID", ""),
                literal(
                    "height",
                    "Camera height",
                    &json!(layout.reference_height * 1.1),
                ),
            ],
        );
        self.groups.push(create);
        let mut slots = vec![String::new()];
        let mut layers = vec![String::new()];
        for layer in layout.layers() {
            layers.push(layer.id.clone());
            for item in &layer.items {
                if let Item::Slot { id, .. } = item {
                    slots.push(id.clone());
                }
            }
        }
        for (id, held) in &self.casts {
            if held.cast.as_ref().is_some_and(|c| c.scene != self.scene) {
                continue;
            }
            let mut g = Group::new(format!("Cast · {id}"));
            g.cast = Some(id.clone());
            g.notes.clone_from(&held.missing);
            g.form("Undo cast", "", "undo", vec![]);
            g.form("Redo cast", "", "redo", vec![]);
            let Some(cast) = &held.cast else {
                self.groups.push(g);
                continue;
            };
            if let Err(e) = cast.validate(|k| models.get(k)) {
                g.notes.push(e.to_string());
            }
            let shot = json!(cast.shot);
            let place = |v: &Value| {
                vec![
                    field("id", "Placement ID", v["id"].as_str().unwrap_or("")),
                    choice(
                        "model",
                        "Model",
                        v["model"].as_str().unwrap_or(&keys[0]),
                        &keys,
                    ),
                    choice(
                        "cast_slot",
                        "Slot",
                        v["cast_slot"].as_str().unwrap_or(""),
                        &slots,
                    ),
                    choice(
                        "layer",
                        "Free layer · no slot",
                        v["layer"].as_str().unwrap_or(""),
                        &layers,
                    ),
                    field(
                        "character",
                        "Character root · optional",
                        v["character"].as_str().unwrap_or(""),
                    ),
                    field(
                        "before",
                        "Before item · free only",
                        v["before"].as_str().unwrap_or(""),
                    ),
                ]
            };
            g.form(
                "Place character",
                "/placements",
                "append",
                place(&Value::Null),
            );
            g.form(
                "Shot",
                "/shot",
                "set",
                vec![
                    literal("frame", "Frame these IDs", &shot["frame"]),
                    literal("frame_all", "Frame all if no IDs", &shot["frame_all"]),
                    literal("center", "Center [x, y]", &shot["center"]),
                    literal("height", "View height", &shot["height"]),
                    literal("dolly", "Dolly · 0.1 moves in 10%", &shot["dolly"]),
                    literal("focus_depth", "Focus depth", &shot["focus_depth"]),
                    literal(
                        "defocus_strength",
                        "Defocus strength",
                        &shot["defocus_strength"],
                    ),
                    literal("observer", "Observer [x, y]", &shot["observer"]),
                    literal("parallax", "Parallax", &shot["parallax"]),
                ],
            );
            g.form(
                "Add camera move",
                "/shot/moves",
                "append",
                vec![
                    literal(
                        "start",
                        "Start in seconds",
                        &json!(cast.shot.moves.last().map_or(0., |m| m.start + m.duration)),
                    ),
                    literal("center", "Center [x, y]", &shot["center"]),
                    literal("height", "View height", &shot["height"]),
                    literal("dolly", "Dolly · blank to keep", &Value::Null),
                    literal("duration", "Duration in seconds", &json!(1.2)),
                    choice(
                        "easing",
                        "Curve",
                        "ease_in_out",
                        &["linear", "ease_in", "ease_out", "ease_in_out"].map(String::from),
                    ),
                ],
            );
            g.form(
                "Shot sequence",
                "/shot",
                "set",
                vec![literal("moves", "Moves", &shot["moves"])],
            );
            g.form(
                "Scene overrides",
                "",
                "set",
                vec![
                    literal("enabled", "Enabled by node ID", &json!(cast.enabled)),
                    literal("cleared", "Cleared slots", &json!(cast.cleared)),
                ],
            );
            g.form("Delete cast", "", "delete", vec![]);
            self.groups.push(g);
            for (i, member) in cast.placements.iter().enumerate() {
                let p = &member.placement;
                let path = format!("/placements/{i}");
                let mut g = Group::new(format!("{id} · {} ({})", member.id, member.model));
                g.cast = Some(id.clone());
                let model = models.get(&member.model);
                let mut base = p.layer.as_deref();
                if let Some(slot) = p.cast_slot.as_deref()
                    && let Ok((layer, s)) = layout.slot(slot)
                {
                    base = Some(&layer.id);
                    for b in &s.default_bindings {
                        g.zone(model, &b.zone, &b.layer, "Slot default");
                    }
                }
                if let Some(base) = base {
                    g.notes.push(format!("Base layer · {base}"));
                }
                let targets = base
                    .and_then(|layer| layout.plane_of(layer).ok())
                    .map_or_default(|plane| {
                        plane
                            .layers
                            .iter()
                            .map(|l| l.id.clone())
                            .collect::<Vec<_>>()
                    });
                let v = json!(member);
                g.form("Swap or reassign", &path, "set", place(&v));
                g.form("Placement overrides", &path, "set", transform(&v));
                g.form(
                    "Visibility overrides",
                    &path,
                    "set",
                    vec![literal("enabled", "Enabled by node ID", &v["enabled"])],
                );
                g.bindings(
                    &format!("{path}/default_bindings"),
                    &v["default_bindings"],
                    &targets,
                    None,
                    true,
                    model,
                );
                g.bindings(
                    &format!("{path}/bindings"),
                    &v["bindings"],
                    &targets,
                    None,
                    false,
                    model,
                );
                g.order(&path, i, cast.placements.len(), true);
                self.groups.push(g);
            }
        }
    }
}

fn invalid() -> EditorError {
    EditorError::BadRequest("That scene control has changed. Refresh the panel.".into())
}
impl Form {
    fn values(&self) -> Result<Value> {
        let mut values = json!({});
        for f in &self.fields {
            let v = f.value.trim();
            values[&f.name] = if v.is_empty() {
                Value::Null
            } else if f.json {
                serde_json::from_str(v)
                    .map_err(|e| EditorError::BadRequest(format!("{} · {e}", f.label)))?
            } else {
                json!(v)
            };
        }
        Ok(values)
    }

    fn apply(&self, data: &mut Value) -> Result<()> {
        let mut values = self.values()?;
        let path = &self.path;
        match self.op.as_str() {
            "up" | "down" | "remove" | "move" => {
                let (parent, index) = path.rsplit_once('/').ok_or_else(invalid)?;
                let i: usize = index.parse().map_err(|_| invalid())?;
                let list = data
                    .pointer_mut(parent)
                    .and_then(Value::as_array_mut)
                    .ok_or_else(invalid)?;
                if i >= list.len() {
                    return Err(invalid());
                }
                match self.op.as_str() {
                    "up" if i > 0 => list.swap(i, i - 1),
                    "down" if i + 1 < list.len() => list.swap(i, i + 1),
                    "remove" => {
                        list.remove(i);
                    }
                    "move" => {
                        let item = list.remove(i);
                        let layer = values["layer"].as_str().ok_or_else(invalid)?;
                        let planes = data["planes"].as_array_mut().ok_or_else(invalid)?;
                        let dest = planes
                            .iter_mut()
                            .filter_map(|p| p["layers"].as_array_mut())
                            .flatten()
                            .find(|l| l["id"] == layer)
                            .ok_or_else(invalid)?;
                        dest["items"].as_array_mut().ok_or_else(invalid)?.push(item);
                    }
                    _ => return Err(invalid()),
                }
            }
            "set" => {
                let target = data
                    .pointer_mut(path)
                    .and_then(Value::as_object_mut)
                    .ok_or_else(invalid)?;
                for (k, v) in values.as_object().ok_or_else(invalid)? {
                    if v.is_null() {
                        target.remove(k);
                    } else {
                        target.insert(k.clone(), v.clone());
                    }
                }
            }
            "clear" | "occupant" => {
                let value = if self.op == "clear" {
                    Value::Null
                } else {
                    values
                };
                if path.is_empty() {
                    *data = value;
                } else {
                    let (parent, key) = path.rsplit_once('/').ok_or_else(invalid)?;
                    data.pointer_mut(parent)
                        .and_then(Value::as_object_mut)
                        .ok_or_else(invalid)?
                        .insert(key.into(), value);
                }
            }
            "plane" | "layer" | "slot" | "append" | "local" => {
                let (parent, key) = path.rsplit_once('/').ok_or_else(invalid)?;
                let target = data
                    .pointer_mut(parent)
                    .and_then(Value::as_object_mut)
                    .ok_or_else(invalid)?;
                let list = target
                    .entry(key)
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .ok_or_else(invalid)?;
                match self.op.as_str() {
                    "plane" => values["layers"] = json!([]),
                    "layer" => values["items"] = json!([]),
                    "local" => {
                        values = json!({"id":values["id"],"nodes":[values["node"]],"blend_mode":values["blend_mode"]});
                    }
                    "slot" => {
                        values = json!({"id":values["id"],"cast_slot":{"name":values["name"].as_str().or_else(||values["id"].as_str()),"position":values["position"]}});
                    }
                    _ => {}
                }
                list.push(values);
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Change {
    cast: Option<String>,
    revision: u64,
    models: BTreeMap<String, u64>,
    form: Form,
}
pub(crate) fn command(
    session: SessionId,
    s: &Session,
    if_rev: u64,
    change: Value,
) -> Result<Command> {
    let Change {
        cast,
        revision,
        models,
        form,
    } = serde_json::from_value(change).map_err(|_| invalid())?;
    if let Some(id) = cast {
        let (p, _) = s.placed.as_ref().ok_or_else(invalid)?;
        let book = lock(&p.book);
        let action = match form.op.as_str() {
            "undo" | "redo" | "delete" => form.op.as_str(),
            _ => "set",
        };
        let mut update = json!({"id":id,"models":models,"if_revision":revision,"action":action});
        if action == "set" {
            let current = book
                .saved
                .get(&id)
                .and_then(|h| h.cast.as_ref())
                .ok_or_else(invalid)?;
            let mut data = json!(current);
            form.apply(&mut data)?;
            update["cast"] = data;
        }
        return Ok(Command::CastUpdate { session, update });
    }
    if form.op == "new" {
        let (_, id) = s.placed.as_ref().ok_or_else(invalid)?;
        let v = form.values()?;
        let cast = json!({"scene":id.as_str(),"shot":{"height":v["height"]}});
        return Ok(Command::CastUpdate {
            session,
            update: json!({"id":v["id"],"cast":cast,"models":models,"if_revision":0,"action":"set"}),
        });
    }
    let authored = layout(s)?;
    let layout = if form.op == "repair_remainder" {
        json!(
            authored
                .repair_remainder(&s.model)
                .map_err(|e| EditorError::BadTarget(e.to_string()))?
        )
    } else {
        let mut data = json!(authored);
        form.apply(&mut data)?;
        data
    };
    Ok(Command::SceneSet {
        session,
        if_rev,
        layout,
    })
}

pub(crate) fn asset(s: &Session, key: &str, expected: u64) -> Result<Model> {
    if let Some((p, _)) = &s.placed {
        let book = lock(&p.book);
        if book.revisions.get(key) == Some(&expected)
            && let Some(m) = book.models.get(key)
        {
            return Ok(m.clone());
        }
    } else if key == "scene" && expected == s.rev {
        return Ok(s.model.clone());
    }
    Err(EditorError::BadTarget(format!(
        "Missing or stale model {key}. Refresh the cast."
    )))
}
