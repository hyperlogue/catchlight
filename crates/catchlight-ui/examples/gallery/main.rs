//! Every control in each of its states, one family per section, then the
//! theme's tokens. Clicks and changes are counted at the bottom of the
//! window. Pass a section's name to open on it.
//!
//! ```text
//! cargo run -p catchlight-ui --example gallery [section]
//! ```

mod forms;
mod inputs;
mod layout;
mod lists;
mod menus;
mod overlays;
mod parts;
mod scale;
mod timing;

use catchlight_ui::gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement as _, IntoElement, ParentElement, Render,
    Rgba, SharedString, StatefulInteractiveElement as _, Styled, Window, div, px, size,
};
use catchlight_ui::{
    Button, ButtonVariant, CountBadge, Icon, IconButton, Image, ImageData, Label, StatusDot,
    TOKENS, Tag, TextField, TextFieldState, Toggle, column, is_typing, open_window, row, run,
    tooltip,
};

/// The surfaces controls sit on, darkest first.
const SURFACES: [(&str, Rgba); 3] = [
    ("crust", TOKENS.crust),
    ("bg", TOKENS.bg),
    ("mantle", TOKENS.mantle),
];

const SECTIONS: [&str; 12] = [
    "Basics", "Buttons", "Text", "Inputs", "Layout", "Menus", "Overlays", "Lists", "Parts",
    "Forms", "Scale", "Tokens",
];

struct Gallery {
    section: usize,
    /// Per surface: an empty field, a filled one and a disabled one.
    fields: Vec<[TextFieldState; 3]>,
    picture: Option<ImageData>,
    inputs: inputs::Inputs,
    parts: parts::Parts,
    forms: forms::Forms,
    scale: scale::Scale,
    timing: timing::Timing,
    layout: layout::Layout,
    lists: lists::Lists,
    scrolled_kind: Option<SharedString>,
    scrolled_popover: bool,
    hand_tool: bool,
    grid_shown: bool,
    focus_mode: bool,
    overlays: overlays::Overlays,
    /// Holds the focus when nothing else does, so menu actions reach the
    /// gallery's handlers.
    focus: FocusHandle,
    heard: usize,
    last: SharedString,
}

impl Gallery {
    fn new(section: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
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
        if section == 0
            && let Some([_, filled, _]) = fields.last()
        {
            filled.focus(window, cx);
        }
        Self {
            section,
            fields,
            picture: picture(),
            inputs: inputs::Inputs::new(window, cx),
            parts: parts::Parts::new(window, cx),
            forms: forms::Forms::new(window, cx),
            scale: scale::Scale::new(),
            timing: timing::Timing::from_env(),
            layout: layout::Layout::new(),
            lists: lists::Lists::new(cx),
            scrolled_kind: None,
            scrolled_popover: false,
            hand_tool: false,
            grid_shown: true,
            focus_mode: false,
            overlays: overlays::Overlays::new(window, cx),
            focus,
            heard: 0,
            last: "nothing yet".into(),
        }
    }

    pub fn heard(&mut self, what: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.heard += 1;
        self.last = what.into();
        cx.notify();
    }

    /// A handler that reports `what` at the bottom of the window.
    fn report<E: ?Sized>(
        what: impl Into<SharedString>,
        cx: &Context<Self>,
    ) -> impl Fn(&E, &mut Window, &mut catchlight_ui::gpui::App) + 'static {
        let what = what.into();
        cx.listener(move |this, _: &E, _, cx| this.heard(what.clone(), cx))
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
        panel(color)
            .flex_1()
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

    fn basics(&self, cx: &mut Context<Self>) -> AnyElement {
        let surfaces: Vec<_> = (0..SURFACES.len())
            .map(|index| self.surface(index, cx))
            .collect();
        row()
            .items_start()
            .gap(px(16.0))
            .children(surfaces)
            .into_any_element()
    }

    fn buttons(&self, cx: &mut Context<Self>) -> AnyElement {
        let variants = [
            ("Default", ButtonVariant::Default),
            ("Primary", ButtonVariant::Primary),
            ("Danger", ButtonVariant::Danger),
            ("Text", ButtonVariant::Text),
        ];
        let mut grid = column().gap(px(10.0));
        for (name, variant) in variants {
            let id = |what: &str| SharedString::from(format!("{name}-{what}"));
            grid = grid.child(
                row()
                    .gap(px(10.0))
                    .child(div().w(px(70.0)).child(Label::hint(name)))
                    .child(
                        Button::new(id("rest"), "Rest")
                            .variant(variant)
                            .on_click(Self::report(format!("{name} rest"), cx)),
                    )
                    .child(
                        Button::new(id("icon"), "Save model")
                            .icon(Icon::Save)
                            .variant(variant)
                            .on_click(Self::report(format!("{name} with icon"), cx)),
                    )
                    .child(
                        Button::new(id("selected"), "Selected")
                            .variant(variant)
                            .selected(true),
                    )
                    .child(
                        Button::new(id("disabled"), "Disabled")
                            .icon(Icon::Trash)
                            .variant(variant)
                            .disabled(true),
                    )
                    .child(
                        Button::new(id("busy"), "Save")
                            .variant(variant)
                            .busy(true, "Saving…"),
                    )
                    .child(
                        Button::new(id("tooltip"), "With tooltip")
                            .variant(variant)
                            .tooltip(format!("A {name} button's title")),
                    ),
            );
        }
        let icon_button = |id: &'static str, icon: Icon, label: &'static str| {
            IconButton::new(id, icon, label).on_click(Self::report(label, cx))
        };
        column()
            .gap(px(16.0))
            .child(section_panel("Buttons", grid))
            .child(section_panel(
                "Full width",
                div().w(px(280.0)).child(
                    Button::new("full", "Import artwork")
                        .icon(Icon::Upload)
                        .full_width(true)
                        .on_click(Self::report("Full width", cx)),
                ),
            ))
            .child(section_panel(
                "Icon buttons",
                row()
                    .gap(px(10.0))
                    .child(icon_button("undo", Icon::Undo, "Undo"))
                    .child(icon_button("grid", Icon::Grid, "Show grid (G)").selected(true))
                    .child(icon_button("trash", Icon::Trash, "Delete").disabled(true))
                    .child(icon_button("more", Icon::More, "More").compact(true))
                    .child(
                        icon_button("compact-pressed", Icon::Eye, "Hide node")
                            .compact(true)
                            .selected(true),
                    ),
            ))
            .child(section_panel(
                "Icons at 18, 15 and 13 px",
                row()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(Icon::ALL.map(|icon| {
                        column()
                            .id(SharedString::from(icon.name()))
                            .w(px(84.0))
                            .items_center()
                            .gap(px(4.0))
                            .p(px(6.0))
                            .rounded(TOKENS.radius)
                            .bg(TOKENS.surface)
                            .tooltip(tooltip(icon.name()))
                            .child(
                                row()
                                    .gap(px(6.0))
                                    .child(icon)
                                    .child(icon.sized(px(15.0)).text_color(TOKENS.text_secondary))
                                    .child(icon.sized(px(13.0)).text_color(TOKENS.text_dim)),
                            )
                            .child(Label::hint(icon.name()))
                    })),
            ))
            .into_any_element()
    }

    fn text(&self) -> AnyElement {
        let dots = [
            ("accent", TOKENS.accent),
            ("warn", TOKENS.warn),
            ("ok", TOKENS.ok),
            ("danger", TOKENS.danger),
            ("agent", TOKENS.agent),
        ];
        let images = match &self.picture {
            Some(picture) => row()
                .items_start()
                .gap(px(16.0))
                .child(Image::thumbnail(picture))
                .child(Image::thumbnail(picture).size(px(80.0)))
                .child(
                    div()
                        .w(px(240.0))
                        .h(px(120.0))
                        .bg(TOKENS.well)
                        .child(Image::new(picture)),
                )
                .child(
                    div()
                        .w(px(80.0))
                        .h(px(160.0))
                        .bg(TOKENS.well)
                        .child(Image::new(picture)),
                )
                .into_any_element(),
            None => Label::error("The picture's pixels did not fit its size").into_any_element(),
        };
        column()
            .gap(px(16.0))
            .child(section_panel(
                "Label roles",
                column()
                    .gap(px(8.0))
                    .max_w(px(520.0))
                    .child(Label::heading("Heading"))
                    .child(Label::new("Body text: lan.clm"))
                    .child(Label::hint(
                        "Hint: drag the preview to move, scroll to zoom",
                    ))
                    .child(Label::error("Error: lan.clm is not a Catchlight model"))
                    .child(Label::warning(
                        "Mesh applied. Reassign slots: eye_l, eye_r. Open the Slots section below.",
                    ))
                    .child(Label::mono("node/7f3a2c91 · {\"weight\": 0.5}")),
            ))
            .child(section_panel(
                "Count badges, tags and status dots",
                row()
                    .gap(px(12.0))
                    .child(Tag::new("Now").active(true))
                    .child(Tag::new("v1"))
                    .child(Tag::new("v12"))
                    .child(CountBadge::new(0))
                    .child(CountBadge::new(3))
                    .child(CountBadge::new(128))
                    .child(CountBadge::new(2).attention(true))
                    .children(dots.map(|(name, color)| {
                        row()
                            .gap(px(7.0))
                            .child(StatusDot::new(color))
                            .child(Label::hint(name))
                    })),
            ))
            .child(section_panel(
                "Images: a thumbnail, wide and tall boxes",
                images,
            ))
            .into_any_element()
    }

    fn tokens(&self) -> AnyElement {
        column()
            .gap(px(16.0))
            .child(section_panel(
                "Colours",
                row()
                    .flex_wrap()
                    .gap(px(10.0))
                    .children(TOKENS.colors().map(|(name, color)| swatch(name, color))),
            ))
            .child(section_panel(
                "Lengths",
                row()
                    .flex_wrap()
                    .gap(px(24.0))
                    .children(TOKENS.lengths().map(|(name, length)| {
                        Label::new(format!("--cl-{name}: {}px", f32::from(length)))
                    })),
            ))
            .into_any_element()
    }
}

/// A 160 × 100 gradient with a transparent corner.
fn picture() -> Option<ImageData> {
    let (width, height) = (160_u32, 100_u32);
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let a = if x + y < 40 { 0 } else { 255 };
            rgba.extend([(x * 255 / width) as u8, (y * 255 / height) as u8, 200, a]);
        }
    }
    ImageData::from_rgba(width, height, rgba)
}

fn panel(color: Rgba) -> catchlight_ui::gpui::Div {
    column()
        .gap(px(10.0))
        .p(px(16.0))
        .bg(color)
        .border_1()
        .border_color(TOKENS.border)
        .rounded(TOKENS.radius_large)
}

pub fn section_panel(title: &'static str, content: impl IntoElement) -> impl IntoElement {
    panel(TOKENS.mantle)
        .child(Label::heading(title))
        .child(content)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.timing.start(window);
        let content = match SECTIONS[self.section] {
            "Basics" => self.basics(cx),
            "Buttons" => self.buttons(cx),
            "Text" => self.text(),
            "Inputs" => self.inputs(cx),
            "Layout" => self.layout(cx),
            "Menus" => self.menus(cx),
            "Overlays" => self.overlays(cx),
            "Lists" => self.lists(cx),
            "Parts" => self.parts(cx),
            "Forms" => self.forms(cx),
            "Scale" => self.scale(window, cx),
            _ => self.tokens(),
        };
        let side = column()
            .w(px(150.0))
            .flex_none()
            .gap(px(2.0))
            .p(px(8.0))
            .bg(TOKENS.mantle)
            .border_r_1()
            .border_color(TOKENS.border)
            .children(SECTIONS.iter().enumerate().map(|(index, name)| {
                Button::new(SharedString::from(format!("section-{name}")), *name)
                    .selected(index == self.section)
                    .full_width(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.section = index;
                        cx.notify();
                    }))
            }));
        let open = self.open_overlays(cx);
        let root = column()
            .id("gallery")
            .track_focus(&self.focus)
            .size_full()
            .bg(TOKENS.crust);
        self.on_menu_actions(root, cx)
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(side.h_full())
                    .child(
                        div()
                            .id("section")
                            .flex_1()
                            .h_full()
                            .overflow_y_scroll()
                            .p(px(16.0))
                            .child(content),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(16.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(TOKENS.border)
                    .child(Label::hint(format!(
                        "{} clicks and changes heard; last: {}; {}",
                        self.heard,
                        self.last,
                        if is_typing(window, cx) {
                            "typing"
                        } else {
                            "not typing"
                        }
                    ))),
            )
            .children(open)
            .child(self.timing.end())
    }
}

fn main() {
    let wanted = std::env::args().nth(1).unwrap_or_default();
    let section = SECTIONS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(&wanted))
        .unwrap_or(0);
    run(move |cx| {
        menus::bind(cx);
        open_window(
            "Catchlight gallery",
            None,
            cx,
            move |window, cx| {
                window.resize(size(px(1360.0), px(880.0)));
                Gallery::new(section, window, cx)
            },
            |opened, cx| {
                if let Err(error) = opened {
                    eprintln!("gallery: {error}");
                    cx.quit();
                }
            },
        );
    });
}
