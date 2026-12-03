//! A motion response's settings and a part's vertex slots
//! (`MotionResponsePanel` in `rigging.tsx`, `SlotsPanel` in
//! `model-panels.tsx`).

use catchlight_editor_protocol::ParamId;
use catchlight_editor_workbench::panels::properties as words;
use catchlight_editor_workbench::panels::properties::{
    NodeProperties, ResponseNumber, ResponseView, SlotsView, SourceChoice,
};
use catchlight_ui::gpui::{
    Context, IntoElement, ParentElement as _, SharedString, Styled as _, div, px,
};
use catchlight_ui::{Button, Disclosure, Icon, IconButton, Label, Select, TOKENS, column, row};

use super::{View, number, typed};
use crate::panels::compose::{Acts, clipped, comment_button, field, review_badge};

/// A choice's value in a select: its place in the list.
fn choice_value(index: usize) -> SharedString {
    index.to_string().into()
}

fn source_select(
    id: impl Into<catchlight_ui::gpui::ElementId>,
    choices: &[SourceChoice],
    held: bool,
) -> Select {
    let mut select = Select::new(id).disabled(held);
    for (index, choice) in choices.iter().enumerate() {
        select = select.option(choice_value(index), choice.label.clone());
    }
    select
}

fn commit(acts: &Acts, node: &catchlight_editor_protocol::NodeId, which: ResponseNumber) -> impl Fn(&f64, &mut catchlight_ui::gpui::Window, &mut catchlight_ui::gpui::App) + 'static {
    let (acts, node) = (acts.clone(), node.clone());
    move |value: &f64, _, cx| {
        let (node, text) = (node.clone(), typed(*value));
        acts.bench(cx, |workbench, session| {
            workbench
                .commit_response_number(session, node, which, &text)
                .ok();
        });
    }
}

pub(super) fn response(
    view: &View,
    response: &ResponseView,
    node: &NodeProperties,
    cx: &Context<View>,
) -> Disclosure {
    let held = node.inert;
    let acts = &view.acts;
    let id = &node.node;
    let mut section = view
        .disclosure("response", words::RESPONSE_HEADING, true, cx)
        .child(field(
            words::PERIOD_LABEL,
            [
                number("response-period", words::PERIOD_LABEL, response.period_s, response.rule, held)
                    .unit(words::PERIOD_UNIT)
                    .on_commit(commit(acts, id, ResponseNumber::Period))
                    .into_any_element(),
            ],
        ))
        .child(field(
            words::DAMPING_LABEL,
            [number(
                "response-damping",
                words::DAMPING_LABEL,
                response.damping_ratio,
                response.rule,
                held,
            )
            .on_commit(commit(acts, id, ResponseNumber::DampingRatio))
            .into_any_element()],
        ));

    let output_value = |output: &Option<ParamId>| -> SharedString {
        output
            .as_ref()
            .map_or_else(SharedString::default, |p| p.to_string().into())
    };
    let mut output = Select::new("response-output")
        .selected(Some(output_value(&response.output)))
        .disabled(held);
    for (param, label) in &response.outputs {
        output = output.option(output_value(param), label.clone());
    }
    let (output_acts, output_node, outputs) =
        (acts.clone(), id.clone(), response.outputs.clone());
    let output = output.on_change(move |picked: &SharedString, _, cx| {
        let Some((param, _)) = outputs.iter().find(|(p, _)| output_value(p) == *picked) else {
            return;
        };
        let (node, param) = (output_node.clone(), param.clone());
        output_acts.bench(cx, |workbench, session| {
            workbench.set_response_output(session, node, param).ok();
        });
    });
    section = section.child(field(words::OUTPUT_LABEL, [div().flex_1().min_w_0().child(output).into_any_element()]));

    for (index, input) in response.inputs.iter().enumerate() {
        let chosen = input.chosen;
        let (source_acts, source_node, choices) =
            (acts.clone(), id.clone(), response.choices.clone());
        let source = source_select(("response-input", index), &response.choices, held)
            .selected(chosen.map(choice_value))
            .on_change(move |picked: &SharedString, _, cx| {
                let Some(choice) = picked
                    .parse::<usize>()
                    .ok()
                    .and_then(|at| choices.get(at))
                else {
                    return;
                };
                let (node, key) = (source_node.clone(), choice.key.clone());
                source_acts.bench(cx, |workbench, session| {
                    workbench.set_response_source(session, node, index, &key).ok();
                });
            });
        let mut input_part = column()
            .child(field(words::INPUT_LABEL, [div().flex_1().min_w_0().child(source).into_any_element()]))
            .child(field(
                words::GAIN_LABEL,
                [number(
                    ("response-gain", index),
                    input.gain_label.clone(),
                    input.gain,
                    catchlight_editor_workbench::panels::properties::NumberRule::ANY,
                    held,
                )
                .on_commit(commit(acts, id, ResponseNumber::Gain(index)))
                .into_any_element()],
            ));
        if let Some((angle, length)) = input.slot {
            input_part = input_part
                .child(field(
                    words::ANGLE_LABEL,
                    [number(
                        ("response-angle", index),
                        words::PROJECTION_ANGLE_LABEL,
                        angle,
                        catchlight_editor_workbench::panels::properties::NumberRule::ANY,
                        held,
                    )
                    .unit(words::DEGREES_UNIT)
                    .on_commit(commit(acts, id, ResponseNumber::Angle(index)))
                    .into_any_element()],
                ))
                .child(field(
                    words::REFERENCE_LENGTH_LABEL,
                    [number(
                        ("response-length", index),
                        words::REFERENCE_LENGTH_LABEL,
                        length,
                        response.rule,
                        held,
                    )
                    .on_commit(commit(acts, id, ResponseNumber::ReferenceLength(index)))
                    .into_any_element()],
                ));
        }
        let (remove_acts, remove_node) = (acts.clone(), id.clone());
        input_part = input_part.child(
            row().my(px(4.0)).child(
                Button::new(("remove-input", index), words::REMOVE_INPUT)
                    .disabled(held)
                    .on_click(move |_, _, cx| {
                        let node = remove_node.clone();
                        remove_acts.bench(cx, |workbench, session| {
                            workbench.remove_response_input(session, node, index).ok();
                        });
                    }),
            ),
        );
        section = section.child(input_part);
    }

    let (add_acts, add_node, choices) = (acts.clone(), id.clone(), response.choices.clone());
    let add = source_select("add-response-input", &response.choices, held)
        .placeholder(words::ADD_INPUT_PLACEHOLDER)
        .selected(None)
        .on_change(move |picked: &SharedString, _, cx| {
            let Some(choice) = picked.parse::<usize>().ok().and_then(|at| choices.get(at)) else {
                return;
            };
            let (node, key) = (add_node.clone(), choice.key.clone());
            add_acts.bench(cx, |workbench, session| {
                workbench.add_response_input(session, node, &key).ok();
            });
        });
    section.child(div().mt(px(4.0)).child(add))
}

pub(super) fn slots(
    view: &View,
    slots: &SlotsView,
    node: &NodeProperties,
    cx: &Context<View>,
) -> Disclosure {
    let t = &TOKENS;
    let held = node.inert;
    let acts = &view.acts;
    let mut section = view
        .disclosure("slots", words::SLOTS_HEADING, slots.open_by_default, cx)
        .badge(slots.rows.len().to_string())
        .child(Label::hint(slots.hint));
    for (index, slot) in slots.rows.iter().enumerate() {
        let mut line = row()
            .gap(px(5.0))
            .my(px(6.0))
            .child(
                clipped(slot.slot.to_string())
                    .flex_none()
                    .w(px(74.0))
                    .text_size(px(11.0))
                    .text_color(t.text),
            );
        if let Some(badge) = &slot.review {
            line = line.child(review_badge(("slot-review", index), badge, acts));
        }
        line = line.child(comment_button(("slot-comment", index), &slot.comment, acts));
        let (vertex_acts, vertex_node, vertex_slot) =
            (acts.clone(), node.node.clone(), slot.slot.clone());
        line = line.child(
            div().flex_1().min_w(px(42.0)).child(
                number(
                    ("slot-vertex", index),
                    slot.vertex_label.clone(),
                    slot.shown as f32,
                    slot.rule,
                    held,
                )
                .on_commit(move |value: &f64, _, cx| {
                    let (node, slot, text) =
                        (vertex_node.clone(), vertex_slot.clone(), typed(*value));
                    vertex_acts.bench(cx, |workbench, session| {
                        workbench.commit_slot_vertex(session, node, slot, &text).ok();
                    });
                }),
            ),
        );
        let (fill_acts, fill_node, fill_slot) =
            (acts.clone(), node.node.clone(), slot.slot.clone());
        line = match slot.can_fill {
            Some(can_fill) => line.child(
                Button::new(("slot-fill", index), words::FILL_SLOT)
                    .disabled(held || !can_fill)
                    .on_click(move |_, _, cx| {
                        let (node, slot) = (fill_node.clone(), fill_slot.clone());
                        fill_acts.bench(cx, |workbench, session| {
                            workbench.fill_slot(session, node, slot, 0).ok();
                        });
                    }),
            ),
            None => line.child(
                IconButton::new(("slot-clear", index), Icon::Minus, slot.clear_label.clone())
                    .disabled(held)
                    .on_click(move |_, _, cx| {
                        let (node, slot) = (fill_node.clone(), fill_slot.clone());
                        fill_acts.bench(cx, |workbench, session| {
                            workbench.clear_slot(session, node, slot).ok();
                        });
                    }),
            ),
        };
        let (delete_acts, delete_node, delete_slot) =
            (acts.clone(), node.node.clone(), slot.slot.clone());
        line = line.child(
            IconButton::new(("slot-delete", index), Icon::Trash, slot.delete_label.clone())
                .disabled(held)
                .on_click(move |_, _, cx| {
                    let (node, slot) = (delete_node.clone(), delete_slot.clone());
                    delete_acts.bench(cx, |workbench, session| {
                        workbench.delete_slot(session, node, slot).ok();
                    });
                }),
        );
        section = section.child(line);
    }
    let (add_acts, add_node) = (acts.clone(), node.node.clone());
    section.child(
        div().mt(px(8.0)).child(
            Button::new("add-slot", words::ADD_SLOT)
                .icon(Icon::Plus)
                .full_width(true)
                .disabled(held)
                .on_click(move |_, _, cx| {
                    let node = add_node.clone();
                    add_acts.bench(cx, |workbench, session| {
                        workbench.add_slot(session, node).ok();
                    });
                }),
        ),
    )
}
