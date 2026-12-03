//! The properties panel: the selected node's inspector, its artwork,
//! masks, mesh, motion response, slots and identity (`properties-panel.tsx`,
//! `inspector.tsx`, the mask and slot parts of `model-panels.tsx`, and
//! `rigging.tsx`).

mod rigging;

use std::collections::HashMap;
use std::rc::Rc;

use catchlight_editor_protocol::{NodeId, SessionId};
use catchlight_editor_workbench::panels::properties::{
    Control, MASK_MODES, MasksView, MeshSummary, NodeProperties, NumberInput, NumberRule,
    PropertiesView, Row, Section,
};
use catchlight_editor_workbench::{Mode, NoticeLevel};
use catchlight_ui::gpui::{
    AnyElement, App, Context, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px, relative,
};
use catchlight_ui::{Field, 
    Button, Checkbox, Disclosure, Icon, IconButton, Label, NumberField, Select, TOKENS, TextField,
    TextFieldState, column, number_group, row,
};

use super::compose::{
    Acts, DISABLED_OPACITY, clipped, comment_button, field,
};
use super::official::empty_state;
use crate::bench::Bench;
use crate::controls::icon;

pub struct View {
    bench: Entity<Bench>,
    acts: Acts,
    /// The view data and the workbench changes it was read at.
    shown: Option<(u64, Rc<PropertiesView>)>,
    /// The node the UI state below belongs to.
    node: Option<NodeId>,
    name: TextFieldState,
    /// The name the field last showed from the model.
    named: String,
    /// Sections the person opened or closed on this node.
    open: HashMap<&'static str, bool>,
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
            acts: Acts::new(bench.clone(), session),
            _observing: cx.observe(&bench, |this: &mut Self, bench, cx| {
                let changes = bench.read(cx).workbench().changes();
                if this.shown.as_ref().is_none_or(|(at, _)| *at != changes) {
                    cx.notify();
                }
            }),
            bench,
            shown: None,
            node: None,
            name: TextFieldState::new("Name", window, cx),
            named: String::new(),
            open: HashMap::new(),
        }
    }

    fn view(&mut self, cx: &Context<Self>) -> Option<Rc<PropertiesView>> {
        let workbench = self.bench.read(cx).workbench();
        let changes = workbench.changes();
        if let Some((at, view)) = &self.shown
            && *at == changes
        {
            return Some(view.clone());
        }
        let view = Rc::new(workbench.shown(self.acts.session())?.properties_panel());
        self.shown = Some((changes, view.clone()));
        Some(view)
    }

    /// Starts the UI state afresh on another node, and shows the model's
    /// name unless the person is typing one.
    fn follow(&mut self, node: &NodeProperties, window: &mut Window, cx: &mut App) {
        if self.node.as_ref() != Some(&node.node) {
            self.node = Some(node.node.clone());
            self.open.clear();
            self.named.clear();
        }
        if self.named != node.name {
            self.named.clone_from(&node.name);
            self.name.set_value(node.name.clone(), window, cx);
        }
    }

    fn disclosure(
        &self,
        key: &'static str,
        title: &'static str,
        default: bool,
        cx: &Context<Self>,
    ) -> Disclosure {
        let open = self.open.get(key).copied().unwrap_or(default);
        Disclosure::new(key, title, open).on_toggle(cx.listener(
            move |this: &mut Self, open: &bool, _, cx| {
                this.open.insert(key, *open);
                cx.notify();
            },
        ))
    }
}

/// A number field for one of the inspector's inputs.
pub(super) fn number(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: f32,
    rule: NumberRule,
    held: bool,
) -> NumberField {
    let mut field = NumberField::new(id, label, f64::from(value))
        .integer(rule.integer)
        .disabled(held);
    if let Some(min) = rule.min {
        field = field.min(f64::from(min));
    }
    if let Some(max) = rule.max {
        field = field.max(f64::from(max));
    }
    field
}

/// The text a committed number reports to the workbench, which reads it as
/// the person typed it.
pub(super) fn typed(value: f64) -> String {
    value.to_string()
}

fn input_field(input: &NumberInput, node: &NodeId, held: bool, acts: &Acts) -> NumberField {
    let mut field = number(
        SharedString::from(format!("{:?}", input.field)),
        input.label.clone(),
        input.value,
        input.rule,
        held,
    );
    if !input.axis.is_empty() {
        field = field.prefix(input.axis);
    }
    if let Some(unit) = input.unit {
        field = field.unit(unit);
    }
    let (acts, node, which) = (acts.clone(), node.clone(), input.field);
    field.on_commit(move |value: &f64, _, cx| {
        let (node, text) = (node.clone(), typed(*value));
        acts.bench(cx, |workbench, session| {
            workbench.commit_node_number(session, node, which, &text).ok();
        });
    })
}

impl View {
    fn inspector_row(&self, row: &Row, node: &NodeProperties) -> AnyElement {
        let held = node.inert;
        let acts = &self.acts;
        let id = node.node.clone();
        match &row.control {
            Control::Name(_) => {
                let acts = acts.clone();
                let name = TextField::new(&self.name).disabled(held).on_commit(
                    move |text: &SharedString, _, cx| {
                        let (node, text) = (id.clone(), text.clone());
                        acts.bench(cx, |workbench, session| {
                            workbench.commit_node_name(session, node, &text).ok();
                        });
                    },
                );
                field(row.label, [name.into_any_element()]).into_any_element()
            }
            Control::Numbers(inputs) => {
                let fields = inputs
                    .iter()
                    .map(|input| input_field(input, &id, held, acts))
                    .collect::<Vec<_>>();
                if row.wide() {
                    div()
                        .my(px(12.0))
                        .child(Field::new(row.label, number_group(fields)).stacked(true))
                        .into_any_element()
                } else {
                    field(row.label, [number_group(fields).flex_1().into_any_element()])
                        .into_any_element()
                }
            }
            Control::Flag {
                field: flag,
                value,
            } => {
                let (acts, flag) = (acts.clone(), *flag);
                let check = Checkbox::new(SharedString::from(format!("{flag:?}")))
                    .checked(*value)
                    .disabled(held)
                    .on_change(move |checked: &bool, _, cx| {
                        let (node, checked) = (id.clone(), *checked);
                        acts.bench(cx, |workbench, session| {
                            workbench.commit_node_flag(session, node, flag, checked).ok();
                        });
                    });
                field(row.label, [check.into_any_element()]).into_any_element()
            }
            Control::Blend { value, options } => {
                let mut select = Select::new("blend")
                    .selected(Some(value.wire_name().into()))
                    .disabled(held);
                for (mode, label) in options {
                    select = select.option(mode.wire_name(), label.clone());
                }
                let (acts, options) = (acts.clone(), options.clone());
                let select = select.on_change(move |picked: &SharedString, _, cx| {
                    let Some((mode, _)) = options.iter().find(|(m, _)| m.wire_name() == picked.as_ref())
                    else {
                        return;
                    };
                    let (node, mode) = (id.clone(), *mode);
                    acts.bench(cx, |workbench, session| {
                        workbench.commit_blend_mode(session, node, mode).ok();
                    });
                });
                field(row.label, [div().flex_1().min_w_0().child(select).into_any_element()]).into_any_element()
            }
            Control::Texture { value, options } => {
                let key = |texture: &Option<_>| -> SharedString {
                    texture
                        .as_ref()
                        .map_or_else(SharedString::default, |t: &catchlight_editor_protocol::TexId| {
                            t.to_string().into()
                        })
                };
                let mut select = Select::new("texture")
                    .selected(Some(key(value)))
                    .disabled(held);
                for (texture, label) in options {
                    select = select.option(key(texture), label.clone());
                }
                let (acts, options) = (acts.clone(), options.clone());
                let select = select.on_change(move |picked: &SharedString, _, cx| {
                    let Some((texture, _)) = options.iter().find(|(t, _)| key(t) == *picked)
                    else {
                        return;
                    };
                    let (node, texture) = (id.clone(), texture.clone());
                    acts.bench(cx, |workbench, session| {
                        workbench.commit_texture(session, node, texture).ok();
                    });
                });
                field(row.label, [div().flex_1().min_w_0().child(select).into_any_element()]).into_any_element()
            }
        }
    }

    fn section(&self, section: &Section, node: &NodeProperties) -> AnyElement {
        let mut part = column().mt(px(4.0)).mb(px(16.0));
        if let Some(title) = section.title {
            part = part.child(div().mb(px(6.0)).child(Label::heading(title).uppercase(true)));
        }
        part.children(
            section
                .rows
                .iter()
                .map(|row| self.inspector_row(row, node)),
        )
        .into_any_element()
    }

    fn masks(&self, masks: &MasksView, node: &NodeProperties, cx: &Context<Self>) -> Disclosure {
        let t = &TOKENS;
        let held = node.inert;
        let mut section = self
            .disclosure("masks", "Masks", masks.open_by_default, cx)
            .badge(masks.rows.len().to_string());
        for mask in &masks.rows {
            let mut mode = Select::new(("mask-mode", mask.index as usize))
                .selected(Some(mask_value(mask.mode)))
                .disabled(held);
            for (value, label) in MASK_MODES {
                mode = mode.option(mask_value(value), label);
            }
            let (acts, node_id, index) = (self.acts.clone(), node.node.clone(), mask.index);
            let mode = mode.on_change(move |picked: &SharedString, _, cx| {
                let Some((value, _)) = MASK_MODES.iter().find(|(m, _)| mask_value(*m) == *picked)
                else {
                    return;
                };
                let (node, value) = (node_id.clone(), *value);
                acts.bench(cx, |workbench, session| {
                    workbench.set_mask_mode(session, node, index, value).ok();
                });
            });
            let (acts, node_id) = (self.acts.clone(), node.node.clone());
            section = section.child(
                row()
                    .gap(px(5.0))
                    .my(px(6.0))
                    .pb(px(8.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(Icon::Part.sized(px(16.0)).text_color(t.text_dim))
                    .child(
                        clipped(mask.source_name.clone())
                            .text_size(px(12.0))
                            .text_color(t.text),
                    )
                    .child(div().w(px(110.0)).child(mode))
                    .child(
                        IconButton::new(
                            ("remove-mask", mask.index as usize),
                            Icon::Close,
                            mask.remove_label.clone(),
                        )
                        .disabled(held)
                        .on_click(move |_, _, cx| {
                            let node = node_id.clone();
                            acts.bench(cx, |workbench, session| {
                                workbench.remove_mask(session, node, index).ok();
                            });
                        }),
                    ),
            );
        }
        let mut source = Select::new("mask-source")
            .placeholder("Choose a source part…")
            .selected(masks.chosen.as_ref().map(|id| id.to_string().into()))
            .disabled(held);
        for (id, name) in &masks.sources {
            source = source.option(id.to_string(), name.clone());
        }
        let (acts, node_id, sources) = (
            self.acts.clone(),
            node.node.clone(),
            masks.sources.clone(),
        );
        let source = source.on_change(move |picked: &SharedString, _, cx| {
            let chosen = sources
                .iter()
                .find(|(id, _)| id.to_string() == picked.as_ref())
                .map(|(id, _)| id.clone());
            let node = node_id.clone();
            acts.shown(cx, |replica| replica.choose_mask_source(&node, chosen));
        });
        let (acts, node_id) = (self.acts.clone(), node.node.clone());
        section = section.child(
            row()
                .gap(px(5.0))
                .my(px(6.0))
                .child(div().flex_1().min_w_0().child(source))
                .child(
                    IconButton::new("add-mask", Icon::Plus, "Add mask")
                        .disabled(held || !masks.can_add)
                        .on_click(move |_, _, cx| {
                            let node = node_id.clone();
                            acts.bench(cx, |workbench, session| {
                                workbench.add_mask(session, node).ok();
                            });
                        }),
                ),
        );
        if let Some(hint) = masks.hint {
            section = section.child(Label::hint(hint));
        }
        section
    }

    fn mesh(&self, mesh: &MeshSummary, node: &NodeProperties, cx: &Context<Self>) -> Disclosure {
        let t = &TOKENS;
        let metric = |count: u32, what: &'static str| {
            row()
                .gap(px(4.0))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .child(count.to_string()),
                )
                .child(what)
        };
        let mut section = self
            .disclosure("mesh", "Mesh", true, cx)
            .badge(mesh.badge.clone())
            .child(
                row()
                    .gap(px(12.0))
                    .pb(px(10.0))
                    .text_size(px(11.0))
                    .text_color(t.text_dim)
                    .child(metric(mesh.vertices, "vertices"))
                    .child(metric(mesh.triangles, "triangles")),
            );
        if let Some(enabled) = mesh.edit_on_artwork {
            let acts = self.acts.clone();
            section = section.child(
                Button::new("edit-mesh", "Edit mesh on artwork…")
                    .icon(Icon::Mesh)
                    .full_width(true)
                    .disabled(node.inert || !enabled)
                    .on_click(move |_, _, cx| {
                        acts.bench(cx, |workbench, session| {
                            workbench.set_mode(session, Mode::Mesh).ok();
                        });
                    }),
            );
        }
        if let Some(hint) = mesh.hint {
            section = section.child(Label::hint(hint));
        }
        section
    }

    /// Composed: the web's dashed replace-artwork box, which opens the file
    /// dialog.
    fn replace_artwork(&self, node: &NodeProperties) -> AnyElement {
        let t = &TOKENS;
        let mut drop = div()
            .id("replace-artwork")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .mx(px(16.0))
            .mb(px(16.0))
            .p(px(8.0))
            .border_1()
            .border_dashed()
            .border_color(t.border_strong)
            .rounded(t.radius)
            .text_size(px(12.0))
            .text_color(t.text_secondary)
            .child(Icon::Upload.sized(px(18.0)).text_color(t.text_secondary))
            .child("Replace artwork");
        if node.inert {
            return drop.opacity(DISABLED_OPACITY).into_any_element();
        }
        let (acts, id) = (self.acts.clone(), node.node.clone());
        drop = drop
            .cursor_pointer()
            .hover(|style| style.border_color(TOKENS.accent).text_color(TOKENS.accent))
            .on_click(move |_, _, cx| choose_artwork(&acts, id.clone(), cx));
        drop.into_any_element()
    }
}

fn mask_value(mode: catchlight_editor_protocol::MaskMode) -> SharedString {
    MASK_MODES
        .iter()
        .position(|(m, _)| *m == mode)
        .unwrap_or(0)
        .to_string()
        .into()
}

/// Asks for an image file and replaces the part's artwork with it.
fn choose_artwork(acts: &Acts, node: NodeId, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Replace artwork".into()),
    });
    let acts = acts.clone();
    cx.spawn(async move |cx| {
        let chosen = match chosen.await {
            Ok(Ok(chosen)) => chosen,
            Ok(Err(error)) => {
                let text = format!("The file dialog could not open: {error}");
                cx.update(|cx| {
                    acts.bench(cx, |workbench, _| {
                        workbench.notify(NoticeLevel::Error, None, text);
                    });
                });
                return;
            }
            Err(_) => return,
        };
        let Some(file) = chosen.and_then(|paths| paths.into_iter().next()) else {
            return;
        };
        cx.update(|cx| {
            acts.bench(cx, |workbench, session| {
                workbench.replace_artwork(session, node, file).ok();
            });
        });
    })
    .detach();
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &TOKENS;
        let Some(view) = self.view(cx) else {
            return column();
        };
        let node = match &*view {
            PropertiesView::Empty(empty) => {
                self.node = None;
                return column().child(empty_state(empty));
            }
            PropertiesView::Node(node) => node,
        };
        self.follow(node, window, cx);
        let mut panel = column().w_full().pb(px(12.0));
        if let Some(warning) = &node.emptied_warning {
            panel = panel.child(div().m(px(14.0)).child(Label::warning(warning.clone())));
        }
        panel = panel.child(
            row()
                .gap(px(10.0))
                .pt(px(14.0))
                .px(px(14.0))
                .pb(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(32.0))
                        .rounded(px(8.0))
                        .bg(t.accent_soft)
                        .children(icon(node.icon).map(|icon| icon.sized(px(16.0)).text_color(t.accent))),
                )
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(relative(1.3))
                                .text_color(t.text)
                                .child(node.name.clone()),
                        )
                        .child(
                            div()
                                .mt(px(1.0))
                                .text_size(t.font_size_small)
                                .text_color(t.text_dim)
                                .child(node.kind_label),
                        ),
                )
                .child(comment_button("comment-node", &node.comment, &self.acts)),
        );
        panel = panel.child(
            column().px(px(14.0)).children(
                node.inspector
                    .iter()
                    .map(|section| self.section(section, node)),
            ),
        );
        if node.replace_artwork {
            panel = panel.child(self.replace_artwork(node));
        }
        if let Some(masks) = &node.masks {
            panel = panel.child(self.masks(masks, node, cx));
        }
        if let Some(mesh) = &node.mesh {
            panel = panel.child(self.mesh(mesh, node, cx));
        }
        if let Some(response) = &node.motion_response {
            panel = panel.child(rigging::response(self, response, node, cx));
        }
        if let Some(slots) = &node.slots {
            panel = panel.child(rigging::slots(self, slots, node, cx));
        }
        let mut identity = self.disclosure("identity", "Identity", false, cx);
        for (label, value) in &node.identity {
            identity = identity
                .child(Label::hint(*label))
                .child(Label::mono(value.clone()));
        }
        panel.child(identity)
    }
}
