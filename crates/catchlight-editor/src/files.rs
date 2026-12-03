//! The system's file dialogs.

use std::path::PathBuf;

use catchlight_editor_workbench::Workbench;
use catchlight_ui::gpui::{Context, Entity, PathPromptOptions};

use crate::bench::Bench;

/// What a file dialog is asked for.
#[derive(Debug, Clone, Copy)]
pub enum Want {
    File,
    Files,
    Folder,
}

/// Asks the system for `want`, then hands what was chosen to `then`. A
/// dialog that cannot open, as on Linux without a desktop portal, posts a
/// notice; one dismissed does nothing.
pub fn pick<T: 'static>(
    bench: &Entity<Bench>,
    want: Want,
    prompt: &'static str,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut Workbench, Vec<PathBuf>) + 'static,
) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: !matches!(want, Want::Folder),
        directories: matches!(want, Want::Folder),
        multiple: matches!(want, Want::Files),
        prompt: Some(prompt.into()),
    });
    let bench = bench.clone();
    cx.spawn(async move |_, cx| {
        let chosen = chosen.await;
        bench.update(cx, |bench, cx| match chosen {
            Ok(Ok(Some(paths))) if !paths.is_empty() => bench.act(cx, |wb| then(wb, paths)),
            Ok(Err(error)) => {
                let error = error.to_string();
                bench.act(cx, |wb| wb.file_dialog_failed(None, &error));
            }
            _ => {}
        });
    })
    .detach();
}
