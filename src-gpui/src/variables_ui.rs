use super::Workbench;
use crate::appearance::{icon, mono};
use gpui::{
    Context, ElementId, Focusable, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, px,
};
use gpui_component::{
    RopeExt, Sizable,
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
};
use regex::Regex;
use serde_json::Value;
use std::{collections::HashSet, ops::Range, sync::LazyLock};

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{([^{}]+?)\}\}").expect("literal variable regex"));

impl Workbench {
    pub(super) fn variable_peek(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let live = self.url.read(cx).value();
        let request = self.active_request()?;
        let workspace = self.workspace();
        let located = request["id"]
            .as_str()
            .and_then(|id| workspace.find_request(id));
        let mut scopes = Vec::new();
        if let Some(item) = located {
            scopes.push((
                super::name(item.collection, "Collection").to_owned(),
                item.collection,
            ));
            if let Some(env) = self.bound_environment(item.collection) {
                scopes.push((
                    format!("Environment: {}", super::name(env, "Environment")),
                    env,
                ));
            }
            for ancestor in item.ancestors {
                scopes.push((super::name(ancestor, "Folder").to_owned(), ancestor));
            }
        }
        let mask = self.doc.settings["privacy"]["maskSecretVariables"] != false;
        let mut used = HashSet::new();
        let entries: Vec<_> = PLACEHOLDER
            .captures_iter(&live)
            .filter_map(|captures| {
                let key = captures.get(1)?.as_str().trim();
                if key.is_empty() || !used.insert(key) {
                    return None;
                }
                let resolved = scopes.iter().rev().find_map(|(label, node)| {
                    let row = node["variables"].as_array()?.iter().rev().find(|row| {
                        row["enabled"] != false
                            && row["key"].as_str().is_some_and(|name| name.trim() == key)
                    })?;
                    let value = if mask && row["secret"] == true {
                        "••••••••".into()
                    } else {
                        display(&row["value"])
                    };
                    Some(format!("{key}   {value}   ({label})"))
                });
                Some(resolved.unwrap_or_else(|| {
                    if matches!(key, "$guid" | "$timestamp" | "$isoTimestamp" | "$randomInt") {
                        format!("{key}   (dynamic at send time)")
                    } else {
                        format!("{key}   (unresolved)")
                    }
                }))
            })
            .collect();
        if entries.is_empty() {
            return None;
        }
        let p = &self.palette;
        let count = entries.len();
        Some(
            Button::new("variable-peek")
                .outline()
                .small()
                .h(px(22.))
                .mr(px(5.))
                .text_color(p.cyan)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .child(icon("braces", p.cyan, 13.))
                        .child(count.to_string()),
                )
                .dropdown_menu(move |mut menu, _, _| {
                    for item in &entries {
                        menu = menu.item(PopupMenuItem::label(item.clone()));
                    }
                    menu
                }),
        )
    }

    /// Every key the active request can resolve, nearest scope first so a folder
    /// override shadows the collection value it replaces, plus the built-ins.
    fn completion_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        let located = self
            .active_request()
            .and_then(|request| request["id"].as_str())
            .and_then(|id| self.workspace().find_request(id));
        if let Some(item) = located {
            let mut scopes = vec![item.collection];
            if let Some(environment) = self.bound_environment(item.collection) {
                scopes.push(environment);
            }
            scopes.extend(item.ancestors);
            for node in scopes.iter().rev() {
                let Some(rows) = node["variables"].as_array() else {
                    continue;
                };
                for row in rows.iter().rev() {
                    if row["enabled"] == false {
                        continue;
                    }
                    let Some(key) = row["key"]
                        .as_str()
                        .map(str::trim)
                        .filter(|key| !key.is_empty())
                    else {
                        continue;
                    };
                    if !keys.iter().any(|seen| seen == key) {
                        keys.push(key.to_owned());
                    }
                }
            }
        }
        for dynamic in ["$guid", "$timestamp", "$isoTimestamp", "$randomInt"] {
            if !keys.iter().any(|seen| seen == dynamic) {
                keys.push(dynamic.to_owned());
            }
        }
        keys.sort_by_key(|key| key.to_lowercase());
        keys
    }

    /// The suggestion list shown while the caret sits inside an unclosed `{{`.
    ///
    /// Gated on focus: without it a saved URL containing `{{` would pop the list
    /// open on every repaint, including when the caret is nowhere near it.
    pub(super) fn variable_completion(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let input = self.url.read(cx);
        if !input.focus_handle(cx).is_focused(window) {
            return None;
        }
        let text = input.value().to_string();
        let caret = input.cursor();
        let (_, prefix) = completion_context(&text, caret)?;
        let keys: Vec<String> = self
            .completion_keys()
            .into_iter()
            // The reference matches anywhere in the name, so `{{url` finds `baseUrl`.
            .filter(|key| key.to_lowercase().contains(&prefix))
            .collect();
        if keys.is_empty() {
            return None;
        }
        let p = &self.palette;
        let view = cx.entity().downgrade();
        let mut list = div()
            .id("variable-completion")
            .flex()
            .flex_col()
            .min_w(px(190.))
            .max_h(px(232.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .shadow_lg()
            .p(px(4.));
        for (index, key) in keys.into_iter().enumerate() {
            let chosen = key.clone();
            let view = view.clone();
            list = list.child(
                div()
                    .id(ElementId::NamedInteger(
                        "variable-completion".into(),
                        index as u64,
                    ))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .font_family(mono())
                    .text_color(p.key)
                    .cursor_pointer()
                    .hover(|style| style.bg(p.hover))
                    .child(key)
                    .on_click(move |_, window, cx| {
                        let _ =
                            view.update(cx, |this, cx| this.complete_variable(&chosen, window, cx));
                    }),
            );
        }
        Some(
            deferred(
                anchored()
                    .position(self.url_bounds.bottom_left())
                    .snap_to_window_with_margin(px(8.))
                    .child(list),
            )
            .with_priority(2),
        )
    }

    /// Replace the typed prefix with `key}}` and park the caret after the braces.
    pub(super) fn complete_variable(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.url.read(cx).value().to_string();
        let caret = self.url.read(cx).cursor();
        let Some((range, _)) = completion_context(&text, caret) else {
            return;
        };
        let mut next = String::with_capacity(text.len() + key.len() + 2);
        next.push_str(&text[..range.start]);
        next.push_str(key);
        next.push_str("}}");
        next.push_str(&text[range.end..]);
        let caret = range.start + key.len() + 2;
        self.url.update(cx, |input, cx| {
            input.set_value(next, window, cx);
            let position = input.text().offset_to_position(caret);
            input.set_cursor_position(position, window, cx);
        });
        cx.notify();
    }
}

fn display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "\"\"".into(),
        value => value.to_string(),
    }
}

/// The variable name being typed at `caret`, if the caret sits inside an unclosed `{{`.
///
/// Returns the byte range of the typed prefix — the text the caller replaces with a
/// chosen key — and that prefix trimmed and lowercased for matching. `None` once the
/// braces are closed, so a finished `{{token}}` never reopens the popup.
pub(super) fn completion_context(text: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let caret = caret.min(text.len());
    if !text.is_char_boundary(caret) {
        return None;
    }
    let head = &text[..caret];
    let open = head.rfind("{{")?;
    let typed = &head[open + 2..];
    if typed.contains("}}") {
        return None;
    }
    let leading = typed.len() - typed.trim_start().len();
    let start = open + 2 + leading;
    Some((start..caret, typed.trim().to_lowercase()))
}

#[cfg(test)]
mod completion_tests {
    use super::*;

    #[test]
    fn context_returns_the_prefix_between_the_braces() {
        let (range, prefix) = completion_context("https://x/{{To", 14).unwrap();
        assert_eq!(range, 12..14);
        assert_eq!(prefix, "to");
    }

    #[test]
    fn context_is_none_once_the_braces_are_closed() {
        assert!(completion_context("{{token}}/x", 11).is_none());
        assert!(completion_context("no braces here", 5).is_none());
    }

    #[test]
    fn context_survives_multibyte_text_before_the_braces() {
        let (_, prefix) = completion_context("café {{to", 10).unwrap();
        assert_eq!(prefix, "to");
    }
}
