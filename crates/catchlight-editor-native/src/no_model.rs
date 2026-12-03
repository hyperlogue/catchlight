//! The left panel with no model open: the chrome the web keeps around its
//! empty state, every control off but the import button and the search.

use catchlight_editor_workbench::chrome::Control;
use catchlight_editor_workbench::panels::structure as words;
use catchlight_editor_workbench::workspace::NoModelLeft;
use catchlight_ui::gpui::{AnyElement, IntoElement, ParentElement as _, Styled as _, div, px};
use catchlight_ui::{IconButton, SearchField, TOKENS, column, row};

use crate::controls;
use crate::panels::compose::Acts;
use crate::panels::official::empty_state;
use crate::shell::Shell;

impl Shell {
    pub(crate) fn no_model_left(&self, left: &NoModelLeft) -> AnyElement {
        match left {
            NoModelLeft::Structure {
                add_enabled,
                empty,
                import,
                duplicate,
                delete,
            } => {
                let tools = row()
                    .flex_none()
                    .gap(px(4.0))
                    .pt(px(8.0))
                    .px(px(8.0))
                    .pb(px(6.0))
                    .child(div().flex_1().min_w_0().child(SearchField::new(
                        "tree-search",
                        &self.no_model_search,
                        words::NODE_SEARCH_LABEL,
                    )))
                    .child(
                        IconButton::new("add-node", catchlight_ui::Icon::Plus, words::ADD_NODE)
                            .disabled(!add_enabled),
                    );
                let footer = row()
                    .flex_none()
                    .gap(px(4.0))
                    .p(px(8.0))
                    .border_t_1()
                    .border_color(TOKENS.divider)
                    .child(
                        div()
                            .flex_1()
                            .child(Acts::import_artwork("tree-import-artwork", import)),
                    )
                    .children(off("duplicate-node", duplicate))
                    .children(off("delete-node", delete));
                column()
                    .size_full()
                    .min_h_0()
                    .child(tools)
                    .child(div().flex_1().min_h_0().child(empty_state(empty)))
                    .child(footer)
                    .into_any_element()
            }
            NoModelLeft::Artwork { empty, import } => column()
                .w_full()
                .child(empty_state(empty))
                .child(
                    div()
                        .mx(px(12.0))
                        .mb(px(12.0))
                        .child(Acts::import_artwork("artwork-import", import)),
                )
                .into_any_element(),
        }
    }
}

/// A footer control the workbench gives, with no model to act on.
fn off(id: &'static str, control: &Control) -> Option<IconButton> {
    let icon = controls::icon(control.icon)?;
    Some(IconButton::new(id, icon, control.label).disabled(!control.enabled))
}
