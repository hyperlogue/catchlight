//! Push buttons: labelled, icon-only, and the web's variants.

use std::rc::Rc;

use gpui_kit::component::button::{Button as KitButton, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Selectable as _};
use gpui_kit::{
    AnyElement, App, BoxShadow, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, point, px, relative, rgb, rgba,
};

use super::Icon;
use crate::common::{ClickHandler, DISABLED_OPACITY, Density, alpha, into_element};
use crate::overlays::tooltip;
use crate::theme::TOKENS;

into_element!(Button, IconButton, RecordButton);

/// The group a button's icon follows the hover of, as the web's
/// `currentColor` does.
const HOVER_GROUP: &str = "catchlight-button";

/// The looks `theme.css` gives buttons.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    #[default]
    Default,
    /// The web's `data-primary`: the one action a view asks for.
    Primary,
    /// The web's `data-catchlight-danger`: an action that destroys.
    Danger,
    /// The web's `data-catchlight-text-button`: an accent link.
    Text,
}

/// A push button with a text label and an optional leading icon. A selected
/// button shows the web's `aria-pressed` look; a busy one shows its busy
/// label and takes no clicks.
#[must_use]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    variant: ButtonVariant,
    selected: bool,
    disabled: bool,
    busy: Option<SharedString>,
    full_width: bool,
    compact: bool,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            variant: ButtonVariant::Default,
            selected: false,
            disabled: false,
            busy: None,
            full_width: false,
            compact: false,
            tooltip: None,
            on_click: None,
        }
    }

    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub const fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// While `busy`, shows `label` in place of its own and is disabled.
    pub fn busy(mut self, busy: bool, label: impl Into<SharedString>) -> Self {
        self.busy = busy.then(|| label.into());
        self
    }

    /// The dock rows' denser size: 24 px tall with 11 px text.
    pub const fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// Fills its container's width, as the web's `data-catchlight-action`.
    pub const fn full_width(mut self, full_width: bool) -> Self {
        self.full_width = full_width;
        self
    }

    /// Text shown on hover, as the web's `title`.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Button {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Button")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("icon", &self.icon)
            .field("variant", &self.variant)
            .field("selected", &self.selected)
            .field("disabled", &self.disabled)
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

/// Hover and press colours for a variant, which gpui-component paints; the
/// rest colours are set on the instance.
fn painted(variant: ButtonVariant, cx: &App) -> ButtonCustomVariant {
    let t = &TOKENS;
    // The web's `button:hover:not(:disabled)` outranks every variant but
    // primary, so they share its hover and press.
    let (foreground, hover, active) = match variant {
        ButtonVariant::Primary => (t.on_accent, t.accent_hover, t.accent_hover),
        ButtonVariant::Danger => (t.danger, t.surface_raised, t.surface_active),
        ButtonVariant::Text => (t.accent, t.surface_raised, t.surface_active),
        ButtonVariant::Default => (t.text, t.surface_raised, t.surface_active),
    };
    ButtonCustomVariant::new(cx)
        .foreground(foreground.into())
        .hover(hover.into())
        .active(active.into())
}

/// The web's base button: 28 px tall, 10 px across, 6 px corners, or the
/// compact one.
fn base(id: ElementId, label: SharedString, density: Density) -> KitButton {
    let t = &TOKENS;
    KitButton::new(id)
        .group(HOVER_GROUP)
        .accessibility_label(label)
        .h(density.height)
        .px(density.inset)
        .gap(px(7.0))
        .rounded(t.radius)
        // The web's transparent 1 px border, which widens the button.
        .border_1()
        .border_color(alpha(t.surface, 0.0))
        .text_size(density.text)
}

/// Wraps `button` in an element that shows `text` on hover.
fn with_tooltip(
    id: &ElementId,
    button: KitButton,
    text: Option<SharedString>,
    full_width: bool,
) -> AnyElement {
    match text {
        Some(text) => {
            let wrapper = div()
                .id(ElementId::Name(format!("{id}-tooltip").into()))
                .flex()
                .tooltip(tooltip(text))
                .child(button);
            if full_width {
                wrapper.w_full().into_any_element()
            } else {
                wrapper.into_any_element()
            }
        }
        None => button.into_any_element(),
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let disabled = self.disabled || self.busy.is_some();
        let label = self.busy.clone().unwrap_or_else(|| self.label.clone());
        let (rest, foreground) = match self.variant {
            ButtonVariant::Default => (t.surface, t.text),
            ButtonVariant::Primary => (t.accent, t.on_accent),
            ButtonVariant::Danger => (alpha(t.danger, 0.06), t.danger),
            ButtonVariant::Text => (alpha(t.surface, 0.0), t.accent),
        };
        let density = Density::of(self.compact);
        // The kit sizes its own text; the label's size outranks it.
        let mut content = div()
            .min_w_0()
            .text_ellipsis()
            .text_size(density.text)
            .line_height(relative(1.4))
            .child(label);
        if self.variant == ButtonVariant::Primary {
            content = content.font_weight(FontWeight(650.0));
        }
        if self.variant == ButtonVariant::Text && !self.compact {
            content = content.text_size(px(12.0));
        }
        let mut button = base(self.id.clone(), self.label.clone(), density)
            .custom(painted(self.variant, cx))
            .selected(self.selected)
            .disabled(disabled);
        if let Some(icon) = self.icon {
            let color = if self.selected {
                t.selection_text
            } else {
                foreground
            };
            let hovered = if self.variant == ButtonVariant::Primary {
                t.on_accent
            } else {
                t.text
            };
            button = button.child(
                icon.sized(density.icon)
                    .text_color(color)
                    .group_hover(HOVER_GROUP, move |style| style.text_color(hovered)),
            );
        }
        button = button.child(content).bg(rest).text_color(foreground);
        if self.selected {
            button = button.bg(t.accent_soft).text_color(t.selection_text);
        }
        if disabled {
            button = button.opacity(DISABLED_OPACITY);
        }
        if self.full_width {
            button = button.w_full();
        }
        if let Some(handler) = self.on_click {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        with_tooltip(&self.id, button, self.tooltip, self.full_width)
    }
}

/// A square button showing only an icon, the web's `IconButton`. Its label
/// is its accessible name and its tooltip.
#[must_use]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    selected: bool,
    disabled: bool,
    compact: bool,
    round: bool,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            selected: false,
            disabled: false,
            compact: false,
            round: false,
            on_click: None,
        }
    }

    /// Shows the web's `aria-pressed` look.
    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The 22 px size with a 13 px icon that the web gives actions inside
    /// list rows and cards.
    pub const fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// A 26 px filled circle with a 13 px icon, as the web's clip play
    /// button; selected, it is filled in the accent, as a playing clip's
    /// stop button.
    pub const fn round(mut self, round: bool) -> Self {
        self.round = round;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for IconButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconButton")
            .field("id", &self.id)
            .field("icon", &self.icon)
            .field("label", &self.label)
            .field("selected", &self.selected)
            .field("disabled", &self.disabled)
            .field("compact", &self.compact)
            .field("round", &self.round)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.round {
            return self.render_round(window, cx);
        }
        let t = &TOKENS;
        let (size, icon_size, padding): (Pixels, Pixels, Pixels) = if self.compact {
            (px(22.0), px(13.0), px(3.0))
        } else {
            (t.control_height, px(18.0), px(4.0))
        };
        let color = if self.selected {
            t.selection_text
        } else {
            t.text_secondary
        };
        let mut button = KitButton::new(self.id.clone())
            .accessibility_label(self.label.clone())
            .custom(
                ButtonCustomVariant::new(cx)
                    .foreground(t.text.into())
                    .hover(t.surface_raised.into())
                    .active(t.surface_active.into()),
            )
            .selected(self.selected)
            .disabled(self.disabled)
            .group(HOVER_GROUP)
            .child(
                self.icon
                    .sized(icon_size)
                    .text_color(color)
                    .group_hover(HOVER_GROUP, |style| style.text_color(TOKENS.text)),
            )
            .size(size)
            .flex_none()
            .p(padding)
            .rounded(t.radius)
            .bg(alpha(t.surface, 0.0))
            .text_color(color);
        if self.selected {
            button = button.bg(t.accent_soft);
        }
        if self.disabled {
            button = button.opacity(DISABLED_OPACITY);
        }
        if let Some(handler) = self.on_click {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        with_tooltip(&self.id, button, Some(self.label), false)
    }
}

impl IconButton {
    fn render_round(self, _: &mut Window, cx: &mut App) -> AnyElement {
        let t = &TOKENS;
        let (rest, hover, color) = if self.selected {
            (t.accent, t.accent_hover, t.on_accent)
        } else {
            (t.surface, t.surface_raised, t.text_secondary)
        };
        let hovered = if self.selected { t.on_accent } else { t.text };
        let mut button = KitButton::new(self.id.clone())
            .accessibility_label(self.label.clone())
            .custom(
                ButtonCustomVariant::new(cx)
                    .foreground(color.into())
                    .hover(hover.into())
                    .active(hover.into()),
            )
            .selected(self.selected)
            .disabled(self.disabled)
            .group(HOVER_GROUP)
            .child(
                self.icon
                    .sized(px(13.0))
                    .text_color(color)
                    .group_hover(HOVER_GROUP, move |style| style.text_color(hovered)),
            )
            .size(px(26.0))
            .flex_none()
            .p_0()
            .rounded_full()
            .bg(rest)
            .text_color(color);
        if self.disabled {
            button = button.opacity(DISABLED_OPACITY);
        }
        if let Some(handler) = self.on_click {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        with_tooltip(&self.id, button, Some(self.label), false)
    }
}

/// The web's record button: solid record red, white text and a dot that
/// turns square while recording.
#[must_use]
pub struct RecordButton {
    id: ElementId,
    label: SharedString,
    recording: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl RecordButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            recording: false,
            disabled: false,
            on_click: None,
        }
    }

    /// Squares the dot.
    pub const fn recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for RecordButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordButton")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("recording", &self.recording)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl RenderOnce for RecordButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let white = rgb(0x00ff_ffff);
        let shade = |color: u32, y: f32, blur: f32, inset: bool| BoxShadow {
            color: Hsla::from(rgba(color)),
            offset: point(px(0.0), px(y)),
            blur_radius: px(blur),
            spread_radius: px(0.0),
            inset,
        };
        let dot = div()
            .size(px(9.0))
            .flex_none()
            .bg(white)
            .rounded(if self.recording { px(1.0) } else { px(4.5) });
        let label = div()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(relative(1.4))
            .child(self.label.clone());
        let painted = ButtonCustomVariant::new(cx)
            .foreground(white.into())
            .hover(t.record_hover.into())
            .active(t.record_hover.into());
        let mut button = base(self.id, self.label, Density::of(false))
            .custom(painted)
            .disabled(self.disabled)
            .h(px(30.0))
            .min_w(px(136.0))
            .px(px(12.0))
            .justify_center()
            .bg(t.record)
            .text_color(white)
            // The web's `inset 0 1px #ffffff26, 0 2px 3px #0004`.
            .shadow(vec![
                shade(0xffff_ff26, 1.0, 0.0, true),
                shade(0x0000_0044, 2.0, 3.0, false),
            ])
            .child(dot)
            .child(label);
        if self.disabled {
            button = button.opacity(DISABLED_OPACITY);
        }
        if let Some(handler) = self.on_click {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        button
    }
}
