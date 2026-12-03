//! The artwork tab: the model's textures with their thumbnails, and the
//! parts that draw them (`AssetsPanel` in `properties-panel.tsx`).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use catchlight_editor_protocol::{SessionId, TexId};
use catchlight_editor_workbench::panels::structure as words;
use catchlight_editor_workbench::chrome::ArtworkImport;
use catchlight_editor_workbench::panels::structure::{ArtworkRow, ArtworkView};
use catchlight_ui::gpui::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use catchlight_ui::{
    Image, ImageData, SearchField, TOKENS, TextFieldState, VirtualList, column, tooltip,
};

use super::compose::{Acts, clipped};
use super::official::empty_state;
use crate::bench::Bench;
use crate::controls::icon;

/// A decoded thumbnail, kept while the workbench hands out the same one.
struct Thumbnail {
    decoded: usize,
    image: ImageData,
}

pub struct View {
    bench: Entity<Bench>,
    acts: Acts,
    search: TextFieldState,
    watch: super::Watch<(ArtworkView, ArtworkImport)>,
    thumbnails: HashMap<TexId, Thumbnail>,
    /// Some row's thumbnail is still decoding.
    waiting: Rc<Cell<bool>>,
    _observing: Subscription,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = TextFieldState::new(words::ARTWORK_SEARCH_PLACEHOLDER, window, cx);
        if let Some(replica) = bench.read(cx).workbench().shown(session) {
            search.set_value(replica.artwork_panel().search, window, cx);
        }
        let watch = super::Watch::new(session, |workbench, session| {
            let view = workbench.shown(session)?.artwork_panel();
            Some((view, workbench.artwork_import()))
        });
        let waiting = Rc::new(Cell::new(false));
        // The view is touched only when its data changed or a thumbnail may
        // have decoded, which changes what shows without changing the data
        // (see `crate::watch`).
        let (id, view) = (cx.entity_id(), cx.weak_entity());
        let observing = App::observe(cx, &bench, {
            let waiting = waiting.clone();
            move |bench, cx| {
                let Some(this) = view.upgrade() else {
                    return;
                };
                let changed = this.read(cx).watch.heard(id, bench.read(cx).workbench());
                if !(changed || waiting.get()) || this.read(cx).watch.stale() {
                    return;
                }
                this.update(cx, |this, cx| {
                    let decoded = this.view(cx).is_some_and(|shown| this.thumbnails(&shown.0, cx));
                    if changed || decoded {
                        cx.notify();
                    }
                });
            }
        });
        Self {
            acts: Acts::new(bench.clone(), session),
            _observing: observing,
            watch,
            bench,
            search,
            thumbnails: HashMap::new(),
            waiting,
        }
    }

    fn view(&mut self, cx: &Context<Self>) -> Option<Rc<(ArtworkView, ArtworkImport)>> {
        self.watch.get(&self.bench, cx)
    }

    /// The thumbnail of each row, once decoded, and whether any came or
    /// went. Asking starts a decode that the next pump runs, so a pump
    /// follows any that are missing.
    fn thumbnails(&mut self, view: &ArtworkView, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let mut waiting = false;
        let mut seen = Vec::with_capacity(view.rows.len());
        let mut fresh = Vec::new();
        {
            let workbench = self.bench.read(cx).workbench();
            let Some(replica) = workbench.shown(self.acts.session()) else {
                return false;
            };
            for row in &view.rows {
                seen.push(row.texture.clone());
                let Some(decoded) = replica.texture_thumbnail(&row.texture) else {
                    waiting = true;
                    continue;
                };
                let key = std::sync::Arc::as_ptr(&decoded) as usize;
                if !self
                    .thumbnails
                    .get(&row.texture)
                    .is_some_and(|thumbnail| thumbnail.decoded == key)
                {
                    fresh.push((row.texture.clone(), key, decoded));
                }
            }
        }
        for (texture, key, decoded) in fresh {
            let Some(image) =
                ImageData::from_rgba(decoded.width, decoded.height, decoded.rgba.clone())
            else {
                continue;
            };
            let thumbnail = Thumbnail {
                decoded: key,
                image,
            };
            changed = true;
            if let Some(old) = self.thumbnails.insert(texture, thumbnail) {
                old.image.release(cx);
            }
        }
        // Rows a search hides keep theirs; textures the model lost go.
        if view.search.trim().is_empty() {
            let gone: Vec<TexId> = self
                .thumbnails
                .keys()
                .filter(|texture| !seen.contains(texture))
                .cloned()
                .collect();
            for texture in gone {
                if let Some(old) = self.thumbnails.remove(&texture) {
                    changed = true;
                    old.image.release(cx);
                }
            }
        }
        self.waiting.set(waiting);
        if waiting {
            let bench = self.bench.clone();
            cx.defer(move |cx| bench.update(cx, Bench::pump));
        }
        changed
    }
}

/// A row's height: the 46 px thumbnail and 8 px padding around it.
const ROW_HEIGHT: f32 = 62.0;

fn artwork_row(
    row: &ArtworkRow,
    index: usize,
    thumbnail: Option<&ImageData>,
    inert: bool,
    acts: &Acts,
) -> AnyElement {
    let t = &TOKENS;
    let thumbnail: AnyElement = match thumbnail {
        Some(image) => Image::thumbnail(image).into_any_element(),
        None => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(46.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .children(
                icon(words::THUMBNAIL_PLACEHOLDER_ICON)
                    .map(|icon| icon.sized(px(18.0)).text_color(t.text_dim)),
            )
            .into_any_element(),
    };
    let mut item = div()
        .id(("artwork", index))
        .flex()
        .items_center()
        .gap(px(10.0))
        .w_full()
        .p(px(8.0))
        .rounded(t.radius)
        .tooltip(tooltip(row.tooltip.clone()))
        .child(thumbnail)
        .child(
            column()
                .flex_1()
                .min_w_0()
                .child(
                    clipped(row.name.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight(450.0))
                        .text_color(t.text),
                )
                .child(
                    div()
                        .mt(px(3.0))
                        .text_size(t.font_size_small)
                        .text_color(t.text_dim)
                        .child(row.size.clone()),
                ),
        );
    item = if row.pressed {
        item.bg(t.accent_soft)
    } else {
        item.hover(|style| style.bg(TOKENS.row_hover))
    };
    if !inert {
        let (acts, texture) = (acts.clone(), row.texture.clone());
        item = item.cursor_pointer().on_click(move |_, _, cx| {
            acts.bench(cx, |workbench, session| {
                workbench.select_artwork_owner(session, &texture).ok();
            });
        });
    }
    item.into_any_element()
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("artwork");
        // A view that did not show reads its thumbnails here, once; after,
        // its observer does.
        let first = self.watch.stale();
        let Some(shown) = self.view(cx) else {
            return column();
        };
        if first {
            self.thumbnails(&shown.0, cx);
        }
        let acts = self.acts.clone();
        let search = SearchField::new("artwork-search", &self.search, words::ARTWORK_SEARCH_LABEL)
            .on_change({
                let acts = acts.clone();
                move |text: &SharedString, _, cx| {
                    let text = text.to_string();
                    acts.shown(cx, |replica| replica.set_artwork_search(text));
                }
            });
        let panel = column()
            .size_full()
            .child(div().flex_none().m(px(14.0)).child(search));
        let import = div()
            .flex_none()
            .mx(px(12.0))
            .mb(px(12.0))
            .child(Acts::import_artwork("artwork-import", &shown.1));
        if let Some(empty) = &shown.0.empty {
            return panel.child(empty_state(empty)).child(import);
        }
        let thumbnails: Vec<Option<ImageData>> = shown
            .0
            .rows
            .iter()
            .map(|row| {
                self.thumbnails
                    .get(&row.texture)
                    .map(|thumbnail| thumbnail.image.clone())
            })
            .collect();
        let count = shown.0.rows.len();
        let list = VirtualList::new("artwork-list", count, move |index, _, _| {
            let view = &shown.0;
            artwork_row(
                &view.rows[index],
                index,
                thumbnails[index].as_ref(),
                view.inert,
                &acts,
            )
        })
        .row_height(px(ROW_HEIGHT))
        .size_full();
        panel
            .child(div().flex_1().min_h_0().px(px(12.0)).pb(px(12.0)).child(list))
            .child(import)
    }
}
