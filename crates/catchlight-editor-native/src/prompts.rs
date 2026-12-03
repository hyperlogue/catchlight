//! The workbench's prompts as dialogs, in its own wording, and its notices
//! as toasts.

use catchlight_editor_workbench::chrome::{Choice, Emphasis};
use catchlight_editor_workbench::{Answer, Guarded, Notice, NoticeLevel, PromptId};
use catchlight_ui::gpui::{
    AnyElement, Context, ElementId, IntoElement as _, ParentElement as _, Styled as _,
};
use catchlight_ui::{Button, ButtonVariant, Label, Modal, Toast, column};

use crate::shell::Shell;

impl Shell {
    /// The first unanswered prompt as a dialog.
    pub(crate) fn prompt_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (prompt, wording) = {
            let workbench = self.bench.read(cx).workbench();
            let prompt = workbench.prompts().next()?.clone();
            let wording = workbench.prompt_wording(&prompt);
            (prompt, wording)
        };
        let id = prompt.id;
        let session = prompt.kind.session();
        let dismiss = wording.dismiss;
        let mut modal = Modal::new(element_id("prompt", id), wording.title).on_close(cx.listener(
            move |this, _, _, cx| {
                this.answer(id, dismiss.clone(), cx);
            },
        ));
        modal = modal.child(
            column()
                .gap_2()
                .child(Label::new(wording.text))
                .children(wording.warning.map(Label::warning)),
        );
        for (index, button) in wording.answers.into_iter().enumerate() {
            let variant = match button.emphasis {
                Emphasis::Plain => ButtonVariant::Default,
                Emphasis::Primary => ButtonVariant::Primary,
                Emphasis::Danger => ButtonVariant::Danger,
            };
            let choice = button.choice;
            let name = wording.file_name.clone();
            modal = modal.footer(
                Button::new(("answer", index), button.label)
                    .variant(variant)
                    .disabled(!button.enabled)
                    .on_click(cx.listener(move |this, _, _, cx| match &choice {
                        Choice::Answer(answer) => this.answer(id, answer.clone(), cx),
                        Choice::SaveDialog => {
                            this.choose_save_path(
                                session,
                                name.clone(),
                                cx,
                                move |this, path, cx| {
                                    let answer = path.map_or(Answer::Cancel, Answer::Location);
                                    this.answer(id, answer, cx);
                                },
                            );
                        }
                    })),
            );
        }
        Some(modal.into_any_element())
    }

    pub(crate) fn answer(&self, prompt: PromptId, answer: Answer, cx: &mut Context<Self>) {
        self.act(cx, |workbench| {
            // An answer to a prompt that went meanwhile does nothing.
            workbench.answer(prompt, answer).ok();
            // Only import and export come back here for the UI to run; this
            // window offers no import yet.
            if let Some(Guarded::Export) = workbench.take_resumed()
                && let Some(session) = workbench.active()
            {
                workbench.export_preview(session).ok();
            }
        });
    }

    /// The oldest notice as a toast. A notice that went right dismisses
    /// itself after a while; a warning or an error stays until dismissed.
    pub(crate) fn toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Notice {
            id, level, text, ..
        } = self.bench.read(cx).workbench().notices().first()?.clone();
        let key = element_id("notice", id);
        let toast = match level {
            NoticeLevel::Info => Toast::notice(key, text),
            NoticeLevel::Warning | NoticeLevel::Error => Toast::error(key, text),
        };
        Some(
            toast
                .on_dismiss(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| workbench.dismiss(id));
                }))
                .into_any_element(),
        )
    }
}

/// An element id for a prompt or a notice, whose ids are opaque but tell
/// themselves apart in their debug form.
fn element_id(kind: &str, id: impl std::fmt::Debug) -> ElementId {
    ElementId::Name(format!("{kind} {id:?}").into())
}
