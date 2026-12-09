//! The character jobs panel: a large dialog over the window while the
//! workbench holds it open, drawn as elements of the [`Shell`] from the
//! workbench's [`JobPanelView`], and the chip that stands for a hidden run.
//! Every word, rule and enabled state is the workbench's; this file only
//! lays them out and hands gestures back.

use std::path::PathBuf;
use std::sync::Arc;

use catchlight_editor_protocol::ImageService;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::character_job::{
    Button as JobButton, CharacterJobId, ConfirmView, Content, DropView, FileMark, FileRow,
    FileView, GenerateView, JobChip, JobList, JobPanelView, KeyCard, KeyState, LayersView,
    MarkKind, PanelTab, PickButton, PreviewBody, RigTab, RowState, RunView, ServicePick, TuningRow,
    UnitRow, UseShown, Want as Pick,
};
use catchlight_editor_workbench::panels::review::picture;
use catchlight_ui::gpui::{
    AnyElement, Context, Div, ElementId, ExternalPaths, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Rgba, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px, rgb,
};
use catchlight_ui::{
    Button, ButtonVariant, Checkbox, Image, ImageData, Label, ListRow, Modal, ScrollArea, Segment,
    Segmented, TOKENS, Tab, TabStrip, TextField, TextFieldState, column, row,
};

use crate::files::{self, Want};
use crate::panels::official::id;
use crate::shell::Shell;

/// The most decoded pictures kept between frames.
const KEPT_PICTURES: usize = 16;

/// The dialog's size, less a margin in a smaller window.
const WIDTH: f32 = 1120.0;
const HEIGHT: f32 = 720.0;
const LEFT: f32 = 300.0;
/// A preview's height, which leaves room below for two versions.
const PREVIEW_HEIGHT: f32 = 280.0;

/// What the panel keeps between frames: the fields being typed in and the
/// pictures decoded for showing.
#[derive(Default)]
pub struct Characters {
    /// Each service's key as typed; cleared once saved, never read back.
    keys: [Option<TextFieldState>; 2],
    name: Option<TextFieldState>,
    filter: Option<TextFieldState>,
    /// The job being renamed in the list, and its field.
    rename: Option<(CharacterJobId, TextFieldState)>,
    tuning: Vec<(&'static str, TextFieldState)>,
    pictures: Vec<(Arc<[u8]>, Option<ImageData>)>,
}

impl std::fmt::Debug for Characters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Characters")
            .field("pictures", &self.pictures.len())
            .finish_non_exhaustive()
    }
}

impl Characters {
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
}

const fn service_slot(service: ImageService) -> usize {
    match service {
        ImageService::OpenAi => 0,
        ImageService::Gemini => 1,
    }
}

const fn service_value(service: ImageService) -> &'static str {
    match service {
        ImageService::OpenAi => "openai",
        ImageService::Gemini => "gemini",
    }
}

const fn files_want(want: Pick) -> Want {
    match want {
        Pick::File(_) => Want::File,
        Pick::Folder => Want::Folder,
    }
}

fn dim(text: impl Into<SharedString>) -> Label {
    Label::new(text).small(true).color(TOKENS.text_dim)
}

/// A view's own title, as a file's name or a run's heading.
fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TOKENS.text)
        .child(text.into())
}

fn section(title: &'static str) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TOKENS.text_secondary)
        .child(title)
}

fn link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> catchlight_ui::gpui::Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_size(TOKENS.font_size_small)
        .text_color(TOKENS.accent)
        .child(label.into())
}

fn card() -> Div {
    column()
        .gap(px(6.0))
        .p(px(12.0))
        .rounded(TOKENS.radius_large)
        .border_1()
        .border_color(TOKENS.border)
        .bg(TOKENS.bg)
}

fn note_box(color: Rgba) -> Div {
    column()
        .gap(px(4.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(TOKENS.radius_large)
        .bg(catchlight_ui::alpha(color, 0.12))
}

/// A well a picture is fitted in: white paper for a drawing or a picture,
/// a mid grey for a layer, on which both light and dark art show.
fn well(data: Option<ImageData>, paper: bool, height: f32) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(height))
        .flex_none()
        .rounded(TOKENS.radius_large)
        .border_1()
        .border_color(TOKENS.border_strong)
        .bg(if paper {
            catchlight_ui::gpui::white()
        } else {
            rgb(0x0080_8488).into()
        })
        .overflow_hidden()
        .children(data.map(|data| Image::new(&data)))
}

const fn mark_color(kind: MarkKind) -> Rgba {
    match kind {
        MarkKind::Optional => TOKENS.text_dim,
        MarkKind::Outdated => TOKENS.warn,
        MarkKind::Running => TOKENS.accent,
        MarkKind::Failed => TOKENS.danger,
    }
}

fn mark(mark: &FileMark) -> Div {
    div()
        .flex_none()
        .px(px(5.0))
        .rounded(px(3.0))
        .text_size(px(10.0))
        .text_color(mark_color(mark.kind))
        .bg(catchlight_ui::alpha(mark_color(mark.kind), 0.14))
        .child(mark.text)
}

const fn badge_color(state: catchlight_editor_workbench::panels::character_job::FileState) -> Rgba {
    use catchlight_editor_workbench::panels::character_job::FileState;
    match state {
        FileState::AwaitingFile => TOKENS.text_dim,
        FileState::ReadyToGenerate => TOKENS.accent,
        FileState::Generated | FileState::Given => TOKENS.ok,
    }
}

/// A workbench button: its label, off with its reason as the tooltip.
fn job_button(key: impl Into<String>, button: &JobButton) -> Button {
    let mut drawn = Button::new(id(key), button.label).disabled(!button.enabled);
    if let Some(reason) = &button.reason {
        drawn = drawn.tooltip(reason.clone());
    }
    drawn
}

impl Shell {
    fn on_jobs<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.act(cx, action)
    }

    /// The panel and its confirmation over the window, while it is open.
    pub(crate) fn characters_panel(
        &mut self,
        view: Option<&JobPanelView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(view) = view else {
            self.characters.pictures.clear();
            self.characters.rename = None;
            return Vec::new();
        };
        let left = column()
            .w(px(LEFT))
            .flex_none()
            .min_h_0()
            .gap(px(12.0))
            .child(self.job_list(&view.jobs, cx))
            .child(self.file_tree(&view.files, cx));
        let mut right = column().flex_1().min_w_0().min_h_0().gap(px(10.0));
        if let Some(text) = view.no_store {
            right = right.child(note_box(TOKENS.warn).child(Label::new(text)));
        }
        if let Some(error) = &view.error {
            right = right.child(note_box(TOKENS.danger).child(Label::error(error.clone())));
        }
        let mut tabs = TabStrip::new("jobs-tabs");
        for tab in &view.tabs {
            let value = tab_value(tab.tab);
            let mut drawn = Tab::new(value, tab.label).disabled(!tab.enabled);
            if let Some(reason) = &tab.reason {
                drawn = drawn.tooltip(reason.clone());
            }
            tabs = tabs.tab(drawn);
        }
        let tabs = tabs.selected(tab_value(view.tab)).on_select(cx.listener(
            |this, value: &SharedString, _, cx| {
                let tab = if value.as_ref() == "rig" {
                    PanelTab::Rig
                } else {
                    PanelTab::Preview
                };
                this.on_jobs(cx, |wb| wb.set_job_tab(tab));
            },
        ));
        let body = match view.tab {
            PanelTab::Preview => self.preview(view, window, cx),
            PanelTab::Rig => self.rig_tab(&view.rig, window, cx),
        };
        right = right.child(tabs).child(
            ScrollArea::new("jobs-right")
                .flex_1()
                .min_h_0()
                .child(column().gap(px(12.0)).pr(px(4.0)).child(body)),
        );
        let modal = Modal::new("jobs", view.title)
            .size(px(WIDTH), px(HEIGHT))
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, Workbench::close_character_jobs);
            }))
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap(px(18.0))
                    // Files dropped anywhere on the panel go to the file
                    // selected, never to the model behind it.
                    .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                        cx.stop_propagation();
                        let paths = dropped.paths().to_vec();
                        this.on_jobs(cx, |wb| {
                            if let Some(target) = wb.job_panel().target().cloned() {
                                drop(wb.give_job_files(target, paths));
                            }
                        });
                    }))
                    .child(left.h_full())
                    .child(right.h_full()),
            )
            .footer(div().flex_1().children(view.busy.map(dim)))
            .footer(Button::new("jobs-close", view.close).on_click(cx.listener(
                |this, _, _, cx| {
                    this.on_jobs(cx, Workbench::close_character_jobs);
                },
            )));
        let mut shown = vec![modal.into_any_element()];
        if let Some(confirm) = &view.confirm {
            shown.push(Self::confirm(confirm, cx).into_any_element());
        }
        shown
    }

    fn confirm(confirm: &ConfirmView, cx: &mut Context<Self>) -> Modal {
        Modal::new("jobs-confirm", confirm.title.clone())
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, Workbench::cancel_character_job_delete);
            }))
            .child(
                column()
                    .gap(px(8.0))
                    .child(Label::new(confirm.text))
                    .child(Label::warning(confirm.warning)),
            )
            .footer(
                Button::new("jobs-confirm-cancel", confirm.cancel).on_click(cx.listener(
                    |this, _, _, cx| this.on_jobs(cx, Workbench::cancel_character_job_delete),
                )),
            )
            .footer(
                Button::new("jobs-confirm-delete", confirm.confirm)
                    .variant(ButtonVariant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_jobs(cx, |wb| drop(wb.confirm_character_job_delete()));
                    })),
            )
    }

    fn job_list(&mut self, list: &JobList, cx: &mut Context<Self>) -> Div {
        let mut rows = column().gap(px(2.0));
        for job in &list.rows {
            rows = rows.child(self.job_row(job, cx));
        }
        if let Some(empty) = list.empty {
            rows = rows.child(div().p(px(8.0)).child(dim(empty)));
        }
        column()
            .gap(px(6.0))
            .flex_none()
            .child(
                row().justify_between().child(section(list.title)).child(
                    job_button("jobs-new", &list.new)
                        .compact(true)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_jobs(cx, Workbench::new_character_job);
                        })),
                ),
            )
            .child(
                ScrollArea::new("jobs-list")
                    .max_h(px(HEIGHT / 3.0 - 40.0))
                    .rounded(TOKENS.radius_large)
                    .border_1()
                    .border_color(TOKENS.border)
                    .p(px(4.0))
                    .child(rows),
            )
    }

    fn job_row(
        &mut self,
        job: &catchlight_editor_workbench::panels::character_job::JobRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let renaming = match (&self.characters.rename, &job.job) {
            (Some((held, field)), Some(id)) if held == id => Some(field.clone()),
            _ => None,
        };
        if let (Some(field), Some(job_id)) = (renaming, job.job.clone()) {
            return div()
                .p(px(4.0))
                .child(TextField::new(&field).compact(true).on_commit(cx.listener(
                    move |this, name: &SharedString, _, cx| {
                        let name = name.to_string();
                        let job = job_id.clone();
                        this.characters.rename = None;
                        this.on_jobs(cx, |wb| drop(wb.rename_character_job(&job, &name)));
                        cx.notify();
                    },
                )))
                .into_any_element();
        }
        let mut drawn = ListRow::new(id(job.id.clone()))
            .selected(job.selected)
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(job.name.clone()),
                    )
                    .child(dim(match job.running {
                        Some(running) => format!("{} · {running}", job.note),
                        None => job.note.to_owned(),
                    })),
            );
        if let Some(job_id) = job.job.clone() {
            let selected = job_id.clone();
            drawn = drawn.on_click(cx.listener(move |this, _, _, cx| {
                let job = selected.clone();
                this.on_jobs(cx, |wb| wb.select_character_job(&job));
            }));
            if job.selected {
                if let Some(rename) = job.rename {
                    let (renamed, name) = (job_id.clone(), job.name.clone());
                    drawn = drawn.action(
                        Button::new(id(format!("{}-rename", job.id)), rename)
                            .compact(true)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let field = TextFieldState::new("", window, cx);
                                field.set_value(name.clone(), window, cx);
                                field.focus(window, cx);
                                this.characters.rename = Some((renamed.clone(), field));
                                cx.notify();
                            })),
                    );
                }
                if let Some(delete) = &job.delete {
                    let deleted = job_id;
                    drawn = drawn.action(
                        job_button(format!("{}-delete", job.id), delete)
                            .compact(true)
                            .variant(ButtonVariant::Danger)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let job = deleted.clone();
                                this.on_jobs(cx, |wb| drop(wb.delete_character_job(&job)));
                            })),
                    );
                }
            }
        }
        drawn.into_any_element()
    }

    fn file_tree(&self, files: &[FileRow], cx: &mut Context<Self>) -> Div {
        let mut rows = column().gap(px(1.0));
        for file in files {
            let target = file.target.clone();
            let mut line = row()
                .flex_1()
                .gap(px(6.0))
                .min_w_0()
                .pl(px(6.0 + 16.0 * f32::from(file.depth)));
            line = match file.folder {
                Some(open) => line.child(
                    div()
                        .id(id(format!("{}-arrow", file.id)))
                        .flex_none()
                        .w(px(12.0))
                        .cursor_pointer()
                        .text_color(TOKENS.text_dim)
                        .child(if open { "▾" } else { "▸" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.on_jobs(cx, Workbench::toggle_job_folder);
                        })),
                ),
                None => line.child(div().flex_none().w(px(12.0))),
            };
            line = line
                .child(
                    row()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_none()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(file.label.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(10.0))
                                .text_color(TOKENS.text_dim)
                                .child(file.key.clone()),
                        ),
                )
                .children(file.marks.iter().map(mark))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.0))
                        .text_color(badge_color(file.state))
                        .child(file.badge),
                );
            rows = rows.child(
                ListRow::new(id(file.id.clone()))
                    .selected(file.selected)
                    .child(line)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let target = target.clone();
                        this.on_jobs(cx, |wb| wb.select_job_file(target));
                    })),
            );
        }
        column()
            .flex_1()
            .min_h_0()
            .gap(px(6.0))
            .child(section("Files"))
            .child(
                ScrollArea::new("jobs-files")
                    .flex_1()
                    .min_h_0()
                    .rounded(TOKENS.radius_large)
                    .border_1()
                    .border_color(TOKENS.border)
                    .p(px(4.0))
                    .child(rows),
            )
    }

    fn pick_button(&self, key: &str, pick: &PickButton, cx: &mut Context<Self>) -> Button {
        let (want, dialog, target) = (files_want(pick.want), pick.dialog, pick.target.clone());
        Button::new(id(key.to_owned()), pick.label)
            .disabled(!pick.enabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                let target = target.clone();
                files::pick(&this.bench, want, dialog, cx, move |wb, paths| {
                    drop(wb.give_job_files(target, paths));
                });
            }))
    }

    fn preview(&mut self, view: &JobPanelView, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = column().gap(px(12.0));
        if let Some(run) = &view.preview.run {
            body = body.child(Self::run_view(run, cx));
        }
        body.child(match &view.preview.body {
            PreviewBody::Empty(text) => div().p(px(20.0)).child(dim(*text)),
            PreviewBody::Drop(drop) => self.drop_view(drop, cx),
            PreviewBody::Generate(generate) => self.generate_view(generate, window, cx),
            PreviewBody::File(file) => self.file_view(file, cx),
            PreviewBody::Layers(layers) => self.layers_view(layers, cx),
        })
    }

    fn drop_view(&self, drop: &DropView, cx: &mut Context<Self>) -> Div {
        let mut buttons = row().gap(px(8.0)).justify_center().pt(px(12.0));
        for (index, pick) in drop.choose.iter().enumerate() {
            let mut button = self.pick_button(&format!("jobs-drop-pick-{index}"), pick, cx);
            if index == 0 {
                button = button.variant(ButtonVariant::Primary);
            }
            buttons = buttons.child(button);
        }
        let target = drop.target.clone();
        column()
            .gap(px(10.0))
            .child(
                column()
                    .id("jobs-drop")
                    .items_center()
                    .gap(px(4.0))
                    .px(px(18.0))
                    .py(px(48.0))
                    .rounded(px(12.0))
                    .bg(TOKENS.well)
                    .border_1()
                    .border_dashed()
                    .border_color(TOKENS.border_strong)
                    .drag_over::<ExternalPaths>(|style, _, _, _| {
                        style.border_color(TOKENS.accent).bg(TOKENS.accent_soft)
                    })
                    .on_drop(cx.listener(move |this, dropped: &ExternalPaths, _, cx| {
                        cx.stop_propagation();
                        let (target, paths) = (target.clone(), dropped.paths().to_vec());
                        this.on_jobs(cx, |wb| std::mem::drop(wb.give_job_files(target, paths)));
                    }))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(drop.title.clone()),
                    )
                    .child(dim(drop.hint))
                    .child(buttons),
            )
            .children(
                drop.reason
                    .clone()
                    .map(|reason| note_box(TOKENS.text_dim).child(Label::new(reason))),
            )
    }

    fn unit_row(&self, unit: &UnitRow, cx: &mut Context<Self>) -> Div {
        let which = unit.unit;
        let tick = Checkbox::new(id(format!("jobs-{}-tick", unit.id)))
            .checked(unit.ticked)
            .disabled(!unit.enabled)
            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.on_jobs(cx, |wb| wb.tick_job_unit(which, on));
            }));
        let mut what = column()
            .flex_1()
            .min_w_0()
            .child(Label::new(unit.title))
            .child(dim(unit.makes));
        if let Some(locked) = &unit.locked {
            what = what.child(Label::new(locked.clone()).small(true).color(TOKENS.accent));
        }
        if let Some(why) = &unit.unavailable {
            what = what.child(Label::new(why.clone()).small(true).color(TOKENS.warn));
        }
        let service = match &unit.service {
            ServicePick::Fixed { label, .. } => dim(*label).into_any_element(),
            ServicePick::Choice {
                chosen,
                options,
                enabled,
            } => {
                let mut segmented =
                    Segmented::new(id(format!("jobs-{}-service", unit.id))).compact(true);
                for (service, label) in options {
                    segmented = segmented
                        .segment(Segment::new(service_value(*service), *label).disabled(!enabled));
                }
                segmented
                    .selected(service_value(*chosen))
                    .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                        let service = if value.as_ref() == "gemini" {
                            ImageService::Gemini
                        } else {
                            ImageService::OpenAi
                        };
                        this.on_jobs(cx, |wb| drop(wb.set_job_unit_service(which, service)));
                    }))
                    .into_any_element()
            }
        };
        row()
            .items_start()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(TOKENS.border)
            .child(div().pt(px(2.0)).child(tick))
            .child(what)
            .child(
                column()
                    .flex_none()
                    .items_end()
                    .gap(px(4.0))
                    .child(service)
                    .children(
                        unit.requests
                            .clone()
                            .map(|n| Label::new(n).small(true).color(TOKENS.text_secondary)),
                    ),
            )
    }

    fn generate_view(
        &mut self,
        generate: &GenerateView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut rows = column()
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(TOKENS.border)
            .overflow_hidden();
        for unit in &generate.rows {
            rows = rows.child(self.unit_row(unit, cx));
        }
        let mut keys = column().gap(px(8.0));
        for key in &generate.keys {
            keys = keys.children(self.key_card(key, window, cx));
        }
        let mut choose = row().gap(px(6.0));
        for (index, pick) in generate.choose.iter().enumerate() {
            choose = choose.child(
                self.pick_button(&format!("jobs-generate-pick-{index}"), pick, cx)
                    .variant(ButtonVariant::Text)
                    .compact(true),
            );
        }
        let mut actions = row()
            .gap(px(8.0))
            .justify_end()
            .child(div().flex_1().child(choose));
        if let Some(back) = generate.back {
            actions = actions.child(Button::new("jobs-back", back).on_click(
                cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::back_from_generate)),
            ));
        }
        actions = actions.child(
            job_button("jobs-generate", &generate.generate)
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.on_jobs(cx, |wb| drop(wb.generate()));
                })),
        );
        column()
            .gap(px(12.0))
            .child(
                row()
                    .justify_between()
                    .child(Label::heading(generate.title))
                    .child(
                        job_button("jobs-select-all", &generate.select_all)
                            .compact(true)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.on_jobs(cx, Workbench::tick_all_job_units);
                            })),
                    ),
            )
            .child(rows)
            .child(
                column()
                    .gap(px(2.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(TOKENS.radius_large)
                    .bg(TOKENS.accent_soft)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(generate.total.clone()),
                    )
                    .child(
                        Label::new(generate.note)
                            .small(true)
                            .color(TOKENS.text_secondary),
                    ),
            )
            .child(keys)
            .child(actions)
    }

    fn key_card(
        &mut self,
        key: &KeyCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let service = key.service;
        let state = match &key.state {
            KeyState::Unknown => return None,
            KeyState::Saved { text, remove } => row()
                .gap(px(8.0))
                .child(div().text_color(TOKENS.ok).child("✓"))
                .child(Label::new(text.clone()).color(TOKENS.text_secondary))
                .children(key.model.clone().map(dim))
                .child(
                    link(
                        id(format!("jobs-key-remove-{}", service_value(service))),
                        *remove,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.on_jobs(cx, |wb| wb.remove_job_image_key(service));
                    })),
                )
                .into_any_element(),
            KeyState::Environment { text } => row()
                .gap(px(8.0))
                .child(div().text_color(TOKENS.ok).child("✓"))
                .child(Label::new(text.clone()).color(TOKENS.text_secondary))
                .children(key.model.clone().map(dim))
                .into_any_element(),
            KeyState::Connect(connect) => {
                let slot = service_slot(service);
                let field = match &self.characters.keys[slot] {
                    Some(field) => field.clone(),
                    None => {
                        let field = TextFieldState::new(connect.placeholder, window, cx);
                        self.characters.keys[slot] = Some(field.clone());
                        field
                    }
                };
                let typed = field.clone();
                let url = connect.link.1;
                let value = service_value(service);
                card()
                    .border_color(TOKENS.accent)
                    .child(title(connect.title.clone()))
                    .children(connect.refused.clone().map(Label::error))
                    .child(Label::new(connect.text).color(TOKENS.text_secondary))
                    .child(
                        row()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().min_w_0().child(
                                    TextField::new(&field)
                                        .password(true)
                                        .compact(true)
                                        .on_commit(cx.listener(
                                            move |this, key: &SharedString, window, cx| {
                                                this.save_job_key(
                                                    service,
                                                    key.to_string(),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        )),
                                ),
                            )
                            .child(
                                Button::new(id(format!("jobs-key-save-{value}")), connect.save)
                                    .variant(ButtonVariant::Primary)
                                    .compact(true)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let key = typed.value(cx).to_string();
                                        this.save_job_key(service, key, window, cx);
                                    })),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(6.0))
                            .flex_wrap()
                            .child(
                                link(id(format!("jobs-key-link-{value}")), connect.link.0)
                                    .on_click(move |_, _, cx| cx.open_url(url)),
                            )
                            .child(dim(format!("· {}", connect.place))),
                    )
                    .into_any_element()
            }
        };
        Some(state)
    }

    /// Hands the key to the workbench and clears the field, once it is done
    /// with the event that carried the key.
    fn save_job_key(
        &mut self,
        service: ImageService,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key.trim().is_empty() {
            return;
        }
        self.on_jobs(cx, |wb| wb.save_job_image_key(service, key));
        cx.defer_in(window, move |this, window, cx| {
            if let Some(field) = &this.characters.keys[service_slot(service)] {
                field.set_value("", window, cx);
            }
        });
    }

    fn use_shown(shown: &UseShown, layers: bool, cx: &mut Context<Self>) -> Div {
        let which = shown.id;
        row()
            .gap(px(10.0))
            .child(Label::new(shown.note).small(true).color(TOKENS.accent))
            .child(
                Button::new("jobs-use-shown", shown.label)
                    .variant(ButtonVariant::Primary)
                    .compact(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if layers {
                            this.on_jobs(cx, |wb| drop(wb.use_job_layer_set(which)));
                        } else {
                            this.on_jobs(cx, |wb| {
                                let key = wb.job_panel().target().map(|t| t.key().to_owned());
                                if let Some(key) = key {
                                    drop(wb.use_job_version(&key, which));
                                }
                            });
                        }
                    })),
            )
    }

    fn file_view(&mut self, file: &FileView, cx: &mut Context<Self>) -> Div {
        let shown = match &file.content {
            Some(Content::Image(bytes)) => {
                let paper = !file.key.starts_with("layers/");
                well(self.characters.decoded(bytes), paper, PREVIEW_HEIGHT).into_any_element()
            }
            Some(Content::Text(text)) => ScrollArea::new("jobs-info")
                .h(px(PREVIEW_HEIGHT))
                .w_full()
                .rounded(TOKENS.radius_large)
                .border_1()
                .border_color(TOKENS.border)
                .bg(TOKENS.well)
                .p(px(10.0))
                .child(Label::mono(text.clone()).small(true))
                .into_any_element(),
            None => well(None, false, PREVIEW_HEIGHT)
                .flex()
                .items_center()
                .justify_center()
                .child(dim("Reading…"))
                .into_any_element(),
        };
        let mut actions = row().gap(px(8.0)).flex_wrap().child(self.pick_button(
            "jobs-replace",
            &file.replace,
            cx,
        ));
        let (key, name) = (file.save.key.clone(), file.save.file_name.clone());
        actions = actions.child(Button::new("jobs-save-copy", file.save.label).on_click(
            cx.listener(move |this, _, _, cx| {
                this.save_job_copy(key.clone(), name.clone(), cx);
            }),
        ));
        if let Some(again) = &file.generate_again {
            actions = actions.child(job_button("jobs-again", again).on_click(
                cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::generate_again)),
            ));
        }
        let mut history = column()
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(TOKENS.border)
            .overflow_hidden();
        for version in &file.history {
            let which = (!version.current).then_some(version.version);
            history = history.child(
                ListRow::new(id(format!("jobs-{}", version.id)))
                    .selected(version.shown)
                    .child(div().flex_1().min_w_0().child(version.label.clone()))
                    .children(version.mark.map(|m| dim(m).into_any_element()))
                    .children(
                        version
                            .outdated
                            .then(|| Label::new("outdated").small(true).color(TOKENS.warn)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.on_jobs(cx, |wb| wb.view_job_version(which));
                    })),
            );
        }
        column()
            .gap(px(10.0))
            .child(
                // As tall as the button it may hold, so showing an older
                // version moves nothing below.
                row()
                    .h(px(28.0))
                    .gap(px(8.0))
                    .child(title(file.title.clone()))
                    .child(dim(file.key.clone()))
                    .child(div().flex_1())
                    .children(
                        file.use_shown
                            .as_ref()
                            .map(|shown| Self::use_shown(shown, false, cx)),
                    ),
            )
            .child(shown)
            .child(dim(file.origin.clone()))
            .children(
                file.outdated
                    .clone()
                    .map(|text| note_box(TOKENS.warn).child(Label::new(text))),
            )
            .child(actions)
            .child(section(file.history_title))
            .child(history)
    }

    fn save_job_copy(&self, key: String, name: String, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_new_path(&PathBuf::from("."), Some(&name));
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(path))) => {
                    this.on_jobs(cx, |wb| drop(wb.save_job_file_copy(&key, path)));
                }
                Ok(Err(error)) => this.could_not_ask(&error, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn layers_view(&self, layers: &LayersView, cx: &mut Context<Self>) -> Div {
        let mut sets = column()
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(TOKENS.border)
            .overflow_hidden();
        for set in &layers.sets {
            let which = (!set.current).then_some(set.set);
            sets = sets.child(
                ListRow::new(id(format!("jobs-{}", set.id)))
                    .selected(set.shown)
                    .child(div().flex_1().min_w_0().child(set.label.clone()))
                    .child(dim(set.size.clone()))
                    .children(set.mark.map(|m| dim(m).into_any_element()))
                    .children(
                        set.outdated
                            .then(|| Label::new("outdated").small(true).color(TOKENS.warn)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.on_jobs(cx, |wb| wb.view_job_layer_set(which));
                    })),
            );
        }
        let mut actions = row().gap(px(8.0)).flex_wrap();
        for (index, pick) in layers.replace.iter().enumerate() {
            actions =
                actions.child(self.pick_button(&format!("jobs-layers-pick-{index}"), pick, cx));
        }
        if let Some(again) = &layers.generate_again {
            actions = actions.child(job_button("jobs-layers-again", again).on_click(
                cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::generate_again)),
            ));
        }
        column()
            .gap(px(10.0))
            .child(title(layers.summary.clone()))
            .child(dim(layers.origin.clone()))
            .children(
                layers
                    .outdated
                    .clone()
                    .map(|text| note_box(TOKENS.warn).child(Label::new(text))),
            )
            .child(actions)
            .child(
                row()
                    .h(px(28.0))
                    .justify_between()
                    .child(section(layers.sets_title))
                    .children(
                        layers
                            .use_shown
                            .as_ref()
                            .map(|shown| Self::use_shown(shown, true, cx)),
                    ),
            )
            .child(sets)
    }

    fn run_view(run: &RunView, cx: &mut Context<Self>) -> Div {
        let mut rows = column()
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(TOKENS.border)
            .overflow_hidden();
        for (index, unit) in run.rows.iter().enumerate() {
            let (sign, color) = match unit.state {
                RowState::Waiting => ("", TOKENS.border_strong),
                RowState::Running => ("…", TOKENS.accent),
                RowState::Done => ("✓", TOKENS.ok),
                RowState::Failed => ("!", TOKENS.danger),
                RowState::Stopped | RowState::Skipped => ("–", TOKENS.text_dim),
            };
            let mut what = column()
                .flex_1()
                .min_w_0()
                .child(Label::new(unit.title))
                .children(unit.detail.clone().map(dim));
            if let Some(problem) = &unit.problem {
                what = what.child(Label::error(problem.title.clone()));
                if let Some((label, url)) = problem.link {
                    what = what.child(
                        link(id(format!("jobs-problem-link-{index}")), label)
                            .on_click(move |_, _, cx| cx.open_url(url)),
                    );
                }
                what = what.child(dim(problem.said.clone()));
            }
            let mut line = row()
                .items_start()
                .gap(px(10.0))
                .px(px(10.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(TOKENS.border)
                .child(
                    div()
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
                        .child(sign),
                )
                .child(what)
                .child(
                    Label::new(unit.text.clone())
                        .small(true)
                        .color(TOKENS.text_secondary),
                );
            if unit.state == RowState::Failed {
                line = line.bg(catchlight_ui::alpha(TOKENS.danger, 0.10));
            }
            rows = rows.child(line);
        }
        let mut actions = row().gap(px(8.0)).justify_end();
        if let Some(stop) = &run.stop {
            actions = actions.child(
                job_button("jobs-stop", stop)
                    .variant(ButtonVariant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_jobs(cx, |wb| {
                            wb.stop_generating();
                        });
                    })),
            );
        }
        if let Some(hide) = run.hide {
            actions = actions.child(Button::new("jobs-hide", hide).on_click(
                cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::close_character_jobs)),
            ));
        }
        if let Some(dismiss) = run.dismiss {
            actions = actions.child(Button::new("jobs-dismiss", dismiss).on_click(
                cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::dismiss_job_run)),
            ));
        }
        card()
            .gap(px(10.0))
            .child(
                column()
                    .child(title(run.heading.clone()))
                    .child(dim(run.status.clone())),
            )
            .child(rows)
            .children(run.kept.as_ref().map(|(title, kept)| {
                note_box(TOKENS.ok).child(
                    row()
                        .flex_wrap()
                        .gap(px(4.0))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(*title))
                        .child(kept.clone()),
                )
            }))
            .child(actions)
    }

    /// A field kept for as long as the panel shows, showing `value` when
    /// the workbench's value moved away from what it holds.
    fn synced(
        field: &mut Option<TextFieldState>,
        placeholder: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TextFieldState {
        let field = field
            .get_or_insert_with(|| TextFieldState::new(placeholder.to_owned(), window, cx))
            .clone();
        if field.value(cx).as_ref() != value {
            field.set_value(value.to_owned(), window, cx);
        }
        field
    }

    fn tuning_row(
        &mut self,
        tuning: &TuningRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let at = self
            .characters
            .tuning
            .iter()
            .position(|(k, _)| *k == tuning.key);
        let field = match at {
            Some(at) => self.characters.tuning[at].1.clone(),
            None => {
                let field = TextFieldState::new(tuning.placeholder.clone(), window, cx);
                self.characters.tuning.push((tuning.key, field.clone()));
                field
            }
        };
        if field.value(cx).as_ref() != tuning.value {
            field.set_value(tuning.value.clone(), window, cx);
        }
        let key = tuning.key;
        column()
            .gap(px(4.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(TOKENS.border)
            .child(
                row()
                    .gap(px(10.0))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(row().gap(px(8.0)).child(Label::mono(tuning.key)).children(
                                tuning.changed.then(|| {
                                    Label::new("changed").small(true).color(TOKENS.accent)
                                }),
                            ))
                            .child(dim(format!(
                                "default {} · {}",
                                tuning.default, tuning.range
                            ))),
                    )
                    .child(
                        div().w(px(140.0)).flex_none().child(
                            TextField::new(&field)
                                .compact(true)
                                .invalid(tuning.invalid.clone().map(SharedString::from))
                                .on_change(cx.listener(move |this, text: &SharedString, _, cx| {
                                    let text = text.to_string();
                                    this.on_jobs(cx, |wb| wb.set_job_tuning(key, &text));
                                })),
                        ),
                    )
                    .child(
                        div()
                            .w(px(56.0))
                            .flex_none()
                            .children(tuning.reset.map(|reset| {
                                Button::new(id(format!("{}-reset", tuning.id)), reset)
                                    .compact(true)
                                    .variant(ButtonVariant::Text)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.on_jobs(cx, |wb| wb.reset_job_tuning(key));
                                    }))
                            })),
                    ),
            )
            .children(
                tuning
                    .doc
                    .map(|doc| Label::new(doc).small(true).color(TOKENS.text_secondary)),
            )
    }

    fn rig_tab(&mut self, rig: &RigTab, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = column().gap(px(14.0));
        if let Some(reason) = &rig.reason {
            body = body.child(note_box(TOKENS.text_dim).child(Label::new(reason.clone())));
        }
        let name = Self::synced(&mut self.characters.name, "", &rig.name, window, cx);
        body = body.child(
            column().gap(px(4.0)).child(section(rig.name_label)).child(
                div().w(px(360.0)).child(
                    TextField::new(&name)
                        .disabled(!rig.enabled)
                        .on_change(cx.listener(|this, text: &SharedString, _, cx| {
                            let text = text.to_string();
                            this.on_jobs(cx, |wb| wb.set_rig_name(&text));
                        }))
                        .on_commit(cx.listener(|this, text: &SharedString, _, cx| {
                            let text = text.to_string();
                            this.on_jobs(cx, |wb| {
                                wb.set_rig_name(&text);
                                drop(wb.commit_rig_name());
                            });
                        })),
                ),
            ),
        );
        let mut steps = row().flex_wrap().gap(px(8.0));
        for (index, switch) in rig.steps.iter().enumerate() {
            let step = switch.step;
            let label = match switch.note {
                Some(note) => format!("{} {note}", switch.label),
                None => switch.label.to_owned(),
            };
            steps = steps.child(
                div().w(px(260.0)).child(
                    Checkbox::new(id(format!("jobs-rig-step-{index}")))
                        .label(label)
                        .checked(switch.on)
                        .disabled(!switch.enabled)
                        .on_change(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.on_jobs(cx, |wb| wb.set_job_rig_step(step, on));
                        })),
                ),
            );
        }
        body = body.child(
            column()
                .gap(px(6.0))
                .child(section(rig.steps_title))
                .child(steps),
        );
        let tuning = &rig.tuning;
        let shown = tuning.shown;
        let mut tuning_box = column().gap(px(8.0)).child(
            row()
                .gap(px(10.0))
                .child(
                    Checkbox::new("jobs-tuning-toggle")
                        .label(tuning.label)
                        .checked(shown)
                        .disabled(!rig.enabled)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            let on = *on;
                            this.on_jobs(cx, |wb| wb.show_job_tuning(on));
                        })),
                )
                .children(tuning.changed.clone().map(dim)),
        );
        if shown {
            let filter = Self::synced(
                &mut self.characters.filter,
                tuning.filter_label,
                &tuning.filter,
                window,
                cx,
            );
            tuning_box = tuning_box.child(div().w(px(260.0)).child(
                TextField::new(&filter).compact(true).on_change(cx.listener(
                    |this, text: &SharedString, _, cx| {
                        let text = text.to_string();
                        this.on_jobs(cx, |wb| wb.set_job_tuning_filter(&text));
                    },
                )),
            ));
            let mut rows = column();
            for row_view in &tuning.rows {
                rows = rows.child(self.tuning_row(row_view, window, cx));
            }
            tuning_box = tuning_box.child(rows);
        }
        body = body.child(tuning_box);
        body.children(
            rig.error
                .clone()
                .map(|e| note_box(TOKENS.danger).child(Label::error(e))),
        )
        .child(
            row()
                .gap(px(10.0))
                .justify_end()
                .children(rig.status.map(dim))
                .child(
                    job_button("jobs-create", &rig.create)
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_jobs(cx, |wb| drop(wb.create_character()));
                        })),
                ),
        )
    }

    /// The chip in the top bar for a hidden run.
    pub(crate) fn job_chip(chip: &JobChip, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("job-chip")
            .flex_none()
            .px(px(10.0))
            .py(px(3.0))
            .rounded_full()
            .cursor_pointer()
            .text_size(TOKENS.font_size_small)
            .bg(if chip.failed {
                catchlight_ui::alpha(TOKENS.danger, 0.16)
            } else {
                TOKENS.accent_soft
            })
            .text_color(if chip.failed {
                TOKENS.danger
            } else {
                TOKENS.accent
            })
            .child(chip.text.clone())
            .on_click(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, Workbench::open_character_jobs);
            }))
            .into_any_element()
    }
}

const fn tab_value(tab: PanelTab) -> &'static str {
    match tab {
        PanelTab::Preview => "preview",
        PanelTab::Rig => "rig",
    }
}
