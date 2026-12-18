//! Project revisions and cast history. Model history entries carry the node
//! identities that were live there, so reusing a deleted spelling never revives it.
use crate::{EditorError, session::Session};
use catchlight_core::{Model, NodeId};
use catchlight_editor_protocol::ResponseBody;
use catchlight_extension_scene::{Binding, Cast, Layout, Scene};
use catchlight_project::{Casts, Contents, SavedCast};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

type Result<T> = std::result::Result<T, EditorError>;
type Names = Arc<BTreeMap<NodeId, u64>>;
type Index = BTreeMap<String, Names>;

pub fn read(model: &Model) -> Result<ResponseBody> {
    let layout = match model.extension::<Scene>() {
        Ok(scene) => Some(scene.layout()),
        Err(catchlight_core::extension::ExtensionError::Missing) => None,
        Err(e) => return Err(EditorError::BadTarget(e.to_string())),
    };
    let plan = layout
        .clone()
        .unwrap_or_default()
        .resolve(model)
        .map_err(|e| EditorError::BadTarget(e.to_string()))?;
    let routes: BTreeMap<_, _> = plan
        .routes
        .iter()
        .map(|(node, r)| (node, json!({"item":r.owner,"layer":r.layer})))
        .collect();
    Ok(ResponseBody::Scene {
        data: json!({"layout":layout,"effective":plan.layout,"warnings":plan.warnings,"routes":routes}),
    })
}

pub fn set(s: &mut Session, layout: Value) -> Result<ResponseBody> {
    if layout.is_null() {
        s.model.remove_extension::<Scene>();
    } else {
        let layout: Layout =
            serde_json::from_value(layout).map_err(|e| EditorError::BadRequest(e.to_string()))?;
        let data =
            Scene::new(&s.model, layout).map_err(|e| EditorError::BadTarget(e.to_string()))?;
        *s.model
            .extension_or_default::<Scene>()
            .map_err(|e| EditorError::BadTarget(e.to_string()))? = data;
    }
    if let Some((p, id)) = &s.placed {
        p.check_casts(id, &s.model)?;
    }
    read(&s.model)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    id: String,
    if_revision: u64,
    models: BTreeMap<String, u64>,
    action: Action,
    cast: Option<Cast>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Set,
    Delete,
    Undo,
    Redo,
}

#[derive(Clone)]
struct Entry {
    saved: SavedCast,
    names: Index,
}
impl Entry {
    fn resolve(&self, live: &Index) -> SavedCast {
        let mut saved = self.saved.clone();
        let Some(c) = &mut saved.cast else {
            return saved;
        };
        let mut remap = |model: &str, id: &NodeId| -> Option<NodeId> {
            let token = self.names.get(model).and_then(|t| t.get(id));
            let now = live.get(model);
            if token.is_some() && now.and_then(|t| t.get(id)) == token {
                return Some(id.clone());
            }
            if let Some(token) = token
                && let Some(now) = now
                && let Some((node, _)) = now.iter().find(|(_, key)| *key == token)
            {
                return Some(node.clone());
            }
            saved.missing.push(format!("{model} lost node {id}"));
            None
        };
        c.enabled = std::mem::take(&mut c.enabled)
            .into_iter()
            .filter_map(|(id, v)| Some((remap(&c.scene, &id)?, v)))
            .collect();
        c.placements.retain_mut(|p| {
            let x = &mut p.placement;
            if let Some(root) = &x.character {
                let Some(node) = remap(&p.model, root) else {
                    if let Some(slot) = &x.cast_slot {
                        c.cleared.push(slot.clone());
                    }
                    c.shot.frame.retain(|id| id != &p.id);
                    return false;
                };
                x.character = Some(node);
            }
            x.enabled = std::mem::take(&mut x.enabled)
                .into_iter()
                .filter_map(|(id, v)| Some((remap(&p.model, &id)?, v)))
                .collect();
            x.bindings.retain_mut(|b| {
                if let Binding::Node { node, .. } = b {
                    let Some(next) = remap(&p.model, node) else {
                        return false;
                    };
                    *node = next;
                }
                true
            });
            true
        });
        saved
    }
}

struct History {
    current: Entry,
    undo: Vec<Entry>,
    redo: Vec<Entry>,
}

pub struct Book {
    pub(crate) models: BTreeMap<String, Model>,
    pub(crate) revisions: BTreeMap<String, u64>,
    next: u64,
    names: Index,
    snapshots: HashMap<(String, u64), Names>,
    histories: BTreeMap<String, History>,
    pub(crate) saved: Casts,
}

impl Book {
    pub(crate) fn new(c: &Contents) -> Self {
        let mut book = Self {
            models: BTreeMap::new(),
            revisions: BTreeMap::new(),
            next: 0,
            names: Index::new(),
            snapshots: HashMap::new(),
            histories: BTreeMap::new(),
            saved: c.casts.clone(),
        };
        for (id, h) in &c.models {
            book.track(id.as_str(), &h.model, 0, 0, None);
        }
        for (key, saved) in &book.saved {
            book.histories.insert(
                key.clone(),
                History {
                    current: Entry {
                        saved: saved.clone(),
                        names: book.names.clone(),
                    },
                    undo: vec![],
                    redo: vec![],
                },
            );
        }
        book
    }

    pub(crate) fn track(
        &mut self,
        id: &str,
        m: &Model,
        rev: u64,
        entry: u64,
        rename: Option<(NodeId, NodeId)>,
    ) -> bool {
        self.models.insert(id.into(), m.clone());
        self.revisions.insert(id.into(), rev);
        let key = (id.to_owned(), entry);
        let map = if let Some(old) = self.snapshots.get(&key) {
            old.clone()
        } else {
            let old = self.names.get(id);
            let nodes = m.nodes_in_order();
            let names = if let Some(previous) = old
                && rename.is_none()
                && previous.len() == nodes.len()
                && nodes.iter().all(|n| previous.contains_key(n))
            {
                previous.clone()
            } else {
                Arc::new(
                    nodes
                        .into_iter()
                        .map(|node| {
                            let orig = rename
                                .as_ref()
                                .filter(|(_, to)| *to == node)
                                .map_or(&node, |(from, _)| from);
                            let token =
                                old.and_then(|o| o.get(orig)).copied().unwrap_or_else(|| {
                                    self.next += 1;
                                    self.next
                                });
                            (node, token)
                        })
                        .collect(),
                )
            };
            self.snapshots.insert(key, names.clone());
            names
        };
        if self
            .names
            .insert(id.into(), map.clone())
            .is_some_and(|old| Arc::ptr_eq(&old, &map))
        {
            return false;
        }
        let mut changed = false;
        for (k, history) in &self.histories {
            let current = self.saved.entry(k.clone()).or_default();
            let mut resolved = history.current.resolve(&self.names);
            resolved.revision = current.revision;
            if resolved != *current {
                resolved.revision = resolved.revision.saturating_add(1);
                *current = resolved;
                changed = true;
            }
        }
        changed
    }
    pub(crate) fn saved(&self) -> Casts {
        self.saved.clone()
    }

    pub(crate) fn check(&self, id: &str, model: &Model) -> Result<()> {
        for (key, held) in &self.saved {
            if let Some(cast) = &held.cast
                && cast.scene == id
            {
                cast.validate(|k| {
                    if k == id {
                        Some(model)
                    } else {
                        self.models.get(k)
                    }
                })
                .map_err(|e| EditorError::BadTarget(format!("cast {key} would break: {e}")))?;
            }
        }
        Ok(())
    }
    pub(crate) fn snapshot(&self, id: &str) -> ResponseBody {
        let mut problems = BTreeMap::new();
        for (key, s) in &self.saved {
            if let Some(c) = &s.cast
                && let Err(e) = c.validate(|k| self.models.get(k))
            {
                problems.insert(key, e.to_string());
            }
        }
        ResponseBody::Casts {
            data: json!({"model":id,"models":self.revisions,"casts":self.saved,"problems":problems}),
        }
    }
    pub(crate) fn update(&mut self, value: Value) -> Result<()> {
        let request: Update =
            serde_json::from_value(value).map_err(|e| EditorError::BadRequest(e.to_string()))?;
        let id = request.id;
        catchlight_core::id::validate_id(&id)
            .map_err(|e| EditorError::BadRequest(e.to_string()))?;
        let revision = self.saved.get(&id).map_or(0, |v| v.revision);
        if request.if_revision != revision {
            return Err(EditorError::BadTarget(format!(
                "cast {id} is at revision {revision}"
            )));
        }
        let next = revision
            .checked_add(1)
            .ok_or(EditorError::RevisionExhausted)?;
        let entry = match request.action {
            Action::Undo | Action::Redo => self
                .histories
                .get(&id)
                .and_then(|h| {
                    if matches!(request.action, Action::Undo) {
                        h.undo.last()
                    } else {
                        h.redo.last()
                    }
                })
                .cloned()
                .ok_or_else(|| EditorError::BadTarget(format!("no cast history for {id}")))?,
            Action::Set | Action::Delete => {
                if matches!(request.action, Action::Set) != request.cast.is_some() {
                    return Err(EditorError::BadRequest("only set takes a cast".into()));
                }
                Entry {
                    saved: SavedCast {
                        revision: next,
                        cast: request.cast,
                        missing: Vec::new(),
                    },
                    names: self.names.clone(),
                }
            }
        };
        let mut resolved = entry.resolve(&self.names);
        resolved.revision = next;
        if matches!(request.action, Action::Set) && !resolved.missing.is_empty() {
            return Err(EditorError::BadTarget(resolved.missing.join(", ")));
        }
        for c in resolved
            .cast
            .iter()
            .chain(self.saved.get(&id).and_then(|s| s.cast.as_ref()))
        {
            for key in std::iter::once(&c.scene).chain(c.placements.iter().map(|p| &p.model)) {
                if self
                    .revisions
                    .get(key)
                    .is_none_or(|rev| request.models.get(key) != Some(rev))
                {
                    return Err(EditorError::BadTarget(format!(
                        "missing or stale model revision for {key}"
                    )));
                }
            }
        }
        if let Some(c) = &resolved.cast {
            c.validate(|k| self.models.get(k))
                .map_err(|e| EditorError::BadTarget(e.to_string()))?;
        }
        let history = self.histories.entry(id.clone()).or_insert_with(|| History {
            current: Entry {
                saved: SavedCast::default(),
                names: Index::new(),
            },
            undo: vec![],
            redo: vec![],
        });
        let old = std::mem::replace(&mut history.current, entry);
        match request.action {
            Action::Undo => {
                history.undo.pop();
                history.redo.push(old);
            }
            Action::Redo => {
                history.redo.pop();
                history.undo.push(old);
            }
            _ => {
                history.undo.push(old);
                history.redo.clear();
            }
        }
        self.saved.insert(id, resolved);
        Ok(())
    }
}
