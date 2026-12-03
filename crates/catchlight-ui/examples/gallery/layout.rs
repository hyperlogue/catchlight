//! The layout section: splits, the dock, tabs, segments and scrolling.

use catchlight_ui::gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, div,
    px,
};
use catchlight_ui::{
    Dock, DocumentTab, DocumentTabs, Edge, Icon, IconButton, Label, ScrollArea, Segment, Segmented,
    Split, TOKENS, Tab, TabStrip, ToggleChip, column, row,
};

use crate::{Gallery, section_panel};

/// What the layout section shows and its owner keeps.
pub struct Layout {
    structure: Pixels,
    dock: Pixels,
    dock_open: bool,
    dock_tab: SharedString,
    panel_tab: SharedString,
    mode: SharedString,
    documents: Vec<(SharedString, bool)>,
    current: Option<SharedString>,
    opened: usize,
}

impl Layout {
    pub fn new() -> Self {
        Self {
            structure: px(248.0),
            dock: px(150.0),
            dock_open: true,
            dock_tab: "params".into(),
            panel_tab: "structure".into(),
            mode: "arrange".into(),
            documents: vec![
                ("lan.clm".into(), true),
                ("mira.clm".into(), false),
                ("a-model-with-a-very-long-name.clm".into(), false),
            ],
            current: Some("lan.clm".into()),
            opened: 0,
        }
    }
}

impl Gallery {
    pub fn layout(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.layout;
        let documents =
            s.documents
                .iter()
                .fold(DocumentTabs::new("documents"), |tabs, (name, dirty)| {
                    tabs.tab(
                        DocumentTab::new(name.clone(), name.clone())
                            .dirty(*dirty)
                            .close_label(format!("Close {}", name.trim_end_matches(".clm"))),
                    )
                });
        let documents = documents
            .current(s.current.clone())
            .on_select(cx.listener(|this, value: &SharedString, _, cx| {
                this.layout.current = Some(value.clone());
                this.heard(format!("document {value} selected"), cx);
            }))
            .on_close(cx.listener(|this, value: &SharedString, _, cx| {
                this.layout.documents.retain(|(name, _)| name != value);
                if this.layout.current.as_ref() == Some(value) {
                    this.layout.current =
                        this.layout.documents.first().map(|(name, _)| name.clone());
                }
                this.heard(format!("document {value} closed"), cx);
            }))
            .on_new(
                "New model",
                cx.listener(|this, _, _, cx| {
                    this.layout.opened += 1;
                    let name: SharedString = format!("untitled-{}.clm", this.layout.opened).into();
                    this.layout.documents.push((name.clone(), false));
                    this.layout.current = Some(name);
                    this.heard("new document", cx);
                }),
            );

        let modes = Segmented::new("modes")
            .segment(Segment::new("arrange", "Arrange").icon(Icon::Select))
            .segment(Segment::new("mesh", "Mesh").icon(Icon::Mesh).disabled(true))
            .segment(Segment::new("record", "Record").icon(Icon::Key))
            .segment(Segment::new("review", "Review").icon(Icon::Comment))
            .selected(s.mode.clone())
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                this.layout.mode = value.clone();
                this.heard(format!("mode {value}"), cx);
            }));

        let dock_tabs = TabStrip::new("dock-tabs")
            .tab(Tab::new("params", "Params").icon(Icon::Settings))
            .tab(Tab::new("bindings", "Bindings").icon(Icon::Link))
            .tab(
                Tab::new("controls", "Controls")
                    .icon(Icon::Control)
                    .count(Some(3)),
            )
            .tab(
                Tab::new("expressions", "Expressions")
                    .icon(Icon::Face)
                    .disabled(true),
            )
            .tab(
                Tab::new("animations", "Animations")
                    .icon(Icon::Film)
                    .hidden(true),
            )
            .selected(s.dock_tab.clone())
            .on_select(cx.listener(|this, value: &SharedString, _, cx| {
                this.layout.dock_tab = value.clone();
                this.layout.dock_open = true;
                this.heard(format!("dock tab {value}"), cx);
            }));
        let open = s.dock_open;
        let dock = Dock::new("dock")
            .open(open)
            .tabs(dock_tabs)
            .action(ToggleChip::new("motion", "Motion").icon(Icon::Play))
            .action(IconButton::new("reset-pose", Icon::Reset, "Reset pose"))
            .action(
                IconButton::new(
                    "collapse",
                    if open { Icon::Down } else { Icon::Chevron },
                    if open {
                        "Collapse posing tools"
                    } else {
                        "Expand posing tools"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.layout.dock_open = !this.layout.dock_open;
                    this.heard(format!("dock open {}", this.layout.dock_open), cx);
                })),
            )
            .body(
                column()
                    .p(px(12.0))
                    .gap(px(6.0))
                    .children((1..=12).map(|n| Label::hint(format!("{} row {n}", s.dock_tab)))),
            );

        let center = Split::new("dock-split", Edge::Bottom, s.dock)
            .limits(px(110.0), px(420.0))
            .default_size(px(150.0))
            .collapsed(!open)
            .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                this.layout.dock = *size;
                this.heard(format!("dock height {:.0}", f32::from(*size)), cx);
            }))
            .rest(
                column()
                    .size_full()
                    .bg(TOKENS.crust)
                    .p(px(12.0))
                    .gap(px(12.0))
                    .child(documents)
                    .child(modes)
                    .child(Label::hint("Drag the handles; focus one and press arrows or Home; double-click to reset.")),
            )
            .pane(dock);

        let structure = column()
            .size_full()
            .bg(TOKENS.mantle)
            .rounded(TOKENS.radius_large)
            .border_1()
            .border_color(TOKENS.border)
            .child(
                TabStrip::new("panel-tabs")
                    .tab(Tab::new("structure", "Structure"))
                    .tab(Tab::new("assets", "Artwork"))
                    .tab(Tab::new("review", "Review").count(Some(2)).attention(true))
                    .selected(s.panel_tab.clone())
                    .on_select(cx.listener(|this, value: &SharedString, _, cx| {
                        this.layout.panel_tab = value.clone();
                        this.heard(format!("panel tab {value}"), cx);
                    })),
            )
            .child(
                ScrollArea::new("structure-scroll")
                    .flex_1()
                    .p(px(12.0))
                    .child(column().gap(px(4.0)).children(
                        (1..=40).map(|n| Label::new(format!("{} line {n}", s.panel_tab))),
                    )),
            );

        let workspace = Split::new("structure-split", Edge::Left, s.structure)
            .limits(px(180.0), px(400.0))
            .default_size(px(248.0))
            .gap(TOKENS.gutter)
            .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                this.layout.structure = *size;
                this.heard(format!("structure width {:.0}", f32::from(*size)), cx);
            }))
            .pane(structure)
            .rest(center);

        column()
            .gap(px(16.0))
            .child(section_panel(
                "Split panes, the dock, tabs and segments",
                div().h(px(560.0)).child(workspace),
            ))
            .child(section_panel(
                "Sizes",
                row()
                    .gap(px(16.0))
                    .child(Label::hint(format!(
                        "structure {:.0} px",
                        f32::from(s.structure)
                    )))
                    .child(Label::hint(format!("dock {:.0} px", f32::from(s.dock)))),
            ))
            .into_any_element()
    }
}
