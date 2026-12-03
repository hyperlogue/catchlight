//! The lists section: a tree the gallery owns, rows, cards, disclosure
//! sections and an empty state.

use std::collections::HashSet;

use catchlight_ui::gpui::{
    AnyElement, App, Context, IntoElement, ParentElement as _, SharedString, Styled as _, div, px,
};
use catchlight_ui::{
    Button, Card, Disclosure, DropZone, EmptyState, Icon, IconButton, Label, ListRow, TOKENS, Tree,
    TreeEvent, TreeRow, TreeState, column, row,
};

use crate::{Gallery, section_panel};

/// A node of the gallery's own model.
struct Node {
    id: SharedString,
    name: SharedString,
    part: bool,
    hidden: bool,
    children: Vec<Self>,
}

impl Node {
    fn group(id: &str, name: &str, children: Vec<Self>) -> Self {
        Self {
            id: id.to_owned().into(),
            name: name.to_owned().into(),
            part: false,
            hidden: false,
            children,
        }
    }

    fn part(id: &str, name: &str) -> Self {
        Self {
            part: true,
            ..Self::group(id, name, Vec::new())
        }
    }

    fn find(&mut self, id: &str) -> Option<&mut Self> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter_mut().find_map(|child| child.find(id))
    }

    fn is_part(&self, id: &str) -> bool {
        if self.id == id {
            return self.part;
        }
        self.children.iter().any(|child| child.is_part(id))
    }

    fn take(&mut self, id: &str) -> Option<Self> {
        if let Some(at) = self.children.iter().position(|child| child.id == id) {
            return Some(self.children.remove(at));
        }
        self.children.iter_mut().find_map(|child| child.take(id))
    }

    /// The parent of `id` and its index there.
    fn place(&self, id: &str) -> Option<(SharedString, usize)> {
        if let Some(at) = self.children.iter().position(|child| child.id == id) {
            return Some((self.id.clone(), at));
        }
        self.children.iter().find_map(|child| child.place(id))
    }
}

pub struct Lists {
    tree: TreeState,
    root: Node,
    collapsed: HashSet<SharedString>,
    selected: Option<SharedString>,
    open: [bool; 2],
    picked: Option<usize>,
}

impl Lists {
    pub fn new(cx: &mut App) -> Self {
        let mut limbs = Vec::new();
        for side in ["Left", "Right"] {
            let s = side.to_lowercase();
            limbs.push(Node::group(
                &format!("{s}-arm"),
                &format!("{side} arm"),
                vec![
                    Node::part(&format!("{s}-upper"), &format!("{side} upper arm")),
                    Node::part(&format!("{s}-fore"), &format!("{side} forearm")),
                    Node::group(
                        &format!("{s}-hand"),
                        &format!("{side} hand"),
                        (1..=5)
                            .map(|f| {
                                Node::part(
                                    &format!("{s}-finger-{f}"),
                                    &format!("{side} finger {f}"),
                                )
                            })
                            .collect(),
                    ),
                ],
            ));
        }
        // Enough strands that the tree builds only the rows in view.
        let hair = Node::group(
            "hair",
            "Hair strands",
            (1..=120)
                .map(|n| Node::part(&format!("strand-{n}"), &format!("Strand {n}")))
                .collect(),
        );
        let head = Node::group(
            "head",
            "Head",
            vec![
                Node::part("face", "Face"),
                Node::part("left-eye", "Left eye"),
                Node::part("right-eye", "Right eye"),
                Node::part("mouth", "Mouth"),
                hair,
            ],
        );
        let mut body = vec![
            head,
            Node::part("torso", "Torso with a rather long name that ellipsizes"),
        ];
        body.extend(limbs);
        let mut root = Node::group("root", "Lan", body);
        if let Some(eye) = root.find("left-eye") {
            eye.hidden = true;
        }
        Self {
            tree: TreeState::new(cx),
            root,
            collapsed: HashSet::from(["right-arm".into()]),
            selected: Some("face".into()),
            open: [true, false],
            picked: Some(1),
        }
    }

    fn rows(&self) -> Vec<TreeRow> {
        fn walk(
            node: &Node,
            depth: usize,
            collapsed: &HashSet<SharedString>,
            out: &mut Vec<TreeRow>,
        ) {
            let mut row = TreeRow::new(node.id.clone(), node.name.clone(), depth)
                .muted(node.hidden)
                .fixed(depth == 0);
            let expanded = !collapsed.contains(&node.id);
            if !node.children.is_empty() {
                row = row.branch(expanded);
            }
            out.push(row);
            if expanded {
                for child in &node.children {
                    walk(child, depth + 1, collapsed, out);
                }
            }
        }
        let mut rows = Vec::new();
        walk(&self.root, 0, &self.collapsed, &mut rows);
        rows
    }

    fn heard(&mut self, event: &TreeEvent) -> String {
        match event {
            TreeEvent::Select(id) => {
                self.selected = Some(id.clone());
                format!("tree select {id}")
            }
            TreeEvent::Expand(id, open) => {
                if *open {
                    self.collapsed.remove(id);
                } else {
                    self.collapsed.insert(id.clone());
                }
                format!("tree expand {id} {open}")
            }
            TreeEvent::Rename(id, name) => {
                if let Some(node) = self.root.find(id) {
                    node.name = name.clone();
                }
                format!("tree rename {id} to {name}")
            }
            TreeEvent::RenameCancelled(id) => format!("tree rename {id} cancelled"),
            TreeEvent::Drop {
                dragged,
                target,
                zone,
            } => {
                let place = match zone {
                    DropZone::Into => Some((target.clone(), usize::MAX)),
                    DropZone::Before | DropZone::After => self.root.place(target),
                };
                if let (Some((parent, _)), Some(node)) = (place, self.root.take(dragged)) {
                    // Indices shift once the dragged node is out.
                    let index = match zone {
                        DropZone::Into => usize::MAX,
                        DropZone::Before => self.root.place(target).map_or(0, |(_, at)| at),
                        DropZone::After => self.root.place(target).map_or(0, |(_, at)| at + 1),
                    };
                    if let Some(parent) = self.root.find(&parent) {
                        let index = index.min(parent.children.len());
                        parent.children.insert(index, node);
                    }
                }
                format!("tree drop {dragged} {zone:?} {target}")
            }
        }
    }
}

impl Gallery {
    pub fn lists(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.lists;
        let (parts, hidden): (HashSet<SharedString>, HashSet<SharedString>) = {
            fn collect(node: &Node, out: &mut HashSet<SharedString>, test: fn(&Node) -> bool) {
                if test(node) {
                    out.insert(node.id.clone());
                }
                node.children
                    .iter()
                    .for_each(|child| collect(child, out, test));
            }
            let mut out = HashSet::new();
            collect(&s.root, &mut out, |node| node.part);
            let mut hidden = HashSet::new();
            collect(&s.root, &mut hidden, |node| node.hidden);
            (out, hidden)
        };
        let kinds = parts;
        let tree = Tree::new("tree", &s.tree)
            .rows(s.rows())
            .selected(s.selected.clone())
            .leading(move |id, _, _| {
                let icon = if kinds.contains(id) {
                    Icon::Part
                } else {
                    Icon::Group
                };
                icon.sized(px(16.0)).into_any_element()
            })
            // The eye shows on a hovered or focused row, and always on a
            // hidden one, as the web's; elsewhere only its room is kept.
            .trailing_on_hover({
                let entity = cx.entity();
                move |id, shown, _, _| {
                    let hidden = hidden.contains(id);
                    if !shown && !hidden {
                        return div().size(px(22.0)).into_any_element();
                    }
                    let (icon, label) = if hidden {
                        (Icon::Hidden, "Show node")
                    } else {
                        (Icon::Eye, "Hide node")
                    };
                    let id = id.clone();
                    let entity = entity.clone();
                    IconButton::new(SharedString::from(format!("eye-{id}")), icon, label)
                        .compact(true)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                if let Some(node) = this.lists.root.find(&id) {
                                    node.hidden = !node.hidden;
                                }
                                this.heard(format!("toggle {id}"), cx);
                            });
                        })
                        .into_any_element()
                }
            })
            // Parts take no children; the root takes no siblings.
            // Parts take no children; the root takes no siblings. The
            // gallery asks its own model, as it stands during the drag.
            .can_drop({
                let entity = cx.entity();
                move |_, target, zone, cx| {
                    let part = entity.read(cx).lists.root.is_part(target);
                    !(zone == DropZone::Into && part)
                        && !(zone != DropZone::Into && target == "root")
                }
            })
            .on_event(cx.listener(|this, event: &TreeEvent, _, cx| {
                let what = this.lists.heard(event);
                this.heard(what, cx);
            }));

        let rows = column()
            .gap(px(2.0))
            .child(
                ListRow::new("row-smile")
                    .child(Label::new("Smile"))
                    .child(Label::hint("mouth, eyes"))
                    .action(
                        IconButton::new("row-smile-edit", Icon::Pen, "Edit Smile").compact(true),
                    )
                    .action(
                        IconButton::new("row-smile-delete", Icon::Trash, "Delete Smile")
                            .compact(true),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.lists.picked = Some(0);
                        this.heard("row Smile", cx);
                    }))
                    .selected(s.picked == Some(0)),
            )
            .child(
                ListRow::new("row-blink")
                    .child(Label::new("Blink"))
                    .child(Label::hint("eyes"))
                    .action(
                        IconButton::new("row-blink-edit", Icon::Pen, "Edit Blink").compact(true),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.lists.picked = Some(1);
                        this.heard("row Blink", cx);
                    }))
                    .selected(s.picked == Some(1)),
            )
            .child(
                ListRow::new("row-frown")
                    .warned(true)
                    .child(Label::new("Frown"))
                    .child(Label::hint("no mouth bound"))
                    .action(
                        Button::new("row-frown-bind", "Bind")
                            .variant(catchlight_ui::ButtonVariant::Text),
                    ),
            );
        let cards = row().gap(px(8.0)).children(
            [("1,204", "Vertices"), ("38", "Parts"), ("12", "Parameters")].map(|(figure, what)| {
                div().flex_1().child(
                    Card::new()
                        .child(
                            div()
                                .text_size(px(21.0))
                                .text_color(TOKENS.accent)
                                .child(figure),
                        )
                        .child(Label::hint(what)),
                )
            }),
        );
        let sections = column()
            .child(
                Disclosure::new("disclosure-bindings", "Bindings", s.open[0])
                    .badge("3")
                    .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                        this.lists.open[0] = *open;
                        this.heard(format!("bindings open {open}"), cx);
                    }))
                    .child(Label::new("Head angle X drives Head"))
                    .child(Label::new("Blink drives Left eye")),
            )
            .child(
                Disclosure::new("disclosure-advanced", "Advanced", s.open[1])
                    .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                        this.lists.open[1] = *open;
                        this.heard(format!("advanced open {open}"), cx);
                    }))
                    .child(Label::hint("Nothing to tune yet.")),
            );
        row()
            .gap(px(16.0))
            .items_start()
            .child(section_panel(
                "Tree: 140 rows, built in view only",
                div()
                    .w(px(300.0))
                    .h(px(560.0))
                    .bg(TOKENS.bg)
                    .rounded(px(6.0))
                    .py(px(4.0))
                    .child(tree),
            ))
            .child(
                column()
                    .flex_1()
                    .gap(px(16.0))
                    .child(section_panel("List rows", rows))
                    .child(section_panel("Cards", cards))
                    .child(section_panel(
                        "Disclosure sections",
                        div().bg(TOKENS.mantle).child(sections),
                    ))
                    .child(section_panel(
                        "Empty state",
                        EmptyState::new(Icon::Response, "No motion responses")
                            .body("Add one to make parts follow the model's movement."),
                    )),
            )
            .into_any_element()
    }
}
