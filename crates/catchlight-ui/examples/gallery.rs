//! Every control in each of its states, on each surface the apps put
//! controls on, then the theme's tokens. Clicks and changes are counted at
//! the bottom of the window. The text field on the mantle starts focused.
//!
//! ```text
//! cargo run -p catchlight-ui --example gallery
//! ```

use catchlight_ui::gpui::{
    Context, IntoElement, ParentElement, Render, Rgba, SharedString, Styled, Window, div, px, size,
};
use catchlight_ui::{
    Button, Label, TOKENS, TextField, TextFieldState, Toggle, column, open_window, row, run,
};

/// The surfaces controls sit on, darkest first.
const SURFACES: [(&str, Rgba); 3] = [
    ("crust", TOKENS.crust),
    ("bg", TOKENS.bg),
    ("mantle", TOKENS.mantle),
];

struct Gallery {
    /// Per surface: an empty field, a filled one and a disabled one.
    fields: Vec<[TextFieldState; 3]>,
    clicks: usize,
    last: SharedString,
}

impl Gallery {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields: Vec<_> = SURFACES
            .iter()
            .map(|_| {
                let filled = TextFieldState::new("Phone's IP address", window, cx);
                filled.set_value("192.168.1.24", window, cx);
                let disabled = TextFieldState::new("Disabled", window, cx);
                [
                    TextFieldState::new("Phone's IP address", window, cx),
                    filled,
                    disabled,
                ]
            })
            .collect();
        if let Some([_, filled, _]) = fields.last() {
            filled.focus(window, cx);
        }
        Self {
            fields,
            clicks: 0,
            last: "nothing yet".into(),
        }
    }

    fn heard(&mut self, what: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.clicks += 1;
        self.last = what.into();
        cx.notify();
    }

    fn surface(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (name, color) = SURFACES[index];
        let id = |what: &'static str| SharedString::from(format!("{name}-{what}"));
        let button = |what: &'static str, label: &'static str| {
            Button::new(id(what), label).on_click(cx.listener(move |this, _, _, cx| {
                this.heard(format!("{label} on {name}"), cx);
            }))
        };
        let toggle = |what: &'static str, label: &'static str, on: bool| {
            Toggle::new(id(what), label).on(on).on_change(cx.listener(
                move |this, on: &bool, _, cx| {
                    this.heard(format!("{label} on {name} asked for {on}"), cx);
                },
            ))
        };
        let [empty, filled, disabled] = &self.fields[index];
        column()
            .flex_1()
            .gap(px(10.0))
            .p(px(16.0))
            .bg(color)
            .border_1()
            .border_color(TOKENS.border)
            .rounded(TOKENS.radius_large)
            .child(Label::new(format!("On --cl-{name}")))
            .child(
                row()
                    .gap(TOKENS.gutter)
                    .flex_wrap()
                    .child(button("rest", "Rest"))
                    .child(button("selected", "Selected").selected(true))
                    .child(button("disabled", "Disabled").disabled(true))
                    .child(
                        button("disabled-selected", "Disabled selected")
                            .selected(true)
                            .disabled(true),
                    ),
            )
            .child(toggle("off", "Off", false))
            .child(toggle("on", "On", true))
            .child(toggle("disabled-off", "Disabled off", false).disabled(true))
            .child(toggle("disabled-on", "Disabled on", true).disabled(true))
            .child(TextField::new(empty))
            .child(TextField::new(filled))
            .child(TextField::new(disabled).disabled(true))
            .child(Label::heading("Section heading"))
            .child(Label::new("Body text: lan.clm"))
            .child(Label::hint(
                "Hint: drag the preview to move, scroll to zoom",
            ))
            .child(Label::error("Error: lan.clm is not a Catchlight model"))
    }
}

fn swatch(name: &'static str, color: Rgba) -> impl IntoElement {
    let hex = u32::from(color) >> 8;
    row()
        .w(px(200.0))
        .gap(px(8.0))
        .child(
            div()
                .size(px(28.0))
                .flex_none()
                .rounded(TOKENS.radius)
                .border_1()
                .border_color(TOKENS.border_strong)
                .bg(color),
        )
        .child(
            column()
                .child(Label::new(format!("--cl-{name}")))
                .child(Label::hint(format!("#{hex:06x}"))),
        )
}

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surfaces: Vec<_> = (0..SURFACES.len())
            .map(|index| self.surface(index, cx))
            .collect();
        column()
            .size_full()
            .gap(px(16.0))
            .p(px(16.0))
            .bg(TOKENS.crust)
            .child(row().items_start().gap(px(16.0)).children(surfaces))
            .child(Label::heading("Colours"))
            .child(
                row()
                    .flex_wrap()
                    .gap(px(10.0))
                    .children(TOKENS.colors().map(|(name, color)| swatch(name, color))),
            )
            .child(Label::heading("Lengths"))
            .child(row().flex_wrap().gap(px(24.0)).children(
                TOKENS.lengths().map(|(name, length)| {
                    Label::new(format!("--cl-{name}: {}px", f32::from(length)))
                }),
            ))
            .child(Label::hint(format!(
                "{} clicks and changes heard; last: {}",
                self.clicks, self.last
            )))
    }
}

fn main() {
    run(|cx| {
        let opened = open_window("Catchlight gallery", cx, |window, cx| {
            window.resize(size(px(1360.0), px(880.0)));
            Gallery::new(window, cx)
        });
        if let Err(error) = opened {
            eprintln!("gallery: {error}");
            cx.quit();
        }
    });
}
