//! The application's menus: the system menu bar on macOS, a bar inside the
//! window elsewhere.

use gpui_kit::{Action, App, ElementId, IntoElement, RenderOnce, SharedString, Window};

use crate::basics::Icon;
use crate::common::into_element;

into_element!(MenuBar);

/// Declares gpui actions, unit structs that key bindings and menu items
/// name, in `namespace`, which also names a module the macro adds beside
/// them:
///
/// ```
/// catchlight_ui::actions!(editor, [
///     /// Saves the open model.
///     Save,
///     Undo,
/// ]);
///
/// let item = catchlight_ui::MenuItem::new("Save", Save);
/// ```
#[macro_export]
macro_rules! actions {
    ($namespace:ident, [$($(#[$attr:meta])* $name:ident),* $(,)?]) => {
        #[doc(hidden)]
        #[allow(
            clippy::derive_partial_eq_without_eq,
            reason = "gpui's actions! derives PartialEq alone"
        )]
        mod $namespace {
            // The derive's output names gpui's items through `gpui::`.
            use $crate::gpui;
            gpui::actions!($namespace, [$($(#[$attr])* $name),*]);
        }
        pub use $namespace::{$($name),*};
    };
}

crate::actions!(
    catchlight,
    [
        /// Quits the app: Cmd+Q on macOS, Ctrl+Q elsewhere.
        Quit
    ]
);

/// An entry of an application [`Menu`]: a gpui action under a label. Its
/// shortcut hint is the action's key binding, or the text
/// [`MenuItem::shortcut_text`] gives.
#[must_use]
pub struct MenuItem {
    pub(super) label: SharedString,
    pub(super) icon: Option<Icon>,
    pub(super) action: Box<dyn Action>,
    pub(super) disabled: bool,
    pub(super) checked: Option<bool>,
    pub(super) shortcut: Option<SharedString>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>, action: impl Action) -> Self {
        Self {
            label: label.into(),
            icon: None,
            action: Box::new(action),
            disabled: false,
            checked: None,
            shortcut: None,
        }
    }

    /// An icon before the label, inside the window; macOS shows none.
    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Greys the entry out. An action nothing focused handles is greyed out
    /// too.
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Marks an entry that is on, as the grid shown or the tool in use,
    /// with a check before its label; unchecked, the entry keeps the
    /// check's room so the labels of a group line up.
    pub const fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// The shortcut hint as text, as "V" or "⇧ F", for a shortcut the app
    /// handles itself rather than through a key binding. It shows where a
    /// binding's hint would, and in its place. macOS's system menus show
    /// only key bindings, so it shows inside the window alone.
    pub fn shortcut_text(mut self, text: impl Into<SharedString>) -> Self {
        self.shortcut = Some(text.into());
        self
    }
}

impl std::fmt::Debug for MenuItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MenuItem")
            .field("label", &self.label)
            .field("icon", &self.icon)
            .field("action", &self.action.name())
            .field("disabled", &self.disabled)
            .field("checked", &self.checked)
            .field("shortcut", &self.shortcut)
            .finish()
    }
}

pub(super) enum Entry {
    Item(MenuItem),
    Separator,
}

/// One menu of the application's menu bar.
#[must_use]
pub struct Menu {
    pub(super) name: SharedString,
    pub(super) entries: Vec<Entry>,
}

impl Menu {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            entries: Vec::new(),
        }
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }
}

impl std::fmt::Debug for Menu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Menu")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The application's menus, declared once. On macOS they go to the system
/// menu bar, after an application menu named `app` that holds Quit, and
/// the element draws nothing; elsewhere it is a menu bar inside the window,
/// as the web editor's File and Edit menus. Declare it on every render:
/// the system menus change only when the declaration does.
#[must_use]
pub struct MenuBar {
    pub(super) id: ElementId,
    pub(super) app: SharedString,
    pub(super) menus: Vec<Menu>,
}

impl MenuBar {
    pub fn new(id: impl Into<ElementId>, app: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            app: app.into(),
            menus: Vec::new(),
        }
    }

    pub fn menu(mut self, menu: Menu) -> Self {
        self.menus.push(menu);
        self
    }
}

impl std::fmt::Debug for MenuBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MenuBar")
            .field("id", &self.id)
            .field("app", &self.app)
            .field("menus", &self.menus)
            .finish()
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::hash::{Hash as _, Hasher as _};

    use gpui_kit::{App, Global, SharedString};

    use super::{Entry, Menu, Quit};

    /// What the system menu bar was last given, so it is set only on change.
    struct Installed(u64);

    impl Global for Installed {}

    fn signature(app: &SharedString, menus: &[Menu]) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        app.hash(&mut hasher);
        for menu in menus {
            menu.name.hash(&mut hasher);
            for entry in &menu.entries {
                match entry {
                    Entry::Item(item) => {
                        item.label.hash(&mut hasher);
                        item.action.name().hash(&mut hasher);
                        item.disabled.hash(&mut hasher);
                        item.checked.hash(&mut hasher);
                    }
                    Entry::Separator => 0_u8.hash(&mut hasher),
                }
            }
        }
        hasher.finish()
    }

    /// Hands `menus` to the system menu bar if they changed.
    pub fn install(app: &SharedString, menus: &[Menu], cx: &mut App) {
        let signature = signature(app, menus);
        if cx.try_global::<Installed>().map(|installed| installed.0) == Some(signature) {
            return;
        }
        cx.set_global(Installed(signature));
        let application = gpui_kit::Menu::new(app.clone())
            .items([gpui_kit::MenuItem::action(format!("Quit {app}"), Quit)]);
        let menus = std::iter::once(application).chain(menus.iter().map(|menu| {
            gpui_kit::Menu::new(menu.name.clone()).items(menu.entries.iter().map(
                |entry| match entry {
                    Entry::Separator => gpui_kit::MenuItem::separator(),
                    Entry::Item(item) => gpui_kit::MenuItem::Action {
                        name: item.label.clone(),
                        action: item.action.boxed_clone(),
                        os_action: None,
                        checked: item.checked.unwrap_or(false),
                        disabled: item.disabled,
                    },
                },
            ))
        }));
        cx.set_menus(menus);
    }
}

impl RenderOnce for MenuBar {
    #[cfg(target_os = "macos")]
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui_kit::InteractiveElement as _;
        system::install(&self.app, &self.menus, cx);
        gpui_kit::div().id(self.id)
    }

    #[cfg(not(target_os = "macos"))]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        super::bar::render(self, window, cx)
    }
}
