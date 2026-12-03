//! Catchlight's native user interface: an app bootstrap, Catchlight's theme,
//! the controls the apps are built from, gpui itself, and viewports that
//! show what another thread renders with wgpu inside a gpui layout.
//!
//! The controls are implemented on gpui-component, which stays inside this
//! crate: apps never name it.

mod app;
mod controls;
mod theme;
pub mod viewport;

pub use app::{open_window, run};
pub use controls::{Button, Label, TextField, TextFieldState, Toggle, column, row};
pub use theme::{TOKENS, Tokens};

/// gpui: elements, contexts, entities, styling and events. gpui-kit's
/// component, base and asset layers are not here:
///
/// ```compile_fail
/// use catchlight_ui::gpui::component::button::Button;
/// ```
///
/// ```compile_fail
/// use catchlight_ui::gpui::base::Root;
/// ```
///
/// ```compile_fail
/// use catchlight_ui::gpui::assets::Assets;
/// ```
///
/// ```compile_fail
/// catchlight_ui::gpui::application();
/// ```
pub mod gpui {
    pub use gpui_kit::*;

    // The kit's glob also carries its component, base and asset layers, its
    // bootstrap, and a self-alias that reaches them again. These private
    // names shadow them, so apps reach the layers only through this crate.
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    mod assets {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    mod base {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    mod component {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    #[expect(clippy::module_inception, reason = "hides the kit's self-alias")]
    mod gpui {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    mod platform {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    #[expect(dead_code, reason = "only shadows the kit's test support")]
    trait TestSupportExt {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    #[expect(dead_code, reason = "only shadows the kit's bootstrap")]
    const fn application() {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    #[expect(dead_code, reason = "only shadows the kit's bootstrap")]
    const fn init() {}
    #[expect(hidden_glob_reexports, reason = "hides the kit's own layers")]
    #[expect(dead_code, reason = "only shadows the kit's bootstrap")]
    const fn open_window() {}
}
