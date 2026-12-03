//! Record mode's inspector: what a recording writes and where, the param
//! that drives it, the keypoint's state, and the mesh shape's keypoint
//! actions or the transform's recorded fields.

use catchlight_editor_protocol::{ParamId, SessionId};
use catchlight_editor_workbench::record::{
    FieldGroup, InspectorBody, InspectorView, PairNote, RecordInspector, RecordedFields,
    ShapeActions, TargetCard,
};
use catchlight_editor_workbench::{Mode, Replica, Workbench};
use catchlight_ui::gpui::{
    Context, Div, Entity, FontWeight, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div, px, relative,
};
use catchlight_ui::{
    Button, Disclosure, Field, Icon, Label, NumberField, Select, TOKENS, column, number_group, row,
};

use super::mesh_inspector::heading;
use super::official::{empty_state, id};
use crate::bench::Bench;
use crate::controls::icon;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    /// The inspector, and whether a recording is on.
    seen: Option<(u64, Option<(InspectorView, bool)>)>,
    actions_open: bool,
    transform_open: bool,
    appearance_open: bool,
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
            actions_open: false,
            transform_open: true,
            appearance_open: false,
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<(InspectorView, bool)> {
        let workbench = self.bench.read(cx).workbench();
        let changes = workbench.changes();
        if let Some((at, data)) = &self.seen
            && *at == changes
        {
            return data.clone();
        }
        let data = workbench
            .replica(self.session)
            .and_then(Replica::record_dock)
            .map(|dock| (dock.inspector, dock.bar.button.recording));
        self.seen = Some((changes, data.clone()));
        data
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    fn ready(
        &self,
        inspector: &RecordInspector,
        recording: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = self.session;
        let t = &TOKENS;
        let tools = inspector.tools.clone().map(|choice| {
            let tool = choice.tool;
            div().flex_1().child(
                Button::new(SharedString::from(choice.label), choice.label)
                    .icon(icon(choice.icon).unwrap_or(Icon::Select))
                    .selected(choice.pressed)
                    .disabled(!choice.enabled)
                    .full_width(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |wb| wb.set_record_tool(session, tool)).ok();
                    })),
            )
        });
        let mut params = Select::new("record param")
            .selected(inspector.param.as_ref().map(|p| SharedString::from(p.to_string())))
            .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                let Ok(param) = ParamId::new(value.as_ref()) else {
                    return;
                };
                this.act(cx, |wb| wb.choose_record_param(session, param)).ok();
            }));
        for choice in &inspector.params {
            params = params.option(choice.id.to_string(), choice.name.clone());
        }
        if let Some(placeholder) = inspector.placeholder {
            params = params.placeholder(placeholder);
        }
        let pairs = (!inspector.pairs.is_empty()).then(|| {
            let mut select = Select::new("record pair")
                .selected(
                    inspector
                        .pairs
                        .iter()
                        .find(|pair| pair.chosen)
                        .map(|pair| SharedString::from(format!("{}|{}", pair.x, pair.y))),
                )
                .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                    let Some((x, y)) = value.split_once('|') else {
                        return;
                    };
                    let (Ok(x), Ok(y)) = (ParamId::new(x), ParamId::new(y)) else {
                        return;
                    };
                    this.act(cx, |wb| wb.choose_record_pair(session, x, y)).ok();
                }));
            for pair in &inspector.pairs {
                select = select.option(format!("{}|{}", pair.x, pair.y), pair.label.clone());
            }
            labelled(inspector.pair_label, select)
        });
        let body = match &inspector.body {
            InspectorBody::Shape(shape) => self.shape(shape, cx),
            InspectorBody::Fields(fields) => self.fields(fields, cx),
            InspectorBody::NoFields(hint) => div().mx(px(16.0)).child(Label::hint(*hint)),
        };
        column()
            .child(heading(
                icon(inspector.icon).unwrap_or(Icon::Key),
                t.record_marker,
                t.accent_soft,
                &inspector.node,
                inspector.subtitle,
            ))
            .child(row().px(px(16.0)).pb(px(16.0)).gap(px(5.0)).children(tools))
            .child(labelled(inspector.param_label, params))
            .children(inspector.paired_with.as_ref().map(pair_note))
            .children(pairs)
            .child(target(&inspector.target, recording))
            .child(div().mx(px(16.0)).my(px(12.0)).child(Label::hint(inspector.hint)))
            .child(body)
            .child(
                div()
                    .mt(px(12.0))
                    .border_t_1()
                    .border_color(t.border)
                    .py(px(14.0))
                    .px(px(16.0))
                    .child(div().child(Label::new(inspector.footer).small(true).color(t.text_dim)).line_height(relative(1.7))),
            )
            .child(
                div().mx(px(16.0)).mb(px(16.0)).child(
                    Button::new("record edit mesh", inspector.edit_mesh)
                        .icon(Icon::Mesh)
                        .full_width(true)
                        .disabled(!inspector.edit_mesh_enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |wb| wb.set_mode(session, Mode::Mesh)).ok();
                        })),
                ),
            )
    }

    fn shape(&self, shape: &ShapeActions, cx: &mut Context<Self>) -> Div {
        let session = self.session;
        let t = &TOKENS;
        column()
            .child(
                row()
                    .items_start()
                    .gap(px(10.0))
                    .pt(px(4.0))
                    .px(px(16.0))
                    .pb(px(16.0))
                    .child(
                        Icon::Select
                            .sized(px(16.0))
                            .text_color(t.record_marker)
                            .flex_none()
                            .mt(px(2.0)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .line_height(relative(1.7))
                            .text_color(t.text_secondary)
                            .child(shape.instructions),
                    ),
            )
            .child(
                Disclosure::new("record key actions", shape.title, self.actions_open)
                    .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                        this.actions_open = *open;
                        cx.notify();
                    }))
                    .child(
                        column()
                            .gap(px(8.0))
                            .child(
                                Button::new("record neutral", shape.neutral)
                                    .icon(Icon::Reset)
                                    .full_width(true)
                                    .disabled(!shape.neutral_enabled)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.act(cx, |wb| wb.set_neutral_key(session)).ok();
                                    })),
                            )
                            .child(
                                Button::new("record clear", shape.clear)
                                    .icon(Icon::Minus)
                                    .full_width(true)
                                    .disabled(!shape.clear_enabled)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.act(cx, |wb| wb.clear_key(session)).ok();
                                    })),
                            )
                            .child(Label::hint(shape.note)),
                    ),
            )
    }

    fn fields(&self, fields: &RecordedFields, cx: &mut Context<Self>) -> Div {
        let transform = self.groups(&fields.transform(), fields.enabled, cx);
        let appearance = fields.appearance_groups().map(|groups| {
            Disclosure::new(
                "record appearance",
                RecordedFields::APPEARANCE,
                self.appearance_open,
            )
            .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                this.appearance_open = *open;
                cx.notify();
            }))
            .child(self.groups(&groups, fields.enabled, cx))
        });
        column()
            .child(
                Disclosure::new(
                    "record transform",
                    RecordedFields::TRANSFORM,
                    self.transform_open,
                )
                .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                    this.transform_open = *open;
                    cx.notify();
                }))
                .child(transform),
            )
            .children(appearance)
    }

    /// Each group's label over its inputs, side by side.
    fn groups(&self, groups: &[FieldGroup], enabled: bool, cx: &mut Context<Self>) -> Div {
        let session = self.session;
        column().gap(px(10.0)).children(groups.iter().map(|group| {
            let inputs: Vec<NumberField> = group
                .inputs
                .iter()
                .map(|input| {
                    let field = input.field;
                    let mut number =
                        NumberField::new(id(input.label), input.label, f64::from(input.value))
                            .integer(input.rule.integer)
                            .disabled(!enabled)
                            .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                                this.act(cx, |wb| {
                                    wb.set_recorded_field(session, field, *value as f32)
                                })
                                .ok();
                            }));
                    if let Some(prefix) = input.prefix {
                        number = number.prefix(prefix);
                    }
                    if let Some(unit) = input.unit {
                        number = number.unit(unit);
                    }
                    if let Some(min) = input.rule.min {
                        number = number.min(f64::from(min));
                    }
                    if let Some(max) = input.rule.max {
                        number = number.max(f64::from(max));
                    }
                    number
                })
                .collect();
            labelled_field(group.label, number_group(inputs))
        }))
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.data(cx) {
            Some((InspectorView::Ready(inspector), recording)) => {
                self.ready(&inspector, recording, cx)
            }
            Some((InspectorView::Empty(empty), _)) => column().child(empty_state(&empty)),
            None => div(),
        }
    }
}

/// What the recording writes and where. Composed here: the library has no
/// card with the web's recording accent.
fn target(card: &TargetCard, recording: bool) -> Div {
    let t = &TOKENS;
    let mut frame = column()
        .mx(px(14.0))
        .p(px(14.0))
        .rounded(px(8.0))
        .bg(t.surface);
    if recording {
        frame = frame
            .bg(t.record_soft)
            .border_l(px(3.0))
            .border_color(t.record);
    }
    let line = |text: String| {
        div()
            .my(px(3.0))
            .text_size(px(12.0))
            .text_color(t.text_secondary)
            .child(text)
    };
    frame
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if recording { t.record_text } else { t.accent })
                .child(card.heading.to_uppercase()),
        )
        .child(
            div()
                .mt(px(5.0))
                .mb(px(8.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(card.what),
        )
        .child(line(card.x.clone()))
        .children(card.y.clone().map(line))
        .child(
            row()
                .gap(px(6.0))
                .pt(px(10.0))
                .mt(px(10.0))
                .child(Icon::Key.sized(px(12.0)).text_color(if card.authored {
                    t.record_marker
                } else {
                    t.text_secondary
                }))
                .child(div().child(Label::new(card.state.clone()).small(true).color(t.text_secondary))),
        )
}

/// "Paired with" and the other param, emphasised as the web does.
/// Composed here: the library's `Notice` has one plain text.
fn pair_note(note: &PairNote) -> Div {
    let t = &TOKENS;
    row()
        .mx(px(16.0))
        .mb(px(12.0))
        .gap(px(7.0))
        .text_size(t.font_size_small)
        .child(Icon::Link.sized(px(13.0)).text_color(t.text_dim))
        .child(div().text_color(t.text_dim).child(note.lead))
        .child(
            div()
                .min_w_0()
                .text_color(t.text_secondary)
                .font_weight(FontWeight::MEDIUM)
                .child(note.name.clone()),
        )
}

/// A labelled control with the inspector's margins.
fn labelled(label: &'static str, control: impl IntoElement) -> Div {
    div().mx(px(16.0)).mb(px(12.0)).child(labelled_field(label, control))
}

/// The label above the control, as the web inspector's mode fields.
fn labelled_field(label: &'static str, control: impl IntoElement) -> Field {
    Field::new(label, control).stacked(true)
}
