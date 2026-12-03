//! The inputs section: text, numbers, choices, selects and sliders.

use catchlight_ui::gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div,
    px,
};
use catchlight_ui::{
    Checkbox, Icon, Label, NumberField, SearchField, Select, Slider, TOKENS, TextArea,
    TextAreaState, TextField, TextFieldState, ToggleChip, column, number_group, row,
};

use crate::{Gallery, section_panel};

/// What the inputs section shows and its owner keeps.
pub struct Inputs {
    name: TextFieldState,
    password: TextFieldState,
    invalid: TextFieldState,
    disabled: TextFieldState,
    search: TextFieldState,
    filled_search: TextFieldState,
    comment: TextAreaState,
    /// A long value and a multi-line note, locked and unlocked together.
    long: TextFieldState,
    note: TextAreaState,
    locked: bool,
    position: [f64; 3],
    color: [f64; 3],
    angle: f64,
    scale: f64,
    columns: f64,
    checked: bool,
    mapped_only: bool,
    playing: bool,
    kind: Option<SharedString>,
    extra_options: usize,
    slider: f64,
    stepped: f64,
    address_valid: bool,
}

impl Inputs {
    pub fn new(window: &mut Window, cx: &mut Context<Gallery>) -> Self {
        let field =
            |placeholder: &str, value: &str, window: &mut Window, cx: &mut Context<Gallery>| {
                let state = TextFieldState::new(placeholder.to_owned(), window, cx);
                state.set_value(value.to_owned(), window, cx);
                state
            };
        Self {
            name: field("Name", "head", window, cx),
            password: field("Password", "hunter2", window, cx),
            invalid: field("Address", "lan:", window, cx),
            disabled: field("Disabled", "Can't edit", window, cx),
            search: field("Find a node…", "", window, cx),
            filled_search: field("Find a node…", "arm", window, cx),
            comment: TextAreaState::new("What should change?", window, cx),
            long: field(
                "Part",
                "arm.left.upper_with_a_long_name_clipped_at_the_end",
                window,
                cx,
            ),
            note: {
                let note = TextAreaState::new("A note", window, cx);
                note.set_value(
                    "First line\nA second line long enough to wrap onto another\nLast line",
                    window,
                    cx,
                );
                note
            },
            locked: true,
            position: [12.5, -3.0, 0.0],
            color: [1.0, 0.5, 0.25],
            angle: 45.0,
            scale: 1.0,
            columns: 8.0,
            checked: true,
            mapped_only: false,
            playing: true,
            kind: None,
            extra_options: 0,
            slider: 0.25,
            stepped: 4.0,
            address_valid: false,
        }
    }
}

impl Gallery {
    pub fn inputs(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.inputs;
        let axes = ["x", "y", "z"].into_iter().enumerate().map(|(axis, name)| {
            NumberField::new(
                SharedString::from(format!("position-{name}")),
                format!("Position {name}"),
                s.position[axis],
            )
            .prefix(name)
            .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                this.inputs.position[axis] = *value;
                this.heard(format!("position {name} committed {value}"), cx);
            }))
        });
        let channels = ["r", "g", "b"]
            .into_iter()
            .enumerate()
            .map(|(channel, name)| {
                NumberField::new(
                    SharedString::from(format!("color-{name}")),
                    format!("Colour {name}"),
                    s.color[channel],
                )
                .prefix(name)
                .min(0.0)
                .max(1.0)
                .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                    this.inputs.color[channel] = *value;
                    this.heard(format!("colour {name} committed {value}"), cx);
                }))
            });
        let units = column()
            .gap(px(8.0))
            .w(px(420.0))
            .child(number_group(axes))
            .child(number_group(channels))
            .child(number_group([
                NumberField::new("angle", "Rotation", s.angle)
                    .unit("°")
                    .on_commit(cx.listener(|this, value: &f64, _, cx| {
                        this.inputs.angle = *value;
                        this.heard(format!("rotation committed {value}"), cx);
                    })),
                NumberField::new("scale", "Scale", s.scale)
                    .unit("×")
                    .on_commit(cx.listener(|this, value: &f64, _, cx| {
                        this.inputs.scale = *value;
                        this.heard(format!("scale committed {value}"), cx);
                    })),
                NumberField::new("columns", "Columns", s.columns)
                    .prefix("C")
                    .min(2.0)
                    .max(128.0)
                    .integer(true)
                    .on_commit(cx.listener(|this, value: &f64, _, cx| {
                        this.inputs.columns = *value;
                        this.heard(format!("columns committed {value}"), cx);
                    })),
            ]))
            .child(number_group([
                NumberField::new("px", "Width", 46.0).unit("px"),
                NumberField::new("percent", "Opacity", 80.0).unit("%"),
                NumberField::new("seconds", "Duration", 1.25).unit("s"),
                NumberField::new("disabled-number", "Disabled", 3.0)
                    .prefix("x")
                    .disabled(true),
            ]))
            .child(Label::hint(
                "Columns take whole numbers from 2 to 128; colour channels 0 to 1.",
            ));

        let fields = column()
            .gap(px(8.0))
            .w(px(320.0))
            .child(TextField::new(&s.name).on_commit(cx.listener(
                |this, value: &SharedString, _, cx| {
                    this.heard(format!("name committed “{value}”"), cx);
                },
            )))
            .child(TextField::new(&s.password).password(true))
            .child(
                TextField::new(&s.invalid)
                    .invalid(
                        (!s.address_valid).then(|| "Use a host and a port, as lan:7300".into()),
                    )
                    .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                        this.inputs.address_valid = is_address(value);
                        this.heard(format!("address changed “{value}”"), cx);
                    })),
            )
            .child(TextField::new(&s.disabled).disabled(true))
            .child(
                SearchField::new("search", &s.search, "Search nodes").on_change(cx.listener(
                    |this, value: &SharedString, _, cx| this.heard(format!("search “{value}”"), cx),
                )),
            )
            .child(
                SearchField::new("filled-search", &s.filled_search, "Search nodes").on_change(
                    cx.listener(|this, value: &SharedString, _, cx| {
                        this.heard(format!("search “{value}”"), cx);
                    }),
                ),
            )
            .child(TextArea::new(&s.comment).on_submit(cx.listener(
                |this, value: &SharedString, window, cx| {
                    // The handler may read and set the area that called it.
                    let read = this.inputs.comment.value(cx).len();
                    this.inputs.comment.set_value("", window, cx);
                    this.inputs
                        .comment
                        .set_placeholder("Add another comment…", window, cx);
                    this.heard(
                        format!("comment submitted: {} characters, read {read}", value.len()),
                        cx,
                    );
                },
            )))
            .child(
                Checkbox::new("locked")
                    .label("Locked")
                    .checked(s.locked)
                    .on_change(cx.listener(|this, locked: &bool, _, cx| {
                        this.inputs.locked = *locked;
                        this.heard(format!("locked {locked}"), cx);
                    })),
            )
            .child(TextField::new(&s.long).disabled(s.locked))
            .child(TextArea::new(&s.note).rows(2, 3).disabled(s.locked));

        let checkbox =
            |id: &'static str, label: &'static str, checked: bool, cx: &mut Context<Self>| {
                Checkbox::new(id)
                    .label(label)
                    .checked(checked)
                    .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                        if id == "checkbox" {
                            this.inputs.checked = *checked;
                        }
                        this.heard(format!("{label} asked for {checked}"), cx);
                    }))
            };
        let choices = column()
            .gap(px(10.0))
            .child(
                row()
                    .gap(px(16.0))
                    .child(checkbox("checkbox", "Enabled", s.checked, cx))
                    .child(checkbox("unchecked", "Unchecked", false, cx))
                    .child(checkbox("disabled-checked", "Disabled", true, cx).disabled(true))
                    .child(Checkbox::new("bare").checked(true)),
            )
            .child(
                row()
                    .gap(px(8.0))
                    .child(
                        ToggleChip::new("mapped", "Mapped only")
                            .pressed(s.mapped_only)
                            .on_change(cx.listener(|this, pressed: &bool, _, cx| {
                                this.inputs.mapped_only = *pressed;
                                this.heard(format!("Mapped only asked for {pressed}"), cx);
                            })),
                    )
                    .child(
                        ToggleChip::new("motion", "Motion")
                            .icon(Icon::Play)
                            .pressed(s.playing)
                            .on_change(cx.listener(|this, pressed: &bool, _, cx| {
                                this.inputs.playing = *pressed;
                                this.heard(format!("Motion asked for {pressed}"), cx);
                            })),
                    )
                    .child(ToggleChip::new("chip-disabled", "Disabled").disabled(true)),
            );

        let mut kinds = Select::new("kind")
            .placeholder("Choose a kind")
            .selected(s.kind.clone())
            .option("group", "Group")
            .option("part", "Part")
            .option("mesh", "Mesh group");
        for extra in 0..s.extra_options {
            kinds = kinds.option(
                format!("extra-{extra}"),
                format!("Added option {}", extra + 1),
            );
        }
        let selects = column()
            .gap(px(8.0))
            .w(px(240.0))
            .child(
                kinds.on_change(cx.listener(|this, value: &SharedString, _, cx| {
                    this.inputs.kind = Some(value.clone());
                    this.inputs.extra_options += 1;
                    this.heard(format!("kind picked {value}; options grow by one"), cx);
                })),
            )
            .child(
                Select::new("blend")
                    .selected(Some("normal".into()))
                    .option("normal", "Normal")
                    .option("multiply", "Multiply")
                    .option("screen", "Screen"),
            )
            .child(
                Select::new("select-disabled")
                    .placeholder("Disabled")
                    .disabled(true),
            );

        let sliders = column()
            .gap(px(8.0))
            .w(px(320.0))
            .child(
                row()
                    .gap(px(10.0))
                    .child(
                        Slider::new("slider", s.slider, 0.0, 1.0)
                            .on_change(cx.listener(|this, value: &f64, _, cx| {
                                this.inputs.slider = *value;
                                cx.notify();
                            }))
                            .on_commit(cx.listener(|this, value: &f64, _, cx| {
                                this.heard(format!("slider released at {value:.3}"), cx);
                            })),
                    )
                    .child(
                        div()
                            .w(px(48.0))
                            .child(Label::hint(format!("{:.3}", s.slider))),
                    ),
            )
            .child(
                row()
                    .gap(px(10.0))
                    .child(
                        Slider::new("stepped", s.stepped, 0.0, 10.0)
                            .step(2.0)
                            .on_change(cx.listener(|this, value: &f64, _, cx| {
                                this.inputs.stepped = *value;
                                cx.notify();
                            }))
                            .on_commit(cx.listener(|this, value: &f64, _, cx| {
                                this.heard(format!("stepped slider released at {value}"), cx);
                            })),
                    )
                    .child(
                        div()
                            .w(px(48.0))
                            .child(Label::hint(format!("{}", s.stepped))),
                    ),
            )
            .child(
                row()
                    .gap(px(10.0))
                    .child(Slider::new("held", 0.6, 0.0, 1.0).disabled(true))
                    .child(div().w(px(48.0)).child(Label::hint("held"))),
            );

        column()
            .gap(px(16.0))
            .child(
                row()
                    .items_start()
                    .gap(px(16.0))
                    .child(section_panel("Text fields", fields))
                    .child(section_panel("Number fields", units)),
            )
            .child(
                row()
                    .items_start()
                    .gap(px(16.0))
                    .child(section_panel("Checkboxes and toggle chips", choices))
                    .child(section_panel("Selects", selects))
                    .child(section_panel("Sliders", sliders)),
            )
            .child(div().h(px(200.0)).bg(TOKENS.crust))
            .into_any_element()
    }
}

/// Whether `text` is a host and a port, as "lan:7300".
fn is_address(text: &str) -> bool {
    text.split_once(':')
        .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok())
}
