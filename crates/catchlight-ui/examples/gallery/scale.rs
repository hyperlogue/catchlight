//! Content that grows with the model: a thousand rows and cards drawn only
//! where they show, and sixty plain fields or sliders to time against.

use std::rc::Rc;

use catchlight_ui::gpui::{
    AnyElement, App, Context, Edges, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, GridSection, Icon, IconButton, Label, NumberField, Reveal, Segment,
    Segmented, Select, Slider, TOKENS, VirtualGrid, VirtualList, VirtualScroll, VirtualSections,
    column, row,
};

use crate::{Gallery, section_panel};

const ITEMS: usize = 1000;
const PLAIN: usize = 60;

/// What the scale section shows and its owner keeps.
pub struct Scale {
    case: SharedString,
    values: Rc<Vec<f64>>,
    kinds: Rc<Vec<SharedString>>,
    list: VirtualScroll,
    grid: VirtualScroll,
    sections: VirtualScroll,
    /// The sections case's selected item, drawn taller.
    selected: Option<usize>,
}

impl Scale {
    pub fn new() -> Self {
        Self {
            case: std::env::var("GALLERY_CASE")
                .unwrap_or_else(|_| "list".into())
                .into(),
            values: Rc::new(vec![0.5; ITEMS]),
            kinds: Rc::new(vec!["eye".into(); ITEMS]),
            list: VirtualScroll::new(),
            grid: VirtualScroll::new(),
            sections: VirtualScroll::new(),
            selected: None,
        }
    }
}

/// Sets item `index`'s value and reports it.
fn set_value(gallery: &WeakEntity<Gallery>, index: usize, value: f64, cx: &mut App) {
    gallery
        .update(cx, |this, cx| {
            Rc::make_mut(&mut this.scale.values)[index] = value;
            this.heard(format!("item {index}: {value}"), cx);
        })
        .ok();
}

/// A param card as the Params dock draws one: the key and name, with its
/// comment and settings buttons over the name's end on hover, then a
/// slider and the value's field; the first card is selected and adds its
/// range line under them.
fn card(
    index: usize,
    value: f64,
    gallery: &WeakEntity<Gallery>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = &TOKENS;
    let (slid, typed) = (gallery.clone(), gallery.clone());
    let selected = index == 0;
    // Built only on a hovered or selected card, or one holding the focus.
    let reveal = Reveal::new(("scale-card-tools", index), window, cx).show(selected);
    let tools = reveal.build(window, cx, |_, _| {
        row()
            .absolute()
            .right_0()
            .gap(px(2.0))
            .rounded(t.radius)
            .bg(t.surface_raised)
            .child(IconButton::new(("card-comment", index), Icon::Comment, "Comment").compact(true))
            .child(
                IconButton::new(("card-settings", index), Icon::Settings, "Settings").compact(true),
            )
    });
    let head = row()
        .relative()
        .flex_grow(2.0)
        .flex_basis(px(0.0))
        .min_w_0()
        .gap(px(2.0))
        .child(
            row()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .min_h(px(24.0))
                .child(Icon::Key.sized(px(13.0)).text_color(t.accent))
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("param_{index}")),
                ),
        )
        .children(tools);
    let values = row()
        .flex_grow(3.0)
        .flex_basis(px(0.0))
        .min_w_0()
        .gap(px(8.0))
        .child(
            div().flex_1().min_w_0().child(
                Slider::new(("card-slider", index), value, 0.0, 1.0)
                    .on_change(move |value, _, cx| set_value(&slid, index, *value, cx)),
            ),
        )
        .child(
            div().flex_none().w(px(54.0)).child(
                NumberField::new(("card-number", index), "Value", value)
                    .min(0.0)
                    .max(1.0)
                    .on_commit(move |value, _, cx| set_value(&typed, index, *value, cx)),
            ),
        );
    let mut body = column()
        .w_full()
        .child(row().gap(px(8.0)).child(head).child(values));
    if selected {
        body = body.child(
            row()
                .mt(px(-4.0))
                .child(div().flex_grow(2.0).flex_basis(px(0.0)))
                .child(
                    row()
                        .flex_grow(3.0)
                        .flex_basis(px(0.0))
                        .justify_between()
                        .pl(px(8.0))
                        .pr(px(62.0))
                        .text_size(px(10.5))
                        .text_color(t.text_dim)
                        .child("0")
                        .child(
                            Button::new(("card-reset", index), "Reset")
                                .variant(ButtonVariant::Text)
                                .compact(true),
                        )
                        .child("1"),
                ),
        );
    }
    let frame = reveal
        .host(div().id(("scale-card", index)))
        .min_h(px(30.0))
        .pl(px(8.0))
        .pr(px(6.0))
        .rounded(t.radius)
        .flex()
        .items_center()
        .child(body);
    if selected {
        frame.bg(t.accent_soft).into_any_element()
    } else {
        frame
            .hover(|style| style.bg(TOKENS.row_hover))
            .into_any_element()
    }
}

/// The sections case: posed, driven and held items under headings, as the
/// Params panel lays them out; every fifth is driven and a line taller, and
/// the selected one taller again.
const SECTIONS: [(&str, usize); 3] = [("Posed", 400), ("Driven", 400), ("Held", 200)];

/// A sections-case item's height: a plain card, a line for being driven
/// and one for being selected.
fn item_height(global: usize, selected: Option<usize>) -> Pixels {
    let mut height = 30.0;
    if global.is_multiple_of(5) {
        height += 16.0;
    }
    if selected == Some(global) {
        height += 16.0;
    }
    px(height)
}

impl Gallery {
    fn sections_case(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.scale.selected;
        let gallery = cx.entity().downgrade();
        let mut grid =
            VirtualSections::new("scale-sections", px(260.0)).scroll(&self.scale.sections);
        // Each heading counts as an item, so the sections' items start
        // past the headings before them.
        let mut start = 0;
        for (index, (name, count)) in SECTIONS.into_iter().enumerate() {
            if index > 0 {
                grid = grid.section(GridSection::full(
                    // The hint wraps below 420 px.
                    |width| {
                        if width < px(420.0) {
                            px(37.0)
                        } else {
                            px(21.0)
                        }
                    },
                    move |_, _| {
                        row()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .child(Label::heading(name))
                            .child(Label::hint("Set by other params").small(true))
                            .flex_wrap()
                            .into_any_element()
                    },
                ));
                start += 1;
            }
            let first = start;
            let gallery = gallery.clone();
            grid = grid.section(
                GridSection::items(
                    count,
                    move |i| item_height(first + i, selected),
                    move |i, _, _| {
                        let global = first + i;
                        let chosen = gallery.clone();
                        let mut card = column()
                            .id(("section-card", global))
                            .size_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .gap(px(2.0))
                            .rounded(TOKENS.radius)
                            .bg(if selected == Some(global) {
                                TOKENS.accent_soft
                            } else {
                                TOKENS.surface
                            })
                            .child(Label::new(format!("{name} {i}")).small(true))
                            .on_click(move |_, _, cx| {
                                chosen
                                    .update(cx, |this, cx| {
                                        this.scale.selected = Some(global);
                                        this.heard(format!("selected item {global}"), cx);
                                    })
                                    .ok();
                            });
                        if global.is_multiple_of(5) {
                            card = card.child(Label::hint("Driven by head_yaw").small(true));
                        }
                        if selected == Some(global) {
                            card = card.child(Label::hint("0 · Reset · 1").small(true));
                        }
                        card.into_any_element()
                    },
                )
                .gap(px(10.0))
                .row_gap(px(1.0))
                .padding(Edges {
                    top: px(0.0),
                    right: px(8.0),
                    bottom: px(10.0),
                    left: px(8.0),
                }),
            );
            start += count;
        }
        let to = self.scale.sections.clone();
        let pick = cx.entity().downgrade();
        column()
            .gap(px(8.0))
            .child(
                row()
                    .gap(px(8.0))
                    .child(Button::new("sections-to-700", "Show item 700").on_click(
                        move |_, window, _| {
                            to.scroll_to_item(700);
                            window.refresh();
                        },
                    ))
                    .child(
                        Button::new("sections-select-700", "Select item 700").on_click(
                            move |_, _, cx| {
                                pick.update(cx, |this, cx| {
                                    this.scale.selected = Some(700);
                                    this.scale.sections.scroll_to_item(700);
                                    cx.notify();
                                })
                                .ok();
                            },
                        ),
                    ),
            )
            .child(grid.h(px(560.0)))
            .into_any_element()
    }

    pub fn scale(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.scale;
        let gallery = cx.entity().downgrade();
        let cases = Segmented::new("scale-case")
            .segment(Segment::new("list", "List of 1,000"))
            .segment(Segment::new("grid", "Grid of 1,000"))
            .segment(Segment::new("sections", "1,000 in sections"))
            .segment(Segment::new("numbers", "60 number fields"))
            .segment(Segment::new("sliders", "60 sliders"))
            .segment(Segment::new("cards", "60 cards, all drawn"))
            .selected(s.case.clone())
            .on_change(cx.listener(|this, case: &SharedString, _, cx| {
                this.scale.case = case.clone();
                cx.notify();
            }));
        let body = match s.case.as_ref() {
            "list" => {
                let (values, kinds) = (s.values.clone(), s.kinds.clone());
                let list = VirtualList::new("scale-list", ITEMS, move |index, _, _| {
                    let (typed, chosen) = (gallery.clone(), gallery.clone());
                    let mut line = row()
                        .gap(px(10.0))
                        .h_full()
                        .px(px(8.0))
                        .border_b_1()
                        .border_color(TOKENS.border)
                        .child(div().w(px(80.0)).child(Label::new(format!("Row {index}"))))
                        .child(
                            div().w(px(90.0)).child(
                                NumberField::new(("row-number", index), "Value", values[index])
                                    .compact(true)
                                    .on_commit(move |value, _, cx| {
                                        set_value(&typed, index, *value, cx);
                                    }),
                            ),
                        );
                    if index % 10 == 0 {
                        line = line.child(
                            div().w(px(120.0)).child(
                                Select::new(("row-kind", index))
                                    .option("eye", "Eye")
                                    .option("brow", "Brow")
                                    .option("mouth", "Mouth")
                                    .selected(Some(kinds[index].clone()))
                                    .compact(true)
                                    .on_change(move |kind: &SharedString, _, cx| {
                                        let kind = kind.clone();
                                        chosen
                                            .update(cx, |this, cx| {
                                                Rc::make_mut(&mut this.scale.kinds)[index] =
                                                    kind.clone();
                                                this.heard(format!("row {index}: {kind}"), cx);
                                            })
                                            .ok();
                                    }),
                            ),
                        );
                    }
                    line.child(
                        Icon::Help
                            .with_tooltip(("row-tip", index), format!("Row {index} of 1,000")),
                    )
                    .into_any_element()
                })
                .row_height(px(36.0))
                .scroll(&s.list)
                .h(px(560.0));
                let to = s.list.clone();
                column()
                    .gap(px(8.0))
                    .child(Button::new("list-to-500", "Show row 500").on_click(
                        move |_, window, _| {
                            to.scroll_to_item(500);
                            window.refresh();
                        },
                    ))
                    .child(list)
                    .into_any_element()
            }
            "sections" => self.sections_case(cx),
            "grid" => {
                let values = s.values.clone();
                let grid =
                    VirtualGrid::new("scale-grid", ITEMS, px(260.0), move |index, window, cx| {
                        card(index, values[index], &gallery, window, cx)
                    })
                    .scroll(&s.grid)
                    .h(px(560.0));
                let to = s.grid.clone();
                column()
                    .gap(px(8.0))
                    .child(Button::new("grid-to-500", "Show card 500").on_click(
                        move |_, window, _| {
                            to.scroll_to_item(500);
                            window.refresh();
                        },
                    ))
                    .child(grid)
                    .into_any_element()
            }
            "numbers" => row()
                .flex_wrap()
                .gap(px(8.0))
                .children((0..PLAIN).map(|index| {
                    let typed = gallery.clone();
                    div().w(px(100.0)).child(
                        NumberField::new(("plain-number", index), "Value", s.values[index])
                            .compact(true)
                            .on_commit(move |value, _, cx| set_value(&typed, index, *value, cx)),
                    )
                }))
                .into_any_element(),
            "sliders" => row()
                .flex_wrap()
                .gap(px(8.0))
                .children((0..PLAIN).map(|index| {
                    let slid = gallery.clone();
                    div().w(px(160.0)).child(
                        Slider::new(("plain-slider", index), s.values[index], 0.0, 1.0)
                            .on_change(move |value, _, cx| set_value(&slid, index, *value, cx)),
                    )
                }))
                .into_any_element(),
            _ => row()
                .flex_wrap()
                .gap(px(8.0))
                .children((0..PLAIN).map(|index| {
                    div()
                        .w(px(300.0))
                        .child(card(index, s.values[index], &gallery, window, cx))
                }))
                .into_any_element(),
        };
        column()
            .gap(px(12.0))
            .child(cases)
            .child(section_panel("Drawn only where they show", body))
            .into_any_element()
    }
}
