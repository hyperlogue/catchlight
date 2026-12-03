//! The structure tab: the node tree with its search, add menu and footer
//! (`node-tree.tsx` and the left panel of `CatchlightEditor.tsx`).

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use catchlight_editor_workbench::chrome::ArtworkImport;
use catchlight_editor_protocol::{NodeId, NodeKind, SessionId};
use catchlight_editor_workbench::panels::structure as words;
use catchlight_editor_workbench::Replica;
use catchlight_editor_workbench::panels::review::ReviewBadge;
use catchlight_editor_workbench::panels::structure::{ADD_KINDS, Disclosure, DropAt, StructureView};
use catchlight_ui::gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, rgb,
};
use catchlight_ui::{
    DropZone, DropdownItem, DropdownMenu, Icon, IconButton, Label, SearchField, TOKENS, TextFieldState,
    Tree, TreeEvent, TreeRow, TreeState, column, row, tooltip,
};

use super::compose::{Acts, review_badge};
use crate::controls::icon;
use crate::bench::Bench;

/// The visibility toggle's size.
const EYE: f32 = 15.0;

/// What a row's leading and trailing parts need, by the row's id.
struct Mark {
    node: NodeId,
    kind: NodeKind,
    kind_label: &'static str,
    icon: &'static str,
    visibility_hint: &'static str,
    visibility_icon: &'static str,
    visibility_pinned: bool,
    enabled: bool,
    review: Option<ReviewBadge>,
}

/// The rows of one [`StructureView`], keyed for the tree.
struct Rows {
    of: Arc<StructureView>,
    marks: Rc<HashMap<SharedString, Mark>>,
}

impl Rows {
    fn of(view: &Arc<StructureView>) -> Self {
        let marks = view
            .rows
            .iter()
            .map(|row| {
                (
                    SharedString::from(row.node.to_string()),
                    Mark {
                        node: row.node.clone(),
                        kind: row.kind,
                        kind_label: row.kind_label,
                        icon: row.icon,
                        visibility_hint: row.visibility_hint,
                        visibility_icon: row.visibility_icon,
                        visibility_pinned: row.visibility_pinned,
                        enabled: row.enabled,
                        review: row.review.clone(),
                    },
                )
            })
            .collect();
        Self {
            of: view.clone(),
            marks: Rc::new(marks),
        }
    }
}

pub struct View {
    bench: Entity<Bench>,
    acts: Acts,
    tree: TreeState,
    search: TextFieldState,
    rows: Option<Rows>,
    /// The row the workbench last asked to rename, so it opens once.
    renaming: Option<NodeId>,
    watch: super::Watch<(Arc<StructureView>, ArtworkImport)>,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = TextFieldState::new(words::NODE_SEARCH_PLACEHOLDER, window, cx);
        if let Some(view) = bench
            .read(cx)
            .workbench()
            .shown(session)
            .map(Replica::structure_panel)
        {
            search.set_value(view.search.clone(), window, cx);
        }
        Self {
            watch: super::Watch::new(session, |workbench, session| {
                let view = workbench.shown(session)?.structure_panel();
                Some((view, workbench.artwork_import()))
            })
            .observe(&bench, cx),
            acts: Acts::new(bench.clone(), session),
            bench,
            tree: TreeState::new(cx),
            search,
            rows: None,
            renaming: None,
        }
    }

    fn rows(&mut self, view: &Arc<StructureView>) -> Rc<HashMap<SharedString, Mark>> {
        if !self
            .rows
            .as_ref()
            .is_some_and(|rows| Arc::ptr_eq(&rows.of, view))
        {
            self.rows = Some(Rows::of(view));
        }
        self.rows
            .as_ref()
            .map(|rows| rows.marks.clone())
            .unwrap_or_default()
    }

    /// Opens the rename the workbench asks for, once.
    fn follow_rename(&mut self, view: &StructureView, window: &mut Window, cx: &mut App) {
        let asked = view.rows.iter().find(|row| row.renaming);
        match asked {
            Some(row) if self.renaming.as_ref() != Some(&row.node) => {
                self.renaming = Some(row.node.clone());
                self.tree
                    .rename(row.node.to_string(), row.name.clone(), window, cx);
            }
            Some(_) => {}
            None => self.renaming = None,
        }
    }
}

const fn drop_at(zone: DropZone) -> DropAt {
    match zone {
        DropZone::Before => DropAt::Before,
        DropZone::Into => DropAt::Into,
        DropZone::After => DropAt::After,
    }
}

fn leading(mark: &Mark) -> AnyElement {
    // The web tints a part's icon apart from the containers.
    let color = if mark.kind == NodeKind::Part {
        rgb(0x00b7_c7df)
    } else {
        TOKENS.text_dim
    };
    div()
        .id("kind")
        .flex()
        .tooltip(tooltip(mark.kind_label))
        .children(icon(mark.icon).map(|icon| icon.sized(px(16.0)).text_color(color)))
        .into_any_element()
}

/// A row's review badge and visibility toggle. A hidden node's eye always
/// shows, as its state; a visible node's shows only on a `hovered` row, and
/// keeps its room otherwise.
fn trailing(mark: &Mark, hovered: bool, inert: bool, acts: &Acts) -> AnyElement {
    let t = &TOKENS;
    let mut trail = row().gap(px(4.0));
    if let Some(badge) = &mark.review {
        trail = trail.child(review_badge("review", badge, acts));
    }
    if !(mark.visibility_pinned || hovered) {
        return trail
            .child(div().flex_none().size(px(EYE)))
            .into_any_element();
    }
    let mut eye = div()
        .id("visibility")
        .flex()
        .text_color(t.text_dim)
        .tooltip(tooltip(mark.visibility_hint))
        .children(
            icon(mark.visibility_icon).map(|icon| icon.sized(px(EYE)).text_color(t.text_dim)),
        );
    if !inert {
        let (acts, node, enabled) = (acts.clone(), mark.node.clone(), mark.enabled);
        eye = eye
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let node = node.clone();
                acts.bench(cx, |workbench, session| {
                    workbench.set_node_enabled(session, node, !enabled).ok();
                });
            });
    }
    trail.child(eye).into_any_element()
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("structure");
        let t = &TOKENS;
        let Some(shown) = self.watch.get(&self.bench, cx) else {
            return column();
        };
        let (view, import) = (shown.0.clone(), &shown.1);
        self.follow_rename(&view, window, cx);
        let marks = self.rows(&view);
        let inert = view.inert;
        let acts = self.acts.clone();

        let search = SearchField::new("tree-search", &self.search, words::NODE_SEARCH_LABEL).on_change({
            let acts = acts.clone();
            move |text: &SharedString, _, cx| {
                let text = text.to_string();
                acts.shown(cx, |replica| replica.set_tree_search(text));
            }
        });
        let mut add = DropdownMenu::icon("add-node", Icon::Plus, words::ADD_NODE).disabled(inert);
        for choice in ADD_KINDS {
            let (acts, kind) = (acts.clone(), choice.kind);
            let mut item = DropdownItem::new(choice.label);
            if let Some(icon) = icon(choice.icon) {
                item = item.icon(icon);
            }
            add = add.item(
                item.on_click(move |_, _, cx| {
                        acts.bench(cx, |workbench, session| {
                            workbench.add_node(session, kind).ok();
                        });
                    }),
            );
        }
        let tools = row()
            .flex_none()
            .gap(px(4.0))
            .pt(px(8.0))
            .px(px(8.0))
            .pb(px(6.0))
            .child(div().flex_1().min_w_0().child(search))
            .child(add);

        let body = match view.empty {
            Some(empty) => div()
                .flex_1()
                .min_h_0()
                .px(px(12.0))
                .py(px(8.0))
                .child(Label::hint(empty))
                .into_any_element(),
            None => {
                let rows = view.rows.iter().map(|row| {
                    let mut entry =
                        TreeRow::new(row.node.to_string(), row.name.clone(), row.depth)
                            .muted(!row.enabled)
                            .fixed(row.fixed);
                    match row.disclosure {
                        Disclosure::Leaf => {}
                        Disclosure::Expanded => entry = entry.branch(true),
                        Disclosure::Collapsed => entry = entry.branch(false),
                    }
                    entry
                });
                let selected = view
                    .rows
                    .iter()
                    .find(|row| row.selected)
                    .map(|row| row.node.to_string());
                let (lead, trail, drops, heard) =
                    (marks.clone(), marks.clone(), marks.clone(), marks);
                let (trail_acts, drop_acts) = (acts.clone(), acts.clone());
                let tree = Tree::new("node-tree", &self.tree)
                    .rows(rows)
                    .selected(selected)
                    .leading(move |id, _, _| {
                        lead.get(id)
                            .map_or_else(|| div().into_any_element(), leading)
                    })
                    .trailing_on_hover(move |id, hovered, _, _| {
                        trail.get(id).map_or_else(
                            || div().into_any_element(),
                            |mark| trailing(mark, hovered, inert, &trail_acts),
                        )
                    })
                    .can_drop(move |dragged, target, zone, cx| {
                        let (Some(dragged), Some(target)) = (drops.get(dragged), drops.get(target))
                        else {
                            return false;
                        };
                        drop_acts
                            .read(cx, |replica| {
                                replica.can_drop_node(&dragged.node, &target.node, drop_at(zone))
                            })
                            .unwrap_or(false)
                    })
                    .on_event(move |event, _, cx| {
                        if inert {
                            return;
                        }
                        let node = |id: &SharedString| heard.get(id).map(|mark| mark.node.clone());
                        match event {
                            TreeEvent::Select(id) => {
                                let node = node(id);
                                acts.bench(cx, |workbench, session| {
                                    workbench.select(session, node).ok();
                                });
                            }
                            TreeEvent::Expand(id, open) => {
                                if let Some(node) = node(id) {
                                    let open = *open;
                                    acts.shown(cx, |replica| {
                                        replica.set_tree_expanded(&node, open);
                                    });
                                }
                            }
                            TreeEvent::Rename(id, name) => {
                                if let Some(node) = node(id) {
                                    acts.bench(cx, |workbench, session| {
                                        workbench.rename_node(session, node, name).ok();
                                    });
                                }
                            }
                            TreeEvent::RenameCancelled(_) => {
                                acts.shown(cx, Replica::cancel_rename);
                            }
                            TreeEvent::Drop {
                                dragged,
                                target,
                                zone,
                            } => {
                                if let (Some(dragged), Some(target)) = (node(dragged), node(target))
                                {
                                    let at = drop_at(*zone);
                                    acts.bench(cx, |workbench, session| {
                                        workbench.drop_node(session, dragged, &target, at).ok();
                                    });
                                }
                            }
                        }
                    });
                div()
                    .flex_1()
                    .min_h_0()
                    .pb(px(20.0))
                    .child(tree)
                    .into_any_element()
            }
        };

        let (duplicate, delete) = (self.acts.clone(), self.acts.clone());
        let footer = row()
            .flex_none()
            .gap(px(4.0))
            .p(px(8.0))
            .border_t_1()
            .border_color(t.divider)
            .child(
                div()
                    .flex_1()
                    .child(Acts::import_artwork("tree-import-artwork", import)),
            )
            .child(
                IconButton::new("duplicate-node", Icon::Duplicate, words::DUPLICATE_NODE)
                    .disabled(inert || !view.can_duplicate)
                    .on_click(move |_, _, cx| {
                        duplicate.bench(cx, |workbench, session| {
                            workbench.duplicate_selected(session).ok();
                        });
                    }),
            )
            .child(
                IconButton::new("delete-node", Icon::Trash, words::DELETE_NODE)
                    .disabled(inert || !view.can_delete)
                    .on_click(move |_, _, cx| {
                        delete.bench(cx, |workbench, session| {
                            workbench.delete_selected(session).ok();
                        });
                    }),
            );

        column()
            .size_full()
            .min_h_0()
            .child(tools)
            .child(body)
            .child(footer)
    }
}
