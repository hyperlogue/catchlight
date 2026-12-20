//! The Review panel: the agent's state and the send button, the open and
//! resolved threads with their comments and replies, the composer with its
//! images, and the markup editor over an image being attached.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{CheckLevel, ReviewTarget, SessionId, ThreadId, ThreadStatus};
use catchlight_editor_workbench::panels::review::markup::{
    MarkupFrame, MarkupView, Polyline,
};
use catchlight_editor_workbench::panels::review::{
    Attachment, AttachmentStrip, CommentRow, ComposerView, DraftAt, EDIT_CANCEL,
    EDIT_SAVE, ImageCell, ImageState, ReviewPanel, ThreadCard, picture,
};
use catchlight_editor_workbench::panels::brief::BriefLine;
use catchlight_editor_workbench::room::places::PlaceChip;
use catchlight_editor_workbench::room::history::WhatChanged;
use catchlight_editor_workbench::room::round::RoundCard;
use catchlight_editor_workbench::{Button as PointerButton, Modifiers, PointerEvent, Workbench};

use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Bounds, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, PathBuilder,
    Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, canvas, div, point, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Chip, CountBadge, Icon, IconButton, Image, ImageData, Label, Modal,
    TOKENS, Tab, TabStrip, Tag, TextArea, TextAreaState, alpha, column, row, tooltip,
};

use crate::bench::Bench;
use super::official::id;
use crate::controls::{agent_dot, icon};

/// Where a picture the panel shows comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PictureKey {
    /// An image on a comment being written, by its bytes' address: the
    /// same bytes keep one picture while the draft holds them.
    Draft(usize),
    /// An image on a comment, by its id in the review.
    Stored(u64),
}

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    /// The new comment's field, while the composer is open.
    composer: Option<TextAreaState>,
    replies: HashMap<ThreadId, TextAreaState>,
    /// The unsent comment being reworded, by thread and number.
    editing: Option<(ThreadId, u64, TextAreaState)>,
    /// Decoded once each; `None` for what will not decode.
    pictures: HashMap<PictureKey, Option<ImageData>>,
    /// The size of each picture decoded, in pixels.
    sizes: HashMap<PictureKey, [u32; 2]>,
    /// Where the image being marked up was last laid out, in the window.
    markup_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    marking: bool,
    /// Where each comment form was last laid out, in the window.
    forms: Rc<RefCell<HashMap<DraftAt, Bounds<Pixels>>>>,
    /// The last form opened that was brought into view.
    revealed: u64,
    watch: super::Watch<Shown>,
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
            composer: None,
            replies: HashMap::new(),
            editing: None,
            pictures: HashMap::new(),
            sizes: HashMap::new(),
            markup_at: Rc::default(),
            marking: false,
            forms: Rc::default(),
            revealed: 0,
        }
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    /// The decoded picture, made on first sight.
    fn picture(&mut self, key: PictureKey, bytes: &[u8], seen: &mut HashSet<PictureKey>) -> Option<ImageData> {
        seen.insert(key);
        let sizes = &mut self.sizes;
        self.pictures
            .entry(key)
            .or_insert_with(|| {
                let decoded = picture(bytes)?;
                sizes.insert(key, [decoded.width, decoded.height]);
                ImageData::from_rgba(decoded.width, decoded.height, decoded.rgba)
            })
            .clone()
    }

    /// A field made as its form opens, focused once drawn.
    fn field(placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> TextAreaState {
        let field = TextAreaState::new(placeholder, window, cx);
        let focus = field.clone();
        cx.defer_in(window, move |_, window, cx| focus.focus(window, cx));
        field
    }

    /// Keeps where the form `at` is laid out, for [`Self::reveal`].
    fn placed(&self, at: DraftAt) -> impl IntoElement {
        let forms = self.forms.clone();
        canvas(
            move |bounds, _, _| {
                forms.borrow_mut().insert(at, bounds);
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Scrolls the right panel, once the form `at` is laid out, the least
    /// that shows it whole, its top first when it is taller than the
    /// panel; and focuses its field.
    fn reveal(&self, at: DraftAt, field: Option<TextAreaState>, window: &mut Window) {
        let (forms, bench) = (self.forms.clone(), self.bench.clone());
        window.on_next_frame(move |window, cx| {
            if let Some(form) = forms.borrow().get(&at).copied() {
                let scroll = bench.read(cx).side_scroll();
                let shown = scroll.bounds();
                let offset = scroll.offset();
                let mut y = offset.y;
                let below = form.bottom() - shown.bottom();
                if below > px(0.0) {
                    y -= below;
                }
                let above = shown.top() - (form.top() + (y - offset.y));
                if above > px(0.0) {
                    y += above;
                }
                let y = y.clamp(-scroll.max_offset().y, px(0.0));
                if y != offset.y {
                    scroll.set_offset(point(offset.x, y));
                }
            }
            if let Some(field) = field {
                field.focus(window, cx);
            }
            window.refresh();
        });
    }

    fn header(&self, panel: &ReviewPanel, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let agent = &panel.agent;
        let dot = agent_dot(agent.phase.dot());
        let session = self.session;
        let send = &panel.send;
        column()
            .gap(px(8.0))
            .child(
                row()
                    .gap(px(8.0))
                    .child(div().flex_none().size(px(8.0)).rounded_full().bg(dot))
                    .child(
                        column()
                            .id("review-agent")
                            .flex_1()
                            .min_w_0()
                            .tooltip(tooltip(agent.title.clone()))
                            .child(Label::new(agent.name.clone()))
                            .child(Label::new(agent.detail.clone()).small(true).color(t.text_dim)),
                    )
                    .child(
                        Button::new("review-send-all", send.label.clone())
                            .icon(Icon::Send)
                            .variant(ButtonVariant::Primary)
                            .compact(true)
                            .disabled(!send.enabled)
                            .tooltip(send.title)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(cx, |workbench| drop(workbench.send_review(session)));
                            })),
                    ),
            )
            .when(panel.connect, |header| {
                header.child(
                    Button::new("review-connect", catchlight_editor_workbench::room::connect::OPEN)
                        .icon(Icon::Spark)
                        .full_width(true)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.act(cx, Workbench::open_connect);
                        })),
                )
            })
            .children(panel.kept.as_ref().map(|kept| {
                column()
                    .gap(px(2.0))
                    .child(Label::hint(kept.text).small(true))
                    .children(kept.problem.clone().map(Label::warning))
            }))
    }

    fn tabs(&self, panel: &ReviewPanel, cx: &mut Context<Self>) -> TabStrip {
        let mut strip = TabStrip::new("review-tabs");
        // A tab's value is its place in the workbench's list.
        let statuses: Vec<ThreadStatus> = panel.tabs.iter().map(|tab| tab.status).collect();
        for (index, tab) in panel.tabs.iter().enumerate() {
            let value = SharedString::from(index.to_string());
            strip = strip.tab(Tab::new(value.clone(), tab.label).count(Some(tab.count)));
            if tab.active {
                strip = strip.selected(value);
            }
        }
        let session = self.session;
        strip.on_select(cx.listener(move |this, value: &SharedString, _, cx| {
            let chosen = value.parse::<usize>().ok().and_then(|index| statuses.get(index));
            if let Some(&status) = chosen {
                this.act(cx, |workbench| drop(workbench.set_review_tab(session, status)));
            }
        }))
    }

    /// The images on a comment being written, with what adds more.
    fn strip(
        &mut self,
        at: DraftAt,
        strip: &AttachmentStrip,
        seen: &mut HashSet<PictureKey>,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = self.session;
        let key = draft_key(at);
        let mut images = row().gap(px(6.0)).flex_wrap();
        for view in &strip.images {
            let index = view.index;
            let data = self.picture(
                PictureKey::Draft(Arc::as_ptr(&view.image.bytes).cast::<u8>() as usize),
                &view.image.bytes,
                seen,
            );
            let thumb = div()
                .id(id(format!("{key} image {index}")))
                .size(px(56.0))
                .rounded(TOKENS.radius)
                .border_1()
                .border_color(TOKENS.border_strong)
                .bg(TOKENS.well)
                .overflow_hidden()
                .cursor_pointer()
                .tooltip(tooltip(view.title))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        if let Some(replica) = workbench.replica_mut(session) {
                            replica.open_markup(at, index);
                        }
                    });
                }))
                .child(match data {
                    Some(data) => Image::new(&data).into_any_element(),
                    None => Label::new(view.image.media_type).small(true).color(TOKENS.text_dim).into_any_element(),
                });
            images = images.child(
                div()
                    .relative()
                    .child(thumb)
                    .child(
                        div().absolute().top(px(-6.0)).right(px(-6.0)).child(
                            IconButton::new(
                                id(format!("{key} remove {index}")),
                                Icon::Close,
                                view.remove.clone(),
                            )
                            .compact(true)
                            .round(true)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(cx, |workbench| {
                                    if let Some(replica) = workbench.replica_mut(session) {
                                        replica.remove_attachment(at, index);
                                    }
                                });
                            })),
                        ),
                    ),
            );
        }
        let dialog = strip.attach_dialog;
        images
            .child(
                IconButton::new(id(format!("{key} attach")), Icon::Upload, strip.attach_label)
                    .compact(true)
                    .disabled(!strip.can_attach)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_images(at, dialog, cx))),
            )
            .child(
                IconButton::new(id(format!("{key} capture")), Icon::Fit, strip.capture_label)
                    .compact(true)
                    .disabled(!strip.can_attach)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| {
                            drop(workbench.capture_for_review(session, at));
                        });
                    })),
            )
    }

    /// Asks the system for image files to attach.
    fn pick_images(&self, at: DraftAt, title: &'static str, cx: &mut Context<Self>) {
        let session = self.session;
        let chosen = cx.prompt_for_paths(catchlight_ui::gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(title.into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match chosen.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Err(error)) => {
                    let error = error.to_string();
                    this.update(cx, |this, cx| {
                        this.act(cx, |workbench| {
                            workbench.file_dialog_failed(Some(session), &error);
                        });
                    })
                    .ok();
                    return;
                }
                _ => return,
            };
            this.update(cx, |this, cx| {
                this.act(cx, |workbench| drop(workbench.attach_files(session, at, paths)));
            })
            .ok();
        })
        .detach();
    }

    fn composer(
        &mut self,
        composer: &ComposerView,
        seen: &mut HashSet<PictureKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = self.session;
        let mut targets = row().gap(px(4.0)).flex_wrap();
        for (index, choice) in composer.choices.iter().enumerate() {
            let target = choice.target.clone();
            targets = targets.child(
                Chip::new(id(format!("review target {index}")), choice.name.clone())
                    .selected(choice.active)
                    .tooltip(choice.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let target = target.clone();
                        this.act(cx, |workbench| drop(workbench.compose(session, Some(target))));
                    })),
            );
        }
        let field = match &self.composer {
            Some(field) => field.clone(),
            None => {
                let field = Self::field(composer.placeholder, window, cx);
                self.composer = Some(field.clone());
                field
            }
        };
        let can_submit = composer.attachments.can_submit(&field.value(cx));
        column()
            .relative()
            .gap(px(8.0))
            .child(self.placed(DraftAt::Composer))
            .child(targets)
            .children(
                composer
                    .place
                    .as_ref()
                    .map(|chip| self.place("composer", chip, None, cx)),
            )
            .child(Label::new(composer.field.clone()).small(true).color(TOKENS.text_secondary))
            .child(
                TextArea::new(&field).on_submit(cx.listener(
                    move |this, text: &SharedString, window, cx| {
                        this.submit_comment(text.to_string(), window, cx);
                    },
                )),
            )
            .child(self.strip(DraftAt::Composer, &composer.attachments, seen, cx))
            .child(
                row()
                    .justify_end()
                    .gap(px(6.0))
                    .child(Button::new("review-compose-cancel", composer.cancel).compact(true).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.act(cx, |workbench| drop(workbench.compose(session, None)));
                        }),
                    ))
                    .child(
                        Button::new("review-compose-submit", composer.submit)
                            .variant(ButtonVariant::Primary)
                            .compact(true)
                            .disabled(!can_submit)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let text = field.value(cx).to_string();
                                this.submit_comment(text, window, cx);
                            })),
                    ),
            )
    }

    /// Where in a clip a comment is about; an agent's plays it on "Show".
    fn place(
        &self,
        key: &str,
        chip: &PlaceChip,
        shows: Option<(ThreadId, u64)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &TOKENS;
        let session = self.session;
        let mut line = row()
            .gap(px(6.0))
            .min_w_0()
            .items_start()
            .child(
                div()
                    .pt(px(3.0))
                    .child(Icon::Film.sized(px(12.0)).text_color(t.accent)),
            )
            .child(
                div()
                    .id(id(format!("{key} place")))
                    .flex_1()
                    .min_w_0()
                    .tooltip(tooltip(chip.label.clone()))
                    .child(Label::new(chip.label.clone()).small(true).color(t.text_secondary)),
            );
        if let (Some(show), Some((thread, comment))) = (chip.show, shows) {
            line = line.child(
                Button::new(id(format!("{key} show")), show)
                    .icon(Icon::Play)
                    .compact(true)
                    .tooltip(chip.title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.act(cx, |workbench| {
                            drop(workbench.show_place(session, thread, comment));
                        });
                    })),
            );
        }
        line
    }

    /// What changed in the round: the agent's notes, then the model's
    /// changes, the first few until "Show all".
    fn changed(&self, changed: &WhatChanged, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let session = self.session;
        let line = |text: String, color| {
            div()
                .text_size(px(12.0))
                .text_color(color)
                .child(text)
        };
        let mut list = column()
            .gap(px(3.0))
            .child(
                row()
                    .gap(px(6.0))
                    .child(Icon::History.sized(px(12.0)).text_color(t.agent))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .child(changed.heading.clone()),
                    ),
            )
            .children(
                changed
                    .notes
                    .iter()
                    .map(|note| line(note.clone(), t.text_secondary)),
            );
        if !changed.lines.is_empty() {
            let mut lines = column().gap(px(2.0)).pl(px(8.0)).border_l_2().border_color(t.divider);
            for text in &changed.lines {
                lines = lines.child(line(text.clone(), t.text_dim));
            }
            list = list.child(lines);
        }
        if let Some(more) = &changed.more {
            let all = more.all;
            list = list.child(
                div().child(
                    Button::new("round changes more", more.label.clone())
                        .compact(true)
                        .variant(ButtonVariant::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |workbench| workbench.show_all_changes(session, all));
                        })),
                ),
            );
        }
        list.children(
            changed
                .note
                .clone()
                .map(|note| Label::hint(note).small(true)),
        )
    }

    /// The character's brief as a section that folds to one line: its
    /// words and art, with the way to change it and to read how it was
    /// made.
    fn brief(&self, line: &BriefLine, folded: bool, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let session = self.session;
        let header = row()
            .id("review-brief-fold")
            .gap(px(6.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.act(cx, |workbench| workbench.fold_brief(!folded));
            }))
            .child(
                if folded { Icon::Chevron } else { Icon::Down }
                    .sized(px(12.0))
                    .text_color(t.text_dim),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_secondary)
                    .child("Brief"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.0))
                    .text_color(t.text_secondary)
                    .when(folded, |words| words.child(line.words.clone())),
            )
            .when(!folded, |header| {
                header.child(
                    Button::new("review-brief-edit", line.edit)
                        .compact(true)
                        .variant(ButtonVariant::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.act(cx, |workbench| workbench.open_brief(session));
                        })),
                )
            });
        if folded {
            return section().child(header);
        }
        let mut facts = row().gap(px(6.0)).flex_wrap();
        if let Some(art) = &line.art {
            facts = facts.child(Label::new(art.clone()).small(true).color(t.text_secondary));
        }
        section()
            .gap(px(4.0))
            .child(header)
            .child(Label::new(line.words.clone()))
            .child(facts)
            .children(line.how.map(|how| {
                row().child(
                    Button::new("review-brief-how", how)
                        .compact(true)
                        .variant(ButtonVariant::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |workbench| workbench.open_how_it_was_made(session));
                        })),
                )
            }))
    }

    /// The newest round an agent presented: its summary, what changed,
    /// each clip with its verdict, and the questions with their options.
    fn round(&self, card: &RoundCard, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let session = self.session;
        let mut clips = column().gap(px(6.0));
        for clip in &card.clips {
            let number = clip.clip;
            let line = row()
                .gap(px(6.0))
                .min_w_0()
                .child(
                    IconButton::new(
                        id(format!("round clip {number} play")),
                        Icon::Play,
                        clip.play.clone(),
                    )
                    .compact(true)
                    .selected(clip.playing)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| drop(workbench.play_round_clip(session, number)));
                    })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.0))
                        .text_color(t.text)
                        .child(format!("{}. {}", clip.number, clip.title)),
                )
                .child(Label::new(clip.length_text.clone()).small(true).color(t.text_dim));
            // The verdicts sit under the title, which keeps the rail's width.
            let mut verdicts = row().gap(px(4.0)).pl(px(30.0));
            for button in &clip.buttons {
                let verdict = button.verdict;
                let mut chip = Button::new(
                    id(format!("round clip {number} {}", button.label)),
                    button.label,
                )
                .compact(true)
                .selected(button.active)
                .tooltip(button.title.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        drop(workbench.set_verdict(session, number, verdict));
                    });
                }));
                if button.active {
                    chip = chip.icon(Icon::Check);
                }
                verdicts = verdicts.child(chip);
            }
            let why = clip.why.map(|why| {
                div()
                    .pl(px(30.0))
                    .text_size(px(11.0))
                    .text_color(t.text_dim)
                    .child(why)
            });
            clips = clips.child(
                column()
                    .gap(px(2.0))
                    .child(line)
                    .child(verdicts)
                    .children(why),
            );
        }
        let checks = card.checks.as_ref().map(|checks| {
            let version = card.version;
            let open = checks.open;
            let mut list = column().gap(px(3.0)).child(
                row()
                    .id("round checks")
                    .gap(px(6.0))
                    .cursor_pointer()
                    .tooltip(tooltip(checks.title.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| workbench.show_check_details(session, !open));
                    }))
                    .child(
                        Icon::Check
                            .sized(px(12.0))
                            .text_color(if checks.failed { t.warn } else { t.text_dim }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(if checks.failed { t.warn } else { t.text_secondary })
                            .child(checks.line.clone()),
                    )
                    .child(Label::new(checks.toggle).small(true).color(t.text_dim)),
            );
            // The drawing is the first thing to look at when the rest pose
            // differs from it, so its link shows with the line closed.
            if let Some(compare) = checks.groups.iter().find_map(|g| g.compare) {
                list = list.child(
                    div().pl(px(14.0)).child(
                        Button::new(id(format!("round checks compare {version}")), compare)
                            .compact(true)
                            .variant(ButtonVariant::Text)
                            .icon(Icon::Composite)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(cx, |workbench| {
                                    drop(workbench.compare_with_drawing(session, Some(version)));
                                });
                            })),
                    ),
                );
            }
            if !open {
                return list;
            }
            for group in &checks.groups {
                let failed = group.level == CheckLevel::Fail;
                let mut lines = column()
                    .gap(px(2.0))
                    .pl(px(18.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(if failed { t.warn } else { t.text_secondary })
                            .child(group.line.clone()),
                    );
                for problem in &group.problems {
                    let index = problem.index;
                    lines = lines.child(
                        div()
                            .id(id(format!("round check {index}")))
                            .pl(px(8.0))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(if problem.level == CheckLevel::Fail { t.warn } else { t.text_dim })
                            .hover(|style| style.text_color(TOKENS.text))
                            .tooltip(tooltip(problem.detail.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(cx, |workbench| drop(workbench.show_check(session, version, index)));
                            }))
                            .child(problem.text.clone()),
                    );
                }
                list = list.child(lines);
            }
            list
        });
        let mut questions = column().gap(px(8.0));
        for question in &card.questions {
            let thread = question.thread;
            let mut options = row().gap(px(4.0)).flex_wrap();
            let asked = question.comment;
            for option in &question.options {
                let version = option.version;
                let mut chip = Button::new(
                    id(format!("question {asked} option {version}")),
                    option.label.clone(),
                )
                .compact(true)
                .selected(option.looking)
                .tooltip(option.title.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        drop(workbench.look_at_option(session, asked, version));
                    });
                }));
                if option.ticked {
                    chip = chip.icon(Icon::Check);
                }
                options = options.child(chip);
            }
            let picks = question.pick.version;
            options = options.child(
                Button::new(id(format!("question {asked} pick")), question.pick.label.clone())
                    .compact(true)
                    .variant(ButtonVariant::Primary)
                    .disabled(picks.is_none())
                    .tooltip(question.pick.title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(version) = picks {
                            this.act(cx, |workbench| {
                                drop(workbench.pick_option(session, thread, version));
                            });
                        }
                    })),
            );
            questions = questions.child(
                agent_words()
                    .gap(px(4.0))
                    .child(
                        row()
                            .gap(px(6.0))
                            .child(Icon::Spark.sized(px(12.0)).text_color(t.agent))
                            .child(Label::new(question.author.clone()).small(true).color(t.agent)),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(t.text_secondary)
                            .child(question.body.clone()),
                    )
                    .children(
                        question
                            .plays
                            .clone()
                            .map(|plays| Label::hint(plays).small(true)),
                    )
                    .child(options),
            );
        }
        section()
            .gap(px(8.0))
            .child(
                row()
                    .gap(px(6.0))
                    .child(Icon::Film.sized(px(13.0)).text_color(t.agent))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .child(card.heading.clone()),
                    )
                    .child(Label::new(card.by.clone()).small(true).color(t.text_dim)),
            )
            .children(card.accepted.clone().map(|accepted| {
                row()
                    .gap(px(3.0))
                    .child(Icon::Check.sized(px(12.0)).text_color(t.ok))
                    .child(Label::new(accepted).small(true).color(t.ok))
            }))
            .when(card.detail, |c| {
                c.children(card.summary.clone().map(|summary| {
                    agent_words()
                        .text_size(px(12.5))
                        .text_color(t.text_secondary)
                        .child(summary)
                }))
                .children(card.changed.as_ref().map(|changed| self.changed(changed, cx)))
            })
            .children(card.no_clips.map(|line| Label::hint(line).small(true)))
            .when(!card.clips.is_empty(), |c| c.child(clips))
            .children(checks)
            .child({
                let detail = card.detail;
                div().child(
                    Button::new("round detail", card.detail_toggle)
                        .compact(true)
                        .variant(ButtonVariant::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |workbench| workbench.show_round_detail(session, !detail));
                        })),
                )
            })
            .when(!card.questions.is_empty(), |c| c.child(questions))
    }

    /// The composer closes once the comment is in, and its field with it.
    fn submit_comment(&mut self, text: String, _: &mut Window, cx: &mut Context<Self>) {
        let session = self.session;
        self.act(cx, |workbench| drop(workbench.submit_comment(session, &text)));
    }

    fn submit_reply(&mut self, thread: ThreadId, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session;
        let sent = self.act(cx, |workbench| {
            workbench.submit_reply(session, thread, &text).is_ok()
        });
        if sent {
            cx.defer_in(window, move |this, window, cx| {
                if let Some(field) = this.replies.get(&thread) {
                    field.set_value("", window, cx);
                }
            });
        }
    }

    fn comment(
        &mut self,
        thread: ThreadId,
        comment: &CommentRow,
        seen: &mut HashSet<PictureKey>,
        load: &mut Vec<u64>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &TOKENS;
        let session = self.session;
        let number = comment.comment;
        let mut head = row()
            .gap(px(6.0))
            .when(comment.agent, |head| {
                head.child(Icon::Spark.sized(px(12.0)).text_color(t.agent))
            })
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(if comment.agent { t.agent } else { t.text })
                    .child(comment.author.clone()),
            )
            .children(comment.delivery.map(|delivery| Tag::new(delivery).active(false)))
            .child(div().flex_1());
        if let Some(chip) = &comment.version {
            head = head.child(
                div()
                    .id(id(format!("comment {number} version")))
                    .tooltip(tooltip(chip.title.clone()))
                    .child(Tag::new(chip.label.clone()).active(true)),
            );
        }
        if comment.editable {
            let body = comment.body.clone().unwrap_or_default();
            head = head.child(
                IconButton::new(id(format!("comment {number} edit")), Icon::Pen, comment.edit)
                    .compact(true)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let field = Self::field("", window, cx);
                        field.set_value(body.clone(), window, cx);
                        this.editing = Some((thread, number, field));
                        cx.notify();
                    })),
            );
        }
        if comment.deletable {
            head = head.child(
                IconButton::new(id(format!("comment {number} delete")), Icon::Trash, comment.delete)
                    .compact(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| {
                            drop(workbench.delete_comment(session, thread, number));
                        });
                    })),
            );
        }
        let place = comment
            .place
            .as_ref()
            .map(|chip| self.place(&format!("comment {number}"), chip, Some((thread, number)), cx));
        let mut images = row().gap(px(6.0)).flex_wrap();
        for cell in &comment.images {
            images = images.child(self.stored(cell, seen, load));
        }
        let editing = self
            .editing
            .as_ref()
            .filter(|(at, n, _)| *at == thread && *n == number)
            .map(|(_, _, field)| field.clone());
        if let Some(field) = editing {
            return column().gap(px(4.0)).child(head).child(self.rewording(
                thread, number, &field, cx,
            ));
        }
        let mut links = row().gap(px(4.0)).flex_wrap();
        for link in &comment.clips {
            let clip = link.clip;
            links = links.child(
                Button::new(id(format!("comment {number} clip {clip}")), link.label.clone())
                    .icon(Icon::Film)
                    .compact(true)
                    .tooltip(link.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.act(cx, |workbench| {
                            drop(workbench.play_review_clip(session, clip));
                        });
                    })),
            );
        }
        let words = if comment.agent {
            agent_words()
        } else {
            column()
        };
        words
            .gap(px(4.0))
            .child(head)
            .children(place)
            .children(comment.body.clone().map(|body| {
                div()
                    .text_size(px(12.5))
                    .text_color(t.text_secondary)
                    .child(body)
            }))
            .when(!comment.clips.is_empty(), |c| c.child(links))
            .when(!comment.images.is_empty(), |c| c.child(images))
    }

    /// The field rewording an unsent comment, with cancel and save.
    fn rewording(
        &self,
        thread: ThreadId,
        number: u64,
        field: &TextAreaState,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = self.session;
        let saved = field.clone();
        column()
            .gap(px(6.0))
            .child(TextArea::new(field).rows(2, 8))
            .child(
                row()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        Button::new(id(format!("comment {number} edit cancel")), EDIT_CANCEL)
                            .compact(true)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(id(format!("comment {number} edit save")), EDIT_SAVE)
                            .variant(ButtonVariant::Primary)
                            .compact(true)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let text = saved.value(cx).to_string();
                                let done = this.act(cx, |workbench| {
                                    workbench.edit_comment(session, thread, number, &text).is_ok()
                                });
                                if done {
                                    this.editing = None;
                                    cx.notify();
                                }
                            })),
                    ),
            )
    }

    /// A stored image: drawn once its bytes are here, asked for otherwise.
    fn stored(&mut self, cell: &ImageCell, seen: &mut HashSet<PictureKey>, load: &mut Vec<u64>) -> AnyElement {
        // A frame or review sheet from a clip is wide; it keeps its shape.
        let width = self
            .sizes
            .get(&PictureKey::Stored(cell.image))
            .map_or(72.0, |&[w, h]| (72.0 * w as f32 / h.max(1) as f32).clamp(72.0, 176.0));
        let frame = div()
            .h(px(72.0))
            .w(px(width))
            .rounded(TOKENS.radius)
            .border_1()
            .border_color(TOKENS.border)
            .bg(TOKENS.well)
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        let missing = || Label::new(cell.missing).small(true).color(TOKENS.text_dim).into_any_element();
        match &cell.state {
            ImageState::NotLoaded => {
                load.push(cell.image);
                frame.into_any_element()
            }
            ImageState::Loading => frame.into_any_element(),
            ImageState::Unavailable => frame.child(missing()).into_any_element(),
            ImageState::Ready(bytes) => {
                match self.picture(PictureKey::Stored(cell.image), bytes, seen) {
                    Some(data) => frame.child(Image::new(&data)).into_any_element(),
                    None => frame.child(missing()).into_any_element(),
                }
            }
        }
    }

    fn thread(
        &mut self,
        card: &ThreadCard,
        seen: &mut HashSet<PictureKey>,
        load: &mut Vec<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &TOKENS;
        let session = self.session;
        let thread = card.thread;
        let key = format!("thread {}", thread.0);
        let target = &card.target;
        let mut target_button = Button::new(id(format!("{key} target")), target.name.clone())
            .compact(true)
            .tooltip(card.target_title.clone())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.act(cx, |workbench| drop(workbench.locate_thread(session, thread)));
            }));
        if let Some(icon) = icon(target.icon) {
            target_button = target_button.icon(icon);
        }
        let mut head = row()
            .gap(px(4.0))
            .child(target_button)
            .child(Label::new(card.target_note).small(true).color(if card.missing { t.warn } else { t.text_dim }))
            .child(div().flex_1());
        if card.attention {
            head = head.child(CountBadge::new(1).attention(true));
        }
        if card.has_pose {
            head = head.child(
                IconButton::new(id(format!("{key} pose")), Icon::Reset, card.pose)
                    .compact(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| drop(workbench.restore_thread_pose(session, thread)));
                    })),
            );
        }
        let status = card.resolve_to;
        head = head
            .child(
                IconButton::new(
                    id(format!("{key} resolve")),
                    icon(card.resolve_icon).unwrap_or(Icon::Check),
                    card.resolve,
                )
                .compact(true)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| drop(workbench.set_thread_status(session, thread, status)));
                })),
            )
            .child(
                IconButton::new(id(format!("{key} delete")), Icon::Trash, card.delete)
                    .compact(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| drop(workbench.delete_thread(session, thread)));
                    })),
            );
        let mut body = column().gap(px(10.0));
        for comment in &card.comments {
            body = body.child(self.comment(thread, comment, seen, load, cx));
        }
        if let Some(holder) = &card.holder {
            body = body.child(Label::new(holder.clone()).small(true).color(t.agent));
        }
        let footer = match &card.reply {
            Some(reply) => {
                let field = self
                    .replies
                    .entry(thread)
                    .or_insert_with(|| Self::field(reply.placeholder, window, cx))
                    .clone();
                let can_submit = reply.attachments.can_submit(&field.value(cx));
                column()
                    .relative()
                    .gap(px(6.0))
                    .child(self.placed(DraftAt::Reply(thread)))
                    .child(Label::new(reply.field.clone()).small(true).color(t.text_secondary))
                    .child(TextArea::new(&field).on_submit(cx.listener(
                        move |this, text: &SharedString, window, cx| {
                            this.submit_reply(thread, text.to_string(), window, cx);
                        },
                    )))
                    .child(self.strip(DraftAt::Reply(thread), &reply.attachments, seen, cx))
                    .child(
                        row()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                Button::new(id(format!("{key} reply cancel")), reply.cancel)
                                    .compact(true)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.act(cx, |workbench| drop(workbench.close_reply(session, thread)));
                                    })),
                            )
                            .child(
                                Button::new(id(format!("{key} reply submit")), reply.submit)
                                    .variant(ButtonVariant::Primary)
                                    .compact(true)
                                    .disabled(!can_submit)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let text = this
                                            .replies
                                            .get(&thread)
                                            .map_or_default(|field| field.value(cx).to_string());
                                        this.submit_reply(thread, text, window, cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            None => Button::new(id(format!("{key} reply")), card.open_reply)
                .compact(true)
                .icon(Icon::Comment)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| drop(workbench.open_reply(session, thread)));
                }))
                .into_any_element(),
        };
        // The selected thread is marked by a bar at its left edge; the
        // panel draws no box round a thread.
        let bar = if card.focused {
            Some(t.accent)
        } else if card.working {
            Some(t.agent)
        } else {
            None
        };
        section()
            .id(id(key))
            .relative()
            .gap(px(8.0))
            .children(bar.map(|color| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(2.0))
                    .bg(color)
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.act(cx, |workbench| drop(workbench.focus_thread(session, Some(thread))));
            }))
            .child(head)
            .child(body)
            .child(footer)
            .into_any_element()
    }

    /// The markup editor over the image being marked up: its tools, the
    /// image with the marks, then cancel or keep.
    fn markup(
        &mut self,
        image: &Attachment,
        view: &MarkupView,
        seen: &mut HashSet<PictureKey>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.session;
        let [width, height] = view.size.map(|side| side.max(1) as f32);
        let room = window.viewport_size();
        let fit = (f32::from(room.width.min(px(720.0))) - 72.0) / width;
        let fit = fit.min((f32::from(room.height) - 260.0).max(120.0) / height);
        let (shown_w, shown_h) = (width * fit, height * fit);
        let data = self.picture(
            PictureKey::Draft(Arc::as_ptr(&image.bytes).cast::<u8>() as usize),
            &image.bytes,
            seen,
        );
        let mut tools = row().gap(px(2.0));
        for button in &view.tools {
            let tool = button.tool;
            tools = tools.child(
                IconButton::new(
                    id(format!("markup {}", button.label)),
                    icon(button.icon).unwrap_or(Icon::Pen),
                    button.label,
                )
                .selected(button.pressed)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        if let Some(replica) = workbench.replica_mut(session) {
                            replica.set_markup_tool(tool);
                        }
                    });
                })),
            );
        }
        tools = tools.child(div().w(px(8.0))).child(
            IconButton::new("markup undo", Icon::Undo, view.undo)
                .disabled(!view.undo_enabled)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        if let Some(replica) = workbench.replica_mut(session) {
                            replica.markup_undo();
                        }
                    });
                })),
        );
        let placed = self.markup_at.clone();
        let painted = Marks {
            size: [width, height],
            strokes: view.strokes.clone(),
            crops: view
                .crops
                .iter()
                .map(|crop| (crop.min, crop.max, crop.edge_width))
                .collect(),
            stroke_width: view.stroke_width,
        };
        let marks = canvas(
            move |bounds, _, _| placed.set(Some(bounds)),
            move |bounds, (), window, _| painted.paint(bounds, window),
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let stage = div()
            .id("markup-stage")
            .relative()
            .w(px(shown_w))
            .h(px(shown_h))
            .bg(TOKENS.well)
            .cursor_crosshair()
            .children(data.map(|data| Image::new(&data)))
            .child(marks)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let Some(frame) = this.frame() else {
                        return;
                    };
                    let at = PointerEvent::primary(position(event.position));
                    this.marking = this.act(cx, |workbench| {
                        workbench
                            .replica_mut(session)
                            .is_some_and(|replica| replica.markup_pointer_down(&frame, &at))
                    });
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(frame) = this.frame().filter(|_| this.marking) else {
                    return;
                };
                let at = PointerEvent {
                    position: position(event.position),
                    button: PointerButton::Primary,
                    modifiers: Modifiers::default(),
                };
                this.act(cx, |workbench| {
                    if let Some(replica) = workbench.replica_mut(session) {
                        replica.markup_pointer_move(&frame, &at);
                    }
                });
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                    if std::mem::take(&mut this.marking) {
                        this.act(cx, |workbench| {
                            if let Some(replica) = workbench.replica_mut(session) {
                                replica.markup_pointer_up();
                            }
                        });
                    }
                }),
            );
        Modal::new("markup", view.title)
            .wide(true)
            .on_close(cx.listener(move |this, _, _, cx| this.cancel_markup(cx)))
            .child(
                column()
                    .gap(px(10.0))
                    .items_center()
                    .child(tools)
                    .child(stage),
            )
            .footer(
                Button::new("markup cancel", view.cancel)
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel_markup(cx))),
            )
            .footer(
                Button::new("markup done", view.done)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.marking = false;
                        this.act(cx, |workbench| drop(workbench.bake_markup(session)));
                    })),
            )
            .into_any_element()
    }

    fn cancel_markup(&mut self, cx: &mut Context<Self>) {
        self.marking = false;
        let session = self.session;
        self.act(cx, |workbench| {
            if let Some(replica) = workbench.replica_mut(session) {
                replica.cancel_markup();
            }
        });
    }

    /// Where the image being marked up shows, in window pixels.
    fn frame(&self) -> Option<MarkupFrame> {
        let bounds = self.markup_at.get()?;
        Some(MarkupFrame {
            min: position(bounds.origin),
            size: Vec2::new(f32::from(bounds.size.width), f32::from(bounds.size.height)),
        })
    }
}

fn position(at: catchlight_ui::gpui::Point<Pixels>) -> Vec2 {
    Vec2::new(f32::from(at.x), f32::from(at.y))
}

fn draft_key(at: DraftAt) -> String {
    match at {
        DraftAt::Composer => "composer".to_owned(),
        DraftAt::Reply(thread) => format!("reply {}", thread.0),
    }
}

fn color(color: catchlight_editor_workbench::Color) -> catchlight_ui::gpui::Rgba {
    let channel = |c: u8| f32::from(c) / 255.0;
    catchlight_ui::gpui::Rgba {
        r: channel(color.r),
        g: channel(color.g),
        b: channel(color.b),
        a: channel(color.a),
    }
}

/// The marks over the image, in its pixels, drawn scaled to where it shows.
struct Marks {
    size: [f32; 2],
    strokes: Vec<Polyline>,
    /// Each crop's corners and edge width.
    crops: Vec<(Vec2, Vec2, f32)>,
    stroke_width: f32,
}

impl Marks {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        use catchlight_editor_workbench::panels::review::markup::{CROP_EDGE, CROP_SHADE, INK};
        let scale = f32::from(bounds.size.width) / self.size[0];
        let at = |p: Vec2| {
            point(
                bounds.origin.x + px(p.x * scale),
                bounds.origin.y + px(p.y * scale),
            )
        };
        let [width, height] = self.size;
        for &(min, max, edge) in &self.crops {
            let shade = color(CROP_SHADE);
            for (from, to) in [
                (Vec2::ZERO, Vec2::new(width, min.y)),
                (Vec2::new(0.0, max.y), Vec2::new(width, height)),
                (Vec2::new(0.0, min.y), Vec2::new(min.x, max.y)),
                (Vec2::new(max.x, min.y), Vec2::new(width, max.y)),
            ] {
                if to.x > from.x && to.y > from.y {
                    window.paint_quad(catchlight_ui::gpui::fill(
                        Bounds::from_corners(at(from), at(to)),
                        shade,
                    ));
                }
            }
            let corners = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)];
            stroke(window, &corners, true, edge * scale, color(CROP_EDGE), &at);
        }
        for line in &self.strokes {
            stroke(window, &line.points, line.closed, self.stroke_width * scale, color(INK), &at);
        }
    }
}

fn stroke(
    window: &mut Window,
    points: &[Vec2],
    closed: bool,
    width: f32,
    ink: catchlight_ui::gpui::Rgba,
    at: &dyn Fn(Vec2) -> catchlight_ui::gpui::Point<Pixels>,
) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut path = PathBuilder::stroke(px(width.max(1.0)));
    path.move_to(at(*first));
    for p in rest {
        path.line_to(at(*p));
    }
    if closed {
        path.close();
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("review");
        let session = self.session;
        let Some(shown) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let (panel, markup) = (&shown.0, shown.1.clone());
        let mut seen = HashSet::new();
        let mut load = Vec::new();
        let mut conversation = section().gap(px(8.0)).child(self.tabs(panel, cx));
        if let Some(new) = &panel.new_comment {
            let target: ReviewTarget = new.target.clone();
            conversation = conversation.child(
                Button::new("review-new", new.text.clone())
                    .icon(Icon::Comment)
                    .full_width(true)
                    .tooltip(new.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let target = target.clone();
                        this.act(cx, |workbench| drop(workbench.compose(session, Some(target))));
                    })),
            );
        }
        if panel.composer.is_none() {
            self.composer = None;
        }
        self.replies
            .retain(|thread, _| panel.threads.iter().any(|t| t.thread == *thread && t.reply.is_some()));
        // A comment sent or deleted meanwhile can no longer be reworded.
        if let Some((thread, number, _)) = &self.editing
            && !panel.threads.iter().any(|card| {
                card.thread == *thread
                    && card.comments.iter().any(|c| c.comment == *number && c.editable)
            })
        {
            self.editing = None;
        }
        if let Some(composer) = &panel.composer {
            conversation = conversation.child(self.composer(composer, &mut seen, window, cx));
        }
        if let Some(empty) = panel.empty {
            conversation = conversation.child(div().py(px(6.0)).child(Label::hint(empty)));
        }
        let mut body = column()
            .child(section().border_t_0().child(self.header(panel, cx)))
            .children(
                panel
                    .brief
                    .as_ref()
                    .map(|line| self.brief(line, panel.brief_folded, cx)),
            )
            .children(panel.round.as_ref().map(|card| self.round(card, cx)))
            .child(conversation);
        for card in &panel.threads {
            body = body.child(self.thread(card, &mut seen, &mut load, window, cx));
        }
        if let Some((image, view)) = &markup {
            body = body.child(self.markup(image, view, &mut seen, window, cx));
        }
        if let Some(reveal) = panel.reveal
            && reveal.count > self.revealed
        {
            self.revealed = reveal.count;
            let field = match reveal.at {
                DraftAt::Composer => self.composer.clone(),
                DraftAt::Reply(thread) => self.replies.get(&thread).cloned(),
            };
            self.reveal(reveal.at, field, window);
        }
        let gone: Vec<PictureKey> = self
            .pictures
            .keys()
            .filter(|key| !seen.contains(key))
            .copied()
            .collect();
        for key in gone {
            self.sizes.remove(&key);
            if let Some(Some(data)) = self.pictures.remove(&key) {
                data.release(cx);
            }
        }
        if !load.is_empty() {
            cx.defer_in(window, move |this, _, cx| {
                this.act(cx, |workbench| {
                    for image in load {
                        workbench.load_review_image(session, image);
                    }
                });
            });
        }
        body.into_any_element()
    }
}

/// The review panel and the image being marked up.
type Shown = (ReviewPanel, Option<(Attachment, MarkupView)>);

/// The panel's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<Shown> {
    let markup = workbench
        .replica(session)
        .and_then(catchlight_editor_workbench::Replica::markup);
    Some((workbench.review_panel(session)?, markup))
}

/// One of the panel's sections, a full-width rule above it: the panel is
/// one card, so nothing inside it is boxed.
fn section() -> Div {
    column()
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(TOKENS.divider)
}

/// The agent's words, on a gentle tint of its colour; the person's words
/// sit plain.
fn agent_words() -> Div {
    column()
        .p(px(8.0))
        .rounded(px(6.0))
        .bg(alpha(TOKENS.agent, 0.10))
}
