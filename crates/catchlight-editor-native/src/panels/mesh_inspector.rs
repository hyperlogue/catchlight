//! Mesh mode's inspector: the draft's counts, a stale draft's reload, the
//! selected vertex's position, generating a mesh, and the draft's state.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::mesh::{
    GenerateMethod, GenerateView, MeshInspector, MeshNumber, SelectionView,
};
use catchlight_editor_workbench::{Replica, Workbench};
use catchlight_ui::gpui::{
    Context, Div, Entity, FontWeight, IntoElement, ParentElement as _, Render, Rgba,
    SharedString, Styled as _, Subscription, Window, div, px, relative,
};
use catchlight_ui::{
    Button, Disclosure, Field, Icon, Label, NumberField, Select, TOKENS, WarningBox, column,
    number_group, row,
};

use super::official::id;
use crate::bench::Bench;
use crate::controls::icon;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    seen: Option<(u64, Option<MeshInspector>)>,
    selection_open: bool,
    generate_open: bool,
    _observing: Subscription,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _observing: cx.observe(&bench, |_, _, cx| cx.notify()),
            bench,
            session,
            seen: None,
            selection_open: true,
            generate_open: false,
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<MeshInspector> {
        let workbench = self.bench.read(cx).workbench();
        let changes = workbench.changes();
        if let Some((at, data)) = &self.seen
            && *at == changes
        {
            return data.clone();
        }
        let data = workbench
            .replica(self.session)
            .and_then(Replica::mesh_view)
            .map(|view| view.inspector);
        self.seen = Some((changes, data.clone()));
        data
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    fn on_replica(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Replica)) {
        let session = self.session;
        self.act(cx, |workbench| {
            if let Some(replica) = workbench.replica_mut(session) {
                action(replica);
            }
        });
    }

    fn selection(&self, inspector: &MeshInspector, cx: &mut Context<Self>) -> Div {
        let body = match &inspector.selection {
            SelectionView::One {
                title,
                label,
                position,
                ..
            } => {
                let fields = position.iter().enumerate().map(|(axis, number)| {
                    field(number).on_commit(cx.listener(move |this, value: &f64, _, cx| {
                        this.on_replica(cx, |replica| {
                            replica.commit_vertex_position(axis, &value.to_string());
                        });
                    }))
                });
                let fields: Vec<NumberField> = fields.collect();
                column()
                    .gap(px(8.0))
                    .child(Label::hint(title.clone()))
                    .child(labelled(label, number_group(fields)))
            }
            SelectionView::Hint(hint) => column().child(Label::hint(hint.clone())),
        };
        body.gap(px(8.0)).child(Label::hint(inspector.nudge_hint))
    }

    fn generate(&self, generate: &GenerateView, cx: &mut Context<Self>) -> Div {
        let session = self.session;
        let mut method = Select::new("mesh method")
            .disabled(!generate.enabled)
            .selected(Some(method_value(generate.method)))
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                let method = if value.as_ref() == method_value(GenerateMethod::Grid).as_ref() {
                    GenerateMethod::Grid
                } else {
                    GenerateMethod::Contour
                };
                this.on_replica(cx, |replica| {
                    replica.set_generate_method(method);
                });
            }));
        for (choice, label) in generate.methods {
            method = method.option(method_value(choice), label);
        }
        let mut body = column()
            .gap(px(10.0))
            .child(labelled(generate.method_label, method));
        // Fields that share a label ("Grid") sit side by side under it.
        let mut fields = generate.fields.iter().peekable();
        while let Some((label, first_field, first)) = fields.next() {
            let mut group = vec![(*first_field, first)];
            while let Some((_, field, number)) = fields.next_if(|(next, ..)| next == label) {
                group.push((*field, number));
            }
            let group: Vec<NumberField> = group
                .into_iter()
                .map(|(which, number)| {
                    field(number).on_commit(cx.listener(move |this, value: &f64, _, cx| {
                        this.on_replica(cx, |replica| {
                            replica.commit_generate_field(which, &value.to_string());
                        });
                    }))
                })
                .collect();
            body = body.child(labelled(label, number_group(group)));
        }
        let button = &generate.button;
        body.child(
            Button::new("mesh generate", button.label)
                .icon(icon(button.icon).unwrap_or(Icon::Mesh))
                .full_width(true)
                .disabled(!button.enabled)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |wb| wb.generate_draft(session)).ok();
                })),
        )
        .child(Label::hint(generate.hint))
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(inspector) = self.data(cx) else {
            return column();
        };
        let session = self.session;
        let t = &TOKENS;
        let metric = |value: usize, label: &'static str| {
            row()
                .items_baseline()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(16.0))
                        .text_color(t.text_secondary)
                        .child(SharedString::from(value.to_string())),
                )
                .child(div().child(Label::new(label).small(true).color(t.text_dim)))
        };
        let selection = self.selection(&inspector, cx);
        let generate = self.generate(&inspector.generate, cx);
        column()
            .child(heading(
                icon(inspector.icon).unwrap_or(Icon::Mesh),
                t.accent,
                t.accent_soft,
                &inspector.heading,
                inspector.subtitle,
            ))
            .child(
                column()
                    .px(px(16.0))
                    .pb(px(12.0))
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(inspector.explainer_title),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .line_height(relative(1.7))
                            .text_color(t.text_dim)
                            .child(inspector.explainer),
                    ),
            )
            .child(
                row()
                    .px(px(16.0))
                    .pb(px(16.0))
                    .gap(px(20.0))
                    .child(metric(inspector.vertices.value, inspector.vertices.label))
                    .child(metric(inspector.triangles.value, inspector.triangles.label)),
            )
            .children(inspector.stale.as_ref().map(|stale| {
                div().mx(px(12.0)).mb(px(12.0)).child(
                    WarningBox::new(stale.text).title(stale.title).action(
                        "mesh reload",
                        stale.reload,
                        cx.listener(move |this, _, _, cx| {
                            this.act(cx, |wb| wb.reload_mesh(session)).ok();
                        }),
                    ),
                )
            }))
            .children(inspector.error.as_ref().map(|error| {
                div()
                    .mx(px(12.0))
                    .mb(px(12.0))
                    .child(WarningBox::new(error.clone()))
            }))
            .child(
                Disclosure::new(
                    "mesh selection",
                    inspector.selection_title,
                    self.selection_open,
                )
                .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                    this.selection_open = *open;
                    cx.notify();
                }))
                .child(selection),
            )
            .child(
                Disclosure::new(
                    "mesh generate section",
                    inspector.generate.title,
                    self.generate_open,
                )
                .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                    this.generate_open = *open;
                    cx.notify();
                }))
                .child(generate),
            )
            .child(
                column()
                    .border_t_1()
                    .border_color(t.border)
                    .py(px(14.0))
                    .px(px(16.0))
                    .gap(px(10.0))
                    .child(small_text(inspector.footer, t.text_dim))
                    .child(small_text(inspector.draft_state, t.accent)),
            )
    }
}

/// A number of the inspector, as the workbench describes it.
fn field(number: &MeshNumber) -> NumberField {
    let mut field = NumberField::new(id(number.label), number.label, f64::from(number.value))
        .integer(number.rule.integer)
        .disabled(!number.enabled);
    if let Some(prefix) = number.prefix {
        field = field.prefix(prefix);
    }
    if let Some(unit) = number.unit {
        field = field.unit(unit);
    }
    if let Some(min) = number.rule.min {
        field = field.min(f64::from(min));
    }
    if let Some(max) = number.rule.max {
        field = field.max(f64::from(max));
    }
    field
}

/// The select's value for a method.
fn method_value(method: GenerateMethod) -> SharedString {
    SharedString::from(format!("{method:?}"))
}

/// The label above the control, as the web inspector's mode fields.
fn labelled(label: &'static str, control: impl IntoElement) -> Field {
    Field::new(label, control).stacked(true)
}

fn small_text(text: &'static str, color: Rgba) -> Div {
    div()
        .line_height(relative(1.7))
        .child(Label::new(text).small(true).color(color))
}

/// The inspector's heading: the icon on its tinted square, the name and
/// what the panel edits. Composed here: the library has no selection
/// heading.
pub fn heading(icon: Icon, color: Rgba, tint: Rgba, name: &str, subtitle: &'static str) -> Div {
    let t = &TOKENS;
    row()
        .gap(px(10.0))
        .pt(px(14.0))
        .px(px(14.0))
        .pb(px(12.0))
        .child(
            div()
                .flex_none()
                .size(px(32.0))
                .rounded(px(8.0))
                .bg(tint)
                .flex()
                .items_center()
                .justify_center()
                .child(icon.sized(px(16.0)).text_color(color)),
        )
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.3))
                        .child(SharedString::from(name.to_owned())),
                )
                .child(div().child(Label::new(subtitle).small(true).color(t.text_secondary))),
        )
}
