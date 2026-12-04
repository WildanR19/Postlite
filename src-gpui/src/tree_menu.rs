//! The right-click menu for sidebar items. It is drawn here instead of with
//! gpui-component's popup so it can use a tight shadow that does not smear
//! over the rows behind it, plus a header, grouped actions, and icons.

use super::{NameAction, Workbench, workspace_ui::find_node};
use crate::appearance::{Palette, icon};
use gpui::{
    BoxShadow, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Rgba, SharedString, StatefulInteractiveElement,
    Styled, Window, anchored, deferred, div, hsla, point, px,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuAction {
    Rename,
    Favorite,
    Duplicate,
    Move,
    NewFolder,
    Variables,
    OAuth,
    RunCollection,
    Export,
    Delete,
}

impl MenuAction {
    fn label(self, favorite: bool) -> &'static str {
        match self {
            Self::Rename => "Rename",
            Self::Favorite if favorite => "Remove from favorites",
            Self::Favorite => "Add to favorites",
            Self::Duplicate => "Duplicate",
            Self::Move => "Move to another workspace",
            Self::NewFolder => "New folder",
            Self::Variables => "Variables",
            Self::OAuth => "OAuth 2.0 settings",
            Self::RunCollection => "Run collection",
            Self::Export => "Export",
            Self::Delete => "Delete",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Rename => "pencil",
            Self::Favorite => "star",
            Self::Duplicate => "copy",
            Self::Move => "export",
            Self::NewFolder => "folder-plus",
            Self::Variables => "braces",
            Self::OAuth => "gear",
            Self::RunCollection => "send",
            Self::Export => "export",
            Self::Delete => "trash",
        }
    }

    /// Actions in display order; `None` draws a divider between groups.
    pub(super) fn for_item(kind: MenuKind, export: bool) -> Vec<Option<Self>> {
        let mut actions = vec![Some(Self::Rename)];
        if kind == MenuKind::Collection {
            actions.push(Some(Self::Favorite));
        }
        if matches!(
            kind,
            MenuKind::Collection | MenuKind::Folder | MenuKind::Request
        ) {
            actions.push(Some(Self::Duplicate));
        }
        if kind == MenuKind::Collection {
            actions.push(Some(Self::Move));
        }
        if matches!(kind, MenuKind::Collection | MenuKind::Folder) {
            actions.extend([
                Some(Self::NewFolder),
                None,
                Some(Self::Variables),
                Some(Self::OAuth),
            ]);
        }
        if kind == MenuKind::Collection {
            actions.extend([None, Some(Self::RunCollection)]);
        }
        if export {
            actions.push(Some(Self::Export));
        }
        actions.extend([None, Some(Self::Delete)]);
        actions
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuKind {
    Collection,
    Folder,
    Request,
    Environment,
}

impl MenuKind {
    fn glyph(self) -> &'static str {
        match self {
            Self::Collection => "stack",
            Self::Folder => "folder",
            Self::Request => "file-plus",
            Self::Environment => "globe",
        }
    }
}

pub(super) struct TreeMenu {
    pub id: String,
    pub label: String,
    pub kind: MenuKind,
    pub actions: Vec<Option<MenuAction>>,
    pub favorite: bool,
    pub position: Point<Pixels>,
}

impl Workbench {
    /// Opens the item menu at the pointer. Bound to right-button presses on
    /// sidebar rows.
    pub(super) fn open_tree_menu(
        &mut self,
        id: String,
        label: String,
        kind: MenuKind,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let export = matches!(kind, MenuKind::Collection | MenuKind::Environment);
        let favorite = kind == MenuKind::Collection
            && find_node(&self.workspace().collections, &id)
                .is_some_and(|node| node["favorite"] == true);
        self.tree_menu = Some(TreeMenu {
            id,
            label,
            kind,
            actions: MenuAction::for_item(kind, export),
            favorite,
            position: event.position,
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn close_tree_menu(&mut self, cx: &mut Context<Self>) {
        if self.tree_menu.take().is_some() {
            cx.notify();
        }
    }

    fn run_menu_action(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.tree_menu.take() else {
            return;
        };
        let id = menu.id;
        match action {
            MenuAction::Rename => {
                self.ask_name("Rename", NameAction::Rename(id), &menu.label, window, cx)
            }
            MenuAction::Favorite => self.toggle_favorite(id, cx),
            MenuAction::Duplicate => self.duplicate_resource(id, cx),
            MenuAction::Move => self.open_move_dialog(id, window, cx),
            MenuAction::NewFolder => {
                self.expanded.insert(id.clone());
                self.ask_name("New folder", NameAction::Folder(id), "", window, cx)
            }
            MenuAction::Variables => self.open_node_settings(id, Some(1), cx),
            MenuAction::OAuth => {
                if let Some(node) = find_node(&self.workspace().collections, &id) {
                    let config = node["auth"]["oauth2"].clone();
                    self.edit_parent_oauth(&id, &config, window, cx);
                }
            }
            MenuAction::RunCollection => self.open_runner(id, window, cx),
            MenuAction::Export => self.export_resource(&id, cx),
            MenuAction::Delete => self.remove_resource(id, window, cx),
        }
        cx.notify();
    }

    pub(super) fn toggle_favorite(&mut self, id: String, cx: &mut Context<Self>) {
        if crate::workspace_edit::toggle_favorite(self.workspace_mut(), &id).is_some() {
            self.changed(cx);
        }
        cx.notify();
    }

    /// The open menu in a top layer, or nothing.
    pub(super) fn tree_menu_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.tree_menu.as_ref()?;
        let p = &self.palette;
        let opened_at = menu.position;
        let mut list = div()
            .id("tree-menu")
            // Keep presses on the menu from reaching the rows underneath.
            .occlude()
            .w(px(224.))
            .flex()
            .flex_col()
            .p(px(4.))
            .bg(p.panel)
            .border_1()
            .border_color(p.line)
            .rounded(px(p.appearance.radius.clamp(2., 10.)))
            .shadow(menu_shadow(p))
            .text_size(px(13.))
            .text_color(p.text)
            .font_family(p.appearance.body_font.family())
            // A press anywhere else closes the menu. A right press that just
            // opened a menu on another row arrives here too; keep that one.
            .on_mouse_down_out(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                let reopened = this
                    .tree_menu
                    .as_ref()
                    .is_some_and(|menu| menu.position != opened_at);
                if !reopened {
                    this.close_tree_menu(cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(menu_header(menu, p))
            .child(divider(p));
        for (index, action) in menu.actions.iter().enumerate() {
            list = match action {
                None => list.child(divider(p)),
                Some(action) => list.child(menu_item(*action, index, p, menu.favorite, cx)),
            };
        }
        Some(
            deferred(
                anchored()
                    .position(menu.position + point(px(2.), px(2.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(list),
            )
            .with_priority(2),
        )
    }
}

/// A close, soft shadow: enough to lift the menu off the sidebar without the
/// wide dark halo of a large blur.
fn menu_shadow(p: &Palette) -> Vec<BoxShadow> {
    let strength = if p.dark { 0.42 } else { 0.14 };
    vec![
        BoxShadow {
            color: hsla(0., 0., 0., strength),
            offset: point(px(0.), px(6.)),
            blur_radius: px(16.),
            spread_radius: px(-6.),
        },
        BoxShadow {
            color: hsla(0., 0., 0., strength * 0.5),
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
        },
    ]
}

fn menu_header(menu: &TreeMenu, p: &Palette) -> Div {
    let kind = match menu.kind {
        MenuKind::Collection => "Collection",
        MenuKind::Folder => "Folder",
        MenuKind::Request => "Request",
        MenuKind::Environment => "Environment",
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .pt(px(4.))
        .pb(px(6.))
        .child(icon(menu.kind.glyph(), p.accent, 14.))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(menu.label.clone())),
                )
                .child(div().text_size(px(11.)).text_color(p.faint).child(kind)),
        )
}

fn divider(p: &Palette) -> Div {
    div().h(px(1.)).mx(px(4.)).my(px(4.)).bg(p.soft_line)
}

fn menu_item(
    action: MenuAction,
    index: usize,
    p: &Palette,
    favorite: bool,
    cx: &mut Context<Workbench>,
) -> impl IntoElement {
    let danger = action == MenuAction::Delete;
    let (ink, glyph_ink, hover) = if danger {
        (p.error, p.error, Rgba { a: 0.12, ..p.error })
    } else {
        (p.text, p.faint, p.hover)
    };
    div()
        .id(("tree-menu-item", index))
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(30.))
        .px(px(8.))
        .rounded(px(p.appearance.radius.clamp(2., 6.)))
        .cursor_pointer()
        .text_color(ink)
        .hover(move |style| style.bg(hover))
        .child(icon(action.glyph(), glyph_ink, 14.))
        .child(action.label(favorite))
        .on_click(cx.listener(move |this, _, window, cx| this.run_menu_action(action, window, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_menu_offers_run_before_export() {
        use MenuAction::*;
        assert_eq!(
            MenuAction::for_item(MenuKind::Collection, true),
            [
                Some(Rename),
                Some(Favorite),
                Some(Duplicate),
                Some(Move),
                Some(NewFolder),
                None,
                Some(Variables),
                Some(OAuth),
                None,
                Some(RunCollection),
                Some(Export),
                None,
                Some(Delete)
            ]
        );
    }

    #[test]
    fn non_collection_menus_do_not_offer_run() {
        use MenuAction::*;
        assert_eq!(
            MenuAction::for_item(MenuKind::Folder, false),
            [
                Some(Rename),
                Some(Duplicate),
                Some(NewFolder),
                None,
                Some(Variables),
                Some(OAuth),
                None,
                Some(Delete)
            ]
        );
        assert_eq!(
            MenuAction::for_item(MenuKind::Request, false),
            [Some(Rename), Some(Duplicate), None, Some(Delete)]
        );
        assert_eq!(
            MenuAction::for_item(MenuKind::Environment, true),
            [Some(Rename), Some(Export), None, Some(Delete)]
        );
    }

    #[test]
    fn favorite_label_reflects_the_current_state() {
        assert_eq!(MenuAction::Favorite.label(false), "Add to favorites");
        assert_eq!(MenuAction::Favorite.label(true), "Remove from favorites");
    }
}
