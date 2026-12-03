//! The panel parts section: the denser controls and parts the editor's
//! docked panels use.

use catchlight_ui::gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div,
    px,
};
use catchlight_ui::{
    Button, Chip, Icon, IconButton, KeySequence, Keycap, Keys, Label, Modifiers, Notice,
    NumberField, RecordButton, ScrollArea, ScrollAxis, Segment, Segmented, Select,
    SelectionHeading, TOKENS, TextField, TextFieldState, WarningBox, auto_columns, column, row,
};

use crate::{Gallery, section_panel};

/// What the panel parts section shows and its owner keeps.
pub struct Parts {
    names: [TextFieldState; 2],
    kinds: [Option<SharedString>; 2],
    values: [f64; 2],
    modes: [SharedString; 2],
    chosen: Option<SharedString>,
    playing: Option<usize>,
    angle: f64,
    weight: f64,
    grid_width: SharedString,
    recording: bool,
}

impl Parts {
    pub fn new(window: &mut Window, cx: &mut Context<Gallery>) -> Self {
        let name = |window: &mut Window, cx: &mut Context<Gallery>| {
            let state = TextFieldState::new("Key name", window, cx);
            state.set_value("blink", window, cx);
            state
        };
        Self {
            names: [name(window, cx), name(window, cx)],
            kinds: [Some("eye".into()), Some("eye".into())],
            values: [0.5, 0.5],
            modes: ["loop".into(), "loop".into()],
            chosen: Some("arm.left".into()),
            playing: Some(1),
            angle: 30.0,
            weight: 0.5,
            grid_width: "narrow".into(),
            recording: false,
        }
    }
}

impl Gallery {
    /// One row of each sized control, at the regular size or the compact.
    fn sized_row(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.parts;
        let i = usize::from(compact);
        let key = |name: &str| SharedString::from(format!("{name}-{i}"));
        row()
            .gap(px(6.0))
            .child(
                Button::new(key("size-button"), "Add key")
                    .compact(compact)
                    .on_click(Self::report(format!("button {i}"), cx)),
            )
            .child(
                div().w(px(110.0)).child(
                    Select::new(key("size-select"))
                        .option("eye", "Eye")
                        .option("mouth", "Mouth")
                        .selected(s.kinds[i].clone())
                        .compact(compact)
                        .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                            this.parts.kinds[i] = Some(value.clone());
                            this.heard(format!("select {i}: {value}"), cx);
                        })),
                ),
            )
            .child(
                div().w(px(64.0)).child(
                    NumberField::new(key("size-number"), "Weight", s.values[i])
                        .compact(compact)
                        .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                            this.parts.values[i] = *value;
                            this.heard(format!("number {i}: {value}"), cx);
                        })),
                ),
            )
            .child(
                div()
                    .w(px(110.0))
                    .child(TextField::new(&s.names[i]).compact(compact)),
            )
            .child(
                Segmented::new(key("size-mode"))
                    .segment(Segment::new("loop", "Loop"))
                    .segment(Segment::new("once", "Once"))
                    .selected(s.modes[i].clone())
                    .compact(compact)
                    .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                        this.parts.modes[i] = value.clone();
                        this.heard(format!("mode {i}: {value}"), cx);
                    })),
            )
    }

    pub fn parts(&self, cx: &mut Context<Self>) -> AnyElement {
        let sizes = column()
            .gap(px(10.0))
            .child(self.sized_row(false, cx))
            .child(self.sized_row(true, cx));
        let stepped = column()
            .gap(px(8.0))
            .child(
                div().w(px(120.0)).child(
                    NumberField::new("step-angle", "Angle", self.parts.angle)
                        .prefix("r")
                        .unit("°")
                        .step(15.0)
                        .on_commit(cx.listener(|this, value: &f64, _, cx| {
                            this.parts.angle = *value;
                            this.heard(format!("angle {value}"), cx);
                        })),
                ),
            )
            .child(
                div().w(px(120.0)).child(
                    NumberField::new("step-weight", "Weight", self.parts.weight)
                        .prefix("w")
                        .min(0.0)
                        .max(1.0)
                        .step(0.05)
                        .compact(true)
                        .on_commit(cx.listener(|this, value: &f64, _, cx| {
                            this.parts.weight = *value;
                            this.heard(format!("weight {value}"), cx);
                        })),
                ),
            )
            .child(
                Label::hint("Up and Down step, Shift ten steps; drag R, ° or W sideways")
                    .small(true),
            );
        let callouts = column()
            .w(px(300.0))
            .gap(px(10.0))
            .child(WarningBox::new(
                "Two parameters map onto Turn; only the first drives it.",
            ))
            .child(
                WarningBox::new("This draft is preserved, but it can't overwrite newer edits.")
                    .title("The model changed")
                    .action(
                        "callout-reload",
                        "Reload mesh",
                        Self::report("reload mesh", cx),
                    ),
            )
            .child(
                Notice::new("Paired with")
                    .emphasis("Blink")
                    .icon(Icon::Link),
            )
            .child(Notice::new("Plays in this tab only"));
        let width = match self.parts.grid_width.as_ref() {
            "narrow" => px(260.0),
            "wide" => px(520.0),
            _ => px(900.0),
        };
        let cells = (1..=9).map(|n| {
            div()
                .h(px(40.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .rounded(TOKENS.radius)
                .bg(TOKENS.surface)
                .child(Label::new(format!("Clip {n}")).small(true))
        });
        let grid = column()
            .gap(px(10.0))
            .child(
                Segmented::new("grid-width")
                    .segment(Segment::new("narrow", "260 px"))
                    .segment(Segment::new("wide", "520 px"))
                    .segment(Segment::new("full", "900 px"))
                    .selected(self.parts.grid_width.clone())
                    .compact(true)
                    .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                        this.parts.grid_width = value.clone();
                        this.heard(format!("grid {value}"), cx);
                    })),
            )
            .child(
                div()
                    .w(width)
                    .p(px(6.0))
                    .border_1()
                    .border_color(TOKENS.border)
                    .child(
                        auto_columns("clip-grid", px(120.0))
                            .gap(px(6.0))
                            .row_gap(px(12.0))
                            .children(cells),
                    ),
            );
        let labels = column()
            .gap(px(8.0))
            .child(Label::heading("Inspector heading"))
            .child(Label::heading("Group heading, in its own case").uppercase(false))
            .child(Label::hint("A hint at its 12 px"))
            .child(Label::hint("A hint at the small 11 px").small(true))
            .child(
                Label::new("Small text in the accent")
                    .small(true)
                    .color(TOKENS.accent),
            )
            .child(Label::mono("node/arm.left"))
            .child(
                Label::mono("node/arm.left at 13 px, in the body colour")
                    .small(false)
                    .color(TOKENS.text),
            );
        let chosen = self.parts.chosen.clone();
        let chips = row().gap(px(6.0)).children(
            ["head", "arm.left", "a_much_longer_node_name_than_fits"].map(|node| {
                let id = SharedString::from(format!("chip-{node}"));
                let chip = Chip::new(id, node)
                    .tooltip(format!("node/{node}"))
                    .selected(chosen.as_deref() == Some(node))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.parts.chosen = Some(node.into());
                        this.heard(format!("chip {node} chosen"), cx);
                    }));
                if node == "head" {
                    chip
                } else {
                    chip.on_remove(Self::report(format!("chip {node} removed"), cx))
                }
            }),
        );
        let still = row()
            .gap(px(6.0))
            .child(Chip::new("chip-still", "Eye Open"))
            .child(
                Chip::new("chip-still-remove", "Mouth")
                    .on_remove(Self::report("chip Mouth removed", cx)),
            );
        let chips = column().gap(px(10.0)).child(chips).child(still);
        let playing = self.parts.playing;
        let clips = column()
            .gap(px(6.0))
            .children(
                ["idle", "wave", "nod"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, clip)| {
                        let on = playing == Some(index);
                        row()
                            .gap(px(8.0))
                            .child(
                                IconButton::new(
                                    SharedString::from(format!("play-{clip}")),
                                    if on { Icon::Stop } else { Icon::Play },
                                    if on {
                                        format!("Stop {clip}")
                                    } else {
                                        format!("Play {clip}")
                                    },
                                )
                                .round(true)
                                .selected(on)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.parts.playing = (!on).then_some(index);
                                        this.heard(
                                            format!("{} {clip}", if on { "stop" } else { "play" }),
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(Label::new(clip).small(true))
                    }),
            )
            .child(
                row()
                    .gap(px(8.0))
                    .child(
                        IconButton::new("play-held", Icon::Play, "Play held")
                            .round(true)
                            .disabled(true),
                    )
                    .child(Label::hint("disabled").small(true)),
            );
        let marks = row()
            .gap(px(10.0))
            .child(Label::new("Arm swing").small(true))
            .child(
                Icon::Warning
                    .with_tooltip(
                        "mark-warning",
                        "Driven by a missing node.\nIt keeps its last value.",
                    )
                    .size(px(13.0))
                    .color(TOKENS.warn),
            )
            .child(Icon::Help.with_tooltip("mark-help", "Plays in this tab only"));
        let recording = self.parts.recording;
        let record = column()
            .gap(px(10.0))
            .child(
                RecordButton::new(
                    "record",
                    if recording {
                        "Stop recording"
                    } else {
                        "Record"
                    },
                )
                .recording(recording)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.parts.recording = !recording;
                    this.heard(
                        if recording {
                            "stop recording"
                        } else {
                            "record"
                        },
                        cx,
                    );
                })),
            )
            .child(RecordButton::new("record-held", "Record").disabled(true));
        let cell = |text: String| {
            div()
                .flex_none()
                .w(px(44.0))
                .h(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .bg(TOKENS.surface)
                .child(Label::new(text).small(true))
        };
        let strip = ScrollArea::new("scroll-sideways")
            .axis(ScrollAxis::Horizontal)
            .w(px(260.0))
            .child(
                row()
                    .flex_none()
                    .gap(px(6.0))
                    .children((1..=12).map(|n| cell(format!("{n}")))),
            );
        let both = ScrollArea::new("scroll-both")
            .axis(ScrollAxis::Both)
            .w(px(260.0))
            .max_h(px(150.0))
            .child(column().flex_none().gap(px(6.0)).children((0..8).map(|y| {
                row()
                    .flex_none()
                    .gap(px(6.0))
                    .children((0..10).map(move |x| cell(format!("{x},{y}"))))
            })));
        // Keys at the right edge: the thumb keeps its own room beside them.
        let keys = ScrollArea::new("scroll-keys")
            .w(px(260.0))
            .max_h(px(96.0))
            .child(column().gap(px(6.0)).children(
                ["Undo", "Redo", "Save", "Close", "Find", "Escape"].map(|name| {
                    row()
                        .justify_between()
                        .child(Label::new(name).small(true))
                        .child(Keycap::new(if name == "Escape" { "Esc" } else { "Ctrl+K" }))
                }),
            ));
        let scrolling = column()
            .gap(px(10.0))
            .child(Label::hint("Keys at the edge").small(true))
            .child(keys)
            .child(Label::hint("Sideways").small(true))
            .child(strip)
            .child(Label::hint("Both ways").small(true))
            .child(both);
        let pair = |icon: Icon, color| {
            row()
                .gap(px(6.0))
                .child(icon.sized(px(16.0)).text_color(color))
                .child(icon.filled(px(16.0)).text_color(color))
        };
        let filled = column()
            .gap(px(10.0))
            .child(
                row()
                    .gap(px(8.0))
                    .child(Icon::Key.sized(px(13.0)).text_color(TOKENS.text_dim))
                    .child(Label::new("Key unset").small(true)),
            )
            .child(
                row()
                    .gap(px(8.0))
                    .child(Icon::Key.filled(px(13.0)).text_color(TOKENS.record_marker))
                    .child(Label::new("Key authored").small(true)),
            )
            .child(
                row()
                    .gap(px(14.0))
                    .child(pair(Icon::Eye, TOKENS.text))
                    .child(pair(Icon::Comment, TOKENS.accent))
                    .child(pair(Icon::Stop, TOKENS.record)),
            );
        let headings = column()
            .w(px(280.0))
            .bg(TOKENS.mantle)
            .child(
                SelectionHeading::new(Icon::Part, "arm.left.upper_with_a_long_name")
                    .subtitle("Part")
                    .end(IconButton::new(
                        "heading-comment",
                        Icon::Comment,
                        "Comment on arm.left",
                    )),
            )
            .child(
                SelectionHeading::new(Icon::Mesh, "Mesh: body").subtitle("Editing the base mesh"),
            )
            .child(
                SelectionHeading::new(Icon::Key, "Head turn")
                    .subtitle("Recording keypoints")
                    .icon_color(TOKENS.record_marker),
            );
        let key_row = |label: &'static str, keys: KeySequence| {
            row()
                .justify_between()
                .gap(px(12.0))
                .child(Label::new(label).small(true))
                .child(keys)
        };
        let keys = column()
            .gap(px(8.0))
            .min_w(px(260.0))
            .child(key_row("Hand tool", KeySequence::new([Keycap::new("H")])))
            .child(key_row(
                "Pan temporarily",
                KeySequence::new([Keycap::new("Space")]).then("+ drag"),
            ))
            .child(key_row(
                "Undo / redo",
                KeySequence::new([
                    Keycap::shortcut(Modifiers::secondary(), "z"),
                    Keycap::shortcut(Modifiers::secondary().shift(true), "z"),
                ]),
            ))
            .child(key_row(
                "Larger nudge",
                KeySequence::new([Keycap::shortcut(Modifiers::default().shift(true), "↑")]),
            ))
            .child(Label::hint(if Keys::is_mac() {
                "This platform writes shortcuts the Mac way."
            } else {
                "This platform writes shortcuts in words."
            }));
        column()
            .gap(px(16.0))
            .child(section_panel("Auto-filled columns, at least 120 px", grid))
            .child(
                row()
                    .flex_wrap()
                    .items_start()
                    .gap(px(16.0))
                    .child(section_panel("Chips", chips))
                    .child(section_panel("Icons with tooltips", marks))
                    .child(section_panel("Outlined and filled icons", filled))
                    .child(section_panel("Selection headings", headings))
                    .child(section_panel("Round play buttons", clips))
                    .child(section_panel("Warnings and notices", callouts))
                    .child(section_panel("Keys", keys))
                    .child(section_panel("Record button", record))
                    .child(section_panel("Scrolling sideways", scrolling)),
            )
            .child(
                row()
                    .flex_wrap()
                    .items_start()
                    .gap(px(16.0))
                    .child(section_panel("Regular and compact", sizes))
                    .child(section_panel("Stepped number fields", stepped))
                    .child(section_panel("Label sizes, colours and case", labels)),
            )
            .into_any_element()
    }
}
