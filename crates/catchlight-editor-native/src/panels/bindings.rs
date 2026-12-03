//! The bindings dock: what the selected node's properties do along a
//! driving param, key strips to move keys, the cell grid, and deform
//! authoring (`BindingsPanel` and `DeformPanel` in `posing-panel.tsx`,
//! `binding-grid.tsx`).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use catchlight_editor_protocol::{Interpolate, ParamId, ScalarTarget, SessionId};
use catchlight_editor_workbench::panels::bindings as words;
use catchlight_editor_workbench::Replica;
use catchlight_editor_workbench::panels::bindings::{
    AddBinding, BindingKey, BindingView, BindingsPanel, BindingsView, CellView, DeformField,
    DeformView, KeyStrip,
};
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use catchlight_ui::{
    ScrollArea, ScrollAxis,    alpha,
    Button, ButtonVariant, Disclosure, Icon, IconButton, Label, NumberField, Select, TOKENS,
    TextField, TextFieldState, column, row, tooltip,
};

use super::compose::{
    Acts, KeyDrag, KeyPress, KeyRelease, field, key_track,
};
use super::properties::typed;
use super::official::empty_state;
use crate::bench::Bench;

/// A cell's field, and the text it was last given.
struct Cell {
    state: TextFieldState,
    shown: String,
}

pub struct View {
    bench: Entity<Bench>,
    acts: Acts,
    cells: HashMap<String, Cell>,
    deform_open: bool,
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
            acts: Acts::new(bench.clone(), session),
            // Strips follow the pose, which moves with the puppet.
            _observing: cx.observe(&bench, |_, _, cx| cx.notify()),
            bench,
            cells: HashMap::new(),
            deform_open: false,
        }
    }

    /// The field of one cell, given the cell's text when that changed.
    fn cell_state(
        &mut self,
        key: String,
        cell: &CellView,
        used: &mut HashSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TextFieldState {
        used.insert(key.clone());
        let entry = self.cells.entry(key).or_insert_with(|| Cell {
            state: TextFieldState::new(cell.placeholder, window, cx),
            shown: String::new(),
        });
        if entry.shown != cell.shown {
            entry.state.set_value(cell.shown.clone(), window, cx);
            entry.shown.clone_from(&cell.shown);
        }
        entry.state.clone()
    }
}

/// A param's value in a select.
fn param_value(param: &ParamId) -> SharedString {
    param.to_string().into()
}

fn add_row(add: &AddBinding, inert: bool, acts: &Acts) -> AnyElement {
    let target_value = |target: ScalarTarget| -> SharedString { format!("{target:?}").into() };
    let mut target = Select::new("binding-target")
        .selected(Some(target_value(add.target)))
        .disabled(inert);
    for (choice, label) in &add.targets {
        target = target.option(target_value(*choice), *label);
    }
    let (target_acts, targets) = (acts.clone(), add.targets.clone());
    let target = target.on_change(move |picked: &SharedString, _, cx| {
        let Some(&(choice, _)) = targets.iter().find(|(t, _)| target_value(*t) == *picked) else {
            return;
        };
        target_acts.shown(cx, |replica| replica.set_binding_target(choice));
    });

    let second_value = |second: &Option<ParamId>| -> SharedString {
        second.as_ref().map_or_else(SharedString::default, param_value)
    };
    let mut second = Select::new("binding-second")
        .selected(Some(second_value(&add.second)))
        .disabled(inert);
    for (choice, label) in &add.seconds {
        second = second.option(second_value(choice), label.clone());
    }
    let (second_acts, seconds) = (acts.clone(), add.seconds.clone());
    let second = second.on_change(move |picked: &SharedString, _, cx| {
        let Some((choice, _)) = seconds.iter().find(|(p, _)| second_value(p) == *picked) else {
            return;
        };
        let choice = choice.clone();
        second_acts.shown(cx, |replica| replica.set_binding_second(choice));
    });
    let bind_acts = acts.clone();
    row()
        .gap(px(6.0))
        .my(px(7.0))
        .max_w(px(300.0))
        .child(div().flex_1().min_w_0().child(target))
        .child(div().flex_1().min_w_0().child(second))
        .child(
            Button::new("add-binding", words::BIND)
                .disabled(inert)
                .on_click(move |_, _, cx| {
                    bind_acts.bench(cx, |workbench, session| {
                        workbench.add_binding(session).ok();
                    });
                }),
        )
        .into_any_element()
}

fn head(binding: &BindingView, index: usize, inert: bool, acts: &Acts) -> AnyElement {
    let t = &TOKENS;
    let mut name = row()
        .min_w(px(105.0))
        .gap(px(5.0))
        .child(Label::mono(binding.label).small(false).color(t.accent));
    if let Some(second) = &binding.second_label {
        name = name.child(Label::mono(second.clone()).color(t.accent));
    }
    let mut interpolate = Select::new(("binding-interpolate", index))
        .selected(Some(binding.interpolate.wire_name().into()))
        .disabled(inert);
    for mode in Interpolate::ALL {
        interpolate = interpolate.option(mode.wire_name(), mode.wire_name());
    }
    let (mode_acts, mode_key) = (acts.clone(), binding.key.clone());
    let interpolate = interpolate.on_change(move |picked: &SharedString, _, cx| {
        let Some(mode) = Interpolate::ALL
            .into_iter()
            .find(|mode| mode.wire_name() == picked.as_ref())
        else {
            return;
        };
        let key = mode_key.clone();
        mode_acts.bench(cx, |workbench, session| {
            workbench.set_binding_interpolation(session, &key, mode).ok();
        });
    });
    let (invert_acts, invert_key) = (acts.clone(), binding.key.clone());
    let (delete_acts, delete_key) = (acts.clone(), binding.key.clone());
    row()
        .flex_wrap()
        .gap(px(6.0))
        .my(px(7.0))
        .child(name)
        .child(
            div()
                .ml_auto()
                .w(px(110.0))
                .child(interpolate),
        )
        .child(
            Button::new(("binding-invert", index), words::INVERT)
                .disabled(inert)
                .tooltip(words::INVERT_TITLE)
                .on_click(move |_, _, cx| {
                    let key = invert_key.clone();
                    invert_acts.bench(cx, |workbench, session| {
                        workbench.invert_binding(session, &key).ok();
                    });
                }),
        )
        .child(
            IconButton::new(
                ("binding-delete", index),
                Icon::Close,
                binding.delete_title.clone(),
            )
            .disabled(inert)
            .on_click(move |_, _, cx| {
                let key = delete_key.clone();
                delete_acts.bench(cx, |workbench, session| {
                    workbench.delete_binding(session, &key).ok();
                });
            }),
        )
        .into_any_element()
}

fn strip(
    binding: &BindingKey,
    strip: &KeyStrip,
    id: (usize, usize),
    inert: bool,
    acts: &Acts,
    window: &mut Window,
    cx: &mut Context<View>,
) -> AnyElement {
    let t = &TOKENS;
    let (press_acts, press_key, press_axis) =
        (acts.clone(), binding.clone(), strip.axis.clone());
    let press: KeyPress = Rc::new(move |index, _, cx| {
        let (key, axis) = (press_key.clone(), press_axis.clone());
        press_acts.shown(cx, |replica| replica.begin_key_drag(&key, &axis, index));
    });
    let drag_acts = acts.clone();
    let dragged: KeyDrag = Rc::new(move |at, _, cx| {
        drag_acts.shown(cx, |replica| replica.drag_key(at));
    });
    let release_acts = acts.clone();
    let release: KeyRelease = Rc::new(move |_, cx| {
        release_acts.bench(cx, |workbench, session| {
            workbench.end_key_drag(session).ok();
        });
    });
    let markers = if inert { &[][..] } else { &strip.markers[..] };
    let track = key_track(
        ("binding-keys", id.0 * 2 + id.1),
        markers,
        press,
        Some((dragged, release)),
        window,
        cx,
    );
    let (insert_acts, insert_key, insert_axis) =
        (acts.clone(), binding.clone(), strip.axis.clone());
    let (delete_acts, delete_key, delete_axis) =
        (acts.clone(), binding.clone(), strip.axis.clone());
    let actions = row()
        .gap(px(4.0))
        .child(
            IconButton::new(
                ("key-insert", id.0 * 2 + id.1),
                Icon::Plus,
                words::ADD_KEY_TITLE,
            )
            .disabled(inert || !strip.can_insert)
            .on_click(move |_, _, cx| {
                let (key, axis) = (insert_key.clone(), insert_axis.clone());
                insert_acts.bench(cx, |workbench, session| {
                    workbench.insert_key(session, &key, &axis).ok();
                });
            }),
        )
        .child(
            IconButton::new(
                ("key-delete", id.0 * 2 + id.1),
                Icon::Minus,
                words::DELETE_KEY_TITLE,
            )
            .disabled(inert || !strip.can_delete)
            .on_click(move |_, _, cx| {
                let (key, axis) = (delete_key.clone(), delete_axis.clone());
                delete_acts.bench(cx, |workbench, session| {
                    workbench.delete_key(session, &key, &axis).ok();
                });
            }),
        );
    row()
        .gap(px(10.0))
        .py(px(8.0))
        .border_t_1()
        .border_color(t.border)
        .child(
            div()
                .flex_none()
                .w(px(96.0))
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_size(px(12.0))
                .text_color(t.text_dim)
                .child(strip.name.clone()),
        )
        .child(
            row()
                .flex_1()
                .min_w_0()
                .gap(px(12.0))
                .child(div().flex_1().min_w_0().pt(px(14.0)).child(track))
                .child(actions),
        )
        .into_any_element()
}

impl View {
    #[expect(clippy::too_many_arguments, reason = "a cell needs its binding, place and the view's state")]
    fn cell(
        &mut self,
        binding: &BindingView,
        cell: &CellView,
        id: usize,
        inert: bool,
        used: &mut HashSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &TOKENS;
        let acts = &self.acts;
        let (click_acts, click_key, at) = (acts.clone(), binding.key.clone(), cell.cell);
        let click = move |cx: &mut catchlight_ui::gpui::App| {
            let key = click_key.clone();
            click_acts.bench(cx, |workbench, session| {
                workbench.click_cell(session, &key, at).ok();
            });
        };
        let mut frame = div()
            .id(("binding-cell", id))
            .flex_none()
            .w(px(60.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.accent, 0.0))
            .tooltip(tooltip(cell.title.clone()));
        if cell.authored {
            frame = frame.border_color(alpha(t.accent, 0.267));
        }
        if cell.selected {
            frame = frame.border_color(t.accent).bg(t.accent_soft);
        }
        if cell.read_only {
            // Composed: a deform cell holds a vertex list, so it shows only
            // whether it is set, as the web's read-only input.
            let text = if cell.shown.is_empty() {
                cell.placeholder.to_owned()
            } else {
                cell.shown.clone()
            };
            frame = frame
                .h(t.control_height)
                .flex()
                .items_center()
                .justify_center()
                .bg(if cell.selected { t.accent_soft } else { t.surface })
                .text_size(px(12.0))
                .text_color(if cell.selected { t.accent } else { t.text_dim })
                .child(text);
            if !inert {
                frame = frame.cursor_pointer().on_click(move |_, _, cx| click(cx));
            }
            return frame.into_any_element();
        }
        let key = format!(
            "{:?}|{}|{:?}|{},{}|{}",
            binding.key.target,
            binding.key.param,
            binding.key.param_y,
            cell.cell[0],
            cell.cell[1],
            cell.placeholder
        );
        let state = self.cell_state(key, cell, used, window, cx);
        let (commit_acts, commit_key) = (self.acts.clone(), binding.key.clone());
        let input = TextField::new(&state)
            .disabled(inert)
            .on_commit(move |text: &SharedString, _, cx| {
                let (key, text) = (commit_key.clone(), text.clone());
                commit_acts.bench(cx, |workbench, session| {
                    workbench.commit_cell(session, &key, at, &text).ok();
                });
            });
        if !inert {
            frame = frame.on_mouse_down(MouseButton::Left, move |_, _, cx| click(cx));
        }
        frame.child(input).into_any_element()
    }

    fn binding(
        &mut self,
        binding: &BindingView,
        index: usize,
        inert: bool,
        used: &mut HashSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &TOKENS;
        let acts = self.acts.clone();
        let mut part = column()
            .mt(px(10.0))
            .pt(px(3.0))
            .border_t_1()
            .border_color(t.border)
            .child(head(binding, index, inert, &acts));
        for (axis, entry) in binding.axes.iter().enumerate() {
            part = part.child(strip(&binding.key, entry, (index, axis), inert, &acts, window, cx));
        }
        let mut id = index * 1000;
        // A wide grid scrolls sideways, as the web's rows overflow.
        let mut grid = column().flex_none();
        for cells in &binding.rows {
            let mut line = row().flex_none().gap(px(6.0)).my(px(7.0));
            for cell in cells {
                id += 1;
                line = line.child(self.cell(binding, cell, id, inert, used, window, cx));
            }
            grid = grid.child(line);
        }
        part = part.child(
            ScrollArea::new(("binding-grid", index))
                .axis(ScrollAxis::Horizontal)
                .w_full()
                .child(grid),
        );
        if let Some(actions) = &binding.cell_actions {
            let (reset, unset, copy) = (acts.clone(), acts.clone(), acts);
            part = part.child(
                row()
                    .flex_wrap()
                    .gap(px(6.0))
                    .my(px(7.0))
                    .child(
                        Button::new(("cell-reset", index), words::RESET_CELL)
                            .disabled(inert)
                            .tooltip(words::RESET_CELL_TITLE)
                            .on_click(move |_, _, cx| {
                                reset.bench(cx, |workbench, session| {
                                    workbench.reset_cell(session).ok();
                                });
                            }),
                    )
                    .child(
                        Button::new(("cell-unset", index), words::UNSET_CELL)
                            .disabled(inert)
                            .tooltip(words::UNSET_CELL_TITLE)
                            .on_click(move |_, _, cx| {
                                unset.bench(cx, |workbench, session| {
                                    workbench.unset_cell(session).ok();
                                });
                            }),
                    )
                    .child(
                        Button::new(("cell-copy", index), actions.copy_label)
                            .selected(actions.copy_armed)
                            .disabled(inert)
                            .tooltip(words::COPY_CELL_TITLE)
                            .on_click(move |_, _, cx| {
                                copy.shown(cx, Replica::toggle_cell_copy);
                            }),
                    ),
            );
        }
        part.into_any_element()
    }

    fn deform(&self, deform: &DeformView, inert: bool, cx: &Context<Self>) -> AnyElement {
        let acts = &self.acts;
        let number = |id: &'static str, label: &'static str, value: f32, which: DeformField| {
            let acts = acts.clone();
            NumberField::new(id, label, f64::from(value))
                .disabled(inert)
                .on_commit(move |value: &f64, _, cx| {
                    let text = typed(*value);
                    acts.shown(cx, |replica| replica.commit_deform_number(which, &text));
                })
        };
        let mut key = Select::new("deform-key")
            .selected(Some(deform.key.to_string().into()))
            .disabled(inert);
        for (index, label) in &deform.keys {
            key = key.option(SharedString::from(index.to_string()), label.clone());
        }
        let key_acts = acts.clone();
        let key = key.on_change(move |picked: &SharedString, _, cx| {
            if let Ok(index) = picked.parse::<usize>() {
                key_acts.shown(cx, |replica| replica.choose_deform_key(index));
            }
        });
        let set_acts = acts.clone();
        Disclosure::new("deform", words::DEFORM_HEADING, self.deform_open)
            .on_toggle(cx.listener(|this: &mut Self, open: &bool, _, cx| {
                this.deform_open = *open;
                cx.notify();
            }))
            .child(Label::hint(deform.hint))
            .child(field(
                words::KEY_POSITION_LABEL,
                [div().flex_1().min_w_0().child(key).into_any_element()],
            ))
            .child(field(
                words::MOVE_LABEL,
                [
                    number("deform-x", words::DEFORM_X_LABEL, deform.x, DeformField::X)
                        .prefix(words::X_PREFIX)
                        .into_any_element(),
                    number("deform-y", words::DEFORM_Y_LABEL, deform.y, DeformField::Y)
                        .prefix(words::Y_PREFIX)
                        .into_any_element(),
                ],
            ))
            .child(field(
                words::ROTATE_LABEL,
                [
                    number("deform-rotate", words::DEFORM_ROTATION_LABEL, deform.rotate, DeformField::Rotate)
                        .unit(words::DEGREES_UNIT)
                        .into_any_element(),
                ],
            ))
            .child(field(
                words::SCALE_LABEL,
                [
                    number("deform-scale", words::DEFORM_SCALE_LABEL, deform.scale, DeformField::Scale)
                        .into_any_element(),
                ],
            ))
            .child(
                row().mt(px(6.0)).child(
                    Button::new("set-deform", words::SET_DEFORM_KEY)
                        .variant(ButtonVariant::Primary)
                        .disabled(inert)
                        .on_click(move |_, _, cx| {
                            set_acts.bench(cx, |workbench, session| {
                                workbench.set_deform_key(session).ok();
                            });
                        }),
                ),
            )
            .into_any_element()
    }

    fn panel(
        &mut self,
        panel: &BindingsPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &TOKENS;
        let inert = panel.inert;
        let acts = self.acts.clone();
        let mut param = Select::new("binding-param")
            .selected(Some(param_value(&panel.param)))
            .disabled(inert);
        for (id, name) in &panel.params {
            param = param.option(param_value(id), name.clone());
        }
        let (param_acts, params) = (acts.clone(), panel.params.clone());
        let param = param.on_change(move |picked: &SharedString, _, cx| {
            let Some((id, _)) = params.iter().find(|(id, _)| param_value(id) == *picked) else {
                return;
            };
            let id = id.clone();
            param_acts.shown(cx, |replica| replica.choose_binding_param(id));
        });
        let mut content = column()
            .w_full()
            .max_w(px(760.0))
            .mx_auto()
            .py(px(12.0))
            .px(px(16.0))
            .child(div().max_w(px(300.0)).child(field(
                words::DRIVEN_BY,
                [
                    div().flex_1().min_w_0().child(param).into_any_element(),
                    div()
                        .flex_none()
                        .max_w(px(110.0))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(11.0))
                        .text_color(t.text_dim)
                        .child(panel.node_name.clone())
                        .into_any_element(),
                ],
            )))
            .child(add_row(&panel.add, inert, &acts));
        let mut used = HashSet::new();
        for (index, binding) in panel.bindings.iter().enumerate() {
            content = content.child(self.binding(binding, index, inert, &mut used, window, cx));
        }
        self.cells.retain(|key, _| used.contains(key));
        if let Some(deform) = &panel.deform {
            content = content.child(div().mt(px(12.0)).child(self.deform(deform, inert, cx)));
        }
        content.into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::renders::note("bindings");
        let Some(view) = self
            .bench
            .read(cx)
            .workbench()
            .shown(self.acts.session())
            .map(Replica::bindings_panel)
        else {
            return column();
        };
        match view {
            BindingsView::Empty(empty) => column().w_full().child(empty_state(&empty)),
            BindingsView::Panel(panel) => column().w_full().child(self.panel(&panel, window, cx)),
        }
    }
}
