//! The review room's own chrome: the rounds strip and the Manual mode
//! switch in the top bar, Nudge's bar over the
//! viewport, the connect card and the settings.

use catchlight_editor_workbench::chrome::WindowAction;
use catchlight_editor_workbench::room::connect::{CliStep, CopyBlock, SkillOption};
use catchlight_editor_workbench::room::nudge::{BRUSH_STEP, NudgeBar};
use catchlight_editor_workbench::room::rounds::{RoundsStrip, SavedBy};
use catchlight_editor_workbench::room::view::{Side, Which};
use catchlight_editor_workbench::room::{ConnectCard, ManualSwitch, SettingsView};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, ElementId, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Icon, IconButton, Label, Modal, TOKENS, Toggle, column, row, tooltip,
};

use crate::compare::{DraggedRound, Ghost};
use crate::shell::Shell;

impl Shell {
    /// Every saved version in order, then Live: choosing one holds the view
    /// on it read-only, choosing Live goes back to the live model, and
    /// dragging one onto another compares the two.
    pub(crate) fn rounds_strip(&self, strip: &RoundsStrip, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let mut chips = row().gap(px(2.0));
        if let Some(empty) = strip.empty {
            chips = chips.child(
                div()
                    .px(px(6.0))
                    .text_size(px(11.0))
                    .text_color(t.text_dim)
                    .child(empty),
            );
        }
        for chip in &strip.chips {
            let version = chip.version;
            let label: SharedString = chip.label.clone().into();
            chips = chips.child(
                comparable(
                    round_chip(
                        ("round", version as usize),
                        label.clone(),
                        chip.title.clone().into(),
                        chip.by == SavedBy::Agent,
                        chip.accepted,
                        chip.selected,
                        chip.side,
                    ),
                    Side::Version(version),
                    label,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.on_active(cx, |workbench, session| {
                        workbench.open_version(session, version).ok();
                    });
                })),
            );
        }
        let live = &strip.live;
        chips = chips.child(
            comparable(
                round_chip(
                    "round live",
                    live.label.into(),
                    live.title.into(),
                    false,
                    false,
                    live.selected,
                    live.side,
                ),
                Side::Live,
                live.label.into(),
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.on_active(cx, |workbench, session| {
                    workbench.back_to_current(session).ok();
                });
            })),
        );
        div()
            .id("rounds")
            .flex_shrink_1()
            .min_w_0()
            .overflow_x_scroll()
            .child(chips)
            .into_any_element()
    }

    pub(crate) fn manual_switch(
        &self,
        switch: &ManualSwitch,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("manual")
            .flex_none()
            .tooltip(tooltip(switch.title))
            .child(
                Toggle::new("manual-mode", switch.label)
                    .on(switch.on)
                    .on_change(cx.listener(|this, _: &bool, window, cx| {
                        this.run(WindowAction::ToggleManual, window, cx);
                    })),
            )
            .into_any_element()
    }

    /// Nudge's tools, what is nudged, Reset, and the button that opens a
    /// comment carrying the nudge.
    pub(crate) fn nudge_bar(&self, bar: &NudgeBar, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let mut tools = row().flex_none().gap(px(2.0));
        for button in &bar.tools {
            let tool = button.tab;
            tools = tools.child(
                Button::new(
                    SharedString::from(format!("nudge-{}", button.label)),
                    button.label,
                )
                .compact(true)
                .selected(button.active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| workbench.choose_nudge_tool(tool));
                })),
            );
        }
        let brush = bar.brush.map(|radius| {
            row()
                .flex_none()
                .items_center()
                .gap(px(2.0))
                .child(
                    IconButton::new("nudge-smaller", Icon::Minus, "Smaller brush ([)").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.act(cx, |workbench| workbench.size_nudge_brush(1.0 / BRUSH_STEP));
                        }),
                    ),
                )
                .child(
                    Label::new(format!("{radius} px"))
                        .small(true)
                        .color(t.text_dim),
                )
                .child(
                    IconButton::new("nudge-larger", Icon::Plus, "Larger brush (])").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.act(cx, |workbench| workbench.size_nudge_brush(BRUSH_STEP));
                        }),
                    ),
                )
        });
        row()
            .w_full()
            // As tall with the brush's size as without it.
            .min_h(px(36.0))
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(4.0))
            .child(tools)
            .children(brush)
            .child(
                div().flex_1().min_w_0().overflow_hidden().child(
                    Label::new(bar.status.clone())
                        .small(true)
                        .color(if bar.nudged { t.text } else { t.text_dim }),
                ),
            )
            .child(
                Button::new("nudge-reset", "Reset")
                    .compact(true)
                    .icon(Icon::Reset)
                    .disabled(!bar.nudged)
                    .tooltip("Drop the nudge")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_active(cx, |workbench, session| {
                            workbench.reset_nudge(session).ok();
                        });
                    })),
            )
            .child(
                Button::new("nudge-comment", "Comment with this nudge")
                    .compact(true)
                    .icon(Icon::Comment)
                    .variant(ButtonVariant::Primary)
                    .disabled(!bar.nudged)
                    .tooltip(bar.comment_title)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_active(cx, |workbench, session| {
                            // A refusal is said as a notice.
                            workbench.comment_with_nudge(session).ok();
                        });
                    })),
            )
            .into_any_element()
    }

    /// How to attach an agent: the CLI and the skill, each found or with the
    /// command that installs it, the prompt to paste and where this
    /// editor's door is. The Editor never starts an agent itself.
    pub(crate) fn connect_card(
        &self,
        card: Option<&ConnectCard>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card = card?;
        let t = &TOKENS;
        let door = if card.door.is_empty() {
            column().children(card.door_closed.map(Label::warning))
        } else {
            column()
                .gap(px(2.0))
                .children(card.door.iter().map(|(label, value)| {
                    row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_none()
                                .w(px(110.0))
                                .text_color(t.text_dim)
                                .child(*label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(t.text_secondary)
                                .child(value.clone()),
                        )
                }))
        };
        let connected =
            row()
                .gap(px(6.0))
                .items_center()
                .child(div().flex_none().size(px(7.0)).rounded_full().bg(
                    if card.connected.is_some() {
                        t.ok
                    } else {
                        t.text_dim
                    },
                ))
                .child(Label::new(
                    card.connected
                        .clone()
                        .unwrap_or_else(|| card.not_connected.clone()),
                ));
        let close = card.close;
        let modal = Modal::new("connect-card", card.title)
            .wide(true)
            .on_close(cx.listener(|this, _, _, cx| {
                this.act(cx, catchlight_editor_workbench::Workbench::close_connect);
            }))
            .child(
                column()
                    .gap(px(14.0))
                    .w_full()
                    .child(Label::new(card.text.clone()))
                    .child(connected)
                    .child(cli_step(&card.cli, cx))
                    .child(copy_block("connect prompt", &card.prompt, cx))
                    .child(skill_option(&card.skill, cx))
                    .children(card.preferences.as_ref().map(|preferences| {
                        column()
                            .gap(px(4.0))
                            .child(
                                Label::new(preferences.heading)
                                    .small(true)
                                    .color(t.text_dim),
                            )
                            .child(
                                div()
                                    .p(px(8.0))
                                    .rounded(t.radius)
                                    .bg(t.well)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_size(px(12.0))
                                    .text_color(if preferences.text.is_empty() {
                                        t.text_dim
                                    } else {
                                        t.text
                                    })
                                    .child(if preferences.text.is_empty() {
                                        preferences.empty.to_owned()
                                    } else {
                                        preferences.text.clone()
                                    }),
                            )
                            .child(Label::hint(preferences.hint).small(true))
                    }))
                    .child(
                        column()
                            .gap(px(4.0))
                            .child(Label::new(card.door_heading).small(true).color(t.text_dim))
                            .child(door),
                    )
                    .child(Label::hint(card.footnote).small(true)),
            )
            .footer(
                Button::new("connect-close", close)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.act(cx, catchlight_editor_workbench::Workbench::close_connect);
                    })),
            );
        Some(modal.into_any_element())
    }

    /// The window's settings: notifications of rounds, and the manual mode
    /// use with its clear button.
    pub(crate) fn settings_dialog(
        &self,
        settings: Option<&SettingsView>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = settings?;
        let t = &TOKENS;
        let usage = &settings.usage;
        let projects = column()
            .gap(px(2.0))
            .children(usage.projects.iter().map(|project| {
                row()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_none()
                            .w(px(150.0))
                            .text_color(t.text_secondary)
                            .child(project.title.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(t.text_dim)
                            .child(project.counted.clone()),
                    )
            }));
        let modal = Modal::new("settings", settings.title)
            .on_close(cx.listener(|this, _, _, cx| {
                this.act(cx, catchlight_editor_workbench::Workbench::close_settings);
            }))
            .child(
                column()
                    .gap(px(16.0))
                    .w_full()
                    .child(
                        column()
                            .gap(px(4.0))
                            .child(
                                Toggle::new("notify-rounds", settings.notify.label)
                                    .on(settings.notify.on)
                                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                                        let on = *on;
                                        this.act(cx, |workbench| {
                                            workbench.set_round_notifications(on);
                                        });
                                    })),
                            )
                            .child(Label::hint(settings.notify.hint).small(true)),
                    )
                    .child(
                        column()
                            .gap(px(6.0))
                            .child(Label::new(usage.heading).small(true).color(t.text_dim))
                            .child(
                                row()
                                    .gap(px(8.0))
                                    .items_start()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Label::new(usage.summary.clone())),
                                    )
                                    .child(
                                        Button::new("usage-clear", usage.clear)
                                            .compact(true)
                                            .disabled(!usage.can_clear)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.act(
                                                    cx,
                                                    catchlight_editor_workbench::Workbench::clear_usage,
                                                );
                                            })),
                                    ),
                            )
                            .children(
                                usage
                                    .kinds
                                    .clone()
                                    .map(|kinds| Label::hint(kinds).small(true)),
                            )
                            .child(projects)
                            .child(Label::hint(usage.note.clone()).small(true)),
                    ),
            )
            .footer(
                Button::new("settings-close", settings.close)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.act(cx, catchlight_editor_workbench::Workbench::close_settings);
                    })),
            );
        Some(modal.into_any_element())
    }
}

/// A chip that drags onto another to compare the two, `side` against the
/// one it lands on.
fn comparable(
    chip: catchlight_ui::gpui::Stateful<catchlight_ui::gpui::Div>,
    side: Side,
    label: SharedString,
    cx: &mut Context<Shell>,
) -> catchlight_ui::gpui::Stateful<catchlight_ui::gpui::Div> {
    chip.on_drag(DraggedRound(side), move |_, _, _, cx| {
        cx.new(|_| Ghost(label.clone()))
    })
    .drag_over::<DraggedRound>(|style, _, _, _| {
        style.border_color(TOKENS.accent).bg(TOKENS.accent_soft)
    })
    .on_drop(cx.listener(move |this, dragged: &DraggedRound, _, cx| {
        if dragged.0 != side {
            this.on_active(cx, |workbench, session| {
                workbench.compare_from_strip(session, dragged.0, side).ok();
            });
        }
    }))
}

/// One version in the rounds strip: who saved it, a tick on the accepted
/// one, and the letter of the compare side it is.
fn round_chip(
    id: impl Into<ElementId>,
    label: SharedString,
    title: SharedString,
    agent: bool,
    accepted: bool,
    selected: bool,
    side: Option<Which>,
) -> catchlight_ui::gpui::Stateful<catchlight_ui::gpui::Div> {
    let t = &TOKENS;
    row()
        .id(id.into())
        .flex_none()
        .gap(px(3.0))
        .h(px(24.0))
        .px(px(7.0))
        .rounded(t.radius)
        .border_1()
        .border_color(if selected { t.accent } else { t.border })
        .bg(if selected { t.accent_soft } else { t.well })
        .text_size(px(11.5))
        .text_color(if selected { t.text } else { t.text_secondary })
        .cursor_pointer()
        .hover(|style| style.bg(TOKENS.row_hover))
        .tooltip(tooltip(title))
        .when(agent, |chip| {
            chip.child(Icon::Spark.sized(px(11.0)).text_color(t.agent))
        })
        .child(label)
        .when(accepted, |chip| {
            chip.child(Icon::Check.sized(px(11.0)).text_color(t.ok))
        })
        .when_some(side, |chip, side| {
            chip.child(
                div()
                    .px(px(3.0))
                    .bg(t.accent)
                    .text_color(t.surface)
                    .text_size(px(10.0))
                    .child(side.letter()),
            )
        })
}

/// Where the CLI is, or the command that installs it.
fn cli_step(step: &CliStep, cx: &mut Context<Shell>) -> AnyElement {
    let t = &TOKENS;
    let mut column = column()
        .gap(px(4.0))
        .child(Label::new(step.heading).small(true).color(t.text_dim))
        .children(step.done.as_ref().map(|done| {
            row()
                .gap(px(6.0))
                .items_center()
                .child(Icon::Check.sized(px(12.0)).text_color(t.ok))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(t.text_secondary)
                        .child(done.clone()),
                )
        }))
        .children(step.missing.map(Label::warning));
    if let Some(copy) = &step.copy {
        column = column.child(copy_block("connect cli", copy, cx));
    }
    column
        .children(step.hint.clone().map(|hint| Label::hint(hint).small(true)))
        .into_any_element()
}

/// The skill, on one quiet line that unfolds its install command.
fn skill_option(skill: &SkillOption, cx: &mut Context<Shell>) -> AnyElement {
    let t = &TOKENS;
    let line = div()
        .id("connect-skill-toggle")
        .cursor_pointer()
        .child(
            row()
                .gap(px(6.0))
                .items_center()
                .child(
                    if skill.open {
                        Icon::Down
                    } else {
                        Icon::Chevron
                    }
                    .sized(px(12.0))
                    .text_color(t.text_dim),
                )
                .child(Label::new(skill.label).small(true).color(t.text_dim)),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.act(
                cx,
                catchlight_editor_workbench::Workbench::toggle_connect_skill,
            );
        }));
    let mut column = column().gap(px(6.0)).child(line);
    if skill.open {
        column = column
            .children(
                skill
                    .installed
                    .clone()
                    .map(|installed| Label::new(installed).small(true).color(t.text_secondary)),
            )
            .child(copy_block("connect skill", &skill.install, cx))
            .child(Label::hint(skill.hint.clone()).small(true));
    }
    column.into_any_element()
}

/// A block of text to copy, under its heading, with a copy button.
fn copy_block(key: &'static str, block: &CopyBlock, cx: &mut Context<Shell>) -> AnyElement {
    let t = &TOKENS;
    let text = block.text.clone();
    column()
        .gap(px(4.0))
        .child(
            Label::new(block.heading.clone())
                .small(true)
                .color(t.text_dim),
        )
        .child(
            row()
                .gap(px(8.0))
                .items_start()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .p(px(8.0))
                        .rounded(t.radius)
                        .bg(t.well)
                        .border_1()
                        .border_color(t.border)
                        .text_size(px(12.0))
                        .text_color(t.text)
                        .child(block.text.clone()),
                )
                .child(
                    Button::new(key, block.copy)
                        .compact(true)
                        .icon(Icon::Duplicate)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        })),
                ),
        )
        .into_any_element()
}
