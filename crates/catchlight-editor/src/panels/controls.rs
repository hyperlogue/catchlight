//! The Controls panel: the humanoid controls mapped onto params and tried
//! live, then the zones and landmarks a camera frames.

use std::collections::HashMap;

use catchlight_editor_protocol::{ParamId, SessionId};
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::controls::{
    ADD_TO_ZONE, AddKeyProblem, ControlCard, Controls, ControlsView, LANDMARK_KEY_EXAMPLE,
    LANDMARKS_HEADING, LANDMARKS_HINT, LandmarkPart, LandmarkPin, LandmarkRow, MAPPED_ONLY,
    MarkKind, SET_LANDMARK, STOP_LABELS, TRAVEL_LABELS, UNMAPPED, USE_SELECTION, VERTEX_PLACEHOLDER,
    VertexProblem, ZONE_KEY_EXAMPLE, ZONES_HEADING, ZONES_HINT, ZoneRow,
};
use catchlight_editor_workbench::panels::official::NodeChip;
use catchlight_ui::gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use catchlight_ui::{
    Button, Checkbox, Chip, Icon, IconButton, Label, NumberField, Select, Slider, TOKENS,
    TextField, TextFieldState, alpha, auto_columns, column, number_group, row, tooltip,
};

use super::official::{empty_state, extension_warnings, id, unread, warning_mark};
use crate::bench::Bench;

/// The value `Select` gives the "Unmapped" choice.
const UNMAPPED_VALUE: &str = "";

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    /// The panel's data as of [`Workbench::changes`].
    watch: super::Watch<ControlsView>,
    zone_key: TextFieldState,
    landmark_key: TextFieldState,
    /// Why the last key typed was not added, while the field still holds it.
    zone_problem: Option<(AddKeyProblem, SharedString)>,
    landmark_problem: Option<(AddKeyProblem, SharedString)>,
    /// The vertex index typed beside each landmark.
    vertices: HashMap<String, TextFieldState>,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            watch: super::Watch::new(session, read).observe(&bench, cx),
            bench,
            session,
            zone_key: TextFieldState::new(ZONE_KEY_EXAMPLE, window, cx),
            landmark_key: TextFieldState::new(LANDMARK_KEY_EXAMPLE, window, cx),
            zone_problem: None,
            landmark_problem: None,
            vertices: HashMap::new(),
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<ControlsView> {
        self.watch.get(&self.bench, cx).map(|data| (*data).clone())
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    fn on_replica(
        &self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut catchlight_editor_workbench::Replica),
    ) {
        let session = self.session;
        self.act(cx, |workbench| {
            if let Some(replica) = workbench.replica_mut(session) {
                action(replica);
            }
        });
    }

    fn add_key(&mut self, kind: MarkKind, window: &mut Window, cx: &mut Context<Self>) {
        let field = match kind {
            MarkKind::Zone => self.zone_key.clone(),
            MarkKind::Landmark => self.landmark_key.clone(),
        };
        let typed = field.value(cx);
        let session = self.session;
        let added = self.act(cx, |workbench| {
            workbench
                .replica_mut(session)
                .map_or(Ok(()), |replica| replica.add_mark_row(kind, &typed))
        });
        let problem = match added {
            Ok(()) => {
                field.set_value("", window, cx);
                None
            }
            Err(problem) => Some((problem, typed)),
        };
        match kind {
            MarkKind::Zone => self.zone_problem = problem,
            MarkKind::Landmark => self.landmark_problem = problem,
        }
        cx.notify();
    }

    fn card(&self, card: &ControlCard, data: &Controls, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let name = card.name.clone();
        let mut select = Select::new(id(format!("control {name} param")))
            .selected(Some(SharedString::from(
                card.mapping
                    .as_ref()
                    .map_or(UNMAPPED_VALUE, |m| m.param.as_str())
                    .to_owned(),
            )))
            .compact(true)
            .option(UNMAPPED_VALUE, UNMAPPED);
        if let Some(mapping) = card.mapping.as_ref().filter(|m| m.removed) {
            select = select.option(mapping.param.as_str().to_owned(), mapping.label.clone());
        }
        for param in &data.params {
            select = select.option(param.id.as_str().to_owned(), param.name.clone());
        }
        let picked = name.clone();
        let select = select.on_change(cx.listener(move |this, value: &SharedString, _, cx| {
            let param = ParamId::new(value.as_ref()).ok();
            let session = this.session;
            let control = picked.clone();
            this.act(cx, |workbench| {
                workbench.choose_control_param(session, &control, param).ok();
            });
        }));

        let head = row()
            .gap(px(6.0))
            .min_w_0()
            .min_h(px(26.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .opacity(if card.mapping.is_some() { 1.0 } else { 0.7 })
                    .child(Label::mono(name.clone())),
            )
            .children(warning_mark(format!("control {name} warned"), &card.warnings))
            .child(div().flex_none().w(px(130.0)).child(select));

        let live = name.clone();
        let slider = Slider::new(
            id(format!("control {name} live")),
            f64::from(card.slider),
            f64::from(card.range.0),
            f64::from(card.range.1),
        )
        .step(f64::from(
            catchlight_editor_workbench::panels::controls::LIVE_STEP,
        ))
        .disabled(!card.slider_enabled)
        .on_change(cx.listener(move |this, value: &f64, _, cx| {
            let control = live.clone();
            this.on_replica(cx, |replica| {
                replica.set_control(&control, Some(*value as f32));
            });
        }));
        let cleared = name.clone();
        let value_row = row()
            .gap(px(6.0))
            .min_w_0()
            .child(slider)
            .child(
                div()
                    .flex_none()
                    .w(px(34.0))
                    .text_right()
                    .child(Label::new(card.live_text.clone()).small(true).color(t.text_secondary)),
            )
            .child(
                IconButton::new(
                    id(format!("control {name} clear")),
                    Icon::Close,
                    card.clear_live_label.clone(),
                )
                .compact(true)
                .disabled(card.live.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let control = cleared.clone();
                    this.on_replica(cx, |replica| replica.set_control(&control, None));
                })),
            );

        let mut body = column().gap(px(2.0)).min_w_0().child(head).child(value_row);
        if let Some(mapping) = &card.mapping {
            let fields = STOP_LABELS.iter().enumerate().map(|(index, label)| {
                let control = name.clone();
                NumberField::new(
                    id(format!("control {name} stop {index}")),
                    format!("{name} stop at {label}"),
                    f64::from(mapping.stops[index]),
                )
                .prefix(*label)
                .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                    let session = this.session;
                    let control = control.clone();
                    this.act(cx, |workbench| {
                        workbench
                            .set_control_stop(session, &control, index, *value as f32)
                            .ok();
                    });
                }))
            });
            body = body.child(number_group(fields));
            if let Some(travel) = mapping.travel {
                let fields = TRAVEL_LABELS.iter().enumerate().map(|(index, label)| {
                    let control = name.clone();
                    NumberField::new(
                        id(format!("control {name} travel {index}")),
                        format!("{name}: {label}, in {}", travel.unit),
                        f64::from(travel.ends[index]),
                    )
                    .prefix(*label)
                    .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                        let session = this.session;
                        let control = control.clone();
                        this.act(cx, |workbench| {
                            workbench
                                .set_control_travel(session, &control, index, *value as f32)
                                .ok();
                        });
                    }))
                });
                body = body.child(number_group(fields));
            }
        }

        let mut frame = div()
            .id(id(format!("control {name}")))
            .min_w_0()
            .pt(px(4.0))
            .pb(px(6.0))
            .pl(px(8.0))
            .pr(px(6.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.warn, 0.0));
        frame = if card.live.is_some() {
            frame.bg(t.accent_soft)
        } else {
            frame.hover(|style| style.bg(TOKENS.row_hover))
        };
        if !card.warnings.is_empty() {
            frame = frame.border_color(alpha(t.warn, 0.35));
        }
        frame.child(body).into_any_element()
    }

    /// A node named on a row, which selects it.
    fn chip(&self, key: &str, chip: &NodeChip, cx: &mut Context<Self>) -> AnyElement {
        let node = chip.node.clone();
        Chip::new(id(format!("{key} chip")), chip.name.clone())
            .selected(chip.selected)
            .tooltip(chip.node.to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                let session = this.session;
                let node = node.clone();
                this.act(cx, |workbench| {
                    workbench.select(session, Some(node)).ok();
                });
            }))
            .into_any_element()
    }

    fn zone(&self, zone: &ZoneRow, cx: &mut Context<Self>) -> AnyElement {
        let key = zone.key.clone();
        let nodes: Vec<AnyElement> = if zone.marked {
            zone.nodes
                .iter()
                .map(|chip| self.chip(&format!("zone {key} {}", chip.node), chip, cx))
                .collect()
        } else {
            vec![
                Label::new(zone.unmarked_text)
                    .small(true)
                    .color(TOKENS.text_dim)
                    .into_any_element(),
            ]
        };
        let (used, added, cleared) = (key.clone(), key.clone(), key.clone());
        mark_row(
            &format!("zone {key}"),
            &zone.label,
            zone.marked,
            zone.standard,
        )
        .child(
            row()
                .flex_1()
                .flex_wrap()
                .gap(px(4.0))
                .min_w_0()
                .children(nodes),
        )
        .child(
            Button::new(id(format!("zone {key} use")), USE_SELECTION)
                .compact(true)
                .disabled(!zone.can_use_selection)
                .tooltip(zone.use_selection_hint.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let session = this.session;
                    let zone = used.clone();
                    this.act(cx, |workbench| {
                        workbench.mark_zone_with_selection(session, &zone, false).ok();
                    });
                })),
        )
        .child(
            Button::new(id(format!("zone {key} add")), ADD_TO_ZONE)
                .compact(true)
                .disabled(!zone.can_add)
                .tooltip(zone.add_hint.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let session = this.session;
                    let zone = added.clone();
                    this.act(cx, |workbench| {
                        workbench.mark_zone_with_selection(session, &zone, true).ok();
                    });
                })),
        )
        .child(
            IconButton::new(
                id(format!("zone {key} clear")),
                Icon::Close,
                zone.clear_label.clone(),
            )
            .compact(true)
            .disabled(!zone.can_clear)
            .on_click(cx.listener(move |this, _, _, cx| {
                let session = this.session;
                let zone = cleared.clone();
                this.act(cx, |workbench| workbench.clear_zone(session, &zone).ok());
            })),
        )
        .into_any_element()
    }

    fn landmark(
        &mut self,
        landmark: &LandmarkRow,
        part: Option<&LandmarkPart>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = landmark.key.clone();
        let field = self
            .vertices
            .entry(key.clone())
            .or_insert_with(|| TextFieldState::new(VERTEX_PLACEHOLDER, window, cx))
            .clone();
        let typed = field.value(cx);
        let (vertex, hint) = match part {
            Some(part) => (part.vertex(&typed).ok(), part.set_hint(&landmark.label, &typed)),
            None => (None, VertexProblem::NoPart.to_string()),
        };
        let mut pin = row().flex_1().flex_wrap().gap(px(4.0)).min_w_0();
        pin = match &landmark.pin {
            LandmarkPin::Pinned { part: chip, slot, .. } => pin
                .child(self.chip(&format!("landmark {key}"), chip, cx))
                .child(
                    div()
                        .id(id(format!("landmark {key} vertex")))
                        .tooltip(tooltip(slot.clone()))
                        .child(Label::new(landmark.pin.text()).small(true).color(TOKENS.text_dim)),
                ),
            _ => pin.child(Label::new(landmark.pin.text()).small(true).color(TOKENS.text_dim)),
        };
        let (set, cleared) = (key.clone(), key.clone());
        let on_set = cx.listener(move |this, _, _, cx| {
            let Some(vertex) = vertex else { return };
            let session = this.session;
            let landmark = set.clone();
            this.act(cx, |workbench| {
                workbench.mark_landmark(session, &landmark, vertex).ok();
            });
        });
        mark_row(
            &format!("landmark {key}"),
            &landmark.label,
            landmark.pin != LandmarkPin::NotMarked,
            landmark.standard,
        )
        .child(pin)
        .child(
            div()
                .flex_none()
                .w(px(64.0))
                .child(TextField::new(&field).compact(true).disabled(part.is_none())),
        )
        .child(
            Button::new(id(format!("landmark {key} set")), SET_LANDMARK)
                .compact(true)
                .disabled(vertex.is_none())
                .tooltip(hint)
                .on_click(on_set),
        )
        .child(
            IconButton::new(
                id(format!("landmark {key} clear")),
                Icon::Close,
                landmark.clear_label.clone(),
            )
            .compact(true)
            .disabled(!landmark.can_clear)
            .on_click(cx.listener(move |this, _, _, cx| {
                let session = this.session;
                let landmark = cleared.clone();
                this.act(cx, |workbench| {
                    workbench.clear_landmark(session, &landmark).ok();
                });
            })),
        )
        .into_any_element()
    }

    fn add_key_row(&self, kind: MarkKind, cx: &mut Context<Self>) -> Div {
        let (field, problem, what) = match kind {
            MarkKind::Zone => (&self.zone_key, &self.zone_problem, "zone"),
            MarkKind::Landmark => (&self.landmark_key, &self.landmark_problem, "landmark"),
        };
        let typed = field.value(cx);
        // A problem shows until the text it was about changes.
        let problem = problem
            .as_ref()
            .filter(|(_, at)| *at == typed)
            .map(|(problem, _)| SharedString::from(problem.to_string()));
        row()
            .items_start()
            .gap(px(6.0))
            .pt(px(4.0))
            .pl(px(8.0))
            .pr(px(4.0))
            .child(
                div()
                    .id(id(format!("{what} key")))
                    .flex_1()
                    .min_w_0()
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" {
                            this.add_key(kind, window, cx);
                        }
                    }))
                    .child(TextField::new(field).compact(true).invalid(problem)),
            )
            .child(
                Button::new(id(format!("{what} add key")), kind.add_label()).compact(true).on_click(
                    cx.listener(move |this, _, window, cx| this.add_key(kind, window, cx)),
                ),
            )
    }
}

/// A section's hint under its heading.
fn hint(text: &'static str) -> Div {
    div()
        .mt(px(4.0))
        .mb(px(6.0))
        .mx(px(2.0))
        .child(Label::hint(text).small(true))
}

/// A zone's or landmark's row: its name, then what the caller adds.
fn mark_row(key: &str, label: &str, marked: bool, standard: bool) -> catchlight_ui::gpui::Stateful<Div> {
    let t = &TOKENS;
    let mut name = div()
        .text_size(px(12.0))
        .text_color(if marked { t.text } else { t.text_dim })
        .child(label.to_owned());
    name = if standard {
        name.flex_none().w(px(76.0))
    } else {
        name.flex_none().min_w(px(76.0)).max_w(px(160.0))
    };
    row()
        .id(id(key.to_owned()))
        .gap(px(6.0))
        .min_w_0()
        .min_h(px(30.0))
        .pl(px(8.0))
        .pr(px(4.0))
        .rounded(t.radius)
        .hover(|style| style.bg(TOKENS.row_hover))
        .child(name)
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("controls");
        let Some(data) = self.data(cx) else {
            return div().into_any_element();
        };
        let data = match data {
            ControlsView::Unread(why) => return unread(&why).into_any_element(),
            ControlsView::Read(data) => data,
        };
        let t = &TOKENS;
        let tools = row()
            .justify_between()
            .gap(px(8.0))
            .pt(px(2.0))
            .pb(px(8.0))
            .px(px(10.0))
            .child(
                Checkbox::new("mapped-only")
                    .label(MAPPED_ONLY)
                    .checked(data.mapped_only)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        this.on_replica(cx, |replica| replica.set_controls_mapped_only(on));
                    })),
            )
            .child(Label::new(data.count.clone()).small(true).color(t.text_dim));

        let warnings = extension_warnings("controls", &data.warnings);

        let mut cells: Vec<AnyElement> = Vec::new();
        for (index, group) in data.groups.iter().enumerate() {
            cells.push(
                div()
                    .col_span_full()
                    .mt(px(if index == 0 { 0.0 } else { 8.0 }))
                    .mb(px(2.0))
                    .mx(px(2.0))
                    .child(Label::heading(group.title).uppercase(false))
                    .into_any_element(),
            );
            for card in &group.cards {
                cells.push(self.card(card, &data, cx));
            }
        }
        let grid = auto_columns("control-cards", px(250.0))
            .gap(px(10.0))
            .row_gap(px(2.0))
            .children(cells);

        let zones: Vec<AnyElement> = data.zones.iter().map(|z| self.zone(z, cx)).collect();
        let part = data.landmark_part.clone();
        let landmarks: Vec<AnyElement> = data
            .landmarks
            .iter()
            .map(|l| self.landmark(l, part.as_ref(), window, cx))
            .collect();
        let shown: Vec<&String> = data.landmarks.iter().map(|l| &l.key).collect();
        self.vertices.retain(|key, _| shown.contains(&key));

        column()
            .pb(px(10.0))
            .child(tools)
            .child(warnings)
            .child(div().px(px(8.0)).child(grid))
            .children(data.empty.as_ref().map(empty_state))
            .child(
                column()
                    .mt(px(10.0))
                    .px(px(10.0))
                    .child(Label::heading(ZONES_HEADING).uppercase(false))
                    .child(hint(ZONES_HINT))
                    .children(zones)
                    .child(self.add_key_row(MarkKind::Zone, cx)),
            )
            .child(
                column()
                    .mt(px(10.0))
                    .px(px(10.0))
                    .child(Label::heading(LANDMARKS_HEADING).uppercase(false))
                    .child(hint(LANDMARKS_HINT))
                    .children(landmarks)
                    .child(self.add_key_row(MarkKind::Landmark, cx)),
            )
            .into_any_element()
    }
}

/// The panel's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<ControlsView> {
    Some(workbench.replica(session)?.controls())
}
