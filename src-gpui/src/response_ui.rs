use super::Workbench;
use crate::{appearance::icon, find, http::Response, workspace_edit};
use base64::Engine;
use gpui::{
    App, AppContext, Context, Div, ParentElement, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{
    RopeExt, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use html5ever::{parse_document, tendril::TendrilSink};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use serde_json::{Value, json};

const MAX_PREVIEW_NODES: usize = 2048;

impl Workbench {
    pub(super) fn response_preview(&self) -> Option<SharedString> {
        let wire = &self.active_response()?.as_ref().ok()?.wire;
        if !content_type(wire).is_some_and(is_html)
            || wire.truncated
            || wire.body.len() > 256 * 1024
        {
            return None;
        }
        safe_html(&wire.body).map(Into::into)
    }

    pub(super) fn request_examples(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.palette;
        let mut actions = div().flex().items_center().gap(px(4.));
        let bookmark = super::icon_button("save-example", "bookmark", p.faint, p.hover, 26.);
        if self.viewing_example.is_none() && self.active_response().is_some_and(Result::is_ok) {
            actions = actions.child(
                bookmark.on_click(cx.listener(|this, _, window, cx| this.ask_example(window, cx))),
            );
        } else {
            actions = actions.child(bookmark);
        }
        let Some(examples) = self
            .active_request()
            .and_then(|req| req["examples"].as_array())
            .filter(|rows| !rows.is_empty())
        else {
            return actions;
        };
        let entries: Vec<_> = examples
            .iter()
            .enumerate()
            .map(|(index, example)| (index, super::name(example, "Example").to_owned()))
            .collect();
        let view = cx.entity().downgrade();
        actions.child(
            Button::new("examples")
                .outline()
                .small()
                .label(format!("Examples  {}", entries.len()))
                .dropdown_menu(move |mut menu, _, _| {
                    for (index, name) in &entries {
                        let viewer = view.clone();
                        let index = *index;
                        menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, window, cx| {
                                let _ = viewer
                                    .update(cx, |this, cx| this.show_example(index, window, cx));
                            },
                        ));
                        let remover = view.clone();
                        let label = format!("Delete “{name}”");
                        menu =
                            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = remover
                                    .update(cx, |this, cx| this.delete_example(index, window, cx));
                            }));
                    }
                    menu
                }),
        )
    }

    pub(super) fn example_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (name, _) = self.viewing_example.as_ref()?;
        let p = &self.palette;
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(37.))
                .px(px(14.))
                .bg(p.raised)
                .child(icon("bookmark", p.accent, 14.))
                .child(format!("Viewing example: {name}"))
                .child(div().flex_1())
                .child(
                    Button::new("back-to-live")
                        .outline()
                        .small()
                        .label("Back to live response")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.viewing_example = None;
                            this.refresh_body(window, cx);
                            cx.notify();
                        })),
                ),
        )
    }

    fn show_example(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(example) = self
            .active_request()
            .and_then(|request| request["examples"].get(index))
        else {
            return;
        };
        self.viewing_example = Some((
            super::name(example, "Example").to_owned(),
            Ok(example_response(example)),
        ));
        self.refresh_body(window, cx);
        cx.notify();
    }

    fn delete_example(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request_id) = self
            .active_request()
            .and_then(|request| request["id"].as_str())
            .map(str::to_owned)
        else {
            return;
        };
        let Some(name) = workspace_edit::delete_example(self.workspace_mut(), &request_id, index)
        else {
            return;
        };
        if self
            .viewing_example
            .as_ref()
            .is_some_and(|(viewing, _)| viewing == &name)
        {
            self.viewing_example = None;
            self.refresh_body(window, cx);
        }
        self.changed(cx);
        cx.notify();
    }

    fn ask_example(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder("Example name"));
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let input = state.clone();
            let weak = weak.clone();
            dialog
                .title("Save response as example")
                .confirm()
                .child(Input::new(&state))
                .on_ok(move |_, _, cx| {
                    let name = input.read(cx).value().to_string();
                    !name.trim().is_empty()
                        && weak
                            .update(cx, |view, cx| view.save_example(name.trim(), cx))
                            .is_ok()
                })
        });
    }

    fn save_example(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(Ok(response)) = self.active_response() else {
            return;
        };
        let wire = &response.wire;
        let example = json!({
            "id": uuid::Uuid::new_v4().to_string(), "name": name.chars().take(80).collect::<String>(),
            "savedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "status": wire.status, "statusText": wire.status_text, "headers": wire.headers,
            "body": wire.body, "bodyB64": wire.body_b64, "elapsedMs": wire.elapsed_ms as u64,
            "sizeBytes": wire.size_bytes, "truncated": wire.truncated, "note": wire.note,
        });
        let collection_id = self
            .active_collection()
            .and_then(|collection| collection["id"].as_str())
            .map(str::to_owned);
        let Some(request) = self.active_request_mut() else {
            return;
        };
        if !request["examples"].is_array() {
            request["examples"] = json!([]);
        }
        if let Some(examples) = request["examples"].as_array_mut() {
            examples.push(example);
        }
        if let Some(id) = collection_id {
            let request = request.clone();
            if let Err(error) = workspace_edit::update_request(self.workspace_mut(), &id, &request)
            {
                self.error = Some(error);
            }
        }
        self.changed(cx);
    }

    pub(super) fn save_response_body(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(response)) = self.active_response() else {
            return;
        };
        let wire = &response.wire;
        let url = self
            .active_request()
            .and_then(|request| request["url"].as_str())
            .unwrap_or("");
        let file_name = response_file_name(url, content_type(wire).unwrap_or(""));
        let binary = wire.body_b64.clone();
        let text = binary.is_none().then(|| wire.body.clone());
        let truncated = wire.truncated;
        let location = crate::export_path::last_dir();
        let prompt = cx.prompt_for_new_path(&location, Some(&file_name));
        cx.spawn(async move |view, cx| {
            let result: Result<std::path::PathBuf, String> = match prompt.await {
                Ok(Ok(Some(path))) => {
                    let target = path.clone();
                    let written = cx
                        .background_executor()
                        .spawn(async move {
                            let content = match binary {
                                Some(encoded) => base64::engine::general_purpose::STANDARD
                                    .decode(encoded)
                                    .map_err(|error| error.to_string())?,
                                None => text.unwrap_or_default().into_bytes(),
                            };
                            std::fs::write(target, content)
                                .map_err(|error| format!("Could not save response: {error}"))
                        })
                        .await;
                    written.map(|()| path)
                }
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => Err(format!("Could not open Save As: {error}")),
            };
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(path) => {
                        crate::export_path::remember(&path);
                        this.error = None;
                        this.notice = Some(if truncated {
                            format!(
                                "Saved to {} (the response was truncated by the size cap — the file holds what arrived)",
                                path.display()
                            )
                        } else {
                            format!("Saved to {}", path.display())
                        });
                    }
                    Err(error) => {
                        this.notice = None;
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

const RESPONSE_EXTENSIONS: [(&str, &str); 9] = [
    ("application/json", "json"),
    ("text/html", "html"),
    ("application/xml", "xml"),
    ("text/xml", "xml"),
    ("text/plain", "txt"),
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("application/pdf", "pdf"),
    ("application/octet-stream", "bin"),
];

fn sanitize_file_stem(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut pending = false;
    for character in segment.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-') {
            if pending {
                out.push('_');
                pending = false;
            }
            out.push(character);
        } else {
            pending = true;
        }
    }
    if pending {
        out.push('_');
    }
    out
}

/// The webview names a saved response after the last URL path segment and the
/// response MIME type, falling back to `response.txt` for relative URLs.
pub(super) fn response_file_name(url: &str, mime: &str) -> String {
    let mime = mime.split(';').next().unwrap_or("").trim();
    let extension = RESPONSE_EXTENSIONS
        .iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(mime))
        .map_or("txt", |(_, extension)| *extension);
    let stem = url::Url::parse(url)
        .ok()
        .and_then(|parsed| {
            parsed
                .path_segments()?
                .filter(|segment| !segment.is_empty())
                .last()
                .map(sanitize_file_stem)
        })
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "response".to_owned());
    format!("{stem}.{extension}")
}

pub(super) fn decode_response(settings: &Value) -> bool {
    settings["request"]["decodeResponse"] != false
}

/// Section ids drawn in the response tab strip. The Headers tab folds away
/// when the setting is off; the remaining ids keep their stable meanings.
pub(super) fn response_sections(settings: &Value) -> Vec<usize> {
    let mut sections = vec![0, 1, 2];
    if settings["response"]["showHeaders"] != false {
        sections.push(3);
    }
    sections.push(4);
    sections
}

pub(super) fn is_html(mime: &str) -> bool {
    mime.eq_ignore_ascii_case("text/html") || mime.eq_ignore_ascii_case("application/xhtml+xml")
}

pub(super) fn content_type(wire: &postlite_core::ResponsePayload) -> Option<&str> {
    wire.headers
        .iter()
        .find(|header| header.key.eq_ignore_ascii_case("content-type"))
        .and_then(|header| header.value.split(';').next())
        .map(str::trim)
}

fn safe_html(source: &str) -> Option<String> {
    let parsed = parse_document(RcDom::default(), Default::default()).one(source);
    let mut output = String::new();
    let mut remaining = MAX_PREVIEW_NODES;
    write_preview_node(&parsed.document, &mut output, 0, &mut remaining)?;
    Some(output)
}

fn write_preview_node(
    node: &Handle,
    output: &mut String,
    depth: usize,
    remaining: &mut usize,
) -> Option<()> {
    *remaining = remaining.checked_sub(1)?;
    if depth >= 32 {
        return Some(());
    }
    let tag = match &node.data {
        NodeData::Element { name, .. } => match name.local.as_ref() {
            "head" | "script" | "style" | "template" | "noscript" | "iframe" | "object" => {
                return Some(());
            }
            tag @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "blockquote" | "ul"
            | "ol" | "li" | "pre" | "code" | "br" | "hr" | "em" | "i" | "strong" | "b"
            | "s" | "del" | "table" | "thead" | "tbody" | "tr" | "th" | "td") => Some(tag),
            _ => None,
        },
        NodeData::Document => None,
        NodeData::Text { contents } => {
            for character in contents.borrow().chars() {
                match character {
                    '&' => output.push_str("&amp;"),
                    '<' => output.push_str("&lt;"),
                    '>' => output.push_str("&gt;"),
                    _ => output.push(character),
                }
            }
            return Some(());
        }
        _ => return Some(()),
    };
    if let Some(tag) = tag {
        output.push('<');
        output.push_str(tag);
        output.push('>');
    }
    for child in node.children.borrow().iter() {
        write_preview_node(child, output, depth + 1, remaining)?;
    }
    if let Some(tag) = tag.filter(|tag| !matches!(*tag, "br" | "hr")) {
        output.push_str("</");
        output.push_str(tag);
        output.push('>');
    }
    Some(())
}

fn example_response(example: &Value) -> Response {
    let body = example["body"].as_str().unwrap_or_default().to_owned();
    let pretty = crate::http::pretty(&body, example["truncated"] == true);
    Response {
        pretty,
        wire: postlite_core::ResponsePayload {
            status: example["status"].as_u64().unwrap_or(0).min(999) as u16,
            status_text: super::val(example, "statusText").to_owned(),
            body,
            body_b64: example["bodyB64"].as_str().map(str::to_owned),
            headers: serde_json::from_value(example["headers"].clone()).unwrap_or_default(),
            truncated: example["truncated"] == true,
            elapsed_ms: example["elapsedMs"].as_u64().unwrap_or(0) as u128,
            size_bytes: example["sizeBytes"].as_u64().unwrap_or(0) as usize,
            error: None,
            note: example["note"].as_str().map(str::to_owned),
        },
        tests: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn response_file_name_uses_the_webview_stem_and_extension() {
        assert_eq!(
            super::response_file_name(
                "https://example.test/api/report%20final",
                "application/json; charset=utf-8"
            ),
            "report_20final.json"
        );
        assert_eq!(
            super::response_file_name("https://example.test/", "image/png"),
            "response.png"
        );
        assert_eq!(
            super::response_file_name("not a url", "application/octet-stream"),
            "response.bin"
        );
    }

    #[test]
    fn response_sections_hide_headers_without_renumbering_the_other_tabs() {
        assert_eq!(super::response_sections(&json!({})), vec![0, 1, 2, 3, 4]);
        assert_eq!(
            super::response_sections(&json!({"response": {"showHeaders": false}})),
            vec![0, 1, 2, 4]
        );
        assert!(super::decode_response(&json!({})));
        assert!(!super::decode_response(
            &json!({"request": {"decodeResponse": false}})
        ));
    }

    #[test]
    fn html_preview_preserves_content_and_discards_active_markup() {
        let result = super::safe_html(
            r#"<head><title>Hidden title</title></head><h1>Report &amp; summary</h1>
            <strong>Bold</strong><script>hidden script</script><style>hidden style</style>
            <a href="file:///private">Link label</a><img src="https://example.test/image">
            <p onclick="evil()">&lt;img src=escaped&gt;</p>"#,
        )
        .unwrap();
        for expected in [
            "<h1>Report &amp; summary</h1>",
            "<strong>Bold</strong>",
            "Link label",
            "<p>&lt;img src=escaped&gt;</p>",
        ] {
            assert!(result.contains(expected), "missing {expected} in {result}");
        }
        for excluded in [
            "Hidden title",
            "hidden script",
            "hidden style",
            "file://",
            "https://",
            "onclick",
            "<img",
        ] {
            assert!(
                !result.contains(excluded),
                "unexpected {excluded} in {result}"
            );
        }
    }

    #[test]
    fn html_preview_rejects_excessive_element_counts() {
        let source = "<p>x</p>".repeat(super::MAX_PREVIEW_NODES);
        assert!(super::safe_html(&source).is_none());
    }
}

impl Workbench {
    /// The text the active response pane draws, plus the byte offset each drawn
    /// line starts at when the pane is a JSON tree.
    ///
    /// Pretty renders a JSON object or array as a tree and drops the editor
    /// entirely (`refresh_body` sets `body = None`), so searching the editor
    /// alone would make Ctrl+F a no-op on the most common response. The tree's
    /// own lines are the text the user actually sees.
    fn find_source(&self, cx: &App) -> Option<(String, Option<Vec<usize>>)> {
        if let Some(body) = &self.body {
            return Some((body.read(cx).value().to_string(), None));
        }
        let (text, starts) = self.json.as_ref()?.find_index();
        Some((text, Some(starts)))
    }

    /// Ctrl+F. Only offered where the reference offers it: a settled response
    /// shown as text, never over an error or the Preview and Headers panes.
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.res_section > 1 || self.find_source(cx).is_none() {
            return;
        }
        if self
            .active_response()
            .is_none_or(|response| response.is_err())
        {
            return;
        }
        self.find_open = true;
        self.find_at = None;
        let query = self.find_query.clone();
        query.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    /// Moves to the next or previous match, wrapping, and reveals it: the caret
    /// in the text view, the matching row in the JSON tree.
    pub(super) fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, starts)) = self.find_source(cx) else {
            return;
        };
        let query = self.find_query.read(cx).value().to_string();
        let found = find::matches(&text, &query);
        let next = find::step(self.find_at, found.len(), forward);
        self.find_at = next;
        if let Some(hit) = next.and_then(|index| found.get(index)) {
            match starts {
                Some(starts) => {
                    let line = starts
                        .partition_point(|start| *start <= hit.start)
                        .saturating_sub(1);
                    // Non-strict scrolling: a row already on screen stays put.
                    self.json_scroll.scroll_to_item(line, ScrollStrategy::Top);
                }
                None => {
                    if let Some(body) = self.body.clone() {
                        let position = body.read(cx).text().offset_to_position(hit.start);
                        body.update(cx, |state, cx| {
                            state.set_cursor_position(position, window, cx)
                        });
                        // `set_cursor_position` focuses the body, so the query
                        // has to take the caret back or the next key lands in
                        // the response.
                        self.find_query
                            .update(cx, |state, cx| state.focus(window, cx));
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.palette;
        let query = self.find_query.read(cx).value().to_string();
        let text = self
            .find_source(cx)
            .map_or_else(String::new, |(text, _)| text);
        let count = find::matches(&text, &query).len();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .bg(p.side)
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .w(px(220.))
                    .child(Input::new(&self.find_query).small()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.dim)
                    .child(find::label(self.find_at, count, &query)),
            )
            .child(
                Button::new("find-previous")
                    .ghost()
                    .small()
                    .label("↑")
                    .on_click(cx.listener(|this, _, window, cx| this.find_step(false, window, cx))),
            )
            .child(
                Button::new("find-next")
                    .ghost()
                    .small()
                    .label("↓")
                    .on_click(cx.listener(|this, _, window, cx| this.find_step(true, window, cx))),
            )
            .child(
                Button::new("find-close")
                    .ghost()
                    .small()
                    .label("Close")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.find_open = false;
                        this.find_at = None;
                        cx.notify();
                    })),
            )
    }
}
