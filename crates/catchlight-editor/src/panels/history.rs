//! History: every edit on the live model's line with who made it and why,
//! under the version saved after it. Read-only, in Inspect's History tab and
//! in manual mode's left panel.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::room::history::{HistoryEntry, HistoryGroup, HistoryView};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, px,
};
use catchlight_ui::{Icon, Label, ScrollArea, TOKENS, column, row};

use super::official::empty_state;
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    watch: super::Watch<HistoryView>,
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
        }
    }
}

fn entry(entry: &HistoryEntry) -> AnyElement {
    let t = &TOKENS;
    column()
        .gap(px(1.0))
        .px(px(8.0))
        .py(px(5.0))
        .rounded(t.radius)
        .child(
            row()
                .gap(px(6.0))
                .when(entry.agent, |line| {
                    line.child(Icon::Spark.sized(px(12.0)).text_color(t.agent))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(if entry.agent { t.agent } else { t.text })
                        .child(entry.author.clone()),
                )
                .child(
                    Label::new(entry.revision_text.clone())
                        .small(true)
                        .color(t.text_dim),
                ),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(if entry.noted {
                    t.text_secondary
                } else {
                    t.text_dim
                })
                .child(entry.note.clone()),
        )
        .into_any_element()
}

fn group(group: &HistoryGroup) -> AnyElement {
    let t = &TOKENS;
    column()
        .gap(px(2.0))
        .pb(px(6.0))
        .child(
            row()
                .gap(px(6.0))
                .px(px(8.0))
                .pt(px(6.0))
                .pb(px(2.0))
                .child(
                    Icon::History
                        .sized(px(12.0))
                        .text_color(if group.version.is_some() {
                            t.accent
                        } else {
                            t.text_dim
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .child(group.heading.clone()),
                ),
        )
        .children(group.entries.iter().map(entry))
        .into_any_element()
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("history");
        let t = &TOKENS;
        let Some(view) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let list = column()
            .child(
                column()
                    .gap(px(2.0))
                    .px(px(10.0))
                    .pt(px(10.0))
                    .pb(px(6.0))
                    .child(div().text_color(t.text).child(view.title))
                    .child(Label::hint(view.hint).small(true)),
            )
            .children(view.note.clone().map(|note| {
                div()
                    .px(px(10.0))
                    .pb(px(8.0))
                    .child(Label::hint(note).small(true))
            }))
            .children(view.changes.as_ref().map(|changes| {
                column()
                    .gap(px(1.0))
                    .mx(px(10.0))
                    .mb(px(8.0))
                    .pl(px(8.0))
                    .border_l_2()
                    .border_color(t.divider)
                    .child(
                        Label::new(changes.heading.clone())
                            .small(true)
                            .color(t.text_secondary),
                    )
                    .children(changes.lines.iter().map(|line| {
                        div()
                            .text_size(px(11.5))
                            .text_color(t.text_dim)
                            .child(line.clone())
                    }))
            }))
            .children(view.empty.as_ref().map(empty_state))
            .child(
                column()
                    .px(px(4.0))
                    .pb(px(8.0))
                    .children(view.groups.iter().map(group)),
            );
        ScrollArea::new("history-scroll")
            .size_full()
            .child(list)
            .into_any_element()
    }
}

/// History's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<HistoryView> {
    workbench.history_view(session)
}
