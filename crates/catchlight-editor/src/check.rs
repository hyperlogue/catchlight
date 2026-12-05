//! The start-up check: open one model, present one viewport frame of it,
//! and quit, passing or failing with the reason.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use catchlight_editor_workbench::NoticeLevel;
use catchlight_ui::gpui::Context;

use crate::shell::Shell;

/// Long enough for a CPU adapter to open and draw a large model.
const DEADLINE: Duration = Duration::from_secs(120);
/// How long quitting may take to let go of the GPU before the check ends
/// the process itself: with no display, gpui never runs its quit handlers.
const QUITTING: Duration = Duration::from_secs(10);

/// The exit code the check settled on, read by the quit handler that ends
/// the process.
pub type Outcome = Rc<Cell<Option<u8>>>;

#[derive(Debug)]
pub struct Check {
    model: PathBuf,
    scratch: Option<PathBuf>,
    presented: bool,
    outcome: Outcome,
}

impl Check {
    pub const fn new(model: PathBuf, scratch: Option<PathBuf>, outcome: Outcome) -> Self {
        Self {
            model,
            scratch,
            presented: false,
            outcome,
        }
    }
}

/// Ends the process with the check's code, taking its directory with it.
pub fn finish(scratch: Option<&Path>, code: u8) -> ! {
    if let Some(dir) = scratch {
        std::fs::remove_dir_all(dir).ok();
    }
    std::process::exit(i32::from(code));
}

/// Fails the check from outside the event loop, which may never run its
/// tasks: with no display to open a window on, gpui waits forever.
pub fn deadline(model: &Path, scratch: Option<PathBuf>) {
    let model = model.display().to_string();
    std::thread::spawn(move || {
        std::thread::sleep(DEADLINE);
        eprintln!(
            "catchlight-editor: check failed on {model}: no frame of the model was \
             presented within {} s",
            DEADLINE.as_secs()
        );
        finish(scratch.as_deref(), 1);
    });
}

impl Shell {
    pub(crate) fn begin_check(&mut self, check: Check, cx: &mut Context<Self>) {
        self.check = Some(check);
        self.check_progress(cx);
    }

    /// The render thread presented a frame with a model in it.
    pub(crate) fn model_presented(&mut self, cx: &mut Context<Self>) {
        if let Some(check) = &mut self.check {
            check.presented = true;
        }
        self.check_progress(cx);
    }

    /// The render thread could not draw the model, which fails a check
    /// through the error notice.
    pub(crate) fn model_failed(&mut self, why: &str, cx: &mut Context<Self>) {
        let text = format!("The model could not be drawn: {why}");
        eprintln!("catchlight-editor: {text}");
        self.act(cx, |workbench| {
            workbench.notify(NoticeLevel::Error, None, text);
        });
        self.check_progress(cx);
    }

    pub(crate) fn check_progress(&mut self, cx: &mut Context<Self>) {
        let Some(check) = &self.check else {
            return;
        };
        let verdict = if let Some(why) = &self.unavailable {
            Some(Err(format!("the viewport is unavailable: {why}")))
        } else if let Some(error) = self
            .bench
            .read(cx)
            .workbench()
            .notices()
            .iter()
            .find(|notice| notice.level == NoticeLevel::Error)
        {
            Some(Err(error.text.clone()))
        } else if check.presented && self.bench.read(cx).workbench().active().is_some() {
            Some(Ok(()))
        } else {
            None
        };
        if let Some(verdict) = verdict {
            self.end_check(verdict, cx);
        }
    }

    fn end_check(&mut self, verdict: Result<(), String>, cx: &mut Context<Self>) {
        let Some(check) = self.check.take() else {
            return;
        };
        let model = check.model.display();
        let code = match verdict {
            Ok(()) => {
                println!("catchlight-editor: check passed: opened {model} and presented it");
                0
            }
            Err(why) => {
                eprintln!("catchlight-editor: check failed on {model}: {why}");
                1
            }
        };
        check.outcome.set(Some(code));
        let scratch = check.scratch;
        std::thread::spawn(move || {
            std::thread::sleep(QUITTING);
            finish(scratch.as_deref(), code);
        });
        cx.quit();
    }
}
