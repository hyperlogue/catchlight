//! The Expressions panel: the model's expressions and visemes, each tried
//! at a live weight and authored as a list of settings, with the visemes
//! lip sync needs and the standard visemes.

use catchlight_editor_protocol::{ExpressionGroup, ParamId, SessionId};
use catchlight_editor_workbench::panels::expressions::{
    ADD_EXPRESSION, ADD_MISSING, ADD_SETTING, ADD_STANDARD_VISEMES, ADD_VISEME, CONTINUE,
    DraftView, EXPRESSIONS_HEADING, ExpressionRow, ExpressionsPanel, ExpressionsView,
    LIP_SYNC_HEADING, LipSyncEntry, NAME_LABEL, Naming, STANDARD_NAMES, SettingKind, SettingRow,
    SettingTarget, VISEMES_HEADING, WEIGHT_STEP,
};
use catchlight_editor_workbench::{Replica, Workbench};
use catchlight_ui::gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px, relative,
};
use catchlight_ui::{
    Button, ButtonVariant, Icon, IconButton, Modal, NumberField, Select, Slider, TOKENS,
    TextField, TextFieldState, column, row, tooltip,
};

use super::official::{
    Columns, alpha, extension_warnings, hover_tint, id, small, small_hint, subheading, unread,
    warning_mark,
};
use crate::bench::Bench;

const CONTROL: &str = "control";
const PARAM: &str = "param";

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    /// The panel's data as of [`Workbench::changes`].
    seen: Option<(u64, ExpressionsView)>,
    warnings_open: Option<bool>,
    /// The name being typed in the name step, for the group it names.
    naming: Option<(ExpressionGroup, TextFieldState)>,
    columns: Columns,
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
            warnings_open: None,
            naming: None,
            columns: Columns::default(),
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<ExpressionsView> {
        let workbench = self.bench.read(cx).workbench();
        let changes = workbench.changes();
        if let Some((at, data)) = &self.seen
            && *at == changes
        {
            return Some(data.clone());
        }
        let data = workbench.replica(self.session)?.expressions();
        self.seen = Some((changes, data.clone()));
        Some(data)
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    fn on_replica(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Replica)) {
        let session = self.session;
        self.act(cx, |workbench| {
            if let Some(replica) = workbench.replica_mut(session) {
                action(replica);
            }
        });
    }

    fn name_member(&self, cx: &mut Context<Self>) {
        let Some((_, field)) = &self.naming else {
            return;
        };
        let typed = field.value(cx);
        // A name the group cannot take keeps the step open; its problem
        // shows under the field.
        self.on_replica(cx, |replica| {
            replica.name_member(&typed).ok();
        });
    }

    fn member(&self, member: &ExpressionRow, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let (group, name) = (member.group, member.name.clone());
        let key = format!("{group:?} {name}");
        let weighed = name.clone();
        let slider = Slider::new(
            id(format!("{key} weight")),
            f64::from(member.weight),
            0.0,
            1.0,
        )
        .step(f64::from(WEIGHT_STEP))
        .on_change(cx.listener(move |this, value: &f64, _, cx| {
            let name = weighed.clone();
            this.on_replica(cx, |replica| {
                replica.set_member_weight(group, &name, *value as f32);
            });
        }));
        let (edited, deleted) = (name.clone(), name.clone());
        let mut frame = row()
            .id(id(key.clone()))
            .gap(px(6.0))
            .min_w_0()
            .min_h(px(30.0))
            .pl(px(8.0))
            .pr(px(4.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.warn, 0.0));
        frame = if member.live.is_some() {
            frame.bg(t.accent_soft)
        } else {
            frame.hover(|style| style.bg(hover_tint()))
        };
        if !member.warnings.is_empty() {
            frame = frame.border_color(alpha(t.warn, 0.35));
        }
        frame
            .child(member_name(&key, &name))
            .children(warning_mark(format!("{key} warned"), &member.warnings))
            .child(div().flex_1().min_w(px(60.0)).child(slider))
            .child(
                div()
                    .flex_none()
                    .w(px(30.0))
                    .text_right()
                    .child(small(member.weight_text.clone(), t.text_secondary)),
            )
            .child(
                small(member.settings_text.clone(), t.text_dim)
                    .flex_none()
                    .w(px(62.0))
                    .whitespace_nowrap(),
            )
            .child(
                IconButton::new(
                    id(format!("{key} edit")),
                    Icon::Settings,
                    member.edit_label.clone(),
                )
                .compact(true)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let name = edited.clone();
                    this.on_replica(cx, |replica| {
                        replica.edit_member(group, &name);
                    });
                })),
            )
            .child(
                IconButton::new(
                    id(format!("{key} delete")),
                    Icon::Trash,
                    member.delete_label.clone(),
                )
                .compact(true)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let session = this.session;
                    let name = deleted.clone();
                    this.act(cx, |workbench| {
                        workbench.delete_expression(session, group, &name).ok();
                    });
                })),
            )
            .into_any_element()
    }

    fn lip_sync(&self, data: &ExpressionsPanel, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let entries: Vec<AnyElement> = data
            .lip_sync
            .iter()
            .map(|entry| match entry {
                LipSyncEntry::Present(member) => self.member(member, cx),
                LipSyncEntry::Missing { name, text } => {
                    let added = name.clone();
                    row()
                        .id(id(format!("lip sync {name} missing")))
                        .gap(px(6.0))
                        .min_w_0()
                        .min_h(px(30.0))
                        .pl(px(8.0))
                        .pr(px(4.0))
                        .child(member_name(&format!("lip sync {name}"), name))
                        .child(small(*text, t.warn).flex_1().min_w_0())
                        .child(
                            Button::new(id(format!("lip sync {name} add")), ADD_MISSING).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let name = added.clone();
                                    this.on_replica(cx, |replica| {
                                        replica.add_lip_sync_viseme(&name);
                                    });
                                }),
                            ),
                        )
                        .into_any_element()
                }
            })
            .collect();
        column()
            .mt(px(2.0))
            .mb(px(8.0))
            .pt(px(2.0))
            .px(px(4.0))
            .pb(px(4.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(alpha(t.accent, 0.4))
            .bg(alpha(t.accent, 0.06))
            .child(
                row()
                    .gap(px(5.0))
                    .min_h(px(24.0))
                    .px(px(4.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.accent)
                            .child(LIP_SYNC_HEADING),
                    )
                    .child(
                        div()
                            .id("lip-sync-help")
                            .tooltip(tooltip(data.lip_sync_help))
                            .child(Icon::Help.sized(px(13.0)).text_color(t.text_dim)),
                    ),
            )
            .children(entries)
    }

    fn naming_modal(
        &mut self,
        naming: &Naming,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.naming.as_ref().is_none_or(|(group, _)| *group != naming.group) {
            let field = TextFieldState::new(naming.placeholder, window, cx);
            let focused = field.clone();
            // After the dialog has taken the focus as it opens.
            window.on_next_frame(move |window, cx| focused.focus(window, cx));
            self.naming = Some((naming.group, field));
        }
        let Some((_, field)) = self.naming.clone() else {
            return div().into_any_element();
        };
        let typed = field.value(cx);
        let checked = naming.check(&typed);
        let problem = checked
            .as_ref()
            .err()
            .map(|problem| SharedString::from(problem.to_string()));
        let mut body = column().gap(px(6.0));
        if !naming.standard.is_empty() {
            let chips = naming.standard.iter().map(|name| {
                let picked = name.clone();
                let field = field.clone();
                let chosen = typed.trim() == name.as_str();
                name_choice(name, chosen).on_click(move |_, window, cx| {
                    field.set_value(picked.clone(), window, cx);
                })
            });
            body = body
                .child(field_label(STANDARD_NAMES))
                .child(row().flex_wrap().gap(px(4.0)).mb(px(12.0)).children(chips));
        }
        body = body
            .child(field_label(NAME_LABEL))
            .child(
                div()
                    .id("expression-name")
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "enter" {
                            this.name_member(cx);
                        }
                    }))
                    .child(TextField::new(&field).invalid(problem)),
            )
            .child(small_hint(naming.hint).text_size(px(12.0)));
        Modal::new("expression-naming", naming.title.clone())
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_replica(cx, Replica::cancel_naming);
            }))
            .child(body)
            .footer(
                Button::new("naming-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.on_replica(cx, Replica::cancel_naming);
                })),
            )
            .footer(
                Button::new("naming-continue", CONTINUE)
                    .variant(ButtonVariant::Primary)
                    .disabled(!matches!(checked, Ok(Some(_))))
                    .on_click(cx.listener(|this, _, _, cx| this.name_member(cx))),
            )
            .into_any_element()
    }

    fn setting(&self, draft: &DraftView, setting: &SettingRow, cx: &mut Context<Self>) -> Div {
        let key = setting.key;
        let kind = match setting.target {
            SettingTarget::Control(_) => CONTROL,
            SettingTarget::Param { .. } => PARAM,
        };
        let mut kinds = Select::new(id(format!("setting {key} kind")))
            .selected(Some(kind.into()));
        if draft.control_enabled {
            kinds = kinds.option(CONTROL, SettingKind::Control.label());
        }
        if draft.param_enabled {
            kinds = kinds.option(PARAM, SettingKind::Param.label());
        }
        let kinds = kinds.on_change(cx.listener(move |this, value: &SharedString, _, cx| {
            let kind = if value.as_ref() == CONTROL {
                SettingKind::Control
            } else {
                SettingKind::Param
            };
            this.on_replica(cx, |replica| {
                replica.set_draft_kind(key, kind).ok();
            });
        }));
        let target = match &setting.target {
            SettingTarget::Control(name) => draft
                .controls
                .iter()
                .fold(
                    Select::new(id(format!("setting {key} control")))
                        .selected(Some(name.clone().into())),
                    |select, control| select.option(control.clone(), control.clone()),
                )
                .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                    let name = value.to_string();
                    this.on_replica(cx, |replica| {
                        replica.set_draft_control(key, &name).ok();
                    });
                })),
            SettingTarget::Param {
                param,
                removed,
                label,
            } => {
                let mut select = Select::new(id(format!("setting {key} param")))
                    .selected(Some(param.as_str().to_owned().into()));
                if *removed {
                    select = select.option(param.as_str().to_owned(), label.clone());
                }
                draft
                    .params
                    .iter()
                    .fold(select, |select, option| {
                        select.option(option.id.as_str().to_owned(), option.name.clone())
                    })
                    .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                        let Ok(param) = ParamId::new(value.as_ref()) else {
                            return;
                        };
                        this.on_replica(cx, |replica| {
                            replica.set_draft_param(key, param).ok();
                        });
                    }))
            }
        };
        let mut value = NumberField::new(
            id(format!("setting {key} value")),
            setting.value_label.clone(),
            f64::from(setting.value),
        );
        if let Some((min, max)) = setting.range {
            value = value.min(f64::from(min)).max(f64::from(max));
        }
        let value = value.on_commit(cx.listener(move |this, value: &f64, _, cx| {
            this.on_replica(cx, |replica| {
                replica.set_draft_value(key, *value as f32).ok();
            });
        }));
        row()
            .gap(px(6.0))
            .min_w_0()
            .child(div().flex_none().w(px(104.0)).child(kinds))
            .child(div().flex_1().min_w_0().child(target))
            .child(div().flex_none().w(px(84.0)).child(value))
            .child(
                IconButton::new(
                    id(format!("setting {key} remove")),
                    Icon::Close,
                    setting.remove_label.clone(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.on_replica(cx, |replica| {
                        replica.remove_draft_setting(key).ok();
                    });
                })),
            )
    }

    fn draft_modal(&self, draft: &DraftView, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<Div> = draft
            .rows
            .iter()
            .map(|setting| self.setting(draft, setting, cx))
            .collect();
        Modal::new("expression-draft", draft.title.clone())
            .wide(true)
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_replica(cx, Replica::cancel_draft);
            }))
            .child(
                column()
                    .gap(px(6.0))
                    .child(small_hint(draft.hint).text_size(px(12.0)).mb(px(6.0)))
                    .children(rows)
                    .child(
                        div().mt(px(2.0)).child(
                            Button::new("draft-add", ADD_SETTING)
                                .icon(Icon::Plus)
                                .full_width(true)
                                .disabled(!draft.can_add)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.on_replica(cx, |replica| {
                                        replica.add_draft_setting().ok();
                                    });
                                })),
                        ),
                    )
                    .children(
                        draft
                            .empty_hint
                            .clone()
                            .map(|hint| small_hint(hint).text_size(px(12.0))),
                    ),
            )
            .footer(
                Button::new("draft-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.on_replica(cx, Replica::cancel_draft);
                })),
            )
            .footer(
                Button::new("draft-save", draft.save_label.clone())
                    .variant(ButtonVariant::Primary)
                    .disabled(!draft.can_save)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let session = this.session;
                        this.act(cx, |workbench| workbench.save_draft(session).ok());
                    })),
            )
            .into_any_element()
    }
}

/// A member's name: 12.5 px, medium, cut short with its whole name as the
/// tooltip.
fn member_name(key: &str, name: &str) -> impl IntoElement {
    div()
        .id(id(format!("{key} name")))
        .flex_none()
        .w(px(96.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(TOKENS.text)
        .tooltip(tooltip(name.to_owned()))
        .child(name.to_owned())
}

/// A field's label above it, as the web's `data-catchlight-form-label`.
/// Composed here: the library has no field label.
fn field_label(text: &'static str) -> Div {
    div()
        .text_size(px(12.0))
        .text_color(TOKENS.text_secondary)
        .child(text)
}

/// A standard name offered in the name step, as the web's name choices.
/// Composed here: the library has no outlined pill choice.
fn name_choice(name: &str, chosen: bool) -> catchlight_ui::gpui::Stateful<Div> {
    let t = &TOKENS;
    let pill = div()
        .id(id(format!("name choice {name}")))
        .h(px(24.0))
        .px(px(9.0))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .text_size(px(12.0))
        .line_height(relative(1.0))
        .child(name.to_owned());
    if chosen {
        pill.border_color(t.accent)
            .bg(t.accent_soft)
            .text_color(t.text)
    } else {
        pill.border_color(t.border_strong)
            .text_color(t.text_secondary)
            .hover(|style| style.bg(TOKENS.surface_raised))
    }
}

/// A group's header: its heading, then its buttons at the right.
fn group_header(title: &'static str, buttons: impl IntoIterator<Item = Button>) -> Div {
    row()
        .gap(px(6.0))
        .min_h(px(30.0))
        .child(subheading(title).flex_1())
        .children(buttons)
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(data) = self.data(cx) else {
            return div().into_any_element();
        };
        let data = match data {
            ExpressionsView::Unread(why) => return unread(&why).into_any_element(),
            ExpressionsView::Read(data) => data,
        };
        let warnings = extension_warnings(
            "expressions",
            &data.warnings,
            self.warnings_open,
            cx.listener(|this, open: &bool, _, cx| {
                this.warnings_open = Some(*open);
                cx.notify();
            }),
        );

        let expressions = column()
            .min_w_0()
            .child(group_header(
                EXPRESSIONS_HEADING,
                [Button::new("add-expression", ADD_EXPRESSION)
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_replica(cx, |replica| {
                            replica.start_naming(ExpressionGroup::Expression);
                        });
                    }))],
            ))
            .children(data.expressions.iter().map(|m| self.member(m, cx)))
            .children(
                data.expressions_hint
                    .map(|hint| small_hint(hint).mt(px(4.0)).mb(px(8.0)).mx(px(2.0))),
            );

        let visemes = column()
            .min_w_0()
            .child(group_header(
                VISEMES_HEADING,
                [
                    Button::new("add-standard-visemes", ADD_STANDARD_VISEMES).on_click(
                        cx.listener(|this, _, _, cx| {
                            let session = this.session;
                            this.act(cx, |workbench| {
                                workbench.add_standard_visemes(session).ok();
                            });
                        }),
                    ),
                    Button::new("add-viseme", ADD_VISEME)
                        .icon(Icon::Plus)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_replica(cx, |replica| {
                                replica.start_naming(ExpressionGroup::Viseme);
                            });
                        })),
                ],
            ))
            .children(
                data.report
                    .clone()
                    .map(|report| small_hint(report).mb(px(6.0)).mx(px(2.0))),
            )
            .child(self.lip_sync(&data, cx))
            .children(data.visemes.iter().map(|m| self.member(m, cx)))
            .children(
                data.visemes_hint
                    .map(|hint| small_hint(hint).mt(px(4.0)).mb(px(8.0)).mx(px(2.0))),
            );

        let groups = self
            .columns
            .grid(
                cx.entity().downgrade(),
                px(300.0),
                px(18.0),
                [expressions.into_any_element(), visemes.into_any_element()],
            )
            .gap_x(px(18.0))
            .gap_y(px(4.0));

        let naming = match &data.naming {
            Some(naming) => Some(self.naming_modal(naming, window, cx)),
            None => {
                self.naming = None;
                None
            }
        };
        let draft = data.draft.as_ref().map(|draft| self.draft_modal(draft, cx));

        column()
            .pb(px(10.0))
            .children(warnings)
            .child(div().px(px(10.0)).child(groups))
            .children(naming)
            .children(draft)
            .into_any_element()
    }
}
