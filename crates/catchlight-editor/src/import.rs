//! Character import: the dialog over the window while the workbench holds
//! it open, from choosing a drawing or See-through's layers to the rigged
//! model's tab.

use std::path::PathBuf;
use std::sync::Arc;

use catchlight_editor_protocol::{ExpressionArtKind, ImageService};
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::import::{
    ArtAction, ArtRow, ImageModelView, ImportView, KeyView, LayersSection, Picture, StepRow,
};
use catchlight_editor_workbench::panels::review::picture;
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Div, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Checkbox, Image, ImageData, Label, Modal, Select, TOKENS, TextField,
    TextFieldState, column, row,
};

use crate::bench::Bench;
use crate::files::{self, Want};
use crate::panels::official::id;
use crate::watch::Watch;

pub struct Dialog {
    bench: Entity<Bench>,
    /// The key being typed; cleared once saved, never read back. Made when
    /// the workbench first asks for the service's key, with its placeholder.
    key: Option<(ImageService, TextFieldState)>,
    model: TextFieldState,
    /// The model name last put in its field, so a change from the
    /// workbench shows and typing is not undone.
    model_shown: Option<String>,
    /// Each expression's picture, by the bytes it was decoded from.
    pictures: Vec<(ExpressionArtKind, Arc<[u8]>, Option<ImageData>)>,
    /// The drawing's thumbnail, by the bytes it was decoded from.
    drawing: Option<(Arc<[u8]>, Option<ImageData>)>,
    watch: Watch<ImportView>,
}

impl Dialog {
    pub fn new(bench: Entity<Bench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            watch: Watch::always(Workbench::import_view).observe(&bench, cx),
            bench,
            key: None,
            model: TextFieldState::new("", window, cx),
            model_shown: None,
            pictures: Vec::new(),
            drawing: None,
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

    fn drawing_thumbnail(&mut self, bytes: &Arc<[u8]>) -> Option<ImageData> {
        if let Some((held, data)) = &self.drawing
            && Arc::ptr_eq(held, bytes)
        {
            return data.clone();
        }
        let decoded = picture(bytes)
            .and_then(|image| ImageData::from_rgba(image.width, image.height, image.rgba));
        self.drawing = Some((bytes.clone(), decoded.clone()));
        decoded
    }

    fn layers(&mut self, layers: &LayersSection, cx: &mut Context<Self>) -> Div {
        let (psd_dialog, folder_dialog) = (layers.psd_dialog, layers.folder_dialog);
        let drawing = layers
            .drawing
            .as_ref()
            .and_then(|bytes| self.drawing_thumbnail(bytes));
        let mut section = column()
            .gap(px(8.0))
            .child(Label::heading(layers.title))
            .child(Label::hint(layers.hint))
            .child(
                row()
                    .gap(px(8.0))
                    .child(
                        Button::new("import psd", layers.choose_psd)
                            .disabled(!layers.enabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick(Want::File, psd_dialog, cx, |wb, paths| {
                                    drop(wb.choose_layers(paths));
                                });
                            })),
                    )
                    .child(
                        Button::new("import folder", layers.choose_folder)
                            .disabled(!layers.enabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick(Want::Folder, folder_dialog, cx, |wb, paths| {
                                    drop(wb.choose_layers(paths));
                                });
                            })),
                    )
                    .children(drawing.map(|data| Image::thumbnail(&data).size(px(48.0))))
                    .children(
                        layers
                            .chosen
                            .clone()
                            .map(|chosen| Label::new(chosen).small(true).color(TOKENS.text)),
                    ),
            );
        for (index, line) in layers.pictures.iter().enumerate() {
            let which: Picture = line.picture;
            let attached = line.attached;
            let dialog = line.dialog;
            section = section.child(
                row()
                    .gap(px(8.0))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(line.label))
                            .child(Label::new(line.detail).small(true).color(TOKENS.text_dim)),
                    )
                    .child(
                        Button::new(id(format!("import picture {index}")), line.action)
                            .compact(true)
                            .disabled(!line.enabled)
                            .tooltip(line.aria)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if attached {
                                    this.act(cx, |wb| drop(wb.choose_picture(which, None)));
                                } else {
                                    this.pick(Want::File, dialog, cx, move |wb, paths| {
                                        drop(wb.choose_picture(which, paths.into_iter().next()));
                                    });
                                }
                            })),
                    ),
            );
        }
        section
    }

    fn steps(title: &'static str, steps: &[StepRow], cx: &mut Context<Self>) -> Div {
        let mut section = column().gap(px(6.0)).child(Label::heading(title));
        for (index, line) in steps.iter().enumerate() {
            let step = line.step;
            section = section.child(
                row()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        Checkbox::new(id(format!("import step {index}")))
                            .checked(line.on)
                            .disabled(!line.enabled)
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                let on = *on;
                                this.act(cx, |wb| wb.set_rig_step(step, on));
                            })),
                    )
                    .child(
                        column()
                            .child(Label::new(line.label))
                            .child(Label::new(line.detail).small(true).color(TOKENS.text_dim)),
                    ),
            );
        }
        section
    }

    /// The picture's thumbnail, decoded once per picture.
    fn thumbnail(&mut self, kind: ExpressionArtKind, bytes: &Arc<[u8]>) -> Option<ImageData> {
        if let Some((_, _, data)) = self
            .pictures
            .iter()
            .find(|(k, held, _)| *k == kind && Arc::ptr_eq(held, bytes))
        {
            return data.clone();
        }
        let decoded = picture(bytes)
            .and_then(|image| ImageData::from_rgba(image.width, image.height, image.rgba));
        self.pictures.retain(|(k, _, _)| *k != kind);
        self.pictures.push((kind, bytes.clone(), decoded.clone()));
        decoded
    }

    fn art(&mut self, art: &ArtRow, cx: &mut Context<Self>) -> Div {
        let kind = art.kind;
        let key = format!("import art {kind:?}");
        let mut select = Select::new(id(format!("{key} source")))
            .compact(true)
            .width(px(148.0))
            .disabled(!art.source_enabled);
        for (index, (source, label)) in art.sources.iter().enumerate() {
            select = select.option(index.to_string(), *label);
            if *source == art.source {
                select = select.selected(Some(index.to_string().into()));
            }
        }
        let sources = art.sources;
        let select = select.on_change(cx.listener(move |this, value: &SharedString, _, cx| {
            let Some((source, _)) = value.parse::<usize>().ok().and_then(|i| sources.get(i)) else {
                return;
            };
            let source = *source;
            this.act(cx, |wb| {
                wb.set_art_on(
                    kind,
                    source != catchlight_editor_workbench::panels::import::ArtSource::None,
                );
            });
        }));
        let mut line = row()
            .gap(px(8.0))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(art.label))
                    .child(Label::new(art.detail).small(true).color(TOKENS.text_dim)),
            )
            .child(select);
        if let Some(bytes) = &art.picture {
            let data = self.thumbnail(kind, bytes);
            let name = art.save_as;
            line = line.children(data.map(|data| Image::thumbnail(&data).size(px(48.0))));
            line = line.child(
                Button::new(id(format!("{key} save")), art.save)
                    .compact(true)
                    .tooltip(name)
                    .on_click(cx.listener(move |this, _, _, cx| this.save_picture(kind, name, cx))),
            );
        }
        match &art.action {
            Some(ArtAction::Draw { label, enabled }) => {
                // Every drawing costs money: only the person's press draws.
                line = line.child(
                    Button::new(id(format!("{key} draw")), *label)
                        .compact(true)
                        .disabled(!enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |wb| drop(wb.draw_again(kind)));
                        })),
                );
            }
            Some(ArtAction::Pick {
                label,
                aria,
                dialog,
                enabled,
                ..
            }) => {
                let dialog = *dialog;
                line = line.child(
                    Button::new(id(format!("{key} pick")), *label)
                        .compact(true)
                        .disabled(!enabled)
                        .tooltip(aria.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick(Want::File, dialog, cx, move |wb, paths| {
                                if let Some(path) = paths.into_iter().next() {
                                    wb.choose_art(kind, path);
                                }
                            });
                        })),
                );
            }
            None => {}
        }
        column()
            .gap(px(4.0))
            .child(line)
            .children(art.error.clone().map(Label::error))
    }

    fn image_model(
        &mut self,
        model: &ImageModelView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.model_shown.as_deref() != Some(model.model.as_str()) {
            self.model_shown = Some(model.model.clone());
            self.model.set_value(model.model.clone(), window, cx);
        }
        let key = match &model.key {
            KeyView::Environment { text } => Label::hint(*text).into_any_element(),
            KeyView::Saved {
                text,
                place,
                remove,
            } => row()
                .gap(px(8.0))
                .child(
                    column()
                        .flex_1()
                        .child(Label::new(*text))
                        .child(Label::new(place.clone()).small(true).color(TOKENS.text_dim)),
                )
                .child(
                    Button::new("import key remove", *remove)
                        .compact(true)
                        .disabled(!model.enabled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.act(cx, Workbench::remove_image_key);
                        })),
                )
                .into_any_element(),
            KeyView::Missing {
                label,
                placeholder,
                save,
                place,
            } => {
                let field = match &self.key {
                    Some((held, field)) if *held == model.service => field.clone(),
                    _ => {
                        let field = TextFieldState::new(*placeholder, window, cx);
                        self.key = Some((model.service, field.clone()));
                        field
                    }
                };
                let typed = field.clone();
                column()
                    .gap(px(4.0))
                    .child(Label::new(*label).small(true).color(TOKENS.text_secondary))
                    .child(
                        row()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().min_w_0().child(
                                    TextField::new(&field)
                                        .password(true)
                                        .compact(true)
                                        .disabled(!model.enabled)
                                        .on_commit(cx.listener(
                                            |this, key: &SharedString, window, cx| {
                                                this.save_key(key.to_string(), window, cx);
                                            },
                                        )),
                                ),
                            )
                            .child(
                                Button::new("import key save", *save)
                                    .compact(true)
                                    .disabled(!model.enabled)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let key = typed.value(cx).to_string();
                                        this.save_key(key, window, cx);
                                    })),
                            ),
                    )
                    .child(Label::new(place.clone()).small(true).color(TOKENS.text_dim))
                    .into_any_element()
            }
        };
        let mut services = Select::new("import service")
            .compact(true)
            .width(px(148.0))
            .disabled(!model.service_enabled);
        for (index, (service, label)) in model.services.iter().enumerate() {
            services = services.option(index.to_string(), *label);
            if *service == model.service {
                services = services.selected(Some(index.to_string().into()));
            }
        }
        let choices = model.services;
        let services = services.on_change(cx.listener(move |this, value: &SharedString, _, cx| {
            let Some((service, _)) = value.parse::<usize>().ok().and_then(|i| choices.get(i))
            else {
                return;
            };
            let service = *service;
            this.act(cx, |wb| drop(wb.set_image_service(service)));
        }));
        column()
            .gap(px(6.0))
            .child(
                row()
                    .gap(px(8.0))
                    .child(Label::new(model.service_label))
                    .child(services),
            )
            .children(model.service_hint.map(Label::hint))
            .child(Label::heading(model.label))
            .child(
                TextField::new(&self.model)
                    .compact(true)
                    .disabled(!model.enabled)
                    .on_commit(cx.listener(|this, name: &SharedString, _, cx| {
                        let name = name.to_string();
                        this.act(cx, |wb| wb.set_image_model(&name));
                    })),
            )
            .child(key)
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
        view: &ImportView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut art = column().gap(px(8.0)).child(Label::heading(view.art_title));
        for line in &view.art {
            art = art.child(self.art(line, cx));
        }
        let mut body = column()
            .gap(px(16.0))
            .child(self.layers(&view.layers, cx))
            .child(Self::steps(view.steps_title, &view.steps, cx))
            .child(art);
        if let Some(model) = &view.image_model {
            body = body.child(self.image_model(model, window, cx));
        }
        let mut modal = Modal::new("import", view.title)
            .wide(true)
            .on_close(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_import)))
            .child(body)
            .child(
                column()
                    .pt(px(12.0))
                    .gap(px(4.0))
                    .children(view.error.clone().map(Label::error))
                    .children(view.hint.clone().map(Label::hint)),
            );
        if let Some(cancel) = view.cancel {
            modal = modal.footer(
                Button::new("import cancel", cancel)
                    .variant(ButtonVariant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.act(cx, Workbench::cancel_import);
                    })),
            );
        }
        modal
            .footer(
                Button::new("import close", view.close)
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_import))),
            )
            .footer(
                Button::new("import start", view.submit)
                    .variant(ButtonVariant::Primary)
                    .disabled(!view.submit_enabled)
                    .when(view.busy, |button| button.busy(true, view.submit))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.act(cx, |wb| drop(wb.start_import()));
                    })),
            )
            .into_any_element()
    }
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("import");
        let Some(view) = self.watch.get(&self.bench, cx) else {
            self.pictures.clear();
            self.drawing = None;
            return div().into_any_element();
        };
        self.dialog(&view, window, cx)
    }
}
