//! Quitting on SIGINT, SIGTERM or SIGHUP (on Windows, Ctrl+C or the console
//! closing) the way Cmd+Q or Ctrl+Q does.
//!
//! Exiting from the signal's own thread runs the GPU driver's exit handlers
//! while a render thread may still be drawing, which crashes inside the
//! driver. Quitting runs the app's quit handlers, which stop such threads,
//! before the process exits.

use std::time::Duration;

use gpui_kit::App;

/// How long a quit may take before the process exits regardless.
const GRACE: Duration = Duration::from_secs(5);

/// A signal's request to quit, held until the app listens.
pub(super) struct Asked(async_channel::Receiver<()>);

/// Asks the app to quit at the first signal, after running `first` on the
/// signal's thread; a second signal, or a quit that takes longer than
/// [`GRACE`], exits at once with code 1. `None` when no handler could be
/// installed.
pub(super) fn on_signal(first: impl FnOnce() + Send + 'static) -> Option<Asked> {
    let (ask, asked) = async_channel::bounded(1);
    let mut first = Some(first);
    let installed = ctrlc::set_handler(move || {
        let Some(first) = first.take() else {
            std::process::exit(1);
        };
        first();
        ask.try_send(()).ok();
        std::thread::spawn(|| {
            std::thread::sleep(GRACE);
            std::process::exit(1);
        });
    });
    if let Err(error) = installed {
        eprintln!("catchlight-ui: installing the signal handler: {error}");
        return None;
    }
    Some(Asked(asked))
}

impl Asked {
    /// Quits the app once asked, or at once if asked already.
    pub(super) fn quit_when_asked(self, cx: &App) {
        cx.spawn(async move |cx| {
            if self.0.recv().await.is_ok() {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    }
}
