//! Inspect: the model's tree and the picked node's properties, read-only,
//! with a comment button on each. Hiding a node hides it in this view
//! only.

use std::cell::Cell;
use std::rc::Rc;

use catchlight_editor_protocol::{NodeId, SessionId};
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::room::inspect::{InspectProperties, InspectRow, InspectView};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Window, canvas, div, point, px,
};
use catchlight_ui::{Icon, IconButton, Label, ScrollArea, TOKENS, column, row};

use super::compose::{Acts, clipped, comment_button, review_badge};
use super::official::{empty_state, id};
use crate::bench::Bench;
use crate::controls::icon;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    watch: super::Watch<InspectView>,
    scroll: ScrollHandle,
    /// The node last brought into view.
    revealed: Option<NodeId>,
    /// The selected row is to be brought into view once laid out.
    reveal: Rc<Cell<bool>>,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            watch: super::Watch::new(session, read).observe(&bench, cx),
            bench,
            session,
            scroll: ScrollHandle::new(),
            revealed: None,
            reveal: Rc::default(),
        }
    }

    /// Scrolls the tree so the selected row, wherever it was picked, shows
    /// in the middle; a row already in view stays where it is.
    fn revealing(&self, row: AnyElement) -> AnyElement {
        let (scroll, pending) = (self.scroll.clone(), self.reveal.clone());
        let probe = canvas(
            move |bounds, window, _| {
                if !pending.replace(false) {
                    return;
                }
                let area = scroll.bounds();
                let (top, bottom) = (area.origin.y, area.origin.y + area.size.height);
                if bounds.origin.y >= top && bounds.origin.y + bounds.size.height <= bottom {
                    return;
                }
                let offset = scroll.offset();
                let wanted = offset.y - (bounds.origin.y - top)
                    + (area.size.height - bounds.size.height) / 2.0;
                let y = wanted.min(px(0.0)).max(-scroll.max_offset().y);
                scroll.set_offset(point(offset.x, y));
                window.refresh();
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div().relative().child(row).child(probe).into_any_element()
    }

    fn acts(&self) -> Acts {
        Acts::new(self.bench.clone(), self.session)
    }

    fn row(&self, node: &InspectRow, acts: &Acts) -> AnyElement {
        let t = &TOKENS;
        let key = format!("inspect {}", node.node);
        let (picked, hid) = (acts.clone(), acts.clone());
        let (target, hidden) = (node.node.clone(), node.hide.hidden);
        let hide_node = node.node.clone();
        let hide = IconButton::new(
            id(format!("{key} hide")),
            if hidden { Icon::Hidden } else { Icon::Eye },
            node.hide.label.clone(),
        )
        .compact(true)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let node = hide_node.clone();
            hid.bench(cx, |workbench, session| {
                workbench.set_hidden(session, &node, !hidden).ok();
            });
        });
        let mut trail = row().flex_none().gap(px(2.0));
        if let Some(badge) = &node.review {
            trail = trail.child(review_badge(id(format!("{key} review")), badge, acts));
        }
        trail = trail
            .child(comment_button(id(format!("{key} comment")), &node.comment, acts))
            .child(hide);
        let dim = node.dimmed || node.disabled || hidden;
        row()
            .id(id(key))
            .gap(px(6.0))
            .h(px(26.0))
            .pl(px(6.0 + 14.0 * node.depth as f32))
            .pr(px(4.0))
            .rounded(t.radius)
            .cursor_pointer()
            .when(node.selected, |row| row.bg(t.accent_soft))
            .when(!node.selected, |row| row.hover(|style| style.bg(TOKENS.row_hover)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                let node = target.clone();
                picked.bench(cx, |workbench, session| {
                    workbench.inspect_select(session, &node).ok();
                });
            })
            .children(icon(node.icon).map(|icon| {
                icon.sized(px(14.0))
                    .text_color(if dim { t.text_dim } else { t.text_secondary })
            }))
            .child(
                clipped(node.name.clone())
                    .text_size(px(12.5))
                    .text_color(if dim { t.text_dim } else { t.text }),
            )
            .child(trail)
            .into_any_element()
    }

    fn properties(&self, properties: &InspectProperties, acts: &Acts) -> AnyElement {
        let t = &TOKENS;
        let lines = properties.lines.iter().enumerate().map(|(index, line)| {
            row()
                .gap(px(8.0))
                .min_h(px(22.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(84.0))
                        .text_size(px(11.5))
                        .text_color(t.text_dim)
                        .child(line.label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(t.text_secondary)
                        .child(line.value.clone()),
                )
                .children(line.comment.as_ref().map(|comment| {
                    comment_button(("inspect line comment", index), comment, acts)
                }))
        });
        column()
            .gap(px(2.0))
            .mx(px(4.0))
            .mb(px(8.0))
            .p(px(8.0))
            .rounded(t.radius)
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .child(
                row()
                    .gap(px(6.0))
                    .pb(px(4.0))
                    .child(clipped(properties.name.clone()).text_color(t.text))
                    .child(Label::new(properties.kind).small(true).color(t.text_dim))
                    .child(comment_button("inspect properties comment", &properties.comment, acts)),
            )
            .children(lines)
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("inspect");
        let t = &TOKENS;
        let Some(view) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let acts = self.acts();
        let picked = view.reveal.map(|at| view.rows[at].node.clone());
        if picked != self.revealed {
            self.reveal.set(picked.is_some());
            self.revealed = picked;
        }
        let rows: Vec<AnyElement> = view
            .rows
            .iter()
            .enumerate()
            .map(|(at, node)| {
                let row = self.row(node, &acts);
                if view.reveal == Some(at) {
                    self.revealing(row)
                } else {
                    row
                }
            })
            .collect();
        let tree = column()
            .child(
                column()
                    .gap(px(2.0))
                    .px(px(10.0))
                    .pt(px(10.0))
                    .pb(px(6.0))
                    .child(div().text_color(t.text).child(view.title))
                    .child(Label::hint(view.hint).small(true)),
            )
            .children(view.empty.as_ref().map(empty_state))
            // The picked node's properties come first: the tree runs long.
            .children(
                view.properties
                    .as_ref()
                    .map(|properties| self.properties(properties, &acts)),
            )
            .children(view.pick.map(|pick| {
                div()
                    .px(px(10.0))
                    .pb(px(10.0))
                    .child(Label::hint(pick).small(true))
            }))
            .child(column().gap(px(1.0)).px(px(4.0)).pb(px(8.0)).children(rows));
        ScrollArea::new("inspect-scroll")
            .size_full()
            .handle(self.scroll.clone())
            .child(tree)
            .into_any_element()
    }
}

/// Inspect's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<InspectView> {
    workbench.inspect_view(session)
}
