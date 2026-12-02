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

const SECRET_MASK: &str = "••••••••";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct VarHit {
    pub value: String,
    pub scope: String,
    pub secret: bool,
}

/// Replace each `{{token}}` with the value from the nearest scope. Missing and dynamic tokens keep
/// their original text so the resolved URL still shows what the request would contain.
fn resolved_url(text: &str, lookup: impl Fn(&str) -> Option<VarHit>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for captures in PLACEHOLDER.captures_iter(text) {
        let whole = captures.get(0).expect("the whole match is always present");
        out.push_str(&text[last..whole.start()]);
        let key = captures
            .get(1)
            .expect("the capture group is always present")
            .as_str()
            .trim();
        match lookup(key) {
            Some(hit) => out.push_str(if hit.secret { SECRET_MASK } else { &hit.value }),
            None => out.push_str(whole.as_str()),
        }
        last = whole.end();
    }
    out.push_str(&text[last..]);
    out
}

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
        let entries: Vec<(String, Option<VarHit>)> = PLACEHOLDER
            .captures_iter(&live)
            .filter_map(|captures| {
                let key = captures.get(1)?.as_str().trim();
                if key.is_empty() || !used.insert(key.to_owned()) {
                    return None;
                }
                let hit = scopes.iter().rev().find_map(|(label, node)| {
                    let row = node["variables"].as_array()?.iter().rev().find(|row| {
                        row["enabled"] != false
                            && row["key"].as_str().is_some_and(|name| name.trim() == key)
                    })?;
                    let secret = mask && row["secret"] == true;
                    Some(VarHit {
                        value: if secret {
                            SECRET_MASK.into()
                        } else {
                            display(&row["value"])
                        },
                        scope: label.clone(),
                        secret,
                    })
                });
                Some((key.to_owned(), hit))
            })
            .collect();
        if entries.is_empty() {
            return None;
        }
        let p = &self.palette;
        let (cyan, text, dim, error) = (p.cyan, p.text, p.dim, p.error);
        let count = entries.len();
        let resolved = resolved_url(&live, |key| {
            entries
                .iter()
                .find(|(name, _)| name == key)
                .and_then(|(_, hit)| hit.clone())
        });
        Some(
            Button::new("variable-peek")
                .outline()
                .small()
                .h(px(22.))
                .mr(px(5.))
                .text_color(cyan)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .child(icon("braces", cyan, 13.))
                        .child(count.to_string()),
                )
                .dropdown_menu(move |mut menu, _, _| {
                    for (key, hit) in &entries {
                        let token = format!("{{{{{key}}}}}");
                        let value = hit
                            .as_ref()
                            .map_or_else(|| "undefined".to_owned(), |hit| hit.value.clone());
                        let scope = hit.as_ref().map_or_else(
                            || "not defined in any scope".to_owned(),
                            |hit| hit.scope.clone(),
                        );
                        let missing = hit.is_none();
                        menu = menu.item(PopupMenuItem::element(move |_, _| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .w(px(340.))
                                .child(
                                    div()
                                        .font_family(mono())
                                        .text_size(px(11.))
                                        .text_color(if missing { error } else { cyan })
                                        .child(token.clone()),
                                )
                                .child(icon("caret", dim, 10.))
                                .child(
                                    div()
                                        .font_family(mono())
                                        .text_size(px(11.))
                                        .text_color(text)
                                        .truncate()
                                        .child(value.clone()),
                                )
                                .child(
                                    div()
                                        .ml_auto()
                                        .text_size(px(10.))
                                        .text_color(dim)
                                        .child(scope.clone()),
                                )
                        }));
                    }
                    menu = menu.item(PopupMenuItem::separator());
                    let resolved = resolved.clone();
                    menu.item(PopupMenuItem::element(move |_, _| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .w(px(340.))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(dim)
                                    .child("Resolved URL"),
                            )
                            .child(
                                div()
                                    .font_family(mono())
                                    .text_size(px(11.))
                                    .text_color(text)
                                    .child(resolved.clone()),
                            )
                    }))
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

#[cfg(test)]
mod peek_tests {
    use super::*;

    fn hit(value: &str, secret: bool) -> VarHit {
        VarHit {
            value: value.into(),
            scope: "Collection".into(),
            secret,
        }
    }

    #[test]
    fn resolved_url_substitutes_known_tokens_and_keeps_the_rest() {
        let resolved = resolved_url("http://api.test/{{id}}/{{missing}}", |key| {
            (key == "id").then(|| hit("42", false))
        });
        assert_eq!(resolved, "http://api.test/42/{{missing}}");
    }

    #[test]
    fn resolved_url_masks_secrets() {
        let resolved = resolved_url("{{token}}", |_| Some(hit("super-secret", true)));
        assert_eq!(resolved, SECRET_MASK);
    }

    #[test]
    fn resolved_url_keeps_dynamic_tokens_verbatim() {
        let resolved = resolved_url("{{$guid}}", |_| None);
        assert_eq!(resolved, "{{$guid}}");
    }
}
