//! Starting an app and opening its windows.

use gpui_kit::{
    App, AppContext as _, Context, Entity, KeyBinding, Render, Result, Window, WindowOptions,
};

use crate::menus::Quit;

/// Runs the app: starts gpui with Catchlight's theme, calls `launch`, and
/// quits once the last window closes or [`Quit`] runs, which Cmd+Q on macOS
/// and Ctrl+Q elsewhere do. Returns when the app quits.
pub fn run(launch: impl FnOnce(&mut App) + 'static) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            crate::theme::install(cx);
            cx.on_action(|_: &Quit, cx| cx.quit());
            let quit = if cfg!(target_os = "macos") {
                "cmd-q"
            } else {
                "ctrl-q"
            };
            cx.bind_keys([KeyBinding::new(quit, Quit, None)]);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            launch(cx);
        });
}

/// Opens a window titled `title` showing the view `build` makes.
pub fn open_window<V: Render>(
    title: &str,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Result<Entity<V>> {
    let title = title.to_owned();
    let (_, view) = gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| build(window, cx))
    })?;
    Ok(view)
}
