//! The versions menu: the top bar's trigger naming what the viewport
//! shows, the list that chooses Live or a saved version, the field that
//! saves a new one, and the banner over a held version.

use std::time::{SystemTime, UNIX_EPOCH};

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::panels::versions::{Banner, VersionRow, VersionsView};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, App, Context, Entity, ExternalPaths, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Icon, Label, ListRow, Popover, TOKENS, Tag, TextField, TextFieldState,
    column, row, tooltip,
};

use crate::bench::Bench;
use crate::panels::official::id;
use crate::watch::Watch;

/// Milliseconds since the Unix epoch, as [`Workbench::versions_view`]
/// takes the time.
///
/// [`Workbench::versions_view`]: catchlight_editor_workbench::Workbench::versions_view
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The trigger and the list it opens, for the active tab.
pub struct Menu {
    bench: Entity<Bench>,
    open: bool,
    /// The save field shows in place of its button.
    saving: bool,
    label: TextFieldState,
    watch: Watch<(SessionId, VersionsView)>,
}

impl Menu {
    pub fn new(bench: Entity<Bench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            watch: Watch::always(|workbench| {
                let session = workbench.active()?;
                Some((session, workbench.versions_view(session, now_ms())?))
            })
            .observe(&bench, cx),
            bench,
            open: false,
            saving: false,
            label: TextFieldState::new("", window, cx),
        }
    }

    /// Opens the list with the save field focused, as
    /// [`WindowAction::NewVersion`] asks.
    ///
    /// [`WindowAction::NewVersion`]: catchlight_editor_workbench::chrome::WindowAction::NewVersion
    pub fn ask_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = self.data(cx).is_some_and(|(_, view)| view.save.enabled);
        if !enabled {
            return;
        }
        self.open = true;
        self.start_saving(window, cx);
    }

    fn start_saving(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = true;
        self.label.set_value("", window, cx);
        // Opening, the popover focuses the field itself; open already, it
        // shows the field in place of the button that had the click.
        self.label.focus(window, cx);
        cx.notify();
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<(SessionId, VersionsView)> {
        self.watch.get(&self.bench, cx).map(|data| (*data).clone())
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.saving = false;
        cx.notify();
    }

    /// Shows `version`, or the live model for `None`, unless it shows now.
    fn pick(
        &mut self,
        session: SessionId,
        version: Option<u64>,
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        self.close(cx);
        if selected {
            return;
        }
        self.bench.update(cx, |bench, cx| {
            bench.act(cx, |workbench| match version {
                Some(version) => drop(workbench.open_version(session, version)),
                None => drop(workbench.back_to_current(session)),
            });
        });
    }

    fn save(&mut self, session: SessionId, label: &str, cx: &mut Context<Self>) {
        let saved = self.bench.update(cx, |bench, cx| {
            bench.act(cx, |workbench| {
                workbench.save_version(session, label).is_ok()
            })
        });
        if saved {
            self.close(cx);
        }
    }

    fn row(&self, session: SessionId, version: &VersionRow, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let (number, selected) = (version.version, version.selected);
        let mut title = row()
            .gap(px(6.0))
            .min_w_0()
            .child(Tag::new(version.badge.clone()).active(selected))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(t.text)
                    .child(version.title.clone()),
            );
        if version.accepted {
            title = title.child(
                row()
                    .flex_none()
                    .gap(px(3.0))
                    .child(Icon::Check.sized(px(12.0)).text_color(t.ok))
                    .child(Label::new("accepted").small(true).color(t.ok)),
            );
        }
        let who = match &version.time {
            Some(time) => format!("{} · {time}", version.author),
            None => version.author.clone(),
        };
        let detail = row()
            .gap(px(4.0))
            .pl(px(2.0))
            .when(version.agent, |line| {
                line.child(Icon::Spark.sized(px(11.0)).text_color(t.agent))
            })
            .child(Label::new(who).small(true).color(t.text_dim));
        ListRow::new(id(format!("version {number}")))
            .selected(selected)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pick(session, Some(number), selected, cx);
            }))
            .child(
                column()
                    .min_w_0()
                    .gap(px(2.0))
                    .when(version.automatic, |rows| rows.opacity(0.55))
                    .child(title)
                    .child(detail),
            )
            .into_any_element()
    }

    fn list(&self, session: SessionId, view: &VersionsView, cx: &mut Context<Self>) -> AnyElement {
        let current = &view.current;
        let selected = current.selected;
        let mut list = column().gap(px(2.0)).child(
            ListRow::new("version live")
                .selected(selected)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick(session, None, selected, cx);
                }))
                .child(
                    column()
                        .gap(px(2.0))
                        .child(Label::new(current.label))
                        .child(
                            Label::new(current.detail)
                                .small(true)
                                .color(TOKENS.text_dim),
                        ),
                ),
        );
        for version in &view.rows {
            list = list.child(self.row(session, version, cx));
        }
        if let Some(toggle) = &view.automatic {
            let shown = toggle.shown;
            list = list.child(
                div().px(px(4.0)).child(
                    Button::new("versions automatic", toggle.label.clone())
                        .compact(true)
                        .variant(ButtonVariant::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bench.update(cx, |bench, cx| {
                                bench.act(cx, |workbench| {
                                    workbench.show_automatic_versions(session, !shown);
                                });
                            });
                        })),
                ),
            );
        }
        if let Some(empty) = view.empty {
            list = list.child(div().px(px(8.0)).py(px(6.0)).child(Label::hint(empty)));
        }
        if let Some(kept) = &view.kept {
            list = list.child(div().px(px(8.0)).child(Label::hint(kept.text)));
            if let Some(problem) = &kept.problem {
                list = list.child(div().px(px(8.0)).child(Label::warning(problem.clone())));
            }
        }
        let save = &view.save;
        let form = if self.saving {
            let submit = save.submit;
            row()
                .gap(px(6.0))
                .child(
                    div().flex_1().min_w_0().child(
                        TextField::new(&self.label)
                            .compact(true)
                            .disabled(!save.enabled)
                            .on_commit(cx.listener(move |this, label: &SharedString, _, cx| {
                                this.save(session, label, cx);
                            })),
                    ),
                )
                .child(
                    Button::new("version save", submit)
                        .variant(ButtonVariant::Primary)
                        .compact(true)
                        .disabled(!save.enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let label = this.label.value(cx);
                            this.save(session, &label, cx);
                        })),
                )
                .into_any_element()
        } else {
            Button::new("version save open", save.open_label)
                .icon(Icon::Plus)
                .full_width(true)
                .disabled(!save.enabled)
                .on_click(cx.listener(|this, _, window, cx| this.start_saving(window, cx)))
                .into_any_element()
        };
        list.child(
            div()
                .mt(px(4.0))
                .pt(px(6.0))
                .border_t_1()
                .border_color(TOKENS.border)
                .child(form),
        )
        .into_any_element()
    }
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("versions");
        let Some((session, view)) = self.data(cx) else {
            return div().into_any_element();
        };
        let trigger = &view.trigger;
        let open = self.open;
        let t = &TOKENS;
        let button = row()
            .id("versions")
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(6.0))
            .rounded(t.radius)
            .border_1()
            .border_color(if trigger.showing { t.accent } else { t.border })
            .bg(if trigger.showing {
                t.accent_soft
            } else {
                t.well
            })
            .cursor_pointer()
            .hover(|style| style.bg(TOKENS.row_hover))
            .tooltip(tooltip(trigger.title))
            .child(Icon::History.sized(px(14.0)).text_color(t.text_secondary))
            .child(
                div()
                    .max_w(px(200.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(trigger.text.clone()),
            )
            .when(trigger.accepted, |button| {
                button.child(Icon::Check.sized(px(12.0)).text_color(t.ok))
            })
            .child(Icon::Down.sized(px(12.0)).text_color(t.text_dim))
            .on_click(cx.listener(move |this, _, _, cx| {
                if open {
                    this.close(cx);
                } else {
                    this.open = true;
                    cx.notify();
                }
            }));
        let mut popover = Popover::new("versions-popover", open)
            .width(px(320.0))
            .trigger(button)
            .when(self.saving, |popover| {
                popover.initial_focus(&self.label.focus_handle(cx))
            })
            .on_dismiss(cx.listener(|this, _, _, cx| this.close(cx)));
        if open {
            popover = popover.child(self.list(session, &view, cx));
        }
        popover.into_any_element()
    }
}

/// The bar atop the viewport while a saved version is held: its tag and
/// label, read-only, then back to Live, accept and go back to it. Narrowed,
/// "read-only" goes first, then the label is cut short; the tag and the
/// buttons keep their width.
pub fn banner(
    banner: &Banner,
    bench: &Entity<Bench>,
    session: SessionId,
    dropped: impl Fn(&ExternalPaths, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let t = &TOKENS;
    let (back, restore, accept) = (bench.clone(), bench.clone(), bench.clone());
    let (version, accepted) = (banner.version, banner.accept.accepted);
    let label = banner.label.as_ref().map(|label| {
        div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_color(t.text)
            .child(format!("· {label}"))
    });
    // Too narrow for the whole note, it wraps past the bar's one line,
    // where nothing shows, rather than show cut short.
    let mut note = div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .h(px(18.0))
        .overflow_hidden()
        .text_color(t.text_dim)
        .child(div().w(px(0.0)).h(px(18.0)))
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .child(format!("· {}", banner.note)),
        );
    note.style().flex_shrink = Some(1000.0);
    let fixed = |button: Button| div().flex_none().child(button);
    row()
        .id("version-banner")
        .min_w_0()
        .gap(px(6.0))
        .h(px(32.0))
        .pl(px(10.0))
        .pr(px(3.0))
        .bg(t.surface)
        .border_1()
        .border_color(t.accent)
        .occlude()
        .on_drop(dropped)
        .child(
            div()
                .flex_none()
                .child(Icon::History.sized(px(14.0)).text_color(t.accent)),
        )
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_color(t.text)
                .child(banner.tag.clone()),
        )
        .children(label)
        .child(note)
        .child(fixed(
            Button::new("version back", banner.back)
                .compact(true)
                .on_click(move |_, _, cx| {
                    back.update(cx, |bench, cx| {
                        bench.act(cx, |workbench| drop(workbench.back_to_current(session)));
                    });
                }),
        ))
        .child(fixed(
            Button::new("version accept", banner.accept.label.clone())
                .compact(true)
                .icon(Icon::Check)
                .selected(accepted)
                .tooltip(banner.accept.title)
                .on_click(move |_, _, cx| {
                    accept.update(cx, |bench, cx| {
                        bench.act(cx, |workbench| {
                            drop(workbench.accept_version(session, (!accepted).then_some(version)));
                        });
                    });
                }),
        ))
        .child(fixed(
            Button::new("version restore", banner.restore.clone())
                .compact(true)
                .variant(ButtonVariant::Primary)
                .disabled(!banner.restore_enabled)
                .on_click(move |_, _, cx| {
                    restore.update(cx, |bench, cx| {
                        bench.act(cx, |workbench| drop(workbench.restore_version(session)));
                    });
                }),
        ))
        .into_any_element()
}
