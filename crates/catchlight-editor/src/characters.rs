//! The character jobs panel: a large dialog over the window while the
//! workbench holds it open, drawn as elements of the [`Shell`] from the
//! workbench's [`JobPanelView`], and the chip that stands for a hidden run.
//! Every word, rule and enabled state is the workbench's; this file only
//! lays them out and hands gestures back.

use std::path::PathBuf;

use catchlight_editor_protocol::ImageService;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::character_job::{
    Button as JobButton, CharacterJobId, ConfirmView, Content, DropView, FileMark, FileRow,
    FileState, FileView, Footer, FooterAction, GenerateView, JobCard, JobChip, JobPanelView,
    JobStep, KeyCard, KeyState, LayersView, MarkKind, PastJobsView, PickButton, Picture,
    PreviewBody, PromptEditor, RigView, RowState, RunView, ServicePick, StepView, TuningRow,
    UnitRow, UnreadableCard, UseShown, Want as Pick,
};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, App, Context, Div, ElementId, ExternalPaths, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Rgba, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px, rgb,
};
use catchlight_ui::{
    Button, ButtonVariant, Checkbox, Disclosure, EmptyState, Icon, IconButton, Image, ImageData,
    Label, ListRow, Modal, ScrollArea, Segment, Segmented, Step, Steps, TOKENS, TextArea,
    TextAreaState, TextField, TextFieldState, column, row,
};

use crate::files::{self, Want};
use crate::panels::official::id;
use crate::shell::Shell;

/// The most picture bytes kept on the GPU between frames: what shows, and
/// what showed a moment ago.
const KEPT_BYTES: usize = 96 << 20;

/// The dialog's size, less a margin in a smaller window.
const WIDTH: f32 = 1120.0;
const HEIGHT: f32 = 800.0;
const LEFT: f32 = 300.0;
/// The side column beside a held file's picture.
const SIDE: f32 = 260.0;
/// The rig step's content is no wider than this, centred.
const RIG_WIDTH: f32 = 780.0;
/// Below this window width the title bar's "Browse past jobs" is an icon.
const NARROW: f32 = 1300.0;
/// A past job's picture.
const CARD_PICTURE: f32 = 96.0;
/// The past jobs' dialog, less a margin in a smaller window.
const PAST_WIDTH: f32 = 760.0;
const PAST_HEIGHT: f32 = 620.0;

/// What the panel keeps between frames: the fields being typed in and the
/// pictures made ready for drawing.
#[derive(Default)]
pub struct Characters {
    /// Each service's key as typed; cleared once saved, never read back.
    keys: [Option<TextFieldState>; 2],
    name: Option<TextFieldState>,
    filter: Option<TextFieldState>,
    /// The job being renamed in the list, and its field.
    rename: Option<(CharacterJobId, TextFieldState)>,
    tuning: Vec<(&'static str, TextFieldState)>,
    /// The open prompt's area, by its unit row's id.
    prompt: Option<(String, TextAreaState)>,
    /// By the workbench's picture id, oldest first.
    /// With each picture's size in bytes.
    pictures: Vec<(String, ImageData, usize)>,
}

impl std::fmt::Debug for Characters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Characters")
            .field("pictures", &self.pictures.len())
            .finish_non_exhaustive()
    }
}

impl Characters {
    /// The workbench decoded and sized the picture on a job; this only
    /// hands its pixels to the GPU, once per picture.
    fn image(&mut self, picture: &Picture, cx: &mut App) -> Option<ImageData> {
        if let Some(at) = self
            .pictures
            .iter()
            .position(|(id, _, _)| *id == picture.id)
        {
            let held = self.pictures.remove(at);
            let data = held.1.clone();
            self.pictures.push(held);
            return Some(data);
        }
        let data = ImageData::from_rgba(picture.width, picture.height, picture.rgba.to_vec())?;
        let mut kept: usize = self.pictures.iter().map(|(_, _, bytes)| bytes).sum();
        while kept + picture.rgba.len() > KEPT_BYTES && !self.pictures.is_empty() {
            let (_, old, bytes) = self.pictures.remove(0);
            kept -= bytes;
            old.release(cx);
        }
        self.pictures
            .push((picture.id.clone(), data.clone(), picture.rgba.len()));
        Some(data)
    }

    fn release(&mut self, cx: &mut App) {
        for (_, data, _) in self.pictures.drain(..) {
            data.release(cx);
        }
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

/// One line that ends in an ellipsis rather than wrapping.
fn line(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}

/// A view's own title, as a file's name or a run's heading.
fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TOKENS.text)
        .child(text.into())
}

/// A section's heading, the same everywhere in the panel.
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

/// A bordered box whose content scrolls inside its rounded corners.
fn framed(scroll: ScrollArea) -> Div {
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .rounded(TOKENS.radius_large)
        .border_1()
        .border_color(TOKENS.border)
        .overflow_hidden()
        .child(scroll)
}

/// A well a picture is fitted in: white paper for a drawing or a picture,
/// a mid grey for a layer, on which both light and dark art show.
fn well(paper: bool) -> Div {
    div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .rounded(TOKENS.radius_large)
        .border_1()
        .border_color(TOKENS.border_strong)
        .bg(if paper {
            catchlight_ui::gpui::white()
        } else {
            rgb(0x0080_8488).into()
        })
        .overflow_hidden()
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

const fn badge_color(state: FileState) -> Rgba {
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

const fn step_value(step: JobStep) -> &'static str {
    match step {
        JobStep::Assets => "assets",
        JobStep::Rig => "rig",
    }
}

fn steps(steps: &[StepView]) -> Steps {
    let mut drawn = Steps::new("jobs-steps");
    for step in steps {
        let mut one = Step::new(step_value(step.step), step.number, step.label)
            .current(step.current)
            .done(step.done)
            .disabled(!step.enabled);
        if let Some(reason) = &step.reason {
            one = one.tooltip(reason.clone());
        }
        drawn = drawn.step(one);
    }
    drawn
}

impl Shell {
    fn on_jobs<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.act(cx, action)
    }

    /// Frees the panels' pictures once neither of their dialogs shows.
    pub(crate) fn release_job_pictures(&mut self, cx: &mut App) {
        self.characters.release(cx);
        self.characters.rename = None;
    }

    /// The panel and its confirmation over the window, while it is open.
    pub(crate) fn characters_panel(
        &mut self,
        view: Option<&JobPanelView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(view) = view else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        if let Some(text) = view.no_store {
            notes.push(note_box(TOKENS.warn).child(Label::new(text)));
        }
        if let Some(error) = &view.error {
            notes.push(note_box(TOKENS.danger).child(Label::error(error.clone())));
        }
        let narrow = window.viewport_size().width < px(NARROW);
        let mut modal = Modal::new("jobs", view.title)
            .size(px(WIDTH), px(HEIGHT))
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, Workbench::close_character_jobs);
            }))
            // Every drop anywhere in the window goes to the panel while it
            // shows, never to the model it covers.
            .on_external_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                let paths = dropped.paths().to_vec();
                this.on_jobs(cx, |wb| wb.drop_on_job_panel(paths));
            }));
        if let Some(subtitle) = &view.subtitle {
            modal = modal.subtitle(format!("· {subtitle}"));
        }
        if !view.steps.is_empty() {
            modal = modal.header_center(steps(&view.steps).on_select(cx.listener(
                |this, value: &SharedString, _, cx| {
                    let step = if value.as_ref() == "rig" {
                        JobStep::Rig
                    } else {
                        JobStep::Assets
                    };
                    this.on_jobs(cx, |wb| drop(wb.go_to_job_step(step)));
                },
            )));
        }
        {
            let browse = &view.browse;
            let open = cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, Workbench::browse_past_jobs);
            });
            modal = if narrow {
                modal.header_action(
                    IconButton::new("jobs-browse", Icon::History, browse.label).on_click(open),
                )
            } else {
                modal.header_action(
                    job_button("jobs-browse", browse)
                        .compact(true)
                        .variant(ButtonVariant::Text)
                        .on_click(open),
                )
            };
        }
        if view.step == JobStep::Rig {
            modal = modal.child(
                div().flex().flex_col().flex_1().min_h_0().child(
                    ScrollArea::new("jobs-rig").flex_1().min_h_0().child(
                        div().flex().justify_center().pb(px(4.0)).child(
                            column()
                                .w_full()
                                .max_w(px(RIG_WIDTH))
                                .gap(px(12.0))
                                .children(notes)
                                .child(self.rig_step(&view.rig, window, cx)),
                        ),
                    ),
                ),
            );
        } else {
            let left = column()
                .w(px(LEFT))
                .flex_none()
                .min_h_0()
                .child(self.file_tree(view.files_title, &view.files, cx));
            let right = column()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .gap(px(10.0))
                .children(notes)
                .child(self.preview(view, window, cx).flex_1().min_h_0());
            modal = modal.child(
                row()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap(px(20.0))
                    .child(left)
                    .child(right),
            );
        }
        for part in self.footer(&view.footer, cx) {
            modal = modal.footer(part);
        }
        let mut shown = vec![modal.into_any_element()];
        if let Some(confirm) = &view.confirm {
            shown.push(Self::confirm(confirm, cx).into_any_element());
        }
        shown
    }

    /// `content` in a scrolling area that fills what is left of the step.
    fn scrolled(key: &'static str, content: impl IntoElement) -> Div {
        div().flex().flex_col().min_h_0().child(
            ScrollArea::new(key)
                .flex_1()
                .min_h_0()
                .child(column().gap(px(12.0)).pb(px(4.0)).child(content)),
        )
    }

    /// The pinned row: the status on the left, closing and the step's
    /// buttons on the right.
    fn footer(&self, footer: &Footer, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let status = footer.status.clone().map(|status| {
            let label = if footer.failed {
                Label::error(status)
            } else {
                Label::new(status).color(TOKENS.text_secondary)
            };
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label)
        });
        let mut parts = vec![
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .children(status)
                .into_any_element(),
        ];
        if let Some(close) = footer.close {
            parts.push(
                Button::new("jobs-close", close)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_jobs(cx, Workbench::close_character_jobs);
                    }))
                    .into_any_element(),
            );
        }
        for drawn in &footer.buttons {
            let action = drawn.action;
            let variant = match action {
                FooterAction::Stop => ButtonVariant::Danger,
                _ if drawn.primary => ButtonVariant::Primary,
                _ => ButtonVariant::Default,
            };
            let key = format!("jobs-footer-{action:?}").to_lowercase();
            parts.push(
                job_button(key, &drawn.button)
                    .variant(variant)
                    .on_click(cx.listener(move |this, _, _, cx| match action {
                        FooterAction::Generate => this.on_jobs(cx, |wb| drop(wb.generate())),
                        FooterAction::Stop => this.on_jobs(cx, |wb| {
                            wb.stop_generating();
                        }),
                        FooterAction::Next => this.on_jobs(cx, |wb| drop(wb.next_job_step())),
                        FooterAction::Back => this.on_jobs(cx, Workbench::back_job_step),
                        FooterAction::Create => this.on_jobs(cx, |wb| drop(wb.create_character())),
                    }))
                    .into_any_element(),
            );
        }
        parts
    }

    fn confirm(confirm: &ConfirmView, cx: &mut Context<Self>) -> Modal {
        Modal::new("jobs-confirm", confirm.title.clone())
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, Workbench::cancel_character_job_delete);
            }))
            .on_external_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                let paths = dropped.paths().to_vec();
                this.on_jobs(cx, |wb| wb.drop_on_job_panel(paths));
            }))
            .child(
                column()
                    .gap(px(8.0))
                    .child(Label::new(confirm.text))
                    .children(confirm.warning.map(Label::warning)),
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

    /// The past jobs' own dialog and its confirmation, while it is open.
    pub(crate) fn past_jobs_dialog(
        &mut self,
        past: Option<&PastJobsView>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(past) = past else {
            self.characters.rename = None;
            return Vec::new();
        };
        let mut body = column().flex_1().min_h_0().gap(px(10.0));
        if let Some(text) = past.no_store {
            body = body.child(note_box(TOKENS.warn).child(Label::new(text)));
        }
        if let Some(error) = &past.error {
            body = body.child(note_box(TOKENS.danger).child(Label::error(error.clone())));
        }
        if let Some(empty) = &past.empty {
            body = body.child(
                column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(EmptyState::new(Icon::Face, empty.title).body(empty.text)),
            );
        } else {
            let mut list = column().gap(px(10.0)).pb(px(4.0));
            for card in &past.cards {
                list = list.child(self.job_card(card, cx));
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(ScrollArea::new("jobs-past").flex_1().min_h_0().child(list)),
            );
        }
        let status = past.busy.map(|busy| {
            div()
                .flex_1()
                .min_w_0()
                .child(Label::new(busy).color(TOKENS.text_secondary))
        });
        let modal = Modal::new("jobs-past", past.title)
            .size(px(PAST_WIDTH), px(PAST_HEIGHT))
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, Workbench::close_past_jobs);
            }))
            .on_external_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                let paths = dropped.paths().to_vec();
                this.on_jobs(cx, |wb| wb.drop_on_job_panel(paths));
            }))
            .child(body)
            .footer(status.unwrap_or_else(|| div().flex_1()))
            .footer(
                Button::new("jobs-past-close", past.close).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.on_jobs(cx, Workbench::close_past_jobs);
                    },
                )),
            )
            .footer({
                let dialog = past.import_dialog;
                job_button("jobs-past-import", &past.import).on_click(cx.listener(
                    move |this, _, _, cx| {
                        files::pick(&this.bench, Want::File, dialog, cx, |wb, paths| {
                            if let [path] = paths.as_slice() {
                                drop(wb.import_character_job(path.clone()));
                            }
                        });
                    },
                ))
            })
            .footer(
                job_button("jobs-past-new", &past.new)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_jobs(cx, Workbench::new_character_from_past);
                    })),
            );
        let mut shown = vec![modal.into_any_element()];
        if let Some(confirm) = &past.confirm {
            shown.push(Self::confirm(confirm, cx).into_any_element());
        }
        shown
    }

    /// Why a job cannot be read, in full, on its expanded card.
    fn unreadable_details(unreadable: &UnreadableCard) -> Div {
        column()
            .gap(px(4.0))
            .pt(px(4.0))
            .child(dim(unreadable.folder.clone()))
            .child(
                Label::mono(unreadable.detail.clone())
                    .small(true)
                    .color(TOKENS.text_dim),
            )
            .child(
                Label::new(unreadable.note)
                    .small(true)
                    .color(TOKENS.text_secondary),
            )
    }

    fn job_card(&mut self, card: &JobCard, cx: &mut Context<Self>) -> AnyElement {
        let renaming = match &self.characters.rename {
            Some((held, field)) if *held == card.job => Some(field.clone()),
            _ => None,
        };
        let picture = self.thumbnail(card.thumbnail.as_ref(), CARD_PICTURE, cx);
        let name: AnyElement = if let Some(field) = renaming {
            let job = card.job.clone();
            TextField::new(&field)
                .compact(true)
                .on_commit(cx.listener(move |this, name: &SharedString, _, cx| {
                    let name = name.to_string();
                    let job = job.clone();
                    this.characters.rename = None;
                    this.on_jobs(cx, |wb| drop(wb.rename_character_job(&job, &name)));
                    cx.notify();
                }))
                .on_escape({
                    let shell = cx.entity().downgrade();
                    move |_, cx| {
                        shell
                            .update(cx, |this, cx| {
                                this.characters.rename = None;
                                cx.notify();
                            })
                            .ok();
                    }
                })
                .into_any_element()
        } else {
            line(card.name.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .into_any_element()
        };
        let mut text = column()
            .flex_1()
            .min_w_0()
            .gap(px(4.0))
            .child(name)
            .child(
                div()
                    .text_size(TOKENS.font_size_small)
                    .text_color(if card.running.is_some() {
                        TOKENS.accent
                    } else {
                        TOKENS.text_dim
                    })
                    .child(card.detail.clone()),
            )
            .children(card.layers.clone().map(|layers| {
                div()
                    .text_size(TOKENS.font_size_small)
                    .text_color(TOKENS.text_dim)
                    .child(layers)
            }))
            .children(card.open_mark.map(|mark| {
                div().flex().child(
                    div()
                        .px(px(6.0))
                        .rounded(px(3.0))
                        .text_size(px(10.0))
                        .text_color(TOKENS.accent)
                        .bg(TOKENS.accent_soft)
                        .child(mark),
                )
            }));
        if let Some(unreadable) = &card.unreadable {
            if unreadable.expanded {
                text = text.child(Self::unreadable_details(unreadable));
            }
            let job = card.job.clone();
            text = text.child(
                link(id(format!("{}-details", card.id)), unreadable.toggle).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let job = job.clone();
                        this.on_jobs(cx, |wb| wb.toggle_past_job_details(&job));
                    },
                )),
            );
        }
        let mut actions = column().flex_none().gap(px(4.0));
        if let Some(rename) = card.rename {
            let (renamed, name) = (card.job.clone(), card.name.clone());
            actions = actions.child(
                IconButton::new(id(format!("{}-rename", card.id)), Icon::Pen, rename)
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
        if let Some(export) = &card.export {
            let (job, name) = (card.job.clone(), export.file_name.clone());
            actions = actions.child(
                IconButton::new(
                    id(format!("{}-export", card.id)),
                    Icon::Download,
                    export.label,
                )
                .compact(true)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.export_job(job.clone(), &name, cx);
                })),
            );
        }
        let deleted = card.job.clone();
        let label = card
            .delete
            .reason
            .clone()
            .unwrap_or_else(|| card.delete.label.to_owned());
        actions = actions.child(
            IconButton::new(id(format!("{}-delete", card.id)), Icon::Trash, label)
                .compact(true)
                .disabled(!card.delete.enabled)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let job = deleted.clone();
                    this.on_jobs(cx, |wb| drop(wb.delete_character_job(&job)));
                })),
        );
        let opened = card.job.clone();
        let readable = card.unreadable.is_none();
        let main = div()
            .id(id(format!("{}-open", card.id)))
            .flex()
            .flex_1()
            .min_w_0()
            .items_start()
            .gap(px(12.0))
            .when(card.dim, |main| main.opacity(0.6))
            .when(readable, |main| {
                main.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let job = opened.clone();
                        this.on_jobs(cx, |wb| wb.open_past_job(&job));
                    }))
            })
            .child(picture)
            .child(text);
        div()
            .id(id(card.id.clone()))
            .flex()
            .items_start()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(if card.open {
                TOKENS.accent
            } else {
                TOKENS.border
            })
            .bg(TOKENS.bg)
            .child(main)
            .child(actions)
            .into_any_element()
    }

    /// A small framed picture, or a neutral glyph without one.
    fn thumbnail(&mut self, picture: Option<&Picture>, side: f32, cx: &mut App) -> Div {
        let data = picture.and_then(|picture| self.characters.image(picture, cx));
        div()
            .relative()
            .flex_none()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .rounded(TOKENS.radius)
            .bg(TOKENS.well)
            .border_1()
            .border_color(TOKENS.border)
            .overflow_hidden()
            .child(match data {
                Some(data) => Image::new(&data).into_any_element(),
                None => Icon::Face
                    .sized(px(side * 0.45))
                    .text_color(TOKENS.text_dim)
                    .into_any_element(),
            })
    }

    fn file_tree(&self, heading: &'static str, files: &[FileRow], cx: &mut Context<Self>) -> Div {
        let mut rows = column().gap(px(1.0)).p(px(4.0));
        for file in files {
            let target = file.target.clone();
            let indent = 4.0 + 16.0 * f32::from(file.depth);
            let arrow = match file.folder {
                Some(open) => {
                    let chevron = Icon::Chevron.sized(px(11.0)).text_color(TOKENS.text_dim);
                    let chevron = if open {
                        chevron.with_transformation(catchlight_ui::gpui::Transformation::rotate(
                            catchlight_ui::gpui::radians(std::f32::consts::FRAC_PI_2),
                        ))
                    } else {
                        chevron
                    };
                    div()
                        .id(id(format!("{}-arrow", file.id)))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(14.0))
                        .cursor_pointer()
                        .child(chevron)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.on_jobs(cx, Workbench::toggle_job_folder);
                        }))
                        .into_any_element()
                }
                None => div().flex_none().w(px(14.0)).into_any_element(),
            };
            let content = row()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .pl(px(indent))
                .child(arrow)
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .child(file.label.clone()),
                )
                .children(file.key.clone().map(|key| {
                    line(key)
                        .flex_1()
                        .text_size(px(10.0))
                        .text_color(TOKENS.text_dim)
                }))
                .when(file.key.is_none(), |row| row.child(div().flex_1()))
                .children(file.marks.iter().map(mark))
                .children(file.badge.map(|badge| {
                    div()
                        .flex_none()
                        .text_size(px(10.0))
                        .text_color(badge_color(file.state))
                        .child(badge)
                }));
            rows = rows.child(
                ListRow::new(id(file.id.clone()))
                    .selected(file.selected)
                    .child(content)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let target = target.clone();
                        this.on_jobs(cx, |wb| wb.select_job_file(target));
                    })),
            );
        }
        column()
            .flex_1()
            .min_h_0()
            .gap(px(8.0))
            .child(row().h(px(24.0)).child(section(heading)))
            .child(
                framed(
                    ScrollArea::new("jobs-files")
                        .stable_gutter(true)
                        .flex_1()
                        .min_h_0()
                        .child(rows),
                )
                .flex_1(),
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

    /// A picker as a link inside a sentence.
    fn pick_link(key: &str, pick: &PickButton, cx: &mut Context<Self>) -> AnyElement {
        let (want, dialog, target) = (files_want(pick.want), pick.dialog, pick.target.clone());
        if !pick.enabled {
            return dim(pick.label).into_any_element();
        }
        link(id(key.to_owned()), pick.label)
            .on_click(cx.listener(move |this, _, _, cx| {
                let target = target.clone();
                files::pick(&this.bench, want, dialog, cx, move |wb, paths| {
                    drop(wb.give_job_files(target, paths));
                });
            }))
            .into_any_element()
    }

    fn preview(&mut self, view: &JobPanelView, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let run = view.assets.run.as_ref().map(|run| Self::run_view(run, cx));
        // A held file or set fills the tab: its picture as large as it goes.
        match &view.assets.body {
            PreviewBody::File(file) => {
                return column()
                    .gap(px(12.0))
                    .children(run)
                    .child(self.file_view(file, cx).flex_1().min_h_0());
            }
            PreviewBody::Layers(layers) => {
                return column()
                    .gap(px(12.0))
                    .children(run)
                    .child(self.layers_view(layers, cx).flex_1().min_h_0());
            }
            _ => {}
        }
        let body = match &view.assets.body {
            PreviewBody::Empty(text) => div().p(px(20.0)).child(dim(*text)),
            PreviewBody::Unreadable(unreadable) => note_box(TOKENS.warn)
                .gap(px(6.0))
                .child(title(unreadable.title))
                .child(Label::new(unreadable.reason.clone()))
                .child(dim(unreadable.folder.clone()))
                .child(
                    Label::mono(unreadable.detail.clone())
                        .small(true)
                        .color(TOKENS.text_dim),
                )
                .child(
                    Label::new(unreadable.note)
                        .small(true)
                        .color(TOKENS.text_secondary),
                )
                .child({
                    let job = unreadable.job.clone();
                    row().pt(px(4.0)).child(
                        job_button("jobs-unreadable-delete", &unreadable.delete)
                            .variant(ButtonVariant::Danger)
                            .compact(true)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let job = job.clone();
                                this.on_jobs(cx, |wb| drop(wb.delete_character_job(&job)));
                            })),
                    )
                }),
            PreviewBody::Drop(drop) => self.drop_view(drop, cx),
            PreviewBody::Generate(generate) => self.generate_view(generate, window, cx),
            PreviewBody::Layers(_) | PreviewBody::File(_) => div(),
        };
        Self::scrolled(
            "jobs-preview",
            column().gap(px(12.0)).children(run).child(body),
        )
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
        column()
            .gap(px(10.0))
            .child(
                column()
                    .id("jobs-drop")
                    .items_center()
                    .gap(px(4.0))
                    .px(px(18.0))
                    .py(px(56.0))
                    .rounded(px(12.0))
                    .bg(TOKENS.well)
                    .border_1()
                    .border_dashed()
                    .border_color(TOKENS.border_strong)
                    .drag_over::<ExternalPaths>(|style, _, _, _| {
                        style.border_color(TOKENS.accent).bg(TOKENS.accent_soft)
                    })
                    .child(Icon::Upload.sized(px(22.0)).text_color(TOKENS.text_dim))
                    .child(
                        div()
                            .pt(px(6.0))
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

    fn unit_row(&mut self, unit: &UnitRow, window: &mut Window, cx: &mut Context<Self>) -> Div {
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
            .gap(px(1.0))
            .child(Label::new(unit.title))
            .child(dim(unit.makes));
        if let Some(locked) = &unit.locked {
            what = what.child(Label::new(locked.clone()).small(true).color(TOKENS.accent));
        }
        if let Some(kept) = &unit.kept {
            what = what.child(Label::new(kept.clone()).small(true).color(TOKENS.warn));
        }
        if let Some(checking) = unit.checking {
            what = what.child(dim(checking));
        } else if let Some(why) = &unit.unavailable {
            what = what.child(Label::new(why.clone()).small(true).color(TOKENS.warn));
        }
        let prompt = &unit.prompt;
        let mut toggle = Button::new(id(format!("jobs-{}-prompt", unit.id)), prompt.label)
            .compact(true)
            .variant(ButtonVariant::Text)
            .disabled(!prompt.enabled && prompt.editor.is_none())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.on_jobs(cx, |wb| drop(wb.toggle_job_prompt(which)));
            }));
        if let Some(reason) = &prompt.reason {
            toggle = toggle.tooltip(reason.clone());
        }
        what = what.child(div().pt(px(2.0)).child(toggle));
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
        let line = row()
            .items_start()
            .gap(px(10.0))
            .child(div().pt(px(2.0)).child(tick))
            .child(what)
            .child(
                column()
                    .flex_none()
                    .items_end()
                    .gap(px(4.0))
                    .child(service)
                    .children(unit.requests.clone().map(dim)),
            );
        let editor = prompt
            .editor
            .as_ref()
            .map(|editor| self.prompt_editor(&unit.id, editor, window, cx));
        if prompt.editor.is_none()
            && self
                .characters
                .prompt
                .as_ref()
                .is_some_and(|(at, _)| *at == unit.id)
        {
            self.characters.prompt = None;
        }
        column()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(TOKENS.border)
            .child(line)
            .children(editor)
    }

    /// The open prompt below its unit's row, with Save and Reset to default.
    fn prompt_editor(
        &mut self,
        unit: &str,
        editor: &PromptEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let area = match &self.characters.prompt {
            Some((at, area)) if at == unit => area.clone(),
            _ => {
                let area = TextAreaState::new("", window, cx);
                area.set_value(editor.text.clone(), window, cx);
                self.characters.prompt = Some((unit.to_owned(), area.clone()));
                area
            }
        };
        let save = job_button(format!("jobs-{unit}-prompt-save"), &editor.save)
            .compact(true)
            .variant(ButtonVariant::Primary)
            .on_click(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, |wb| drop(wb.save_job_prompt()));
            }));
        let reset = job_button(format!("jobs-{unit}-prompt-reset"), &editor.reset)
            .compact(true)
            .on_click(cx.listener(|this, _, _, cx| {
                this.on_jobs(cx, |wb| drop(wb.reset_job_prompt()));
            }));
        column()
            .gap(px(6.0))
            .pl(px(26.0))
            .child(TextArea::new(&area).rows(4, 14).on_change(cx.listener(
                |this, text: &SharedString, _, cx| {
                    let text = text.to_string();
                    this.on_jobs(cx, |wb| wb.set_job_prompt(&text));
                },
            )))
            .child(row().gap(px(6.0)).justify_end().child(reset).child(save))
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
            rows = rows.child(self.unit_row(unit, window, cx));
        }
        let mut keys = column().gap(px(8.0));
        for key in &generate.keys {
            keys = keys.children(self.key_card(key, window, cx));
        }
        // A quiet sentence: "Already have layers? Choose a PSD… or a folder…".
        let mut other = row()
            .gap(px(5.0))
            .items_center()
            .px(px(2.0))
            .child(dim(generate.already));
        for (index, pick) in generate.choose.iter().enumerate() {
            other = other.child(Self::pick_link(
                &format!("jobs-generate-pick-{index}"),
                pick,
                cx,
            ));
        }
        other = other.child(div().flex_1());
        if let Some(back) = generate.back {
            other = other.child(Button::new("jobs-back", back).compact(true).on_click(
                cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::back_from_generate)),
            ));
        }
        column()
            .gap(px(10.0))
            .child(
                row()
                    .h(px(24.0))
                    .justify_between()
                    .child(section(generate.title))
                    .child(
                        job_button("jobs-select-all", &generate.select_all)
                            .compact(true)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.on_jobs(cx, Workbench::tick_all_job_units);
                            })),
                    ),
            )
            .child(rows)
            .child(other)
            .child(dim(generate.note))
            .child(keys)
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
                .child(Icon::Check.sized(px(12.0)).text_color(TOKENS.ok))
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
                .child(Icon::Check.sized(px(12.0)).text_color(TOKENS.ok))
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
                    .gap(px(8.0))
                    .border_color(TOKENS.accent)
                    .child(
                        row()
                            .gap(px(8.0))
                            .child(Icon::Key.sized(px(14.0)).text_color(TOKENS.accent))
                            .child(title(connect.title.clone())),
                    )
                    .children(connect.refused.clone().map(Label::error))
                    .child(Label::new(connect.text).color(TOKENS.text_secondary))
                    .child(
                        row()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().min_w_0().child(
                                    TextField::new(&field)
                                        .on_escape(|_, _| {})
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
                                    .compact(true)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let key = typed.value(cx).to_string();
                                        this.save_job_key(service, key, window, cx);
                                    })),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(10.0))
                            .flex_wrap()
                            .child(
                                link(id(format!("jobs-key-link-{value}")), connect.link.0)
                                    .on_click(move |_, _, cx| cx.open_url(url)),
                            )
                            .child(dim(connect.place)),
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
        column()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(TOKENS.radius_large)
            .bg(TOKENS.accent_soft)
            .child(Label::new(shown.note).small(true))
            .child(
                Button::new("jobs-use-shown", shown.label)
                    .variant(ButtonVariant::Primary)
                    .compact(true)
                    .full_width(true)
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

    /// A held file: its picture filling the height on the left; what it is,
    /// where it came from, what can be done with it and its versions in a
    /// column beside it.
    fn file_view(&mut self, file: &FileView, cx: &mut Context<Self>) -> Div {
        let shown = match &file.content {
            Some(Content::Image { picture, .. }) => {
                let data = self.characters.image(picture, cx);
                well(file.paper)
                    .size_full()
                    .children(data.map(|data| Image::new(&data)))
                    .into_any_element()
            }
            Some(Content::Text(text)) => framed(
                ScrollArea::new("jobs-info")
                    .flex_1()
                    .min_h_0()
                    .p(px(12.0))
                    .child(Label::mono(text.clone()).small(true)),
            )
            .size_full()
            .bg(TOKENS.well)
            .into_any_element(),
            Some(Content::Unreadable) | None => well(file.paper)
                .size_full()
                .children(file.placeholder.map(dim))
                .into_any_element(),
        };
        let mut actions = column().gap(px(6.0)).child(
            self.pick_button("jobs-replace", &file.replace, cx)
                .full_width(true),
        );
        let (key, name) = (file.save.key.clone(), file.save.file_name.clone());
        actions = actions.child(
            Button::new("jobs-save-copy", file.save.label)
                .full_width(true)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.save_job_copy(key.clone(), name.clone(), cx);
                })),
        );
        if let Some(again) = &file.generate_again {
            actions = actions.child(job_button("jobs-again", again).full_width(true).on_click(
                cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::generate_again)),
            ));
        }
        let mut history = column().gap(px(1.0)).p(px(4.0));
        for version in &file.history {
            let which = (!version.current).then_some(version.version);
            let thumbnail = self.thumbnail(version.thumbnail.as_ref(), 32.0, cx);
            history = history.child(
                ListRow::new(id(format!("jobs-{}", version.id)))
                    .selected(version.shown)
                    .child(thumbnail)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .py(px(3.0))
                            .child(line(version.label.clone()).text_size(TOKENS.font_size_small))
                            .child(
                                row()
                                    .gap(px(6.0))
                                    .child(dim(version.when.clone()))
                                    .children(version.mark.map(dim))
                                    .children(version.outdated.map(|text| {
                                        Label::new(text).small(true).color(TOKENS.warn)
                                    })),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.on_jobs(cx, |wb| wb.view_job_version(which));
                    })),
            );
        }
        let side = column()
            .w(px(SIDE))
            .flex_none()
            .min_h_0()
            .gap(px(12.0))
            .child(
                column()
                    .gap(px(2.0))
                    .child(title(file.title.clone()))
                    .child(dim(file.key.clone())),
            )
            .child(
                Label::new(file.origin.clone())
                    .small(true)
                    .color(TOKENS.text_secondary),
            )
            .children(
                file.use_shown
                    .as_ref()
                    .map(|shown| Self::use_shown(shown, false, cx)),
            )
            .children(
                file.outdated
                    .clone()
                    .map(|text| note_box(TOKENS.warn).child(Label::new(text).small(true))),
            )
            .child(actions)
            .child(
                column()
                    .flex_1()
                    .min_h_0()
                    .gap(px(8.0))
                    .child(section(file.history_title))
                    .child(
                        framed(ScrollArea::new("jobs-versions").child(history)).flex_shrink(1.0),
                    ),
            );
        row()
            .items_stretch()
            .gap(px(16.0))
            .child(div().flex_1().min_w_0().h_full().child(shown))
            .child(side)
    }

    fn export_job(&self, job: CharacterJobId, name: &str, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_new_path(&PathBuf::from("."), Some(name));
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(path))) => {
                    this.on_jobs(cx, |wb| drop(wb.export_character_job(&job, path)));
                }
                Ok(Err(error)) => this.could_not_ask(&error, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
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

    /// The layers folder: the shown set put together on the left; what it
    /// is, what can be done with it and every set in a column beside it.
    fn layers_view(&mut self, layers: &LayersView, cx: &mut Context<Self>) -> Div {
        let mut sets = column().gap(px(1.0)).p(px(4.0));
        for set in &layers.sets {
            let which = (!set.current).then_some(set.set);
            let thumbnail = self.thumbnail(set.thumbnail.as_ref(), 32.0, cx);
            sets = sets.child(
                ListRow::new(id(format!("jobs-{}", set.id)))
                    .selected(set.shown)
                    .child(thumbnail)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .py(px(3.0))
                            .child(line(set.label.clone()).text_size(TOKENS.font_size_small))
                            .child(
                                row()
                                    .gap(px(6.0))
                                    .child(dim(set.when.clone()))
                                    .child(dim(set.size.clone()))
                                    .children(set.mark.map(dim))
                                    .children(set.outdated.map(|text| {
                                        Label::new(text).small(true).color(TOKENS.warn)
                                    })),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.on_jobs(cx, |wb| wb.view_job_layer_set(which));
                    })),
            );
        }
        let mut actions = column().gap(px(6.0));
        for (index, pick) in layers.replace.iter().enumerate() {
            actions = actions.child(
                self.pick_button(&format!("jobs-layers-pick-{index}"), pick, cx)
                    .full_width(true),
            );
        }
        if let Some(again) = &layers.generate_again {
            actions = actions.child(
                job_button("jobs-layers-again", again)
                    .full_width(true)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.on_jobs(cx, Workbench::generate_again)),
                    ),
            );
        }
        let composite = layers
            .composite
            .as_ref()
            .and_then(|picture| self.characters.image(picture, cx));
        let shown = well(false)
            .size_full()
            .children(composite.map(|data| Image::new(&data)))
            .children(layers.placeholder.map(dim));
        let side = column()
            .w(px(SIDE))
            .flex_none()
            .min_h_0()
            .gap(px(12.0))
            .child(title(layers.summary.clone()))
            .child(
                Label::new(layers.origin.clone())
                    .small(true)
                    .color(TOKENS.text_secondary),
            )
            .children(
                layers
                    .use_shown
                    .as_ref()
                    .map(|shown| Self::use_shown(shown, true, cx)),
            )
            .children(
                layers
                    .outdated
                    .clone()
                    .map(|text| note_box(TOKENS.warn).child(Label::new(text).small(true))),
            )
            .child(actions)
            .child(
                column()
                    .flex_1()
                    .min_h_0()
                    .gap(px(8.0))
                    .child(section(layers.sets_title))
                    .child(framed(ScrollArea::new("jobs-sets").child(sets)).flex_shrink(1.0)),
            );
        row()
            .items_stretch()
            .gap(px(16.0))
            .child(div().flex_1().min_w_0().h_full().child(shown))
            .child(side)
    }

    fn run_view(run: &RunView, cx: &mut Context<Self>) -> Div {
        let mut rows = column()
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(TOKENS.border)
            .overflow_hidden();
        for (index, unit) in run.rows.iter().enumerate() {
            let (icon, color) = match unit.state {
                RowState::Waiting => (None, TOKENS.border_strong),
                RowState::Running => (Some(Icon::Play), TOKENS.accent),
                RowState::Done => (Some(Icon::Check), TOKENS.ok),
                RowState::Failed => (Some(Icon::Warning), TOKENS.danger),
                RowState::Stopped | RowState::Skipped => (Some(Icon::Minus), TOKENS.text_dim),
            };
            let mut what = column()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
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
            let mut drawn = row()
                .items_start()
                .gap(px(10.0))
                .px(px(12.0))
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
                        .children(icon.map(|icon| icon.sized(px(10.0)).text_color(color))),
                )
                .child(what)
                .child(dim(unit.text.clone()));
            if unit.state == RowState::Failed {
                drawn = drawn.bg(catchlight_ui::alpha(TOKENS.danger, 0.08));
            }
            rows = rows.child(drawn);
        }
        let dismiss =
            run.dismiss.map(|dismiss| {
                row().justify_end().child(
                    Button::new("jobs-dismiss", dismiss)
                        .compact(true)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_jobs(cx, Workbench::dismiss_job_run);
                        })),
                )
            });
        card()
            .gap(px(10.0))
            .child(
                column()
                    .gap(px(2.0))
                    .child(title(run.heading.clone()))
                    .child(dim(run.status.clone())),
            )
            .child(rows)
            .children(run.kept.as_ref().map(|(heading, kept)| {
                note_box(TOKENS.ok).child(
                    row()
                        .flex_wrap()
                        .gap(px(4.0))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(*heading))
                        .child(kept.clone()),
                )
            }))
            .children(dismiss)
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
        row()
            .items_start()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(8.0))
            .border_t_1()
            .border_color(TOKENS.border)
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(
                        row().gap(px(8.0)).child(Label::mono(tuning.key)).children(
                            tuning
                                .changed_mark
                                .map(|text| Label::new(text).small(true).color(TOKENS.accent)),
                        ),
                    )
                    .children(
                        tuning
                            .doc
                            .map(|doc| Label::new(doc).small(true).color(TOKENS.text_secondary)),
                    )
                    .child(dim(tuning.limits.clone())),
            )
            .child(
                div().w(px(150.0)).flex_none().child(
                    TextField::new(&field)
                        .on_escape(|_, _| {})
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
            )
    }

    fn rig_step(&mut self, rig: &RigView, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = column().gap(px(18.0));
        if let Some(reason) = &rig.reason {
            body = body.child(note_box(TOKENS.text_dim).child(Label::new(reason.clone())));
        }
        let name = Self::synced(&mut self.characters.name, "", &rig.name, window, cx);
        body = body.child(
            column().gap(px(6.0)).child(section(rig.name_label)).child(
                div().w(px(360.0)).child(
                    TextField::new(&name)
                        .on_escape(|_, _| {})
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
        if !rig.inputs.is_empty() {
            let mut inputs = column();
            for (index, input) in rig.inputs.iter().enumerate() {
                let target = input.target.clone();
                let mut drawn = row()
                    .id(id(format!("jobs-rig-input-{index}")))
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(7.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(TOKENS.row_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let target = target.clone();
                        this.on_jobs(cx, |wb| wb.select_job_file(target));
                    }))
                    .child(div().flex_none().w(px(14.0)).child(if input.given {
                        Icon::Check.sized(px(12.0)).text_color(TOKENS.ok)
                    } else {
                        Icon::Minus.sized(px(12.0)).text_color(TOKENS.text_dim)
                    }))
                    .child(div().w(px(130.0)).flex_none().child(input.label.clone()))
                    .child(
                        line(input.state.clone())
                            .flex_1()
                            .text_size(TOKENS.font_size_small)
                            .text_color(if input.given {
                                TOKENS.text_secondary
                            } else {
                                TOKENS.text_dim
                            }),
                    );
                if input.picture.is_some() {
                    drawn = drawn.child(self.thumbnail(input.picture.as_ref(), 22.0, cx));
                }
                if index > 0 {
                    drawn = drawn.border_t_1().border_color(TOKENS.border);
                }
                inputs = inputs.child(drawn);
            }
            body = body.child(
                column()
                    .gap(px(6.0))
                    .child(section(rig.inputs_title))
                    .child(
                        inputs
                            .rounded(TOKENS.radius_large)
                            .border_1()
                            .border_color(TOKENS.border),
                    ),
            );
        }
        let mut steps = column().gap(px(12.0));
        let mut pair = row().gap(px(16.0)).items_start();
        for (index, switch) in rig.steps.iter().enumerate() {
            let step = switch.step;
            let drawn = column()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(
                    Checkbox::new(id(format!("jobs-rig-step-{index}")))
                        .label(switch.label)
                        .checked(switch.on)
                        .disabled(!switch.enabled)
                        .on_change(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.on_jobs(cx, |wb| wb.set_job_rig_step(step, on));
                        })),
                )
                .children(switch.note.map(|note| div().pl(px(22.0)).child(dim(note))));
            pair = pair.child(drawn);
            if index % 2 == 1 {
                steps = steps.child(pair);
                pair = row().gap(px(16.0)).items_start();
            }
        }
        if rig.steps.len() % 2 == 1 {
            steps = steps.child(pair.child(div().flex_1()));
        }
        body = body.child(
            column()
                .gap(px(8.0))
                .child(section(rig.steps_title))
                .child(steps),
        );
        let tuning = &rig.tuning;
        let mut disclosure = Disclosure::new("jobs-tuning", tuning.label, tuning.shown)
            .badge(tuning.summary.clone())
            .on_toggle(cx.listener(|this, open: &bool, _, cx| {
                let open = *open;
                this.on_jobs(cx, |wb| wb.show_job_tuning(open));
            }));
        if tuning.shown {
            let filter = Self::synced(
                &mut self.characters.filter,
                tuning.filter_label,
                &tuning.filter,
                window,
                cx,
            );
            disclosure = disclosure.child(
                div().px(px(14.0)).pb(px(10.0)).w(px(300.0)).child(
                    TextField::new(&filter)
                        .on_escape(|_, _| {})
                        .compact(true)
                        .on_change(cx.listener(|this, text: &SharedString, _, cx| {
                            let text = text.to_string();
                            this.on_jobs(cx, |wb| wb.set_job_tuning_filter(&text));
                        })),
                ),
            );
            for row_view in &tuning.rows {
                disclosure = disclosure.child(self.tuning_row(row_view, window, cx));
            }
        }
        body.child(
            div()
                .rounded(TOKENS.radius_large)
                .border_1()
                .border_color(TOKENS.border)
                .child(disclosure),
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
