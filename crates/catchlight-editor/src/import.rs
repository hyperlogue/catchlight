//! Creating a character: the dialog over the window while the workbench
//! holds it open, from the drawing or the layers through the review and the
//! run's steps to what was made.

use std::path::PathBuf;
use std::sync::Arc;

use catchlight_editor_protocol::{ExpressionArtKind, ImageService, SessionId};
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::import::{
    ConnectCard, CreateView, DialogBody, HeaderStep, ImportDialog, KeyState, MoreOptions,
    PickButton, PlanMark, PlanRow, ReadyView, ReviewView, RouteLink, RowState, SourceView,
    StepMark, TaskRow, Want as Pick,
};
use catchlight_editor_workbench::panels::review::picture;
use catchlight_ui::gpui::{
    AnyElement, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px, relative,
};
use catchlight_ui::{
    Button, ButtonVariant, Checkbox, Disclosure, Image, ImageData, Label, Modal, Segment,
    Segmented, TOKENS, TextField, TextFieldState, column, row,
};

use crate::bench::Bench;
use crate::files::{self, Want};
use crate::panels::official::id;
use crate::watch::Watch;

/// The most decoded pictures kept between frames.
const KEPT_PICTURES: usize = 16;

pub struct Dialog {
    bench: Entity<Bench>,
    /// The key being typed; cleared once saved, never read back. Made when
    /// the workbench first asks for the service's key, with its placeholder.
    key: Option<(ImageService, TextFieldState)>,
    model: TextFieldState,
    /// The model name last put in its field, so a change from the
    /// workbench shows and typing is not undone.
    model_shown: Option<String>,
    name: TextFieldState,
    name_shown: Option<String>,
    more_open: bool,
    /// Pictures decoded for showing, by the bytes they came from.
    pictures: Vec<(Arc<[u8]>, Option<ImageData>)>,
    watch: Watch<ImportDialog>,
}

fn link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> catchlight_ui::gpui::Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_color(TOKENS.accent)
        .child(label.into())
}

fn dim(text: impl Into<SharedString>) -> Label {
    Label::new(text).small(true).color(TOKENS.text_dim)
}

/// The well a picture is drawn in, white as paper.
fn frame(data: Option<ImageData>) -> Div {
    div()
        .relative()
        .w(px(190.0))
        .h(px(300.0))
        .flex_none()
        .rounded(TOKENS.radius_large)
        .border_1()
        .border_color(TOKENS.border_strong)
        .bg(catchlight_ui::gpui::white())
        .overflow_hidden()
        .children(data.map(|data| Image::new(&data)))
}

fn list() -> Div {
    column()
        .flex_none()
        .rounded(TOKENS.radius_large)
        .border_1()
        .border_color(TOKENS.border)
        .overflow_hidden()
}

fn list_row() -> Div {
    row()
        .items_start()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(8.0))
        .bg(TOKENS.mantle)
        .border_b_1()
        .border_color(TOKENS.border)
}

fn soft_box() -> Div {
    column()
        .gap(px(2.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(TOKENS.radius_large)
        .bg(TOKENS.accent_soft)
}

const fn files_want(want: Pick) -> Want {
    match want {
        Pick::File(_) => Want::File,
        Pick::Folder => Want::Folder,
    }
}

impl Dialog {
    pub fn new(bench: Entity<Bench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            watch: Watch::always(Workbench::import_dialog).observe(&bench, cx),
            bench,
            key: None,
            model: TextFieldState::new("", window, cx),
            model_shown: None,
            name: TextFieldState::new("", window, cx),
            name_shown: None,
            more_open: false,
            pictures: Vec::new(),
        }
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    /// Asks the system for one file or a folder, then hands it to `then`.
    fn pick(
        &self,
        want: Want,
        prompt: &'static str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Workbench, Vec<PathBuf>) + 'static,
    ) {
        files::pick(&self.bench, want, prompt, cx, then);
    }

    /// A button that picks the drawing or the layers.
    fn source_button(&self, index: usize, pick: &PickButton, cx: &mut Context<Self>) -> Button {
        let (want, dialog) = (files_want(pick.want), pick.dialog);
        Button::new(id(format!("import pick {index}")), pick.label)
            .disabled(!pick.enabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pick(want, dialog, cx, |wb, paths| drop(wb.choose_layers(paths)));
            }))
    }

    fn route_link(switch: &RouteLink, cx: &mut Context<Self>) -> AnyElement {
        let route = switch.route;
        link("import route", switch.label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.act(cx, |wb| drop(wb.set_import_route(route)));
            }))
            .into_any_element()
    }

    /// Asks where to keep a picture, then writes it there.
    fn save_picture(&self, kind: ExpressionArtKind, name: &'static str, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_new_path(&PathBuf::from("."), Some(name));
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(path))) => this.act(cx, |wb| drop(wb.save_art(kind, path))),
                Ok(Err(error)) => {
                    let error = error.to_string();
                    this.act(cx, |wb| wb.file_dialog_failed(None, &error));
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Asks where to save the new model, saves it there and closes.
    fn save_model(&self, session: SessionId, cx: &mut Context<Self>) {
        let (directory, name) = match self.bench.read(cx).workbench().model_save(session) {
            Some(save) => (save.directory, Some(save.file_name)),
            None => (PathBuf::from("."), None),
        };
        let chosen = cx.prompt_for_new_path(&directory, name.as_deref());
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(path))) => this.act(cx, |wb| {
                    if wb.save_as(session, &path).is_ok() {
                        wb.close_import();
                    }
                }),
                Ok(Err(error)) => {
                    let error = error.to_string();
                    this.act(cx, |wb| wb.file_dialog_failed(Some(session), &error));
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// A picture decoded once for as long as it shows.
    fn decoded(&mut self, bytes: &Arc<[u8]>) -> Option<ImageData> {
        if let Some((_, data)) = self
            .pictures
            .iter()
            .find(|(held, _)| Arc::ptr_eq(held, bytes))
        {
            return data.clone();
        }
        let decoded = picture(bytes)
            .and_then(|image| ImageData::from_rgba(image.width, image.height, image.rgba));
        if self.pictures.len() >= KEPT_PICTURES {
            self.pictures.remove(0);
        }
        self.pictures.push((bytes.clone(), decoded.clone()));
        decoded
    }

    fn thumbnail(&mut self, bytes: &Arc<[u8]>, size: f32) -> Option<AnyElement> {
        self.decoded(bytes)
            .map(|data| Image::thumbnail(&data).size(px(size)).into_any_element())
    }

    fn header(steps: &[HeaderStep; 3]) -> Div {
        let mut header = row().justify_end().gap(px(8.0)).pb(px(14.0));
        for (index, step) in steps.iter().enumerate() {
            if index > 0 {
                header = header.child(div().w(px(18.0)).h(px(1.0)).bg(TOKENS.border_strong));
            }
            let (mark, fill, text, border) = match step.mark {
                StepMark::Done => ("✓".to_owned(), None, TOKENS.ok, TOKENS.ok),
                StepMark::Current => (
                    step.number.to_string(),
                    Some(TOKENS.accent),
                    TOKENS.on_accent,
                    TOKENS.accent,
                ),
                StepMark::Ahead => (
                    step.number.to_string(),
                    None,
                    TOKENS.text_dim,
                    TOKENS.border_strong,
                ),
            };
            let mut circle = div()
                .size(px(18.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(border)
                .text_size(px(11.0))
                .text_color(text)
                .child(mark);
            if let Some(fill) = fill {
                circle = circle.bg(fill).font_weight(FontWeight::BOLD);
            }
            header = header.child(
                row()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(if step.mark == StepMark::Current {
                        TOKENS.text
                    } else {
                        TOKENS.text_dim
                    })
                    .child(circle)
                    .child(step.label),
            );
        }
        header
    }

    fn source(&self, source: &SourceView, modal: Modal, cx: &mut Context<Self>) -> Modal {
        let mut buttons = row().gap(px(8.0)).justify_center().pt(px(12.0));
        for (index, pick) in source.pick.iter().enumerate() {
            let mut button = self.source_button(index, pick, cx);
            if index == 0 {
                button = button.variant(ButtonVariant::Primary);
            }
            if let Some(reading) = source.reading {
                button = button.busy(true, reading);
            }
            buttons = buttons.child(button);
        }
        let well = column()
            .items_center()
            .gap(px(2.0))
            .px(px(18.0))
            .py(px(38.0))
            .rounded(px(12.0))
            .bg(TOKENS.well)
            .border_1()
            .border_dashed()
            .border_color(TOKENS.border_strong)
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(source.drop_title),
            )
            .child(dim(source.drop_hint))
            .child(buttons);
        let mut body = column().gap(px(16.0)).child(well);
        if let Some(title) = source.tips_title {
            let mut tips = row().gap(px(10.0)).items_start();
            for tip in &source.tips {
                tips = tips.child(
                    column()
                        .flex_1()
                        .p(px(10.0))
                        .rounded(TOKENS.radius_large)
                        .bg(TOKENS.mantle)
                        .border_1()
                        .border_color(TOKENS.border)
                        .child(Label::new(tip.title))
                        .child(Label::new(tip.text).color(TOKENS.text_secondary)),
                );
            }
            body = body.child(
                column()
                    .gap(px(8.0))
                    .child(Label::new(title).color(TOKENS.text_secondary))
                    .child(tips),
            );
        }
        modal
            .child(body)
            .footer(div().flex_1().child(Self::route_link(&source.switch, cx)))
            .footer(
                Button::new("import cancel", source.cancel)
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_import))),
            )
    }

    fn plan_row(&mut self, index: usize, line: &PlanRow, cx: &mut Context<Self>) -> Div {
        let mark = match line.mark {
            PlanMark::Fixed => div()
                .w(px(16.0))
                .flex_none()
                .text_color(TOKENS.ok)
                .child("✓")
                .into_any_element(),
            PlanMark::Tick { kind, on } => Checkbox::new(id(format!("import tick {index}")))
                .checked(on)
                .disabled(!line.enabled)
                .on_change(cx.listener(move |this, on: &bool, _, cx| {
                    let on = *on;
                    this.act(cx, |wb| wb.set_art_on(kind, on));
                }))
                .into_any_element(),
        };
        let thumbnail = line
            .thumbnail
            .as_ref()
            .and_then(|bytes| self.thumbnail(bytes, 34.0));
        list_row()
            .child(mark)
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(line.label))
                    .child(dim(line.detail.clone())),
            )
            .children(thumbnail)
            .children(
                line.cost
                    .clone()
                    .map(|cost| Label::new(cost).small(true).color(TOKENS.text_secondary)),
            )
    }

    fn connect(
        &mut self,
        card: &ConnectCard,
        service: ImageService,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = match &self.key {
            Some((held, field)) if *held == service => field.clone(),
            _ => {
                let field = TextFieldState::new(card.placeholder, window, cx);
                self.key = Some((service, field.clone()));
                field
            }
        };
        let typed = field.clone();
        let url = card.link.1;
        column()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(TOKENS.accent)
            .child(Label::heading(card.title.clone()))
            .children(card.refused.clone().map(Label::error))
            .child(Label::new(card.text).color(TOKENS.text_secondary))
            .child(
                row()
                    .gap(px(8.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            TextField::new(&field)
                                .password(true)
                                .compact(true)
                                .on_commit(cx.listener(|this, key: &SharedString, window, cx| {
                                    this.save_key(key.to_string(), window, cx);
                                })),
                        ),
                    )
                    .child(
                        Button::new("import key save", card.save)
                            .variant(ButtonVariant::Primary)
                            .compact(true)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let key = typed.value(cx).to_string();
                                this.save_key(key, window, cx);
                            })),
                    ),
            )
            .child(
                row()
                    .gap(px(6.0))
                    .flex_wrap()
                    .text_size(TOKENS.font_size_small)
                    .child(
                        link("import key link", card.link.0)
                            .on_click(move |_, _, cx| cx.open_url(url)),
                    )
                    .child(dim(format!("· {}", card.place))),
            )
    }

    fn key(
        &mut self,
        key: &KeyState,
        service: ImageService,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(match key {
            KeyState::Unknown | KeyState::Unneeded => return None,
            KeyState::Saved { text, remove } => row()
                .gap(px(8.0))
                .child(div().text_color(TOKENS.ok).child("✓"))
                .child(Label::new(text.clone()).color(TOKENS.text_secondary))
                .child(
                    link("import key remove", *remove)
                        .text_size(TOKENS.font_size_small)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.act(cx, Workbench::remove_image_key);
                        })),
                )
                .into_any_element(),
            KeyState::Environment { text } => row()
                .gap(px(8.0))
                .child(div().text_color(TOKENS.ok).child("✓"))
                .child(Label::new(text.clone()).color(TOKENS.text_secondary))
                .into_any_element(),
            KeyState::Connect(card) => self.connect(card, service, window, cx).into_any_element(),
        })
    }

    fn more(
        &mut self,
        more: &MoreOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Disclosure {
        let mut rig = row().flex_wrap().gap(px(6.0));
        for (index, switch) in more.rig.iter().enumerate() {
            let step = switch.step;
            let label = match switch.note {
                Some(note) => format!("{} {note}", switch.label),
                None => switch.label.to_owned(),
            };
            rig = rig.child(
                div().w(px(220.0)).child(
                    Checkbox::new(id(format!("import rig {index}")))
                        .label(label)
                        .checked(switch.on)
                        .disabled(!switch.enabled)
                        .on_change(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.act(cx, |wb| wb.set_rig_step(step, on));
                        })),
                ),
            );
        }
        let mut own = column().gap(px(6.0));
        for picture in &more.own {
            let kind = picture.kind;
            let key = format!("import own {kind:?}");
            let (choose, dialog) = (picture.choose.label, picture.choose.dialog);
            let mut line = row()
                .gap(px(8.0))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(picture.label))
                        .children(picture.chosen.clone().map(dim)),
                )
                .child(
                    Button::new(id(format!("{key} choose")), choose)
                        .compact(true)
                        .disabled(!picture.choose.enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick(Want::File, dialog, cx, move |wb, paths| {
                                if let Some(path) = paths.into_iter().next() {
                                    wb.choose_art(kind, path);
                                }
                            });
                        })),
                );
            if let Some(forget) = picture.forget {
                line = line.child(
                    Button::new(id(format!("{key} forget")), forget)
                        .compact(true)
                        .disabled(!picture.enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |wb| wb.forget_own_art(kind));
                        })),
                );
            }
            if let Some((save, name)) = picture.save {
                line = line.child(
                    Button::new(id(format!("{key} save")), save)
                        .compact(true)
                        .tooltip(name)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.save_picture(kind, name, cx)),
                        ),
                );
            }
            if let Some(again) = picture.draw_again {
                line = line.child(
                    Button::new(id(format!("{key} again")), again)
                        .compact(true)
                        .disabled(!picture.enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |wb| drop(wb.draw_again(kind)));
                        })),
                );
            }
            own = own.child(line);
        }
        if let Some(model) = &more.model
            && self.model_shown.as_deref() != Some(model.as_str())
        {
            self.model_shown = Some(model.clone());
            self.model.set_value(model.clone(), window, cx);
        }
        let mut disclosure = Disclosure::new("import more", more.title, self.more_open)
            .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                this.more_open = *open;
                cx.notify();
            }))
            .child(
                column()
                    .gap(px(10.0))
                    .pt(px(10.0))
                    .child(Label::new(more.rig_title).color(TOKENS.text_secondary))
                    .child(rig)
                    .child(Label::new(more.own_title).color(TOKENS.text_secondary))
                    .child(own)
                    .child(Label::new(more.model_label.clone()).color(TOKENS.text_secondary))
                    .child(
                        TextField::new(&self.model)
                            .compact(true)
                            .on_commit(cx.listener(|this, name: &SharedString, _, cx| {
                                let name = name.to_string();
                                this.act(cx, |wb| wb.set_image_model(&name));
                            })),
                    ),
            );
        if let Some(title) = more.pictures_title {
            let mut pictures = column()
                .gap(px(6.0))
                .pt(px(10.0))
                .child(Label::new(title).color(TOKENS.text_secondary));
            for (index, line) in more.pictures.iter().enumerate() {
                let which = line.picture;
                let attached = line.attached;
                let dialog = line.choose.dialog;
                pictures = pictures.child(
                    row()
                        .gap(px(8.0))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .child(Label::new(line.label))
                                .child(dim(line.detail)),
                        )
                        .child(
                            Button::new(id(format!("import picture {index}")), line.action)
                                .compact(true)
                                .disabled(!line.choose.enabled)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if attached {
                                        this.act(cx, |wb| drop(wb.choose_picture(which, None)));
                                    } else {
                                        this.pick(Want::File, dialog, cx, move |wb, paths| {
                                            drop(
                                                wb.choose_picture(which, paths.into_iter().next()),
                                            );
                                        });
                                    }
                                })),
                        ),
                );
            }
            disclosure = disclosure.child(pictures);
        }
        disclosure
    }

    fn review(
        &mut self,
        review: &ReviewView,
        modal: Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Modal {
        if self.name_shown.as_deref() != Some(review.name.as_str()) {
            self.name_shown = Some(review.name.clone());
            self.name.set_value(review.name.clone(), window, cx);
        }
        let shown = review
            .picture
            .as_ref()
            .and_then(|bytes| self.decoded(bytes));
        let mut left = column()
            .w(px(190.0))
            .flex_none()
            .gap(px(4.0))
            .child(frame(shown))
            .child(
                div().pt(px(6.0)).child(
                    Label::new(review.name_label)
                        .small(true)
                        .color(TOKENS.text_secondary),
                ),
            )
            .child(
                TextField::new(&self.name)
                    .compact(true)
                    .on_commit(cx.listener(|this, name: &SharedString, _, cx| {
                        let name = name.to_string();
                        this.act(cx, |wb| wb.set_import_name(&name));
                    })),
            )
            .children(review.source_note.clone().map(dim));
        for (index, pick) in review.change.iter().enumerate() {
            let (want, dialog) = (files_want(pick.want), pick.dialog);
            left = left.child(
                link(id(format!("import change {index}")), pick.label)
                    .text_size(TOKENS.font_size_small)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick(want, dialog, cx, |wb, paths| drop(wb.choose_layers(paths)));
                    })),
            );
        }
        let mut plan = list();
        for (index, line) in review.plan.iter().enumerate() {
            plan = plan.child(self.plan_row(index, line, cx));
        }
        let service = review
            .service
            .as_ref()
            .map_or(ImageService::Gemini, |choice| choice.chosen);
        let mut right = column()
            .flex_1()
            .min_w_0()
            .gap(px(12.0))
            .child(Label::heading(review.plan_title))
            .child(plan)
            .child(
                soft_box()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(review.cost.summary.clone()),
                    )
                    .child(
                        Label::new(review.cost.note)
                            .small(true)
                            .color(TOKENS.text_secondary),
                    ),
            );
        if let Some(choice) = &review.service {
            let mut segmented = Segmented::new("import service").compact(true);
            for (service, label) in choice.services {
                segmented = segmented
                    .segment(Segment::new(service_value(service), label).disabled(!choice.enabled));
            }
            let segmented =
                segmented
                    .selected(service_value(choice.chosen))
                    .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                        let service = if value.as_ref() == "gemini" {
                            ImageService::Gemini
                        } else {
                            ImageService::OpenAi
                        };
                        this.act(cx, |wb| drop(wb.set_image_service(service)));
                    }));
            right = right.child(
                row()
                    .gap(px(8.0))
                    .child(Label::new(choice.label).color(TOKENS.text_secondary))
                    .child(segmented),
            );
        }
        right = right
            .children(self.key(&review.key, service, window, cx))
            .child(self.more(&review.more, window, cx));
        let mut modal = modal.child(row().items_start().gap(px(20.0)).child(left).child(right));
        modal = modal.footer(
            div().flex_1().children(
                review
                    .switch
                    .as_ref()
                    .map(|switch| Self::route_link(switch, cx)),
            ),
        );
        modal
            .footer(
                Button::new("import cancel", review.cancel)
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_import))),
            )
            .footer(
                Button::new("import create", review.create)
                    .variant(ButtonVariant::Primary)
                    .disabled(!review.create_enabled)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.act(cx, |wb| drop(wb.start_import()));
                    })),
            )
    }

    fn task_row(&mut self, index: usize, task: &TaskRow) -> Div {
        let (mark, color) = match task.state {
            RowState::Waiting => ("", TOKENS.border_strong),
            RowState::Running => ("…", TOKENS.accent),
            RowState::Done => ("✓", TOKENS.ok),
            RowState::Failed => ("!", TOKENS.danger),
        };
        let state = div()
            .size(px(18.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(color)
            .text_color(color)
            .text_size(px(11.0))
            .child(mark);
        let mut what = column()
            .flex_1()
            .min_w_0()
            .child(
                Label::new(task.label.clone()).color(if task.state == RowState::Waiting {
                    TOKENS.text_secondary
                } else {
                    TOKENS.text
                }),
            );
        if let Some(detail) = &task.detail {
            what = what.child(dim(detail.clone()));
        }
        if let Some(problem) = &task.problem {
            what = what.child(Label::error(problem.title.clone()));
            if let Some((label, url)) = problem.link {
                what = what.child(
                    link(id(format!("import problem link {index}")), label)
                        .text_size(TOKENS.font_size_small)
                        .on_click(move |_, _, cx| cx.open_url(url)),
                );
            }
            what = what.child(dim(problem.said.clone()));
        }
        let mut line = list_row().items_center().child(state).child(what);
        if task.state == RowState::Failed {
            line = line
                .items_start()
                .bg(catchlight_ui::alpha(TOKENS.danger, 0.12));
        }
        for bytes in &task.thumbnails {
            if let Some(thumbnail) = self.thumbnail(bytes, 34.0) {
                line = line.child(thumbnail);
            }
        }
        line.children(
            task.time
                .clone()
                .or_else(|| task.count.clone())
                .map(|text| Label::new(text).small(true).color(TOKENS.text_secondary)),
        )
    }

    fn create(&mut self, create: &CreateView, modal: Modal, cx: &mut Context<Self>) -> Modal {
        let shown = create
            .picture
            .as_ref()
            .and_then(|bytes| self.decoded(bytes));
        let mut rows = list();
        for (index, task) in create.rows.iter().enumerate() {
            rows = rows.child(self.task_row(index, task));
        }
        let mut right = column().flex_1().min_w_0().gap(px(12.0)).child(
            column()
                .child(Label::heading(create.heading.clone()))
                .child(dim(create.status.clone())),
        );
        if let Some(progress) = create.progress {
            right = right.child(
                div()
                    .h(px(6.0))
                    .w_full()
                    .rounded(px(3.0))
                    .bg(TOKENS.well)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative(progress.clamp(0.0, 1.0)))
                            .rounded(px(3.0))
                            .bg(TOKENS.accent),
                    ),
            );
        }
        right =
            right
                .child(rows)
                .children(create.note.map(dim))
                .children(create.kept.as_ref().map(|(title, kept)| {
                    div()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(TOKENS.radius_large)
                        .bg(catchlight_ui::alpha(TOKENS.ok, 0.12))
                        .child(
                            row()
                                .flex_wrap()
                                .gap(px(4.0))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(*title))
                                .child(kept.clone()),
                        )
                }));
        let mut modal = modal.child(
            row()
                .items_start()
                .gap(px(20.0))
                .children(create.picture.as_ref().map(|_| frame(shown)))
                .child(right),
        );
        modal = modal.footer(div().flex_1().children(create.stop.map(|(stop, tip)| {
            Button::new("import stop", stop)
                .variant(ButtonVariant::Danger)
                .tooltip(tip)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.act(cx, Workbench::cancel_import);
                }))
        })));
        if let Some(hide) = create.hide {
            modal = modal.footer(
                Button::new("import hide", hide)
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_import))),
            );
        }
        if let Some(back) = create.back {
            modal = modal.footer(
                Button::new("import back", back)
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Workbench::import_back))),
            );
        }
        if let Some(without) = &create.without {
            modal = modal.footer(Button::new("import without", without.clone()).on_click(
                cx.listener(|this, _, _, cx| {
                    this.act(cx, |wb| drop(wb.create_without_failed()));
                }),
            ));
        }
        if let Some(retry) = create.retry {
            modal = modal.footer(
                Button::new("import retry", retry)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.act(cx, |wb| drop(wb.start_import()));
                    })),
            );
        }
        modal
    }

    fn ready(&mut self, ready: &ReadyView, modal: Modal, cx: &mut Context<Self>) -> Modal {
        let shown = ready.picture.as_ref().and_then(|bytes| self.decoded(bytes));
        let mut made = row().flex_wrap().gap(px(8.0));
        for line in &ready.made {
            made = made.child(
                row()
                    .w(px(220.0))
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(TOKENS.radius_large)
                    .bg(TOKENS.mantle)
                    .border_1()
                    .border_color(TOKENS.border)
                    .child(div().text_color(TOKENS.ok).child("✓"))
                    .child(line.clone()),
            );
        }
        let session = ready.session;
        modal
            .child(
                row()
                    .items_start()
                    .gap(px(20.0))
                    .children(ready.picture.as_ref().map(|_| frame(shown)))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(12.0))
                            .child(Label::heading(ready.heading))
                            .child(made)
                            .children(ready.warning.map(Label::warning))
                            .child(
                                soft_box()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(ready.save_title),
                                    )
                                    .child(
                                        Label::new(ready.save_note.clone())
                                            .small(true)
                                            .color(TOKENS.text_secondary),
                                    ),
                            )
                            .child(Label::new(ready.next).color(TOKENS.text_secondary)),
                    ),
            )
            .footer(
                Button::new("import show", ready.show)
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_import))),
            )
            .footer(
                Button::new("import save", ready.save)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(move |this, _, _, cx| this.save_model(session, cx))),
            )
    }

    /// Hands the key to the workbench and clears the field, once it is done
    /// with the event that carried the key.
    fn save_key(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        if key.trim().is_empty() {
            return;
        }
        self.act(cx, |wb| wb.save_image_key(key));
        cx.defer_in(window, |this, window, cx| {
            if let Some((_, key)) = &this.key {
                key.set_value("", window, cx);
            }
        });
    }

    fn dialog(
        &mut self,
        view: &ImportDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let modal = Modal::new("import", view.title.clone())
            .wide(true)
            .on_close(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_import)))
            .child(Self::header(&view.steps))
            .children(
                view.error
                    .clone()
                    .map(|error| div().pb(px(12.0)).child(Label::error(error))),
            );
        match &view.body {
            DialogBody::Source(source) => self.source(source, modal, cx),
            DialogBody::Review(review) => self.review(review, modal, window, cx),
            DialogBody::Create(create) => self.create(create, modal, cx),
            DialogBody::Ready(ready) => self.ready(ready, modal, cx),
        }
        .into_any_element()
    }
}

const fn service_value(service: ImageService) -> &'static str {
    match service {
        ImageService::OpenAi => "openai",
        ImageService::Gemini => "gemini",
    }
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("import");
        let Some(view) = self.watch.get(&self.bench, cx) else {
            self.pictures.clear();
            return div().into_any_element();
        };
        self.dialog(&view, window, cx)
    }
}
