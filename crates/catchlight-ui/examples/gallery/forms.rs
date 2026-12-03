//! The forms section: options, text areas, field rows and warning lists
//! as the editor's panels and dialogs use them.

use catchlight_ui::gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    SharedString, Styled as _, Window, div, px,
};
use catchlight_ui::{
    Chip, Field, Label, NumberField, Select, TextArea, TextAreaState, TextField, TextFieldState,
    WarningList, column, row,
};

use crate::{Gallery, section_panel};

/// What the forms section shows and its owner keeps.
pub struct Forms {
    shape: Option<SharedString>,
    /// Plain, monospace, read-only and disabled.
    areas: [TextAreaState; 4],
    key: TextFieldState,
    /// A committing field in a panel that hears Escape, outside any overlay.
    part: TextFieldState,
    weld: Option<SharedString>,
    param: SharedString,
    scale: f64,
    name: SharedString,
}

const JSON: &str = "{\n  \"blink\": 0.4,\n  \"smile\": [0, 1]\n}";

impl Forms {
    pub fn new(window: &mut Window, cx: &mut Context<Gallery>) -> Self {
        let area = |text: &str, window: &mut Window, cx: &mut Context<Gallery>| {
            let state = TextAreaState::new("What should change?", window, cx);
            state.set_value(text.to_owned(), window, cx);
            state
        };
        Self {
            shape: Some("eye".into()),
            key: TextFieldState::new("catchlight.example", window, cx),
            part: {
                let part = TextFieldState::new("Name", window, cx);
                part.set_value("arm.left", window, cx);
                part
            },
            weld: None,
            param: "param_01".into(),
            scale: 1.0,
            name: "Smile".into(),
            areas: [
                area("", window, cx),
                area(JSON, window, cx),
                area(JSON, window, cx),
                area(JSON, window, cx),
            ],
        }
    }
}

impl Gallery {
    pub fn forms(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.forms;
        let options = column()
            .gap(px(10.0))
            .child(
                Select::new("shape")
                    .width(px(200.0))
                    .option("eye", "Eye")
                    .disabled_option("mouth", "Mouth (already mapped)")
                    .option("brow", "Brow")
                    .disabled_option("jaw", "Jaw (already mapped)")
                    .selected(s.shape.clone())
                    .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                        this.forms.shape = Some(value.clone());
                        this.heard(format!("shape {value}"), cx);
                    })),
            )
            .child(
                row()
                    .gap(px(8.0))
                    .w(px(320.0))
                    .child(
                        div()
                            .flex_1()
                            .child(Label::new("A row's select keeps its width")),
                    )
                    .child(
                        Select::new("narrow-select")
                            .option("file", "From file")
                            .option("layer", "From layer")
                            .selected(Some("file".into()))
                            .compact(true)
                            .width(px(110.0)),
                    ),
            )
            .child(
                // Longer than its list: the highlight scrolls into view.
                (1..=40).fold(
                    Select::new("long-select")
                        .width(px(200.0))
                        .selected(Some(s.param.clone()))
                        .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                            this.forms.param = value.clone();
                            this.heard(format!("param {value}"), cx);
                        })),
                    |select, n| {
                        let name = format!("param_{n:02}");
                        select.option(name.clone(), name)
                    },
                ),
            );
        let [plain, mono, read, held] = &s.areas;
        let areas = column()
            .w(px(320.0))
            .gap(px(6.0))
            .child(Label::hint("Three to eight lines, the default"))
            .child(TextArea::new(plain))
            .child(Label::hint("Monospace, two to four lines"))
            .child(TextArea::new(mono).mono(true).rows(2, 4))
            .child(Label::hint("Read-only: selectable, not dimmed"))
            .child(TextArea::new(read).mono(true).rows(4, 4).read_only(true))
            .child(Label::hint("Disabled"))
            .child(TextArea::new(held).mono(true).rows(4, 4).disabled(true));
        let rows = column()
            .w(px(300.0))
            .child(Field::new(
                "First part",
                Select::new("field-first")
                    .option("arm", "Arm")
                    .option("hand", "Hand")
                    .placeholder("Pick a part")
                    .selected(s.weld.clone())
                    .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                        this.forms.weld = Some(value.clone());
                        this.heard(format!("first part {value}"), cx);
                    })),
            ))
            .child(
                Field::new(
                    "Scale",
                    NumberField::new("field-scale", "Scale", s.scale)
                        .unit("×")
                        .on_commit(cx.listener(|this, value: &f64, _, cx| {
                            this.forms.scale = *value;
                            this.heard(format!("scale {value}"), cx);
                        })),
                )
                .hint("1 keeps the drawing's size"),
            )
            .child(Field::new(
                "A label long enough to wrap",
                Label::new("value"),
            ))
            .child(
                div()
                    .mt(px(12.0))
                    .child(Field::new("Key", TextField::new(&s.key)).stacked(true)),
            )
            .child(
                // Escape reverts an edit and stops; with none it reaches
                // the panel, as it would to clear a selection.
                div()
                    .mt(px(12.0))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            this.heard("Escape reached the panel".to_owned(), cx);
                        }
                    }))
                    .child(
                        Field::new(
                            "Part name",
                            TextField::new(&s.part).on_commit(cx.listener(
                                |this, value: &SharedString, _, cx| {
                                    this.heard(format!("part renamed {value}"), cx);
                                },
                            )),
                        )
                        .stacked(true),
                    ),
            );
        let lists = column()
            .w(px(300.0))
            .gap(px(10.0))
            .child(
                WarningList::new(
                    "warnings-open",
                    "2 warnings",
                    [
                        "Blink maps onto a parameter this model lacks.",
                        "Smile and Grin both drive Mouth Form.",
                    ],
                )
                .default_open(true),
            )
            .child(WarningList::new(
                "warnings-folded",
                "6 warnings",
                (1..=6).map(|n| format!("Clip {n} keys a node that is gone.")),
            ))
            .child(WarningList::new(
                "warnings-none",
                "0 warnings",
                Vec::<String>::new(),
            ))
            .child(Label::hint("A list with no messages shows nothing above."));
        let names = row().flex_wrap().w(px(300.0)).gap(px(6.0)).children(
            ["Smile", "Frown", "Surprised", "Angry", "Blink"].map(|name| {
                Chip::new(SharedString::from(format!("name-{name}")), name)
                    .outlined(true)
                    .selected(s.name == name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.forms.name = name.into();
                        this.heard(format!("name {name}"), cx);
                    }))
            }),
        );
        column()
            .gap(px(16.0))
            .child(
                row()
                    .flex_wrap()
                    .items_start()
                    .gap(px(16.0))
                    .child(section_panel("Disabled options", options))
                    .child(section_panel("Text areas", areas))
                    .child(section_panel("Field rows", rows))
                    .child(section_panel("Folded warnings", lists))
                    .child(section_panel("Outlined chips", names)),
            )
            .into_any_element()
    }
}
