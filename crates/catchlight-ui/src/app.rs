//! Starting an app and opening its windows.

use std::rc::Rc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, KeyBinding, Pixels, Render, Result, Size,
    Window, WindowOptions,
};

use crate::menus::Quit;

mod stop;

/// Runs the app: starts gpui with Catchlight's theme, calls `launch`, and
/// quits once the last window closes or [`Quit`] runs, which Cmd+Q on macOS
/// and Ctrl+Q elsewhere do, unless the app decides those quits itself with
/// [`on_quit_asked`]. A SIGINT, SIGTERM or SIGHUP (on Windows, Ctrl+C or the
/// console closing) quits at once without asking the app, since nobody may
/// be at the window to answer. Returns when the app quits.
pub fn run(launch: impl FnOnce(&mut App) + 'static) {
    run_with_signal_hook(|| {}, launch);
}

/// As [`run`], with `on_signal` run on the signal's own thread before the
/// app hears of the first signal: for what must be undone even when the
/// quit does not finish, such as a file other processes read. A second
/// signal, or a quit that takes longer than 5 s, exits at once with code 1.
pub fn run_with_signal_hook(
    on_signal: impl FnOnce() + Send + 'static,
    launch: impl FnOnce(&mut App) + 'static,
) {
    // Before gpui starts, so that a signal while it does is not lost.
    let asked = stop::on_signal(on_signal);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            crate::theme::install(cx);
            if let Some(asked) = asked {
                asked.quit_when_asked(cx);
            }
            cx.on_action(|_: &Quit, cx| {
                if quit_goes_ahead(cx) {
                    cx.quit();
                }
            });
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

/// What the app does with a quit the person asks for.
struct QuitAsked(Rc<dyn Fn(&mut App)>);

impl Global for QuitAsked {}

/// Hands the quits the person asks for to `decide` instead of quitting:
/// [`Quit`], and a request to close the last window, which stays open. The
/// app quits with [`App::quit`] once, and if, it decides to.
pub fn on_quit_asked(cx: &mut App, decide: impl Fn(&mut App) + 'static) {
    cx.set_global(QuitAsked(Rc::new(decide)));
}

/// `true` when nothing decides quits, so the asked quit goes ahead.
fn quit_goes_ahead(cx: &mut App) -> bool {
    let Some(decide) = cx.try_global::<QuitAsked>().map(|asked| asked.0.clone()) else {
        return true;
    };
    decide(cx);
    false
}

/// Opens a window titled `title` showing the view `build` makes. The
/// person cannot make it smaller than `min_size`, where the platform's
/// window manager enforces it. The window opens after this returns, and
/// `opened` then gets its view, or why it did not open.
pub fn open_window<V: Render>(
    title: &str,
    min_size: Option<Size<Pixels>>,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
    opened: impl FnOnce(Result<Entity<V>>, &mut App) + 'static,
) {
    let title = title.to_owned();
    let options = WindowOptions {
        window_min_size: min_size,
        ..WindowOptions::default()
    };
    let window = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title(&title);
        window.on_window_should_close(cx, |_, cx| cx.windows().len() > 1 || quit_goes_ahead(cx));
        cx.new(|cx| build(window, cx))
    });
    cx.spawn(async move |cx| {
        let view = window.await.map(|(_, view)| view);
        cx.update(|cx| opened(view, cx));
    })
    .detach();
}
