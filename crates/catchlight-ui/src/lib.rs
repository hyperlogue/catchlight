//! Catchlight's native user interface: an app bootstrap, Catchlight's theme,
//! the controls the apps are built from, gpui itself, and viewports that
//! show what another thread renders with wgpu inside a gpui layout.
//!
//! The controls are implemented on gpui-component, which stays inside this
//! crate: apps never name it.

mod app;
mod basics;
mod common;
mod inputs;
mod layout;
mod lists;
mod menus;
mod overlays;
mod theme;
pub mod viewport;

pub use app::{on_quit_asked, open_window, run, run_with_signal_hook};
pub use basics::{
    Button, ButtonVariant, Chip, CountBadge, Icon, IconButton, Image, ImageData, KeySequence,
    Keycap, Label, Notice, RecordButton, Reveal, SelectionHeading, StatusDot, Tag, TippedIcon,
    WarningBox, WarningList,
};
pub use common::{DISABLED_FIELD_OPACITY, DISABLED_OPACITY, alpha, mix};
pub use inputs::{
    Checkbox, Field, NumberField, SearchField, Select, Slider, TextArea, TextAreaState, TextField,
    TextFieldState, Toggle, ToggleChip, is_typing, number_group,
};
pub use layout::{
    AutoColumns, Dock, DocumentTab, DocumentTabs, Edge, ScrollArea, ScrollAxis, Segment, Segmented,
    Split, Step, Steps, Tab, TabStrip, auto_columns, column, row,
};
pub use lists::{
    Card, Disclosure, DropZone, EmptyState, GridSection, ListRow, Tree, TreeEvent, TreeRow,
    TreeState, VirtualGrid, VirtualList, VirtualScroll, VirtualSections,
};
pub use menus::{
    DropdownItem, DropdownMenu, Keys, Menu, MenuBar, MenuItem, Modifiers, Quit, format_keys,
    format_shortcut, shortcut_hint, shortcut_text,
};
pub use overlays::{CommandPalette, Modal, PaletteCommand, Popover, Toast, tooltip};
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
