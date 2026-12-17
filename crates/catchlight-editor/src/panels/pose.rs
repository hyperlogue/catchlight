//! The Pose instrument: the model's standard controls first, then its
//! expressions and visemes, and every param under "All". Posing moves this
//! tab's pose and live inputs, never the model.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::room::pose::{PoseInput, PoseRow, PoseSection, PoseView};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use catchlight_ui::{
    Button, Icon, IconButton, Label, Slider, TOKENS, auto_columns, column, row, tooltip,
};

use super::official::id;
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    watch: super::Watch<PoseView>,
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
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            watch: super::Watch::new(session, read).observe(&bench, cx),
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
            .px(px(6.0))
            .rounded(t.radius)
            .when(pose.set, |row| row.bg(t.accent_soft))
            .child(
                div()
                    .id(id(format!("{key} name")))
                    .flex_none()
                    .w(px(120.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.0))
                    .text_color(if pose.set { t.text } else { t.text_secondary })
                    .tooltip(tooltip(pose.label.clone()))
                    .child(pose.label.clone()),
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
        let mut head = row()
            .gap(px(8.0))
            .h(px(26.0))
            .px(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(t.text_dim)
                    .child(section.title),
            );
        if let Some(toggle) = section.toggle {
            let open = section.open;
            let session = self.session;
            head = head.child(
                Button::new(id(format!("pose {} fold", section.title)), toggle)
                    .compact(true)
                    .icon(if open { Icon::Down } else { Icon::Chevron })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| {
                            if let Some(replica) = workbench.shown_mut(session) {
                                replica.set_pose_all(!open);
                            }
                        });
                    })),
            );
        }
        let mut rows = auto_columns(id(format!("pose {}", section.title)), px(320.0))
            .gap(px(14.0))
            .row_gap(px(1.0));
        for pose in &section.rows {
            rows = rows.child(self.row(pose, cx));
        }
        column()
            .gap(px(2.0))
            .child(head)
            .children(section.empty.map(|empty| {
                div().px(px(6.0)).child(Label::hint(empty).small(true))
            }))
            .when(!section.rows.is_empty(), |column| column.child(rows))
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("pose");
        let Some(view) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let view = (*view).clone();
        column()
            .gap(px(8.0))
            .px(px(8.0))
            .pb(px(10.0))
            .children(view.sections.iter().map(|section| self.section(section, cx)))
            .into_any_element()
    }
}

/// The instrument's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<PoseView> {
    workbench.pose_view(session)
}
