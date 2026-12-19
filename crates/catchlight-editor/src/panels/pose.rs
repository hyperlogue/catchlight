//! The Pose instrument, in the review room's left panel: a filter, then
//! the model's standard controls, its expressions and visemes, and every
//! param a person poses under "All", one per row in folding groups. Posing moves this
//! tab's pose and live inputs, never the model.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::room::pose::{PoseInput, PoseRow, PoseSection, PoseView};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use catchlight_ui::{
    Icon, IconButton, Label, ScrollArea, SearchField, Slider, TOKENS, TextFieldState, column, row,
    tooltip,
};

use super::official::id;
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    watch: super::Watch<PoseView>,
    search: TextFieldState,
}

fn key(input: &PoseInput) -> String {
    match input {
        PoseInput::Control(name) => format!("control {name}"),
        PoseInput::Expression(name) => format!("expression {name}"),
        PoseInput::Viseme(name) => format!("viseme {name}"),
        PoseInput::Param(param) => format!("param {param}"),
    }
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            watch: super::Watch::new(session, read).observe(&bench, cx),
            search: TextFieldState::new(
                catchlight_editor_workbench::room::pose::POSE_SEARCH,
                window,
                cx,
            ),
            bench,
            session,
        }
    }

    fn act(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench)) {
        self.bench
            .update(cx, |bench, cx| bench.act(cx, |workbench| action(workbench)));
    }

    fn row(&self, pose: &PoseRow, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let key = key(&pose.input);
        let (slid, cleared) = (pose.input.clone(), pose.input.clone());
        let session = self.session;
        let slider = Slider::new(
            id(format!("{key} slider")),
            f64::from(pose.value),
            f64::from(pose.min),
            f64::from(pose.max),
        )
        .on_change(cx.listener(move |this, value: &f64, _, cx| {
            let input = slid.clone();
            this.act(cx, |workbench| {
                workbench.pose(session, &input, Some(*value as f32)).ok();
            });
        }));
        let clear = IconButton::new(id(format!("{key} clear")), Icon::Reset, pose.clear_label.clone())
            .compact(true)
            .disabled(!pose.set)
            .on_click(cx.listener(move |this, _, _, cx| {
                let input = cleared.clone();
                this.act(cx, |workbench| {
                    workbench.pose(session, &input, None).ok();
                });
            }));
        row()
            .id(id(key.clone()))
            .gap(px(6.0))
            .min_w_0()
            .min_h(px(28.0))
            .px(px(8.0))
            .when(pose.set, |row| row.bg(t.accent_soft))
            .child(
                div()
                    .id(id(format!("{key} name")))
                    .flex_none()
                    .w(px(128.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(12.0))
                    .text_color(if pose.set { t.text } else { t.text_secondary })
                    .tooltip(tooltip(pose.label.clone()))
                    .child(middle(&pose.label, 19)),
            )
            .child(div().flex_1().min_w(px(60.0)).child(slider))
            .child(
                div()
                    .flex_none()
                    .w(px(36.0))
                    .text_right()
                    .child(Label::new(pose.text.clone()).small(true).color(t.text_secondary)),
            )
            .child(clear)
            .into_any_element()
    }

    fn section(&self, section: &PoseSection, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let (session, kind, open) = (self.session, section.kind, section.open);
        let mut head = row()
            .id(id(format!("pose {} fold", section.title)))
            .gap(px(6.0))
            .h(px(28.0))
            .px(px(8.0))
            // Unfolded by a search, it keeps its chevron so the headings
            // stay in line.
            .child(
                if open { Icon::Down } else { Icon::Chevron }
                    .sized(px(12.0))
                    .text_color(if section.folds {
                        t.text_dim
                    } else {
                        t.border_strong
                    }),
            )

            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_secondary)
                    .child(section.title),
            );
        if section.folds {
            head = head
                .cursor_pointer()
                .hover(|style| style.bg(TOKENS.row_hover))
                .tooltip(tooltip(section.toggle))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        if let Some(replica) = workbench.shown_mut(session) {
                            replica.fold_pose_group(kind, !open);
                        }
                    });
                }));
        }
        column()
            .child(head)
            .children(
                section
                    .empty
                    .map(|empty| div().px(px(10.0)).pb(px(4.0)).child(Label::hint(empty).small(true))),
            )
            .children(section.rows.iter().map(|pose| self.row(pose, cx)))
            .into_any_element()
    }
}

/// `label` cut in its middle to `chars`, so names that share a start or an
/// end still read apart.
fn middle(label: &str, chars: usize) -> String {
    let count = label.chars().count();
    if count <= chars {
        return label.to_owned();
    }
    let head = (chars - 1).div_ceil(2);
    let tail = chars - 1 - head;
    let start: String = label.chars().take(head).collect();
    let end: String = label.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("pose");
        let Some(view) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let view = (*view).clone();
        let (session, bench) = (self.session, self.bench.clone());
        let search = SearchField::new("pose-search", &self.search, "filter controls").on_change(
            move |text: &SharedString, _, cx| {
                let text = text.to_string();
                bench.update(cx, |bench, cx| {
                    bench.act(cx, |workbench| workbench.set_pose_search(session, &text));
                });
            },
        );
        column()
            .size_full()
            .min_h_0()
            .child(div().flex_none().p(px(8.0)).child(search))
            .child(
                ScrollArea::new("pose-scroll").flex_1().min_h_0().child(
                    column()
                        .pb(px(10.0))
                        .children(view.no_match.map(|none| {
                            div().p(px(10.0)).child(Label::hint(none).small(true))
                        }))
                        .children(view.sections.iter().map(|section| self.section(section, cx))),
                ),
            )
            .into_any_element()
    }
}

/// The instrument's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<PoseView> {
    workbench.pose_view(session)
}

#[cfg(test)]
mod tests {
    use super::middle;

    #[test]
    fn a_long_name_is_cut_in_its_middle() {
        assert_eq!(middle("head_yaw", 18), "head_yaw");
        assert_eq!(middle("back_hair_strand_2_sway", 12), "back_h…_sway");
    }
}
