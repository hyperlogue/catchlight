//! The panel parts section: the denser controls and parts the editor's
//! docked panels use.

use catchlight_ui::gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div,
    px,
};
use catchlight_ui::{
    Button, NumberField, Segment, Segmented, Select, TextField, TextFieldState, column, row,
};

use crate::{Gallery, section_panel};

/// What the panel parts section shows and its owner keeps.
pub struct Parts {
    names: [TextFieldState; 2],
    kinds: [Option<SharedString>; 2],
    values: [f64; 2],
    modes: [SharedString; 2],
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
        column()
            .gap(px(16.0))
            .child(section_panel("Regular and compact", sizes))
            .into_any_element()
    }
}
