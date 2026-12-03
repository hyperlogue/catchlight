//! Catchlight's palette and sizes.
//!
//! The shared palette here must match `packages/editor-web/src/theme.css`:
//! each field is named after its `--cl-*` token there. There is no
//! generator; change both files together.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Pixels, Rgba, px};

/// The tokens the native apps style with, one dark theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_strong: Rgba,
    pub on_accent: Rgba,
    pub accent_soft: Rgba,
    pub selection_text: Rgba,
    pub agent: Rgba,
    pub agent_soft: Rgba,
    pub ok: Rgba,
    pub warn: Rgba,
    pub danger: Rgba,
    pub record: Rgba,
    pub record_hover: Rgba,
    pub record_marker: Rgba,
    pub record_text: Rgba,
    pub record_soft: Rgba,
    pub crust: Rgba,
    pub well: Rgba,
    pub bg: Rgba,
    pub mantle: Rgba,
    pub surface: Rgba,
    pub surface_raised: Rgba,
    pub surface_active: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub divider: Rgba,
    /// The faint white wash on a hovered row or card.
    pub row_hover: Rgba,
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub text_dim: Rgba,
    pub radius: Pixels,
    pub radius_large: Pixels,
    pub gutter: Pixels,
    pub font_size: Pixels,
    pub font_size_small: Pixels,
    pub control_height: Pixels,
    /// The dock's denser rows.
    pub control_height_compact: Pixels,
    /// The width of a field row's label.
    pub label_width: Pixels,
    pub row_height: Pixels,
}

pub const TOKENS: Tokens = Tokens {
    accent: hex(0x72bffb),
    accent_hover: hex(0x9bd3fd),
    accent_strong: hex(0x68b7f7),
    on_accent: hex(0x0b2233),
    accent_soft: hex(0x16303f),
    selection_text: hex(0xdcefff),
    agent: hex(0xb9a3ff),
    agent_soft: hex(0x241f3d),
    ok: hex(0x7fd6a4),
    warn: hex(0xe9bd81),
    danger: hex(0xf5a6a6),
    record: hex(0xdc3345),
    record_hover: hex(0xc2293a),
    record_marker: hex(0xff6370),
    record_text: hex(0xffcbc7),
    record_soft: hex(0x33222a),
    crust: hex(0x090b0e),
    well: hex(0x0d1014),
    bg: hex(0x171d22),
    mantle: hex(0x14181d),
    surface: hex(0x1d232a),
    surface_raised: hex(0x272f38),
    surface_active: hex(0x323c47),
    border: hex(0x20262d),
    border_strong: hex(0x333d48),
    divider: hex(0x1e242b),
    row_hover: Rgba {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 5.0 / 255.0,
    },
    text: hex(0xe7ebef),
    text_secondary: hex(0xb3bcc6),
    text_dim: hex(0x8491a0),
    radius: px(6.0),
    radius_large: px(12.0),
    gutter: px(6.0),
    font_size: px(13.0),
    font_size_small: px(11.0),
    control_height: px(28.0),
    control_height_compact: px(24.0),
    label_width: px(70.0),
    row_height: px(28.0),
};

/// An opaque sRGB colour from `0xrrggbb`.
const fn hex(rgb: u32) -> Rgba {
    Rgba {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

impl Tokens {
    /// Each colour with its name in `theme.css`, less the `--cl-` prefix.
    #[must_use]
    pub const fn colors(&self) -> [(&'static str, Rgba); 30] {
        [
            ("accent", self.accent),
            ("accent-hover", self.accent_hover),
            ("accent-strong", self.accent_strong),
            ("on-accent", self.on_accent),
            ("accent-soft", self.accent_soft),
            ("selection-text", self.selection_text),
            ("agent", self.agent),
            ("agent-soft", self.agent_soft),
            ("ok", self.ok),
            ("warn", self.warn),
            ("danger", self.danger),
            ("record", self.record),
            ("record-hover", self.record_hover),
            ("record-marker", self.record_marker),
            ("record-text", self.record_text),
            ("record-soft", self.record_soft),
            ("crust", self.crust),
            ("well", self.well),
            ("bg", self.bg),
            ("mantle", self.mantle),
            ("surface", self.surface),
            ("surface-raised", self.surface_raised),
            ("surface-active", self.surface_active),
            ("border", self.border),
            ("border-strong", self.border_strong),
            ("divider", self.divider),
            ("row-hover", self.row_hover),
            ("text", self.text),
            ("text-secondary", self.text_secondary),
            ("text-dim", self.text_dim),
        ]
    }

    /// Each length with its name in `theme.css`, less the `--cl-` prefix.
    #[must_use]
    pub const fn lengths(&self) -> [(&'static str, Pixels); 9] {
        [
            ("radius", self.radius),
            ("radius-large", self.radius_large),
            ("gutter", self.gutter),
            ("font-size", self.font_size),
            ("font-size-small", self.font_size_small),
            ("control-height", self.control_height),
            ("control-height-compact", self.control_height_compact),
            ("label-width", self.label_width),
            ("row-height", self.row_height),
        ]
    }
}

/// Puts gpui-component's theme in dark mode and paints it with [`TOKENS`],
/// so the controls this crate wraps follow them.
pub fn install(cx: &mut App) {
    // Loading the mode replaces the colours, so they go in a second edit.
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| paint(&TOKENS, theme));
}

fn paint(tokens: &Tokens, theme: &mut Theme) {
    let t = tokens;
    let transparent = theme.transparent;
    let c = &mut theme.colors;

    c.background = t.crust.into();
    c.foreground = t.text.into();
    c.muted = t.surface.into();
    c.muted_foreground = t.text_dim.into();
    c.border = t.border.into();
    c.window_border = t.border.into();
    // Web buttons and inputs draw a transparent 1px border.
    c.input = transparent;
    c.ring = t.accent.into();
    c.caret = t.text.into();
    // gpui paints a selection under the text without recolouring it, so the
    // web's solid accent selection would hide the text.
    c.selection = Rgba { a: 0.4, ..t.accent }.into();
    c.link = t.accent.into();
    c.link_hover = t.accent_hover.into();
    c.link_active = t.accent_strong.into();

    c.button = t.surface.into();
    c.button_hover = t.surface_raised.into();
    c.button_active = t.surface_active.into();
    c.button_foreground = t.text.into();
    c.primary = t.accent.into();
    c.primary_hover = t.accent_hover.into();
    c.primary_active = t.accent_strong.into();
    c.primary_foreground = t.on_accent.into();
    c.button_primary = t.accent.into();
    c.button_primary_hover = t.accent_hover.into();
    c.button_primary_active = t.accent_strong.into();
    c.button_primary_foreground = t.on_accent.into();
    c.secondary = t.surface.into();
    c.secondary_hover = t.surface_raised.into();
    c.secondary_active = t.surface_active.into();
    c.secondary_foreground = t.text_secondary.into();
    c.accent = t.surface_raised.into();
    c.accent_foreground = t.text.into();

    c.switch = t.surface_active.into();
    c.switch_thumb = t.text.into();

    c.popover = t.surface.into();
    c.popover_foreground = t.text.into();
    c.sidebar = t.mantle.into();
    c.sidebar_border = t.border.into();
    c.sidebar_foreground = t.text.into();

    c.scrollbar = transparent;
    c.scrollbar_thumb = t.surface_active.into();
    c.scrollbar_thumb_hover = t.border_strong.into();

    c.danger = t.danger.into();
    c.warning = t.warn.into();
    c.success = t.ok.into();
    c.info = t.accent.into();

    theme.radius = t.radius;
    theme.radius_lg = t.radius_large;
    // Web controls have no shadow.
    theme.shadow = false;
    theme.focus_ring = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Hsla;

    #[test]
    fn painting_the_theme_sets_what_wrapped_controls_read() {
        let mut theme = Theme::default();
        paint(&TOKENS, &mut theme);
        let hsla = Hsla::from;
        assert_eq!(theme.button, hsla(TOKENS.surface));
        assert_eq!(theme.button_hover, hsla(TOKENS.surface_raised));
        assert_eq!(theme.button_active, hsla(TOKENS.surface_active));
        assert_eq!(theme.button_foreground, hsla(TOKENS.text));
        assert_eq!(theme.primary, hsla(TOKENS.accent));
        assert_eq!(theme.switch, hsla(TOKENS.surface_active));
        assert_eq!(theme.switch_thumb, hsla(TOKENS.text));
        assert_eq!(theme.ring, hsla(TOKENS.accent));
        assert_eq!(theme.foreground, hsla(TOKENS.text));
        assert_eq!(theme.muted_foreground, hsla(TOKENS.text_dim));
        assert_eq!(theme.background, hsla(TOKENS.crust));
        assert_eq!(theme.radius, TOKENS.radius);
        assert!(!theme.shadow);
    }

    /// `theme.css` declares `--cl-<name>: <value>;` once per token, inside
    /// the `.catchlight` rule.
    fn web_tokens() -> Vec<(String, String)> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/editor-web/src/theme.css"
        );
        let css = std::fs::read_to_string(path).unwrap_or_default();
        css.lines()
            .filter_map(|line| line.trim().strip_prefix("--cl-"))
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| {
                let value = value.trim().trim_end_matches(';').trim();
                (name.to_owned(), value.to_owned())
            })
            .collect()
    }

    fn web_token(tokens: &[(String, String)], name: &str) -> Option<String> {
        tokens
            .iter()
            .find(|(web, _)| web == name)
            .map(|(_, value)| value.clone())
    }

    #[test]
    fn the_palette_matches_the_web_editor() {
        let web = web_tokens();
        assert!(!web.is_empty(), "theme.css has no --cl- tokens");
        for (name, color) in TOKENS.colors() {
            let rgba = u32::from(color);
            let written = if color.a < 1.0 {
                format!("#{rgba:08x}")
            } else {
                format!("#{:06x}", rgba >> 8)
            };
            assert_eq!(web_token(&web, name), Some(written), "--cl-{name}");
        }
        for (name, length) in TOKENS.lengths() {
            assert_eq!(
                web_token(&web, name),
                Some(format!("{}px", f32::from(length))),
                "--cl-{name}"
            );
        }
    }
}
