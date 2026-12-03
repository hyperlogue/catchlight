//! The params panel: a card per param to pose it, the new-param form and a
//! param's settings (`ParamsPanel` in `posing-panel.tsx`, `param-slider.tsx`
//! and `param-list.tsx`).

use std::rc::Rc;

use catchlight_editor_protocol::{ParamId, SessionId};
use catchlight_editor_workbench::panels::params as words;
use catchlight_editor_workbench::Replica;
use catchlight_editor_workbench::panels::params::{
    NewParamField, NewParamView, ParamBound, ParamCard, ParamSettings, ParamsView,
};
use catchlight_ui::gpui::{
    AnyElement, App, Context, Edges, Entity, Pixels, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use catchlight_ui::{
    Button, GridSection, Reveal, VirtualScroll, VirtualSections, ButtonVariant, Icon, IconButton, Label, Modal, NumberField, SearchField, Slider,
    TOKENS, TextField, TextFieldState, column, row, tooltip,
};

use super::compose::{
    Acts, KeyPress, clipped, comment_button, field, key_track,
    review_badge, text_button,
};
use super::properties::{number, typed};
use super::official::empty_state;
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    acts: Acts,
    search: TextFieldState,
    /// The new-param form's name, which the form follows as it is typed.
    new_name: TextFieldState,
    new_open: bool,
    /// The name in a param's settings, and the param and name it showed.
    settings_name: TextFieldState,
    settings_for: Option<(ParamId, String)>,
    /// Poses move with every frame a moving puppet draws.
    watch: super::Watch<ParamsView>,
    scroll: VirtualScroll,
    /// The selected param whose card was last brought into view.
    revealed: Option<ParamId>,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = TextFieldState::new(words::PARAM_SEARCH_PLACEHOLDER, window, cx);
        if let Some(replica) = bench.read(cx).workbench().shown(session) {
            search.set_value(replica.params_panel().search, window, cx);
        }
        Self {
            watch: super::Watch::new(session, |workbench, session| {
                workbench.shown(session).map(Replica::params_panel)
            })
            .observe(&bench, cx),
            acts: Acts::new(bench.clone(), session),
            bench,
            search,
            new_name: TextFieldState::new(words::NAME_PLACEHOLDER, window, cx),
            new_open: false,
            settings_name: TextFieldState::new(words::NAME_LABEL, window, cx),
            settings_for: None,
            scroll: VirtualScroll::new(),
            revealed: None,
        }
    }
}

/// A card's height: a line for the name and value, and one more each for a
/// selected card's range and a driven card's driver.
fn card_height(card: &ParamCard) -> Pixels {
    let lines = 1 + usize::from(card.selected) + usize::from(card.driver.is_some());
    #[expect(clippy::cast_precision_loss, reason = "at most three lines")]
    let extra = EXTRA_LINE * (lines - 1) as f32;
    px(30.0 + extra)
}

/// What a selected card's range or a driven card's driver adds.
const EXTRA_LINE: f32 = 16.0;
/// The driven heading's text and hint lines.
const HEADING_LINE: f32 = 15.0;
/// A wide guess at the hint's 11 px characters, so a wrapped hint fits.
const HINT_CHAR: f32 = 6.2;

/// The driven heading's height in `width`: its line, and the hint's lines
/// as they wrap, with the padding of 4 10 2 px and the hint's 2 and 4 px.
fn heading_height(hint: Option<&str>, width: Pixels) -> Pixels {
    let mut height = 4.0 + HEADING_LINE + 2.0;
    if let Some(hint) = hint {
        let inside = (f32::from(width) - 20.0).max(HINT_CHAR);
        #[expect(clippy::cast_precision_loss, reason = "a hint is a sentence")]
        let lines = (hint.chars().count() as f32 * HINT_CHAR / inside).ceil().max(1.0);
        height += 2.0 + HEADING_LINE * lines + 4.0;
    }
    px(height)
}

fn heading(hint: Option<&'static str>) -> AnyElement {
    let t = &TOKENS;
    let mut head = column().pt(px(4.0)).px(px(10.0)).pb(px(2.0)).child(
        div()
            .text_size(px(11.0))
            .line_height(px(HEADING_LINE))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.text_dim)
            .child(words::DRIVEN_HEADING),
    );
    if let Some(hint) = hint {
        head = head.child(
            div()
                .mt(px(2.0))
                .mb(px(4.0))
                .text_size(px(11.0))
                .line_height(px(HEADING_LINE))
                .text_color(t.text_dim)
                .child(hint),
        );
    }
    head.into_any_element()
}

fn card(
    card: &ParamCard,
    index: usize,
    inert: bool,
    acts: &Acts,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = &TOKENS;
    let held = inert || card.held;
    let id = card.param.clone();

    let mut actions = row().gap(px(2.0)).flex_none();
    if let Some(badge) = &card.review {
        actions = actions.child(review_badge(("param-review", index), badge, acts));
    }
    let settings_acts = acts.clone();
    let settings_id = id.clone();
    // The web shows these on a hovered card or one holding the focus, over
    // the end of the name, as its absolutely placed buttons.
    let reveal = Reveal::new(("param-tools", index), window, cx);
    let tools = reveal.build(window, cx, |_, _| {
        row()
        .absolute()
        .right_0()
        .gap(px(2.0))
        .rounded(t.radius)
        .bg(t.surface_raised)
        .child(comment_button(("param-comment", index), &card.comment, acts))
        .child(
            IconButton::new(
                ("param-settings", index),
                Icon::Settings,
                card.settings_label.clone(),
            )
            .compact(true)
            .disabled(inert)
            .on_click(move |_, _, cx| {
                let param = settings_id.clone();
                settings_acts.shown(cx, |replica| replica.open_param_settings(&param));
            }),
        )
    });
    let head = row()
        .relative()
        .flex_grow(2.0)
        .flex_basis(px(0.0))
        .min_w_0()
        .gap(px(2.0))
        .child(
            row()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .min_h(px(24.0))
                .child(Icon::Key.sized(px(13.0)).text_color(t.accent))
                .child(
                    // Beyond the web, which has no title: cut short, many
                    // names read alike.
                    clipped(card.name.clone())
                        .id(("param-name", index))
                        .tooltip(tooltip(card.name.clone()))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text),
                ),
        )
        .child(actions)
        .children(tools);

    let (slide_acts, slide_id) = (acts.clone(), id.clone());
    let slider = Slider::new(
        ("param-slider", index),
        f64::from(card.value),
        f64::from(card.min),
        f64::from(card.max),
    )
    .disabled(held)
    .on_change(move |value: &f64, _, cx| {
        let (param, value) = (slide_id.clone(), *value as f32);
        slide_acts.shown(cx, |replica| {
            replica.slide_param(&param, value);
        });
    });
    let (entry_acts, entry_id) = (acts.clone(), id.clone());
    let entry = number(
        ("param-value", index),
        card.value_label.clone(),
        card.value,
        card.rule,
        held,
    )
    .on_commit(move |value: &f64, _, cx| {
        let (param, text) = (entry_id.clone(), typed(*value));
        entry_acts.shown(cx, |replica| {
            replica.commit_param_value(&param, &text);
        });
    });
    let value_row = row()
        .flex_grow(3.0).flex_basis(px(0.0))
        .min_w_0()
        .gap(px(8.0))
        .child(div().flex_1().min_w_0().child(slider))
        .child(div().flex_none().w(px(54.0)).child(entry));

    let mut body = column()
        .w_full()
        .child(row().gap(px(8.0)).child(head).child(value_row));
    if let Some(driver) = &card.driver {
        let (driver_acts, driver_id) = (acts.clone(), id.clone());
        body = body.child(
            row().mt(px(-4.0)).pb(px(2.0)).child(
                div()
                    .id(("param-driver", index))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .min_w_0()
                    .px(px(4.0))
                    .ml(px(-4.0))
                    .rounded(px(4.0))
                    .text_size(px(10.5))
                    .text_color(t.text_dim)
                    .cursor_pointer()
                    .hover(|style| style.bg(TOKENS.surface_raised))
                    .tooltip(tooltip(driver.title.clone()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        let param = driver_id.clone();
                        driver_acts.bench(cx, |workbench, session| {
                            workbench.select_param_driver(session, &param).ok();
                        });
                    })
                    .child(Icon::Response.sized(px(12.0)).text_color(t.text_dim))
                    .child(words::DRIVEN_BY)
                    .child(
                        clipped(driver.name.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_secondary),
                    ),
            ),
        );
    }
    if card.selected {
        let (reset_acts, reset_id) = (acts.clone(), id.clone());
        body = body.child(
            row()
                .mt(px(-4.0))
                .child(div().flex_grow(2.0).flex_basis(px(0.0)))
                .child(
                    row()
                        .flex_grow(3.0).flex_basis(px(0.0))
                        .justify_between()
                        .pl(px(8.0))
                        .pr(px(62.0))
                        .text_size(px(10.5))
                        .text_color(t.text_dim)
                        .child(card.min_shown.clone())
                        .child(
                            text_button(("param-reset", index), card.reset_label, held, {
                                move |_, cx| {
                                    let param = reset_id.clone();
                                    reset_acts.shown(cx, |replica| {
                                        replica.reset_param(&param);
                                    });
                                }
                            })
                            .tooltip(tooltip(words::RESET_TITLE)),
                        )
                        .child(card.max_shown.clone()),
                ),
        );
    }

    let mut frame = reveal
        .host(div().id(("param-card", index)))
        .h(card_height(card))
        .pl(px(8.0))
        .pr(px(6.0))
        .rounded(t.radius)
        .flex()
        .items_center()
        .child(body);
    frame = if card.selected {
        frame.bg(t.accent_soft)
    } else {
        frame.hover(|style| style.bg(TOKENS.row_hover))
    };
    if !card.selected && !inert {
        let (select_acts, select_id) = (acts.clone(), id);
        frame = frame.on_mouse_down(MouseButton::Left, move |_, _, cx| {
            let param = select_id.clone();
            select_acts.shown(cx, |replica| replica.select_param(Some(param)));
        });
    }
    frame.into_any_element()
}

impl View {
    fn new_param(&mut self, form: Option<&NewParamView>, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(form) = form else {
            self.new_open = false;
            return None;
        };
        if !self.new_open {
            self.new_open = true;
            self.new_name.set_value(form.form.name.clone(), window, cx);
        }
        let acts = &self.acts;
        let bound = |id: &'static str, label: &'static str, value: f32, which: NewParamField| {
            let acts = acts.clone();
            NumberField::new(id, label, f64::from(value)).on_commit(move |value: &f64, _, cx| {
                let text = typed(*value);
                acts.shown(cx, |replica| replica.commit_new_param_number(which, &text));
            })
        };
        let (close_acts, create_acts) = (acts.clone(), acts.clone());
        let mut modal = Modal::new("new-param", words::NEW_PARAM_TITLE)
            .initial_focus(&self.new_name.focus_handle(cx))
            .on_close(move |_, _, cx| close_acts.shown(cx, Replica::close_new_param))
            .child(
                column()
                    .gap(px(6.0))
                    .mb(px(8.0))
                    .child(Label::new(words::NAME_LABEL))
                    .child(TextField::new(&self.new_name).on_change({
                        let acts = acts.clone();
                        move |name: &SharedString, _, cx| {
                            let name = name.to_string();
                            acts.shown(cx, |replica| replica.set_new_param_name(name));
                        }
                    })),
            )
            .child(field(
                words::RANGE_LABEL,
                [
                    div()
                        .flex_1()
                        .child(bound("new-min", words::MINIMUM_LABEL, form.form.min, NewParamField::Min).unit(words::MINIMUM_UNIT))
                        .into_any_element(),
                    div()
                        .flex_1()
                        .child(bound("new-max", words::MAXIMUM_LABEL, form.form.max, NewParamField::Max).unit(words::MAXIMUM_UNIT))
                        .into_any_element(),
                ],
            ))
            .child(field(
                words::DEFAULT_LABEL,
                [number("new-default", words::DEFAULT_VALUE_LABEL, form.form.default, form.default_rule, false)
                    .on_commit({
                        let acts = acts.clone();
                        move |value: &f64, _, cx| {
                            let text = typed(*value);
                            acts.shown(cx, |replica| {
                                replica.commit_new_param_number(NewParamField::Default, &text);
                            });
                        }
                    })
                    .into_any_element()],
            ))
            .child(Label::hint(words::NEW_PARAM_HINT));
        if let Some(problem) = form.problem {
            modal = modal.child(Label::error(problem));
        }
        let cancel_acts = acts.clone();
        modal = modal
            .footer(Button::new("new-cancel", words::CANCEL).on_click(move |_, _, cx| {
                cancel_acts.shown(cx, Replica::close_new_param);
            }))
            .footer(
                Button::new("new-create", words::CREATE_PARAM)
                    .variant(ButtonVariant::Primary)
                    .disabled(!form.can_create)
                    .on_click(move |_, _, cx| {
                        create_acts.bench(cx, |workbench, session| {
                            workbench.create_param(session).ok();
                        });
                    }),
            );
        Some(modal.into_any_element())
    }

    fn settings(
        &mut self,
        settings: Option<&ParamSettings>,
        inert: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(settings) = settings else {
            self.settings_for = None;
            return None;
        };
        let card = &settings.card;
        let shows = (card.param.clone(), card.name.clone());
        if self.settings_for.as_ref() != Some(&shows) {
            self.settings_name.set_value(card.name.clone(), window, cx);
            self.settings_for = Some(shows);
        }
        let acts = &self.acts;
        let param = card.param.clone();
        let bound = |id: &'static str, label: &'static str, value: f32, which: ParamBound| {
            let (acts, param) = (acts.clone(), param.clone());
            NumberField::new(id, label, f64::from(value))
                .disabled(inert)
                .on_commit(move |value: &f64, _, cx| {
                    let (param, text) = (param.clone(), typed(*value));
                    acts.bench(cx, |workbench, session| {
                        workbench.commit_param_bound(session, param, which, &text).ok();
                    });
                })
        };
        let (rename_acts, rename_id) = (acts.clone(), param.clone());
        let name = TextField::new(&self.settings_name)
            .disabled(inert)
            .on_commit(move |text: &SharedString, _, cx| {
                let (param, text) = (rename_id.clone(), text.clone());
                rename_acts.bench(cx, |workbench, session| {
                    workbench.rename_param(session, param, &text).ok();
                });
            });
        let (delete_acts, delete_id) = (acts.clone(), param.clone());
        let (slide_acts, slide_id) = (acts.clone(), param.clone());
        let slider = Slider::new(
            "settings-slider",
            f64::from(card.value),
            f64::from(card.min),
            f64::from(card.max),
        )
        .disabled(inert || card.held)
        .on_change(move |value: &f64, _, cx| {
            let (param, value) = (slide_id.clone(), *value as f32);
            slide_acts.shown(cx, |replica| {
                replica.slide_param(&param, value);
            });
        });
        let values: Vec<f32> = settings.keys.iter().map(|marker| marker.value).collect();
        let (pose_acts, pose_id) = (acts.clone(), param.clone());
        let pose: KeyPress = Rc::new(move |index, _, cx| {
            let Some(value) = values.get(index).copied() else {
                return;
            };
            let param = pose_id.clone();
            pose_acts.shown(cx, |replica| {
                replica.slide_param(&param, value);
            });
        });
        let keys = key_track("settings-keys", &settings.keys, pose, None, window, cx);
        let close_acts = acts.clone();
        let modal = Modal::new("param-settings", words::SETTINGS_TITLE)
            .on_close(move |_, _, cx| close_acts.shown(cx, Replica::close_param_settings))
            .child(field(words::NAME_LABEL, [name.into_any_element()]))
            .child(field(
                words::RANGE_LABEL,
                [
                    div()
                        .flex_1()
                        .child(bound("settings-min", words::MINIMUM_LABEL, card.min, ParamBound::Min).unit(words::MINIMUM_UNIT))
                        .into_any_element(),
                    div()
                        .flex_1()
                        .child(bound("settings-max", words::MAXIMUM_LABEL, card.max, ParamBound::Max).unit(words::MAXIMUM_UNIT))
                        .into_any_element(),
                ],
            ))
            .child(field(
                words::DEFAULT_LABEL,
                [bound("settings-default", words::DEFAULT_VALUE_LABEL, settings.default, ParamBound::Default)
                    .into_any_element()],
            ))
            .child(
                row().mt(px(8.0)).child(
                    Button::new("delete-param", words::DELETE_PARAM)
                        .icon(Icon::Trash)
                        .variant(ButtonVariant::Danger)
                        .disabled(inert)
                        .tooltip(settings.delete_title.clone())
                        .on_click(move |_, _, cx| {
                            let param = delete_id.clone();
                            delete_acts.bench(cx, |workbench, session| {
                                workbench.delete_param(session, param).ok();
                            });
                        }),
                ),
            )
            .child(
                column()
                    .mt(px(20.0))
                    .gap(px(4.0))
                    .child(Label::hint(words::SETTINGS_HINT))
                    .child(slider)
                    .child(div().mt(px(12.0)).mb(px(12.0)).child(keys)),
            );
        Some(modal.into_any_element())
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("params");
        let Some(view) = self.watch.get(&self.bench, cx) else {
            return column();
        };
        let acts = self.acts.clone();
        let inert = view.inert;

        let search = SearchField::new("param-search", &self.search, words::PARAM_SEARCH_LABEL)
            .on_change({
                let acts = acts.clone();
                move |text: &SharedString, _, cx| {
                    let text = text.to_string();
                    acts.shown(cx, |replica| replica.set_param_search(text));
                }
            });
        let new_acts = acts;
        let actions = Button::new("new-param", words::NEW_PARAM)
            .icon(Icon::Plus)
            .disabled(inert)
            .on_click(move |_, _, cx| new_acts.shown(cx, Replica::open_new_param));
        let mut panel = column().size_full().child(
            row()
                .flex_none()
                .justify_between()
                .gap(px(8.0))
                .pt(px(2.0))
                .px(px(10.0))
                .pb(px(8.0))
                .child(div().w(px(190.0)).child(search))
                .child(actions),
        );

        if let Some(held) = view.held {
            panel = panel.child(div().px(px(10.0)).child(Label::hint(held)));
        } else if let Some(empty) = &view.empty {
            panel = panel.child(empty_state(empty));
        } else {
            self.reveal_selected(&view);
            panel = panel.child(div().flex_1().min_h_0().child(self.cards(&view)));
        }
        if let Some(modal) = self.new_param(view.new_param.as_ref(), window, cx) {
            panel = panel.child(modal);
        }
        if let Some(modal) = self.settings(view.settings.as_ref(), inert, window, cx) {
            panel = panel.child(modal);
        }
        panel
    }
}

impl View {
    /// The posed cards, then the driven heading and cards, drawn only as
    /// far as they show. Item indices run on across the sections.
    fn cards(&self, view: &Rc<ParamsView>) -> VirtualSections {
        let posed = view.posed.len();
        let section = |cards: fn(&ParamsView) -> &[ParamCard], from: usize| {
            let (sizes, built, acts) = (view.clone(), view.clone(), self.acts.clone());
            GridSection::items(
                cards(view).len(),
                move |index| card_height(&cards(&sizes)[index]),
                move |index, window, cx| {
                    card(&cards(&built)[index], from + index, built.inert, &acts, window, cx)
                },
            )
            .gap(px(10.0))
            .row_gap(px(1.0))
            .padding(Edges {
                top: px(0.0),
                right: px(8.0),
                bottom: px(10.0),
                left: px(8.0),
            })
        };
        let mut grid = VirtualSections::new("params", px(260.0))
            .section(section(|view| &view.posed, 0))
            .scroll(&self.scroll)
            .size_full();
        if !view.driven.is_empty() {
            let hint = view.driven_hint;
            grid = grid
                .section(GridSection::full(
                    move |width| heading_height(hint, width),
                    move |_, _| heading(hint),
                ))
                .section(section(|view| &view.driven, posed));
        }
        grid
    }

    /// Brings a newly selected param's card into view, wherever it was
    /// selected from.
    fn reveal_selected(&mut self, view: &ParamsView) {
        let posed = view.posed.len();
        let selected = view
            .posed
            .iter()
            .position(|card| card.selected)
            .or_else(|| {
                let driven = view.driven.iter().position(|card| card.selected)?;
                // The heading sits between the sections as one item.
                Some(posed + 1 + driven)
            });
        let param = selected.map(|index| {
            if index < posed {
                view.posed[index].param.clone()
            } else {
                view.driven[index - posed - 1].param.clone()
            }
        });
        if param != self.revealed {
            if let Some(index) = selected {
                self.scroll.scroll_to_item(index);
            }
            self.revealed = param;
        }
    }
}
