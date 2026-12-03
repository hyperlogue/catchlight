//! Content that grows with the model: a thousand rows and cards drawn only
//! where they show, and sixty plain fields or sliders to time against.

use std::rc::Rc;

use catchlight_ui::gpui::{
    AnyElement, App, Context, IntoElement, ParentElement as _, SharedString, Styled as _,
    WeakEntity, div, px,
};
use catchlight_ui::{
    Button, Icon, Label, NumberField, Segment, Segmented, Select, Slider, TOKENS, VirtualGrid,
    VirtualList, VirtualScroll, column, row,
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

/// A param card as the Params dock draws one: its name, a slider and the
/// value's field.
fn card(index: usize, value: f64, gallery: &WeakEntity<Gallery>) -> AnyElement {
    let (slid, typed) = (gallery.clone(), gallery.clone());
    column()
        .gap(px(6.0))
        .p(px(10.0))
        .rounded(TOKENS.radius)
        .bg(TOKENS.surface)
        .child(Label::new(format!("param_{index}")).small(true))
        .child(
            row()
                .gap(px(8.0))
                .child(
                    div().flex_1().child(
                        Slider::new(("card-slider", index), value, 0.0, 1.0)
                            .on_change(move |value, _, cx| set_value(&slid, index, *value, cx)),
                    ),
                )
                .child(
                    div().w(px(64.0)).child(
                        NumberField::new(("card-number", index), "Value", value)
                            .compact(true)
                            .step(0.05)
                            .on_commit(move |value, _, cx| set_value(&typed, index, *value, cx)),
                    ),
                ),
        )
        .into_any_element()
}

impl Gallery {
    pub fn scale(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.scale;
        let gallery = cx.entity().downgrade();
        let cases = Segmented::new("scale-case")
            .segment(Segment::new("list", "List of 1,000"))
            .segment(Segment::new("grid", "Grid of 1,000"))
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
            "grid" => {
                let values = s.values.clone();
                let grid = VirtualGrid::new("scale-grid", ITEMS, px(220.0), move |index, _, _| {
                    card(index, values[index], &gallery)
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
                        .w(px(220.0))
                        .child(card(index, s.values[index], &gallery))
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
