//! The forms section: options, text areas, field rows and warning lists
//! as the editor's panels and dialogs use them.

use catchlight_ui::gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div,
    px,
};
use catchlight_ui::{Select, column, row};

use crate::{Gallery, section_panel};

/// What the forms section shows and its owner keeps.
pub struct Forms {
    shape: Option<SharedString>,
}

impl Forms {
    pub fn new(_: &mut Window, _: &mut Context<Gallery>) -> Self {
        Self {
            shape: Some("eye".into()),
        }
    }
}

impl Gallery {
    pub fn forms(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.forms;
        let options = div().w(px(200.0)).child(
            Select::new("shape")
                .option("eye", "Eye")
                .disabled_option("mouth", "Mouth (already mapped)")
                .option("brow", "Brow")
                .disabled_option("jaw", "Jaw (already mapped)")
                .selected(s.shape.clone())
                .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                    this.forms.shape = Some(value.clone());
                    this.heard(format!("shape {value}"), cx);
                })),
        );
        column()
            .gap(px(16.0))
            .child(
                row()
                    .flex_wrap()
                    .items_start()
                    .gap(px(16.0))
                    .child(section_panel("Disabled options", options)),
            )
            .into_any_element()
    }
}
