//! Scene authoring and cast preview in the Arrange dock.
use std::rc::Rc;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::scene::{Action, Controls, Form};
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Field, Label, Modal, Select, TextField, TextFieldState, WarningBox,
    column, row,
};

use super::official::id;
use crate::bench::Bench;
type Read = Result<Controls, String>;

struct Draft {
    source: Rc<Read>,
    cast: Option<String>,
    form: Form,
    fields: Vec<TextFieldState>,
}
pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    watch: super::Watch<Read>,
    open: Option<usize>,
    draft: Option<Draft>,
    error: Option<String>,
}
impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            watch: super::Watch::new(session, Workbench::scene_controls).observe(&bench, cx),
            bench,
            session,
            open: None,
            draft: None,
            error: None,
        }
    }
    fn preview(
        &self,
        key: String,
        title: impl Into<String>,
        action: Action,
        source: Rc<Read>,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(id(key), title.into()).on_click(cx.listener(move |this, _, _, cx| {
            let Ok(data) = source.as_ref() else { return };
            let session = this.session;
            this.error = this
                .bench
                .update(cx, |bench, cx| {
                    bench.act(cx, |wb| wb.preview_scene(session, &data.panel, &action))
                })
                .err()
                .map(|e| e.message);
            cx.notify();
        }))
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.draft else { return };
        let Ok(data) = d.source.as_ref() else { return };
        for (field, state) in d.form.fields.iter_mut().zip(&d.fields) {
            field.value = state.value(cx).to_string();
        }
        let session = self.session;
        self.error = self
            .bench
            .update(cx, |bench, cx| {
                bench.act(cx, |wb| {
                    wb.submit_scene(session, &data.panel, d.cast.as_deref(), &d.form)
                })
            })
            .err()
            .map(|e| e.message);
        if self.error.is_none() {
            self.draft = None;
        }
        cx.notify();
    }
    fn close(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.error = None;
        cx.notify();
    }
    fn modal(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let d = self.draft.as_ref()?;
        let mut body = column().gap(px(6.));
        for (i, (f, state)) in d.form.fields.iter().zip(&d.fields).enumerate() {
            let input = if f.choices.is_empty() {
                TextField::new(state).into_any_element()
            } else {
                let mut select =
                    Select::new(id(format!("scene-choice-{i}"))).selected(Some(state.value(cx)));
                for v in &f.choices {
                    select = select.option(
                        v.clone(),
                        if v.is_empty() {
                            "Inherit".to_owned()
                        } else {
                            v.clone()
                        },
                    );
                }
                select
                    .on_change(cx.listener(move |this, value: &SharedString, window, cx| {
                        if let Some(s) = this.draft.as_mut().and_then(|d| d.fields.get_mut(i)) {
                            s.set_value(value.clone(), window, cx);
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            };
            body = body.child(Field::new(f.label.clone(), input).stacked(true));
        }
        if d.form.fields.is_empty() {
            body = body.child(Label::hint("Apply this change?"));
        }
        Some(
            Modal::new("scene-form", d.form.title.clone())
                .on_close(cx.listener(|this, _, _, cx| this.close(cx)))
                .child(body.children(self.error.clone().map(WarningBox::new)))
                .footer(
                    Button::new("cancel-scene", "Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                )
                .footer(
                    Button::new("apply-scene", "Apply")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                )
                .into_any_element(),
        )
    }
}
impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(source) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let data = match source.as_ref() {
            Ok(data) => data,
            Err(e) => return WarningBox::new(e.clone()).into_any_element(),
        };
        let mut buttons = row().gap(px(4.)).flex_wrap();
        let mut actions = vec![
            ("Preview".to_owned(), Action::Play(None)),
            ("Show selection".into(), Action::ShowSelection),
        ];
        for (id, c) in &data.panel.casts {
            if let Some(cast) = &c.cast
                && cast.scene == data.panel.scene
            {
                actions.push((format!("Play {id}"), Action::Play(Some(id.clone()))));
            }
        }
        if data.preview {
            for id in &data.panel.subjects {
                actions.push((format!("Frame {id}"), Action::Frame(vec![id.clone()])));
            }
            actions.extend([
                ("Exit preview".into(), Action::Stop),
                ("Clear / white".into(), Action::Background),
                ("Frame all".into(), Action::Frame(vec![])),
                ("Focus −".into(), Action::Focus(-0.25)),
                ("Focus +".into(), Action::Focus(0.25)),
                ("Blur −".into(), Action::Blur(-0.0025)),
                ("Blur +".into(), Action::Blur(0.0025)),
                ("Observer ←".into(), Action::Observe(-0.05)),
                ("Observer →".into(), Action::Observe(0.05)),
                ("Dolly out".into(), Action::Dolly(-0.05)),
                ("Dolly in".into(), Action::Dolly(0.05)),
            ]);
        }
        for (i, (label, action)) in actions.into_iter().enumerate() {
            buttons = buttons.child(self.preview(
                format!("preview-{i}"),
                label,
                action,
                source.clone(),
                cx,
            ));
        }
        let mut body = column()
            .p(px(8.))
            .gap(px(6.))
            .child(buttons)
            .children(data.panel.notes.iter().cloned().map(Label::hint));
        if self.draft.is_none() {
            body = body.children(self.error.clone().map(WarningBox::new));
        }
        for (i, g) in data.panel.groups.iter().enumerate() {
            body = body.child(
                Button::new(id(format!("scene-group-{i}")), g.title.clone()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.open = (this.open != Some(i)).then_some(i);
                        cx.notify();
                    },
                )),
            );
            if self.open != Some(i) {
                continue;
            }
            body = body.children(g.notes.iter().cloned().map(Label::hint));
            let mut controls = row().flex_wrap().gap(px(4.));
            for (j, f) in g.forms.iter().enumerate() {
                let source = source.clone();
                controls = controls.child(
                    Button::new(id(format!("scene-edit-{i}-{j}")), f.title.clone()).on_click(
                        cx.listener(move |this, _, window, cx| {
                            let Ok(data) = source.as_ref() else { return };
                            let group = &data.panel.groups[i];
                            let form = group.forms[j].clone();
                            let fields = form
                                .fields
                                .iter()
                                .map(|f| {
                                    let state = TextFieldState::new("", window, cx);
                                    state.set_value(f.value.clone(), window, cx);
                                    state
                                })
                                .collect();
                            this.draft = Some(Draft {
                                source: source.clone(),
                                cast: group.cast.clone(),
                                form,
                                fields,
                            });
                            this.error = None;
                            cx.notify();
                        }),
                    ),
                );
            }
            body = body.child(controls);
        }
        body.children(self.modal(cx)).into_any_element()
    }
}
