//! The clip list in the review room's left panel: a search field, then a
//! folding section for each version's review clips, newest first, and the
//! model's animations. Picking a clip holds it on the character and brings
//! up the rail under the viewport.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::room::clips::{ClipItem, ClipRef};
use catchlight_editor_workbench::room::shelf::{ClipShelf, ShelfKey, ShelfSection};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use catchlight_ui::{Icon, Label, ScrollArea, SearchField, TOKENS, TextFieldState, column, row, tooltip};

use super::official::id;
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    watch: super::Watch<ClipShelf>,
    search: TextFieldState,
}

fn key_text(key: ShelfKey) -> String {
    match key {
        ShelfKey::Version(Some(version)) => format!("v{version}"),
        ShelfKey::Version(None) => "none".to_owned(),
        ShelfKey::Animations => "animations".to_owned(),
    }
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
            search: TextFieldState::new(
                catchlight_editor_workbench::room::shelf::CLIP_SEARCH,
                window,
                cx,
            ),
            bench,
            session,
        }
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench
            .update(cx, |bench, cx| bench.act(cx, |workbench| action(workbench)))
    }

    fn item(&self, item: &ClipItem, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let session = self.session;
        let clip = item.clip.clone();
        let key = match &item.clip {
            ClipRef::Review(clip) => format!("review {clip}"),
            ClipRef::Animation(name) => format!("animation {name}"),
        };
        let mut line = row()
            .id(id(format!("clip item {key}")))
            .gap(px(6.0))
            .min_w_0()
            .h(px(26.0))
            .pl(px(24.0))
            .pr(px(8.0))
            .cursor_pointer()
            .when(item.selected, |line| line.bg(t.accent_soft))
            .when(!item.selected, |line| {
                line.hover(|style| style.bg(TOKENS.row_hover))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let clip = clip.clone();
                this.act(cx, |workbench| drop(workbench.pick_clip(session, clip)));
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.0))
                    .text_color(if item.selected { t.text } else { t.text_secondary })
                    .child(item.title.clone()),
            );
        line = line.tooltip(tooltip(match &item.note {
            Some(note) => format!("{}\n{note}", item.title),
            None => item.title.clone(),
        }));
        if item.comments > 0 {
            line = line.child(
                row()
                    .flex_none()
                    .gap(px(2.0))
                    .child(Icon::Comment.sized(px(11.0)).text_color(t.text_dim))
                    .child(
                        Label::new(item.comments.to_string())
                            .small(true)
                            .color(t.text_dim),
                    ),
            );
        }
        line.child(
            div().flex_none().child(
                Label::new(item.length_text.clone())
                    .small(true)
                    .color(t.text_dim),
            ),
        )
        .into_any_element()
    }

    fn section(&self, section: &ShelfSection, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let (session, key, open) = (self.session, section.key, section.open);
        let mut head = row()
            .id(id(format!("clip section {}", key_text(key))))
            .gap(px(6.0))
            .min_w_0()
            .h(px(28.0))
            .px(px(8.0))
            // Unfolded by a search, it keeps its chevron so the headings
            // stay in line.
            .child(
                if open { Icon::Down } else { Icon::Chevron }
                    .sized(px(12.0))
                    .text_color(if section.folds {
                        t.text_dim
                    } else {
                        t.border_strong
                    }),
            )

            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_secondary)
                    .child(section.heading.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .child(Label::new(section.count.to_string()).small(true).color(t.text_dim)),
            );
        if section.folds {
            head = head
                .cursor_pointer()
                .hover(|style| style.bg(TOKENS.row_hover))
                .tooltip(tooltip(section.fold_title))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| {
                        workbench.fold_clip_section(session, key, !open);
                    });
                }));
        }
        column()
            .child(head)
            .children(section.clips.iter().map(|item| self.item(item, cx)))
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("clips");
        let Some(shelf) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let shelf = (*shelf).clone();
        let session = self.session;
        let bench = self.bench.clone();
        let search = SearchField::new("clip-search", &self.search, "search clips").on_change(
            move |text: &SharedString, _, cx| {
                let text = text.to_string();
                bench.update(cx, |bench, cx| {
                    bench.act(cx, |workbench| workbench.set_clip_search(session, &text));
                });
            },
        );
        let mut list = column().pb(px(8.0));
        if let Some(empty) = shelf.empty {
            list = list.child(div().p(px(10.0)).child(Label::hint(empty).small(true)));
        }
        if let Some(none) = &shelf.no_match {
            list = list.child(div().p(px(10.0)).child(Label::hint(none.clone()).small(true)));
        }
        for section in &shelf.sections {
            list = list.child(self.section(section, cx));
        }
        column()
            .size_full()
            .min_h_0()
            .child(div().flex_none().p(px(8.0)).child(search))
            .child(
                ScrollArea::new("clip-list")
                    .flex_1()
                    .min_h_0()
                    .child(list),
            )
            .into_any_element()
    }
}

/// The list's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<ClipShelf> {
    workbench.clip_shelf(session)
}
