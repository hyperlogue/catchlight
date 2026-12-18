//! The brief and "How it was made" as dialogs over the window, drawn from
//! the workbench's [`BriefView`] and [`HowView`]. Every word, rule and
//! enabled state is the workbench's; this file only lays them out and hands
//! gestures back.

use catchlight_editor_protocol::CharacterUse;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::brief::{BriefView, HowRow, HowUnit, HowView};
use catchlight_editor_workbench::panels::character_job::Want as Pick;
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Div, ExternalPaths, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Window, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Icon, Label, Modal, Segment, Segmented, TOKENS, TextArea, TextAreaState,
    TextField, TextFieldState, column, row,
};

use crate::files::{self, Want};
use crate::shell::Shell;

/// The brief's fields, kept while it shows.
#[derive(Default)]
pub struct BriefFields {
    words: Option<TextAreaState>,
    budget: Option<TextFieldState>,
}

impl std::fmt::Debug for BriefFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BriefFields").finish_non_exhaustive()
    }
}

const fn use_value(purpose: CharacterUse) -> &'static str {
    purpose.name()
}

fn use_of(value: &str) -> Option<CharacterUse> {
    CharacterUse::ALL.into_iter().find(|u| u.name() == value)
}

fn heading(text: &'static str) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TOKENS.text_secondary)
        .child(text)
}

fn dim(text: impl Into<SharedString>) -> Label {
    Label::new(text).small(true).color(TOKENS.text_dim)
}

/// Who set a setting, in the agent's colour when an agent did.
fn by(by: Option<&String>, agent: bool) -> Option<AnyElement> {
    let by = by?;
    let color = if agent {
        TOKENS.agent
    } else {
        TOKENS.text_secondary
    };
    Some(
        row()
            .gap(px(3.0))
            .flex_none()
            .when(agent, |r| {
                r.child(Icon::Spark.sized(px(11.0)).text_color(color))
            })
            .child(Label::new(by.clone()).small(true).color(color))
            .into_any_element(),
    )
}

fn section() -> Div {
    column()
        .rounded(TOKENS.radius_large)
        .border_1()
        .border_color(TOKENS.border)
        .overflow_hidden()
}

fn line() -> Div {
    row()
        .items_start()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(7.0))
        .border_t_1()
        .border_color(TOKENS.border)
}

impl Shell {
    /// The brief, while it is open.
    pub(crate) fn brief_dialog(
        &mut self,
        view: Option<&BriefView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(view) = view else {
            self.brief_fields = BriefFields::default();
            return None;
        };
        let words = self
            .brief_fields
            .words
            .get_or_insert_with(|| {
                let area = TextAreaState::new(view.words.placeholder, window, cx);
                area.set_value(view.words.text.clone(), window, cx);
                area
            })
            .clone();
        if words.value(cx).as_ref() != view.words.text {
            words.set_value(view.words.text.clone(), window, cx);
        }
        let budget = self
            .brief_fields
            .budget
            .get_or_insert_with(|| TextFieldState::new(view.budget.placeholder, window, cx))
            .clone();
        if budget.value(cx).as_ref() != view.budget.text {
            budget.set_value(view.budget.text.clone(), window, cx);
        }
        let mut body = column()
            .gap(px(16.0))
            .w_full()
            .child(Label::new(view.intro).color(TOKENS.text_secondary))
            .child(self.brief_art(view, cx));
        body = body.child(
            column()
                .gap(px(6.0))
                .child(heading(view.words.heading))
                .child(TextArea::new(&words).rows(2, 5).on_change(cx.listener(
                    |this, text: &SharedString, _, cx| {
                        let text = text.to_string();
                        this.act(cx, |wb| wb.set_brief_words(&text));
                    },
                )))
                .child(dim(view.words.hint)),
        );
        let mut uses = Segmented::new("brief-use");
        for choice in &view.uses {
            uses = uses.segment(Segment::new(use_value(choice.purpose), choice.label));
        }
        if let Some(chosen) = view.uses.iter().find(|u| u.chosen) {
            uses = uses.selected(use_value(chosen.purpose));
        }
        body = body.child(
            column()
                .gap(px(6.0))
                .child(heading(view.uses_heading))
                .child(
                    uses.on_change(cx.listener(|this, value: &SharedString, _, cx| {
                        if let Some(purpose) = use_of(value) {
                            this.act(cx, |wb| wb.choose_brief_use(purpose));
                        }
                    })),
                ),
        );
        let spent = view.budget.spent.clone().map(|spent| {
            Label::new(spent)
                .small(true)
                .color(if view.budget.spent_out {
                    TOKENS.warn
                } else {
                    TOKENS.text_secondary
                })
        });
        body = body.child(
            column()
                .gap(px(6.0))
                .child(heading(view.budget.heading))
                .child(
                    row()
                        .gap(px(10.0))
                        .child(
                            div().w(px(220.0)).flex_none().child(
                                TextField::new(&budget)
                                    .on_escape(|_, _| {})
                                    .compact(true)
                                    .on_change(cx.listener(|this, text: &SharedString, _, cx| {
                                        let text = text.to_string();
                                        this.act(cx, |wb| wb.set_brief_budget(&text));
                                    })),
                            ),
                        )
                        .children(spent),
                )
                .child(dim(view.budget.hint.clone())),
        );
        if let Some(error) = &view.error {
            body = body.child(Label::error(error.clone()));
        }
        let mut submit = Button::new("brief-submit", view.submit.label)
            .variant(ButtonVariant::Primary)
            .disabled(!view.submit.enabled)
            .on_click(cx.listener(|this, _, _, cx| {
                this.act(cx, |wb| drop(wb.submit_brief()));
            }));
        if let Some(reason) = &view.submit.reason {
            submit = submit.tooltip(reason.clone());
        }
        let session = self.bench.read(cx).workbench().brief().session();
        let mut modal = Modal::new("brief", view.title)
            .wide(true)
            .on_close(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_brief)))
            .on_external_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                let paths = dropped.paths().to_vec();
                this.act(cx, |wb| wb.drop_on_brief(paths));
            }))
            .child(body);
        if let Some(subtitle) = &view.subtitle {
            modal = modal.subtitle(format!("· {subtitle}"));
        }
        if let (Some(how), Some(session)) = (view.how, session) {
            modal = modal.footer(Button::new("brief-how", how).on_click(cx.listener(
                move |this, _, _, cx| this.act(cx, |wb| wb.open_how_it_was_made(session)),
            )));
        }
        modal = modal
            .footer(
                Button::new("brief-close", view.close)
                    .on_click(cx.listener(|this, _, _, cx| this.act(cx, Workbench::close_brief))),
            )
            .footer(submit);
        Some(modal.into_any_element())
    }

    fn brief_art(&self, view: &BriefView, cx: &mut Context<Self>) -> Div {
        let art = &view.art;
        let given = art.given.as_ref().map(|given| {
            row()
                .gap(px(8.0))
                .child(Icon::Check.sized(px(13.0)).text_color(TOKENS.ok))
                .child(Label::new(given.clone()))
                .children(art.kind.map(dim))
        });
        let Some(zone) = &art.drop else {
            return column()
                .gap(px(6.0))
                .child(heading(art.heading))
                .children(given)
                .when(art.given.is_none(), |c| {
                    c.child(dim("No art was handed over."))
                });
        };
        let mut buttons = row().gap(px(8.0)).justify_center().pt(px(8.0));
        for (index, choose) in zone.choose.iter().enumerate() {
            let want = match choose.want {
                Pick::File(_) => Want::File,
                Pick::Folder => Want::Folder,
            };
            let dialog = choose.dialog;
            let mut button = Button::new(
                SharedString::from(format!("brief-choose-{index}")),
                choose.label,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                files::pick(&this.bench, want, dialog, cx, |wb, paths| {
                    drop(wb.set_brief_art(paths));
                });
            }));
            if index == 0 && art.given.is_none() {
                button = button.variant(ButtonVariant::Primary);
            }
            buttons = buttons.child(button);
        }
        column().gap(px(6.0)).child(heading(art.heading)).child(
            column()
                .id("brief-drop")
                .items_center()
                .gap(px(4.0))
                .px(px(18.0))
                .py(px(if art.given.is_some() { 18.0 } else { 32.0 }))
                .rounded(px(12.0))
                .bg(TOKENS.well)
                .border_1()
                .border_dashed()
                .border_color(TOKENS.border_strong)
                .drag_over::<ExternalPaths>(|style, _, _, _| {
                    style.border_color(TOKENS.accent).bg(TOKENS.accent_soft)
                })
                .child(Icon::Upload.sized(px(20.0)).text_color(TOKENS.text_dim))
                .children(given)
                .child(
                    div()
                        .pt(px(4.0))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(zone.title),
                )
                .child(dim(zone.text))
                .child(buttons),
        )
    }

    /// "How it was made", while it is open.
    pub(crate) fn how_dialog(
        &self,
        view: Option<&HowView>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = view?;
        let mut body = column()
            .gap(px(14.0))
            .w_full()
            .child(Label::new(view.intro).color(TOKENS.text_secondary));
        if let Some(error) = &view.error {
            body = body.child(Label::error(error.clone()));
        }
        if view.loading {
            body = body.child(dim("Reading the character job…"));
        } else if let Some(empty) = view.empty {
            body = body.child(Label::hint(empty));
        } else if view.error.is_none() {
            body = body
                .child(
                    row()
                        .gap(px(16.0))
                        .child(Label::new(view.spent.clone()))
                        .child(Label::new(view.budget.clone()).color(TOKENS.text_secondary)),
                )
                .child(
                    column()
                        .gap(px(6.0))
                        .child(heading(view.units_heading))
                        .child(
                            view.units
                                .iter()
                                .fold(section(), |list, unit| list.child(how_unit(unit, cx))),
                        ),
                )
                .child(
                    column()
                        .gap(px(6.0))
                        .child(heading(view.rig_heading))
                        .child(view.rig.iter().fold(section(), |list, setting| {
                            list.child(how_row(setting, false))
                        })),
                );
            let toggle = view.tunings_toggle.clone().map(|label| {
                let all = label.starts_with("Show all");
                Button::new("how-tunings", label)
                    .compact(true)
                    .variant(ButtonVariant::Text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |wb| wb.show_all_tunings(all));
                    }))
            });
            let tunings = if view.tunings.is_empty() {
                dim("The rig's own tunings, none changed.").into_any_element()
            } else {
                view.tunings
                    .iter()
                    .fold(section(), |list, tuning| list.child(how_row(tuning, true)))
                    .into_any_element()
            };
            body = body.child(
                column()
                    .gap(px(6.0))
                    .child(
                        row()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(TOKENS.text_secondary)
                                    .child(view.tunings_heading.clone()),
                            )
                            .children(toggle),
                    )
                    .child(tunings),
            );
        }
        let mut modal = Modal::new("how-it-was-made", view.title)
            .wide(true)
            .on_close(cx.listener(|this, _, _, cx| {
                this.act(cx, Workbench::close_how_it_was_made);
            }))
            .child(body);
        if let Some(subtitle) = &view.subtitle {
            modal = modal.subtitle(format!("· {subtitle}"));
        }
        if let Some(change) = view.change {
            modal = modal.footer(Button::new("how-change", change).on_click(
                cx.listener(|this, _, _, cx| this.act(cx, Workbench::change_how_it_was_made)),
            ));
        }
        modal = modal.footer(
            Button::new("how-close", view.close)
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.act(cx, Workbench::close_how_it_was_made);
                })),
        );
        Some(modal.into_any_element())
    }
}

fn how_unit(unit: &HowUnit, cx: &mut Context<Shell>) -> Div {
    let which = unit.unit;
    let toggle = unit.prompt_toggle.map(|label| {
        Button::new(
            SharedString::from(format!("how-prompt-{}", unit.title)),
            label,
        )
        .compact(true)
        .variant(ButtonVariant::Text)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.act(cx, |wb| wb.toggle_whole_prompt(which));
        }))
    });
    line()
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    row()
                        .gap(px(8.0))
                        .child(Label::new(unit.title))
                        .child(dim(unit.asked.clone())),
                )
                .child(
                    Label::new(unit.service.clone())
                        .small(true)
                        .color(TOKENS.text_secondary),
                )
                .child(dim(unit.prompt_label))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(TOKENS.text_secondary)
                        .child(unit.prompt.clone()),
                )
                .children(toggle.map(|toggle| row().child(toggle))),
        )
        .children(by(unit.by.as_ref(), unit.agent))
}

fn how_row(setting: &HowRow, key: bool) -> Div {
    line()
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(if key {
                    Label::mono(setting.label.clone())
                } else {
                    Label::new(setting.label.clone())
                })
                .when(!setting.doc.is_empty(), |c| {
                    c.child(dim(setting.doc.clone()))
                }),
        )
        .child(
            Label::new(setting.value.clone())
                .small(true)
                .color(if setting.changed {
                    TOKENS.accent
                } else {
                    TOKENS.text
                }),
        )
        .children(by(setting.by.as_ref(), setting.agent))
}
