//! The workbench's prompts as dialogs, its save prompt as the system's save
//! dialog, and its notices as toasts.

use catchlight_editor_workbench::panels::Question;
use catchlight_editor_workbench::{
    Answer, MeshMode, Notice, NoticeLevel, Prompt, PromptId, PromptKind,
};
use catchlight_ui::gpui::{
    AnyElement, Context, ElementId, IntoElement as _, ParentElement as _, Styled as _,
};
use catchlight_ui::{Button, ButtonVariant, Label, Modal, Toast, column};

use crate::shell::Shell;
use crate::wording;

/// One answer as its button shows it.
struct Choice {
    label: String,
    answer: Answer,
    variant: ButtonVariant,
    disabled: bool,
}

impl Choice {
    fn new(label: impl Into<String>, answer: Answer) -> Self {
        Self {
            label: label.into(),
            answer,
            variant: ButtonVariant::Default,
            disabled: false,
        }
    }

    const fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// What a dialog says for a prompt: its title, its lines, its answers in
/// the order they show, and the answer closing it gives.
struct Asked {
    title: String,
    lines: Vec<String>,
    warning: Option<&'static str>,
    choices: Vec<Choice>,
    dismissed: Answer,
}

/// `None` for the save prompt, which the system's save dialog answers.
fn asked(prompt: &Prompt, stale: bool) -> Option<Asked> {
    Some(match &prompt.kind {
        PromptKind::SaveLocation { .. } => return None,
        PromptKind::UnsavedChanges { title, .. } => Asked {
            title: wording::UNSAVED_TITLE.into(),
            lines: vec![wording::unsaved_text(title)],
            warning: None,
            choices: vec![
                Choice::new(wording::UNSAVED_KEEP, Answer::KeepEditing),
                Choice::new(wording::UNSAVED_DISCARD, Answer::Discard)
                    .variant(ButtonVariant::Danger),
                Choice::new(wording::UNSAVED_SAVE, Answer::Save).variant(ButtonVariant::Primary),
            ],
            dismissed: Answer::KeepEditing,
        },
        PromptKind::MeshDraft { .. } => Asked {
            title: wording::DRAFT_TITLE.into(),
            lines: vec![wording::DRAFT_TEXT.into()],
            warning: stale.then_some(wording::DRAFT_STALE),
            choices: vec![
                Choice::new(wording::DRAFT_KEEP, Answer::KeepEditing),
                Choice::new(wording::DRAFT_DISCARD, Answer::Discard),
                Choice::new(wording::DRAFT_APPLY, Answer::Apply)
                    .variant(ButtonVariant::Primary)
                    .disabled(stale),
            ],
            dismissed: Answer::KeepEditing,
        },
        PromptKind::Panel { question, .. } => match question {
            Question::Nonstandard(question) => Asked {
                title: question.title.into(),
                lines: vec![question.text.clone()],
                warning: None,
                choices: vec![
                    Choice::new(wording::CANCEL, Answer::Cancel),
                    Choice::new(question.keep, Answer::Keep).variant(ButtonVariant::Primary),
                ],
                dismissed: Answer::Cancel,
            },
            Question::StandardVisemes(question) => Asked {
                title: question.title.into(),
                lines: vec![question.text.clone()],
                warning: None,
                choices: vec![
                    Choice::new(wording::CANCEL, Answer::Cancel),
                    Choice::new(question.keep, Answer::Keep),
                    Choice::new(question.replace, Answer::Replace).variant(ButtonVariant::Primary),
                ],
                dismissed: Answer::Cancel,
            },
        },
    })
}

impl Shell {
    /// The first unanswered prompt as a dialog.
    pub(crate) fn prompt_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (prompt, stale) = {
            let workbench = self.bench.read(cx).workbench();
            let prompt = workbench.prompts().next()?.clone();
            let stale = workbench
                .replica(prompt.kind.session())
                .and_then(|replica| replica.mesh())
                .is_some_and(MeshMode::stale);
            (prompt, stale)
        };
        let asked = asked(&prompt, stale)?;
        let id = prompt.id;
        let dismissed = asked.dismissed;
        let mut modal = Modal::new(element_id("prompt", id), asked.title).on_close(cx.listener(
            move |this, _, _, cx| {
                this.answer(id, dismissed.clone(), cx);
            },
        ));
        modal = modal.child(
            column()
                .gap_2()
                .children(asked.lines.into_iter().map(Label::new))
                .children(asked.warning.map(Label::warning)),
        );
        for (index, choice) in asked.choices.into_iter().enumerate() {
            let answer = choice.answer;
            modal = modal.footer(
                Button::new(("answer", index), choice.label)
                    .variant(choice.variant)
                    .disabled(choice.disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer(id, answer.clone(), cx);
                    })),
            );
        }
        Some(modal.into_any_element())
    }

    pub(crate) fn answer(&self, prompt: PromptId, answer: Answer, cx: &mut Context<Self>) {
        self.act(cx, |workbench| {
            // An answer to a prompt that went meanwhile does nothing.
            workbench.answer(prompt, answer).ok();
            // Only import and export come back here for the UI to run, and
            // this window offers neither yet.
            drop(workbench.take_resumed());
        });
    }

    /// Answers a save prompt from the system's save dialog, once per prompt.
    pub(crate) fn ask_location(&mut self, cx: &mut Context<Self>) {
        let asking = self
            .bench
            .read(cx)
            .workbench()
            .prompts()
            .find_map(|prompt| match prompt.kind {
                PromptKind::SaveLocation { session, .. } => Some((prompt.id, session)),
                _ => None,
            });
        let Some((prompt, session)) = asking else {
            self.locating = None;
            return;
        };
        if self.locating == Some(prompt) {
            return;
        }
        self.locating = Some(prompt);
        self.choose_save_path(session, cx, move |this, path, cx| {
            let answer = path.map_or(Answer::Cancel, Answer::Location);
            this.answer(prompt, answer, cx);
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
