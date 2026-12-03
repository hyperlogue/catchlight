//! The Model tab: the model's health, the welds that connect its parts, and
//! its extensions.

use std::collections::HashMap;

use catchlight_editor_protocol::{NodeId, SessionId, SlotId};
use catchlight_editor_workbench::panels::model::{
    ADD_EXTENSION, CONNECT_PARTS, CONNECT_TITLE, CONNECTIONS_HEADING, CREATE_WELD, ConnectView,
    EXTENSION_TITLE, EXTENSIONS_HEADING, ExtensionEditor, ExtensionRow, FIRST_PART, Health,
    KEY_LABEL, ModelPanel, NO_REFERENCES, NODES_LABEL, NOT_PAIRED, PARAMS_LABEL, REMOVE_WELD,
    SECOND_PART, TEXTURES_LABEL, WeldRow, Welds,
};
use catchlight_editor_workbench::{Replica, Workbench};
use catchlight_ui::gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use catchlight_ui::{
    Button, ButtonVariant, Card, Disclosure, Icon, IconButton, Label, Modal, NumberField, Select,
    TOKENS, TextArea, TextAreaState, TextField, TextFieldState, column, row,
};

use super::official::{alpha, empty_state, id, small, warning_box};
use crate::bench::Bench;

/// The value `Select` gives "Not paired".
const NOT_PAIRED_VALUE: &str = "";

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    /// The panel's data as of [`Workbench::changes`].
    seen: Option<(u64, ModelPanel)>,
    /// Disclosures the person opened or closed, by key.
    open: HashMap<String, bool>,
    /// The extension open in the editor, by key ("" for a new one), and
    /// the text typed for it until it is saved.
    editing: Option<String>,
    key: TextFieldState,
    value: TextAreaState,
    _observing: Subscription,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _observing: cx.observe(&bench, |_, _, cx| cx.notify()),
            bench,
            session,
            seen: None,
            open: HashMap::new(),
            editing: None,
            key: TextFieldState::new("", window, cx),
            value: TextAreaState::new("", window, cx),
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<ModelPanel> {
        let workbench = self.bench.read(cx).workbench();
        let changes = workbench.changes();
        if let Some((at, data)) = &self.seen
            && *at == changes
        {
            return Some(data.clone());
        }
        let data = workbench.model_panel(self.session)?;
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

    /// A disclosure keyed `key`, open as the person left it or `default`.
    fn disclosure(
        &self,
        key: &str,
        title: impl Into<SharedString>,
        default: bool,
        cx: &mut Context<Self>,
    ) -> Disclosure {
        let open = self.open.get(key).copied().unwrap_or(default);
        let toggled = key.to_owned();
        Disclosure::new(id(format!("disclosure {key}")), title, open).on_toggle(cx.listener(
            move |this, open: &bool, _, cx| {
                this.open.insert(toggled.clone(), *open);
                cx.notify();
            },
        ))
    }

    fn weld(&self, weld: &WeldRow, cx: &mut Context<Self>) -> AnyElement {
        let key = format!("weld {} {}", weld.a, weld.b);
        let pairs: Vec<Div> = weld.pairs.iter().map(|pair| {
            let (a, b, slot) = (weld.a.clone(), weld.b.clone(), pair.a.clone());
            field(
                pair.label.clone(),
                NumberField::new(
                    id(format!("{key} {} weight", pair.a)),
                    pair.weight_label.clone(),
                    f64::from(pair.weight),
                )
                .min(0.0)
                .max(1.0)
                .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                    let session = this.session;
                    let (a, b, slot) = (a.clone(), b.clone(), slot.clone());
                    this.act(cx, |workbench| {
                        workbench
                            .set_weld_weight(session, &a, &b, &slot, *value as f32)
                            .ok();
                    });
                })),
            )
        }).collect();
        let (a, b) = (weld.a.clone(), weld.b.clone());
        self.disclosure(&key, weld.title.clone(), true, cx)
            .children(pairs)
            .child(
                row().mt(px(4.0)).child(
                    Button::new(id(format!("{key} remove")), REMOVE_WELD)
                        .variant(ButtonVariant::Danger)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let session = this.session;
                            let (a, b) = (a.clone(), b.clone());
                            this.act(cx, |workbench| workbench.remove_weld(session, &a, &b).ok());
                        })),
                ),
            )
            .into_any_element()
    }

    fn welds(&self, welds: &Welds, cx: &mut Context<Self>) -> Div {
        column()
            .children(welds.empty.as_ref().map(empty_state))
            .children(welds.rows.iter().map(|weld| self.weld(weld, cx)))
            .child(
                div().mt(px(8.0)).child(
                    Button::new("connect-parts", CONNECT_PARTS)
                        .icon(Icon::Plus)
                        .full_width(true)
                        .disabled(!welds.can_connect)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_replica(cx, |replica| {
                                replica.start_connecting();
                            });
                        })),
                ),
            )
    }

    fn connect_modal(&self, connect: &ConnectView, cx: &mut Context<Self>) -> AnyElement {
        let parts = |select: Select, options: &[catchlight_editor_workbench::panels::model::PartOption]| {
            options.iter().fold(select, |select, part| {
                select.option(part.id.as_str().to_owned(), part.name.clone())
            })
        };
        let first = parts(
            Select::new("weld-first").selected(Some(connect.a.as_str().to_owned().into())),
            &connect.parts,
        )
        .on_change(cx.listener(|this, value: &SharedString, _, cx| {
            let Ok(part) = NodeId::new(value.as_ref()) else {
                return;
            };
            this.on_replica(cx, |replica| {
                replica.connect_first(part).ok();
            });
        }));
        let second = parts(
            Select::new("weld-second").selected(Some(connect.b.as_str().to_owned().into())),
            &connect.second,
        )
        .on_change(cx.listener(|this, value: &SharedString, _, cx| {
            let Ok(part) = NodeId::new(value.as_ref()) else {
                return;
            };
            this.on_replica(cx, |replica| {
                replica.connect_second(part).ok();
            });
        }));
        let pairs = connect.left.iter().map(|choice| {
            let slot = choice.slot.clone();
            let select = choice
                .options
                .iter()
                .fold(
                    Select::new(id(format!("weld pair {}", choice.slot)))
                        .selected(Some(
                            choice
                                .paired
                                .as_ref()
                                .map_or(NOT_PAIRED_VALUE, SlotId::as_str)
                                .to_owned()
                                .into(),
                        ))
                        .option(NOT_PAIRED_VALUE, NOT_PAIRED),
                    |select, option| select.option(option.as_str().to_owned(), option.to_string()),
                )
                .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                    let to = SlotId::new(value.as_ref()).ok();
                    let slot = slot.clone();
                    this.on_replica(cx, |replica| {
                        replica.connect_pair(slot, to).ok();
                    });
                }));
            field(choice.slot.to_string(), select)
        });
        Modal::new("connect-parts", CONNECT_TITLE)
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_replica(cx, Replica::cancel_connecting);
            }))
            .child(
                column()
                    .child(div().mb(px(8.0)).child(Label::hint(connect.hint)))
                    .child(field(FIRST_PART, first))
                    .child(field(SECOND_PART, second))
                    .children(pairs)
                    .children(connect.warning.map(|w| warning_box(w).mt(px(8.0)))),
            )
            .footer(
                Button::new("connect-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.on_replica(cx, Replica::cancel_connecting);
                })),
            )
            .footer(
                Button::new("connect-create", CREATE_WELD)
                    .variant(ButtonVariant::Primary)
                    .disabled(!connect.can_create)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let session = this.session;
                        this.act(cx, |workbench| workbench.create_weld(session).ok());
                    })),
            )
            .into_any_element()
    }

    fn extension(&self, ext: &ExtensionRow, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let key = ext.key.clone();
        let opened = key.clone();
        let deleted = key.clone();
        let open = ext.opens.map(|opens| {
            Button::new(
                id(format!("extension {key} open")),
                opens.label(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let key = opened.clone();
                this.on_replica(cx, |replica| {
                    replica.open_extension(&key);
                });
            }))
        });
        let delete = ext.can_delete.then(|| {
            IconButton::new(
                id(format!("extension {key} delete")),
                Icon::Trash,
                ext.delete_label.clone(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let session = this.session;
                let key = deleted.clone();
                this.act(cx, |workbench| {
                    workbench.delete_extension(session, &key).ok();
                });
            }))
        });
        row()
            .gap(px(8.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(t.border)
            .child(Icon::Code.sized(px(18.0)).text_color(t.text_secondary))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(t.text)
                            .child(ext.key.clone()),
                    )
                    .child(small(ext.description.clone(), t.text_dim)),
            )
            .children(open)
            .children(delete)
            .into_any_element()
    }

    fn extension_modal(
        &mut self,
        editor: &ExtensionEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.editing.as_deref() != Some(editor.key.as_str()) {
            self.key = TextFieldState::new(editor.key_placeholder, window, cx);
            self.key.set_value(editor.key.clone(), window, cx);
            self.value.set_value(editor.value.clone(), window, cx);
            self.editing = Some(editor.key.clone());
        }
        let t = &TOKENS;
        let mut body = column()
            .gap(px(6.0))
            .child(label(KEY_LABEL))
            .child(TextField::new(&self.key).disabled(!editor.key_editable));
        if let Some(maintained) = &editor.maintained {
            let refs: Vec<AnyElement> = if maintained.refs.is_empty() {
                vec![Label::hint(NO_REFERENCES).into_any_element()]
            } else {
                maintained
                    .refs
                    .iter()
                    .map(|r| Label::mono(r.clone()).into_any_element())
                    .collect()
            };
            body = body
                .child(div().mt(px(6.0)).child(Label::hint(maintained.text.clone())))
                .child(
                    column()
                        .id("extension-refs")
                        .max_h(px(160.0))
                        .overflow_y_scroll()
                        .mb(px(10.0))
                        .children(refs),
                );
        }
        body = body
            .child(label(editor.value_label).mt(px(6.0)))
            .child(TextArea::new(&self.value).disabled(editor.read_only))
            .children(editor.problem.clone().map(|p| warning_box(p).mt(px(6.0))));
        let mut modal = Modal::new("extension-editor", EXTENSION_TITLE)
            .on_close(cx.listener(|this, _, _, cx| {
                this.on_replica(cx, Replica::close_extension);
            }))
            .child(body.text_color(t.text))
            .footer(
                Button::new("extension-dismiss", editor.dismiss_label).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.on_replica(cx, Replica::close_extension);
                    },
                )),
            );
        if let Some(save) = editor.save_label {
            modal = modal.footer(
                Button::new("extension-save", save)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let session = this.session;
                        let key = this.key.value(cx);
                        let text = this.value.value(cx);
                        this.act(cx, |workbench| {
                            workbench.save_extension(session, &key, &text).ok();
                        });
                    })),
            );
        }
        modal.into_any_element()
    }
}

/// A labelled field: the label at the web's 70 px, the control after it.
/// Composed here: the library has no labelled field row.
fn field(text: impl Into<SharedString>, control: impl IntoElement) -> Div {
    row()
        .gap(px(8.0))
        .min_h(TOKENS.control_height)
        .my(px(2.0))
        .child(
            div()
                .flex_none()
                .w(px(70.0))
                .text_size(px(12.0))
                .text_color(TOKENS.text_secondary)
                .child(text.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// A form label above its field.
fn label(text: &'static str) -> Div {
    div()
        .text_size(px(12.0))
        .text_color(TOKENS.text_secondary)
        .child(text)
}

fn health(health: &Health) -> Div {
    let t = &TOKENS;
    let stat = |count: usize, what: &'static str| {
        div().flex_1().child(
            Card::new()
                .child(
                    div()
                        .text_size(px(21.0))
                        .font_weight(FontWeight(450.0))
                        .text_color(t.accent)
                        .child(count.to_string()),
                )
                .child(small(what, t.text_dim)),
        )
    };
    let stats = row()
        .gap(px(8.0))
        .mx(px(16.0))
        .my(px(20.0))
        .child(stat(health.nodes, NODES_LABEL))
        .child(stat(health.params, PARAMS_LABEL))
        .child(stat(health.textures, TEXTURES_LABEL));
    let checked = match &health.summary {
        None => row()
            .items_start()
            .gap(px(9.0))
            .mx(px(16.0))
            .mb(px(16.0))
            .p(px(12.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(alpha(t.accent, 0.125))
            .bg(t.accent_soft)
            .child(Icon::Check.sized(px(18.0)).text_color(t.accent))
            .child(
                column()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight(550.0))
                            .text_color(t.text)
                            .child(catchlight_editor_workbench::panels::model::HEALTH_PASSED),
                    )
                    .child(small(
                        catchlight_editor_workbench::panels::model::HEALTH_PASSED_TEXT,
                        t.text_secondary,
                    )),
            ),
        Some(summary) => column()
            .gap(px(8.0))
            .mx(px(16.0))
            .mb(px(16.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .line_height(relative(1.55))
                    .text_color(t.text_dim)
                    .child(summary.clone()),
            )
            .children(health.warnings.iter().map(|w| warning_box(w.clone()))),
    };
    column().child(stats).child(checked)
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(data) = self.data(cx) else {
            return div().into_any_element();
        };
        let connections = self
            .disclosure("connections", CONNECTIONS_HEADING, true, cx)
            .child(self.welds(&data.welds, cx));
        let extensions = self
            .disclosure("extensions", EXTENSIONS_HEADING, false, cx)
            .child(Label::hint(data.extensions.hint))
            .children(
                data.extensions
                    .rows
                    .iter()
                    .map(|row| self.extension(row, cx)),
            )
            .child(
                div().mt(px(8.0)).child(
                    Button::new("add-extension", ADD_EXTENSION)
                        .icon(Icon::Plus)
                        .full_width(true)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_replica(cx, Replica::new_extension);
                        })),
                ),
            );
        let connect = data
            .welds
            .connecting
            .as_ref()
            .map(|connect| self.connect_modal(connect, cx));
        let editor = match &data.extensions.editor {
            Some(editor) => Some(self.extension_modal(editor, window, cx)),
            None => {
                self.editing = None;
                None
            }
        };
        column()
            .child(health(&data.health))
            .child(connections)
            .child(extensions)
            .children(connect)
            .children(editor)
            .into_any_element()
    }
}
