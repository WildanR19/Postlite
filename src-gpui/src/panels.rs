#[path = "panel_edit.rs"]
mod edit;
pub(super) use edit::FieldEditor;
use edit::FieldTarget;

use super::response_ui::{decode_response, response_sections};
use super::{Workbench, name, val};
use crate::appearance::{Appearance, Palette, icon, mono};
use crate::scripts::TestResult;
use gpui::{
    AnyElement, Bounds, ClipboardItem, Context, Div, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, Rgba, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, prelude::FluentBuilder,
    px, size,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
    text::TextView,
};
use serde_json::{Value, json};

const REQUEST_TABS: [&str; 5] = ["Params", "Auth", "Headers", "Body", "Scripts"];
const RESPONSE_TABS: [&str; 5] = ["Pretty", "Raw", "Preview", "Headers", "Tests"];
const NODE_SECTIONS: [&str; 3] = ["Auth", "Variables", "Scripts"];

fn node_section_label(index: usize) -> &'static str {
    NODE_SECTIONS.get(index).copied().unwrap_or("Auth")
}

/// The webview shows the basename of a picked file but keeps the full path in
/// the row and in the tooltip. A trailing separator falls back to the path.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

/// Response tabs are filtered by the settings, but their ids stay stable so
/// hiding Headers does not turn Tests into section 3.
fn response_tab_data(
    settings: &Value,
    headers: usize,
    tests: usize,
) -> (Vec<&'static str>, Vec<usize>, Vec<usize>) {
    let sections = response_sections(settings);
    let labels = sections
        .iter()
        .map(|&section| RESPONSE_TABS[section])
        .collect();
    let counts = sections
        .iter()
        .map(|&section| match section {
            3 => headers,
            4 => tests,
            _ => 0,
        })
        .collect();
    (labels, counts, sections)
}

const SECRET_MASK: &str = "••••••••";

/// The raw body content types offered by the webview's select. The first entry clears the header
/// and lets reqwest infer the type, exactly like the webview's blank "text" option.
const CONTENT_TYPE_PRESETS: [(&str, &str); 5] = [
    ("text", ""),
    ("application/json", "application/json"),
    ("x-www-form-urlencoded", "application/x-www-form-urlencoded"),
    ("text/plain", "text/plain"),
    ("application/xml", "application/xml"),
];

fn content_type_label(value: &str) -> &str {
    CONTENT_TYPE_PRESETS
        .iter()
        .find(|(_, preset)| *preset == value)
        .map_or(value, |(label, _)| *label)
}

fn content_type_is_preset(value: &str) -> bool {
    CONTENT_TYPE_PRESETS
        .iter()
        .any(|(_, preset)| *preset == value)
}

impl Workbench {
    pub(super) fn choose_form_file(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        index: usize,
    ) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select file to upload".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let selected = match picker.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.error = Some(format!("Could not open file chooser: {error}"));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let Some(path) = selected else {
                return;
            };
            let value = path.to_string_lossy().into_owned();
            let _ = this.update_in(cx, |this, _, cx| {
                this.set_request_field(
                    FieldTarget::Row(Table::Multipart, index, "value"),
                    json!(value),
                    cx,
                );
            });
        })
        .detach();
    }

    pub(super) fn node_settings_pane(&self, cx: &mut Context<Self>) -> Div {
        let palette = &self.palette;
        let Some(node) = self.settings_node() else {
            return div();
        };
        let id = val(node, "id").to_owned();
        let kind = if node["kind"] == "folder" {
            "Folder"
        } else {
            "Collection"
        };
        let variables = node["variables"].as_array();
        let variable_count = variables.map_or(0, |rows| {
            rows.iter()
                .filter(|row| row["enabled"] != false && !val(row, "key").is_empty())
                .count()
        });
        let tabs = section_tabs(
            "node-settings",
            &NODE_SECTIONS,
            &[0, variable_count, 0],
            &[0, 1, 2],
            self.node_section,
            palette,
            cx,
        );
        let content = match self.node_section {
            1 => self.node_variables_pane(&id, cx),
            2 => div()
                .flex()
                .flex_col()
                .gap_2()
                .min_h_full()
                .child(section_label("Pre-request script", palette))
                .child(editable(
                    self,
                    FieldTarget::NodeScript("pre"),
                    code_surface(string(&node["scripts"]["pre"]), 120., palette),
                    false,
                    "Pre-request script",
                    cx,
                ))
                .child(section_label("Tests", palette))
                .child(editable(
                    self,
                    FieldTarget::NodeScript("test"),
                    code_surface(string(&node["scripts"]["test"]), 120., palette),
                    false,
                    "Tests",
                    cx,
                )),
            _ => auth_panel(self, node, cx, true),
        };
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(palette.bg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(14.))
                    .py(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(palette.appearance.text + 2.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!(
                                "{kind} · {} · {}",
                                name(node, kind),
                                node_section_label(self.node_section)
                            )),
                    )
                    .child(
                        super::icon_button(
                            "close-node-settings",
                            "x",
                            palette.faint,
                            palette.hover,
                            26.,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.close_node_settings(cx))),
                    ),
            )
            .child(tabs)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p(px(14.))
                    .overflow_hidden()
                    .child(content),
            )
    }

    fn node_variables_pane(&self, id: &str, cx: &mut Context<Self>) -> Div {
        let palette = &self.palette;
        let Some(node) = self.settings_node() else {
            return div();
        };
        let mask = self.doc.settings["privacy"]["maskSecretVariables"] != false;
        let mut table = div().flex().flex_col().gap_1().child(
            div()
                .flex()
                .items_center()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.faint)
                .child(div().flex_1().child("Key"))
                .child(div().flex_1().child("Value"))
                .child(div().w(px(180.)).child("Options")),
        );
        if let Some(rows) = node["variables"].as_array() {
            for (index, row) in rows.iter().enumerate() {
                let mut line = div().flex().items_center().gap_1();
                for (field, caption) in [("key", "Variable key"), ("value", "Variable value")] {
                    let actual = val(row, field).to_owned();
                    let shown = if field == "value" && row["secret"] == true && mask {
                        "••••••••".to_owned()
                    } else if actual.is_empty() {
                        caption.to_owned()
                    } else {
                        actual.clone()
                    };
                    line = line.child(editable(
                        self,
                        FieldTarget::NodeVariable(index, field),
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if actual.is_empty() {
                                palette.faint
                            } else {
                                palette.text
                            })
                            .child(shown),
                        false,
                        caption,
                        cx,
                    ));
                }
                for (field, enabled, caption) in [
                    ("enabled", row["enabled"] != false, "Enabled"),
                    ("secret", row["secret"] == true, "Secret"),
                ] {
                    let resource = id.to_owned();
                    line = line.child(
                        div()
                            .id((field, index))
                            .w(px(78.))
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(if enabled {
                                palette.accent
                            } else {
                                palette.faint
                            })
                            .child(format!("{} {caption}", if enabled { "✓" } else { "○" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(row) = this.environment_row(&resource, index) {
                                    row[field] = json!(!enabled);
                                    this.changed(cx);
                                }
                            })),
                    );
                }
                let resource = id.to_owned();
                table = table.child(
                    line.child(
                        super::icon_button(
                            ("delete-node-variable", index),
                            "x",
                            palette.faint,
                            palette.hover,
                            22.,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_variable(&resource, index, cx)
                        })),
                    ),
                );
            }
        }
        table.child(
            Button::new("add-node-variable")
                .ghost()
                .small()
                .label("+ Add variable")
                .on_click(cx.listener(|this, _, window, cx| this.add_node_variable(window, cx))),
        )
    }

    pub(super) fn request_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let palette = &self.palette;
        let request = self.active_request().unwrap_or(&Value::Null);
        let params = values(&request["params"]);
        let path_vars = values(&request["pathVars"]);
        let headers = values(&request["headers"]);
        let counts = [
            params.iter().filter(|row| counted(row)).count() + path_vars.len(),
            0,
            headers.iter().filter(|row| counted(row)).count(),
            0,
            0,
        ];
        let tabs = section_tabs(
            "request",
            &REQUEST_TABS,
            &counts,
            &[0, 1, 2, 3, 4],
            self.req_section,
            palette,
            cx,
        );
        let section = match self.req_section {
            1 => auth_panel(self, request, cx, false),
            2 => kv_table(self, headers, Table::Headers, cx).child(add_caption(
                "+ Add header",
                Table::Headers,
                palette,
                cx,
            )),
            3 => body_panel(self, &request["body"], cx),
            4 => div()
                .flex()
                .flex_col()
                .gap_2()
                .min_h_full()
                .child(section_label("Pre-request script", palette))
                .child(editable(
                    self,
                    FieldTarget::Script("pre"),
                    code_surface(string(&request["scripts"]["pre"]), 72., palette),
                    false,
                    "Pre-request script",
                    cx,
                ))
                .child(section_label("Tests", palette))
                .child(editable(
                    self,
                    FieldTarget::Script("test"),
                    code_surface(string(&request["scripts"]["test"]), 72., palette),
                    false,
                    "Tests",
                    cx,
                )),
            _ => {
                let section = kv_table(self, params, Table::Query, cx).child(add_caption(
                    "+ Add param",
                    Table::Query,
                    palette,
                    cx,
                ));
                if path_vars.is_empty() {
                    section
                } else {
                    section
                        .child(
                            div()
                                .mt(px(14.))
                                .child(section_label("Path Variables", palette)),
                        )
                        .child(kv_table(self, path_vars, Table::Path, cx))
                }
            }
        };

        div()
            .id("request-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(palette.panel)
            .map(|pane| inset_pane(pane, palette))
            .child(
                panel_head("Request", palette)
                    .child(div().flex_1())
                    .child(
                        toolbar_label("cookies-drawer", "Cookies", palette).on_click(
                            cx.listener(|this, _, window, cx| this.open_cookies(window, cx)),
                        ),
                    )
                    .child(
                        toolbar_label("code-drawer", "Code", palette).on_click(
                            cx.listener(|this, _, window, cx| this.open_code(window, cx)),
                        ),
                    ),
            )
            .child(tabs)
            .child(
                div()
                    .id("request-section")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(14.))
                    .pt(px(10.))
                    .pb(px(12.))
                    .child(section),
            )
    }

    pub(super) fn response_panel(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = &self.palette;
        let response = self.active_response();
        let wire = response
            .and_then(|response| response.as_ref().ok())
            .map(|response| &response.wire);
        let active_key = self.active_key();
        let fallback_tests = active_key
            .as_ref()
            .and_then(|key| self.test_results.get(key))
            .map(Vec::clone)
            .unwrap_or_default();
        let shown_tests = response
            .and_then(|result| result.as_ref().ok())
            .map(|result| result.tests.as_slice())
            .unwrap_or(&fallback_tests);
        let stage = match response {
            Some(Err(error)) if self.res_section == 4 => tests_pane(shown_tests, palette),
            Some(Err(error)) => idle_response(Some(error), palette),
            Some(Ok(response)) => match self.res_section {
                2 => match &self.html_preview {
                    Some(html) => div()
                        .id("response-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(14.))
                        .child(
                            TextView::html(
                                ("response-html", self.html_preview_id),
                                html.clone(),
                                window,
                                cx,
                            )
                            .selectable(true)
                            .h_auto(),
                        )
                        .into_any_element(),
                    None => {
                        use super::response_ui::{content_type, is_html};
                        match content_type(&response.wire) {
                            Some(mime) if mime.eq_ignore_ascii_case("application/pdf") => {
                                self.pdf_pane(cx)
                            }
                            Some(mime) if is_html(mime) => centered_message(
                                "This HTML response is too large to preview. Open Raw or save the response.",
                                palette,
                            ),
                            _ => centered_message(
                                "Preview is available for HTML and PDF responses.",
                                palette,
                            ),
                        }
                    }
                },
                3 => response_headers(&response.wire.headers, self.mask_secrets, palette),
                4 => tests_pane(&response.tests, palette),
                0 if self.json.is_some() => self
                    .json_view(cx)
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
                _ => div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .children(self.body.as_ref().map(|state| {
                        Input::new(state)
                            .h_full()
                            .appearance(false)
                            .disabled(true)
                            .font_family(mono())
                            .text_size(px(12.))
                    }))
                    .into_any_element(),
            },
            _ if self.is_sending() => centered_message("Sending request…", palette),
            _ => idle_response(None, palette),
        };

        let (status, color) = match response {
            Some(Ok(response)) => (
                format!("{} {}", response.wire.status, response.wire.status_text),
                match response.wire.status {
                    500.. => palette.error,
                    400..=499 => palette.warn,
                    300..=399 => palette.info,
                    _ => palette.ok,
                },
            ),
            Some(Err(_)) => ("failed".to_owned(), palette.error),
            _ if self.is_sending() => ("Sending".to_owned(), palette.dim),
            _ => ("No response".to_owned(), palette.dim),
        };
        let status_bg = if response.is_some() {
            translucent(color, 0.14)
        } else {
            palette.hover
        };
        let status_border = if response.is_some() {
            translucent(color, 0.35)
        } else {
            palette.line
        };
        let mut head = panel_head("Response", palette).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .font_family(mono())
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .bg(status_bg)
                .border_1()
                .border_color(status_border)
                .rounded(px(palette.appearance.chip_radius))
                .px(px(7.))
                .py(px(2.))
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(status),
        );
        if let Some(wire) = wire {
            let settings = &self.doc.settings["response"];
            head = head
                .children(
                    (settings["showTime"] != false)
                        .then(|| metric(format!("{} ms", wire.elapsed_ms), palette)),
                )
                .children(
                    (settings["showSize"] != false)
                        .then(|| metric(format_size(wire.size_bytes), palette)),
                );
            if let Some(note) = &wire.note {
                head = head.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(palette.warn)
                        .child(note.clone()),
                );
            }
        }
        head = head.child(div().flex_1());
        if wire.is_some() {
            head = head
                .child(
                    div()
                        .id("copy-response")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(26.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|style| style.bg(palette.hover))
                        .child(icon("copy", palette.dim, 14.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let Some(Ok(response)) = this.active_response() else {
                                return;
                            };
                            let wire = &response.wire;
                            let text = match this.res_section {
                                3 => wire
                                    .headers
                                    .iter()
                                    .map(|header| format!("{}: {}", header.key, header.value))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                                4 => {
                                    let results = &response.tests;
                                    let mut text = tests_summary(results);
                                    for (passed, name, message) in tests_rows(results) {
                                        text.push('\n');
                                        text.push_str(if passed { "✓ " } else { "✕ " });
                                        text.push_str(&name);
                                        if let Some(message) = message.filter(|m| !m.is_empty()) {
                                            text.push_str(": ");
                                            text.push_str(&message);
                                        }
                                    }
                                    text
                                }
                                _ => wire.body.clone(),
                            };
                            if !text.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                        })),
                )
                .child(
                    super::icon_button(
                        "save-response",
                        "export",
                        palette.faint,
                        palette.hover,
                        26.,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.save_response_body(cx))),
                );
        }
        head = head.child(self.request_examples(cx));

        let (labels, counts, sections) = response_tab_data(
            &self.doc.settings,
            wire.map_or(0, |wire| wire.headers.len()),
            shown_tests.len(),
        );
        div()
            .id("response-panel")
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(palette.bg)
            .map(|pane| inset_pane(pane, palette))
            .child(head)
            .children(self.example_banner(cx))
            .child(section_tabs(
                "response",
                &labels,
                &counts,
                &sections,
                self.res_section,
                palette,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    // Above the theme branch: the find bar is not part of Ledger's
                    // ruled margin and must exist in every appearance.
                    .children(self.find_open.then(|| self.find_bar(cx)))
                    .child(if palette.appearance.gutter > 0. {
                        // Ledger rules a margin down the left of the response body.
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(
                                div()
                                    .w(px(palette.appearance.gutter))
                                    .flex_none()
                                    .bg(palette.line),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .child(stage),
                            )
                            .into_any_element()
                    } else {
                        stage.into_any_element()
                    }),
            )
            .children(response.and_then(|response| response.as_ref().ok()).and_then(|response| {
                let pretty = self.res_section == 0 && decode_response(&self.doc.settings);
                let limited_display =
                    self.res_section <= 1 && response.text(pretty).len() > super::RESPONSE_DISPLAY_BYTES;
                match (limited_display, response.wire.truncated) {
                        (true, true) => Some("Showing the first 512 KiB. The capture reached the configured size limit."),
                        (true, false) => Some("Showing the first 512 KiB. Copy or save to get the full captured body."),
                    (false, true) => Some("Response truncated at the configured size limit."),
                    _ => None,
                }
            }).map(|notice| {
                div()
                    .border_t_1()
                    .border_color(palette.line)
                    .px(px(14.))
                    .py(px(8.))
                    .bg(palette.raised)
                    .text_size(px(12.))
                    .text_color(palette.warn)
                    .child(notice)
            }))
    }
}

/// Studio floats its panes as rounded cards inside the workbench.
fn inset_pane<E: Styled>(pane: E, palette: &Palette) -> E {
    if palette.appearance.pane_inset > 0. {
        pane.rounded(px(palette.appearance.pane_radius))
            .border_1()
            .border_color(palette.line)
    } else {
        pane
    }
}

fn panel_head(title: &'static str, palette: &Palette) -> Div {
    // Workbench treats the pane label as an instrument caption: quiet, wide-ish,
    // set in the display face. The older appearances keep their bright heading.
    let workbench = matches!(
        palette.appearance,
        Appearance::Workbench | Appearance::Studio
    );
    div()
        .flex()
        .items_center()
        .h(px(palette.appearance.pane_head))
        .flex_shrink_0()
        .min_w_0()
        .px(px(if palette.appearance.pane_inset > 0. {
            16.
        } else {
            14.
        }))
        .gap(px(10.))
        .when(palette.appearance.divided_tabs, |head| {
            head.border_b_1().border_color(palette.line)
        })
        .child(
            div()
                .font_family(palette.appearance.heading_font.family())
                .text_size(px(palette.appearance.heading))
                .font_weight(if workbench {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::BOLD
                })
                .text_color(if workbench {
                    palette.dim
                } else {
                    palette.text
                })
                .child(title),
        )
}

fn section_tabs(
    panel: &'static str,
    labels: &[&'static str],
    counts: &[usize],
    sections: &[usize],
    selected: usize,
    palette: &Palette,
    cx: &mut Context<Workbench>,
) -> Stateful<Div> {
    let studio = palette.appearance == Appearance::Studio;
    div()
        .id(panel)
        .flex()
        .items_center()
        .h(px(palette.appearance.section_tabs))
        .gap(px(if studio { 4. } else { 2. }))
        .flex_shrink_0()
        .px(px(14.))
        .border_b_1()
        .border_color(palette.soft_line)
        .overflow_x_scroll()
        .children(
            labels
                .iter()
                .copied()
                .zip(counts.iter().copied())
                .zip(sections.iter().copied())
                .map(|((label, count), section)| {
                    div()
                        .id((panel, section))
                        .relative()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .px(px(11.))
                        .gap(px(5.))
                        .cursor_pointer()
                        .map(|tab| {
                            if studio {
                                // Studio swaps the underline for a soft pill.
                                tab.h(px(28.))
                                    .rounded_full()
                                    .when(selected == section, |tab| tab.bg(palette.selected))
                            } else {
                                tab.h_full()
                            }
                        })
                        .text_size(px(palette.appearance.text))
                        .font_weight(FontWeight::MEDIUM)
                        .when(selected == section, |tab| {
                            tab.font_weight(FontWeight::SEMIBOLD)
                        })
                        .text_color(if selected == section {
                            palette.text
                        } else {
                            palette.faint
                        })
                        .hover(|style| style.text_color(palette.text))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if panel == "request" {
                                if this.req_section != section {
                                    this.panel_editor = None;
                                    this.req_section = section;
                                }
                            } else if panel == "node-settings" {
                                if this.node_section != section {
                                    this.panel_editor = None;
                                    this.node_section = section;
                                }
                            } else if this.res_section != section {
                                this.res_section = section;
                                this.refresh_body(window, cx);
                            }
                            cx.notify();
                        }))
                        .child(label)
                        .children((count > 0).then(|| {
                            div()
                                .rounded_full()
                                .bg(if selected == section {
                                    palette.selected
                                } else {
                                    palette.hover
                                })
                                .border_1()
                                .border_color(palette.line)
                                .rounded(px(palette.appearance.chip_radius))
                                .px(px(5.))
                                .text_size(px(10.5))
                                .font_family(mono())
                                .text_color(palette.dim)
                                .child(count.to_string())
                        }))
                        .children((selected == section && !studio).then(|| {
                            div()
                                .absolute()
                                .bottom(px(0.))
                                .left(px(9.))
                                .right(px(9.))
                                .h(px(2.))
                                .rounded_full()
                                .bg(palette.accent)
                        }))
                }),
        )
}

fn toolbar_label(id: &'static str, label: &'static str, palette: &Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(25.))
        .flex()
        .items_center()
        .px(px(7.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|style| style.bg(palette.selected).text_color(palette.accent))
        .text_size(px(12.))
        .text_color(palette.faint)
        .child(label)
}

fn metric(label: String, palette: &Palette) -> Div {
    div()
        .text_size(px(11.))
        .font_family(mono())
        .text_color(palette.dim)
        .child(label)
}

fn section_label(label: &'static str, palette: &Palette) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.faint)
        .child(label)
}

fn add_caption(
    label: &'static str,
    table: Table,
    palette: &Palette,
    cx: &mut Context<Workbench>,
) -> Div {
    div().flex().justify_center().child(
        div()
            .id(label)
            .py(px(8.))
            .text_size(px(13.))
            .text_color(palette.accent)
            .px(px(8.))
            .rounded(px(5.))
            .hover(|style| style.bg(palette.selected))
            .cursor_pointer()
            .on_click(
                cx.listener(move |this, _, window, cx| this.add_request_row(table, window, cx)),
            )
            .child(label),
    )
}

fn code_surface(text: &str, min_height: f32, palette: &Palette) -> Div {
    div()
        .min_h(px(min_height))
        .border_1()
        .border_color(palette.line)
        .rounded(px(6.))
        .bg(palette.input)
        .p_2()
        .font_family(mono())
        .text_size(px(12.))
        .text_color(palette.text)
        .child(text.to_owned())
}

fn auth_panel(
    workbench: &Workbench,
    owner: &Value,
    cx: &mut Context<Workbench>,
    node: bool,
) -> Div {
    let palette = &workbench.palette;
    let auth = &owner["auth"];
    let kind = match auth["type"].as_str() {
        Some("apikey") => "apikey",
        Some("basic") => "basic",
        Some("bearer") => "bearer",
        Some("oauth2") => "oauth2",
        Some("noauth") => "noauth",
        _ => "inherit",
    };
    let types = [
        ("inherit", "Inherit auth from parent"),
        ("noauth", "No Auth"),
        ("bearer", "Bearer Token"),
        ("basic", "Basic Auth"),
        ("apikey", "API Key"),
        ("oauth2", "OAuth 2.0"),
    ];
    let label = types
        .iter()
        .find_map(|(value, label)| (*value == kind).then_some(*label))
        .unwrap_or("Inherit auth from parent");
    let fields: &[(&str, &str, bool)] = match kind {
        "apikey" => &[
            ("Key", "key", false),
            ("Value", "value", true),
            ("Add to", "addTo", false),
        ],
        "basic" => &[
            ("Username", "username", false),
            ("Password", "password", true),
        ],
        "bearer" => &[("Token", "token", true)],
        "oauth2" => &[
            ("Authorization URL", "authorizeUrl", false),
            ("Token URL", "tokenUrl", false),
            ("Client ID", "clientId", false),
            ("Scope", "scope", false),
            ("Redirect port (0 = random)", "redirectPort", false),
        ],
        _ => &[],
    };
    let view = cx.entity().downgrade();
    let auth_type_target = if node {
        FieldTarget::NodeAuthType
    } else {
        FieldTarget::AuthType
    };
    let auth_field_target = move |kind: &'static str, key: &'static str| {
        if node {
            FieldTarget::NodeAuth(kind, key)
        } else {
            FieldTarget::Auth(kind, key)
        }
    };
    let auth_select = Button::new("auth-type")
        .outline()
        .small()
        .w(px(206.))
        .h(px(32.))
        .label(label)
        .child(icon("chevron-down", palette.faint, 12.))
        .dropdown_menu(move |mut menu, _, _| {
            for (id, label) in types {
                let view = view.clone();
                menu = menu.item(PopupMenuItem::new(label).checked(kind == id).on_click(
                    move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.panel_editor = None;
                            this.set_request_field(auth_type_target, json!(id), cx);
                        });
                    },
                ));
            }
            menu
        });
    let mut panel = div().flex().flex_col().gap_2().child(auth_select);
    let is_code = auth["oauth2"]["grantType"] == "authorization_code";
    if kind == "oauth2" {
        let view = cx.entity().downgrade();
        panel = panel.child(super::oauth_ui::oauth_choice(
            "oauth-grant",
            is_code,
            super::oauth_ui::GRANTS,
            move |code, _, cx| {
                let _ = view.update(cx, |app, cx| {
                    app.set_request_field(
                        auth_field_target("oauth2", "grantType"),
                        json!(if code {
                            "authorization_code"
                        } else {
                            "client_credentials"
                        }),
                        cx,
                    );
                });
            },
        ));
    }
    for &(name, key, secret) in fields {
        if kind == "oauth2" && !is_code && matches!(key, "authorizeUrl" | "redirectPort") {
            continue;
        }
        let masked = workbench.mask_secrets && secret;
        let number = auth[kind][key].as_u64().map(|n| n.to_string());
        let value = masked_value(
            number
                .as_deref()
                .unwrap_or_else(|| string(&auth[kind][key])),
            masked,
        );
        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(section_label(name, palette))
                .child(editable(
                    workbench,
                    auth_field_target(kind, key),
                    code_surface(value, 32., palette),
                    masked,
                    name,
                    cx,
                )),
        );
    }
    if kind == "oauth2" {
        let view = cx.entity().downgrade();
        panel = panel.child(super::oauth_ui::oauth_choice(
            "oauth-client-auth",
            auth["oauth2"]["clientAuthIn"] == "basic",
            super::oauth_ui::CLIENT_AUTH,
            move |basic, _, cx| {
                let _ = view.update(cx, |app, cx| {
                    app.set_request_field(
                        auth_field_target("oauth2", "clientAuthIn"),
                        json!(if basic { "basic" } else { "body" }),
                        cx,
                    );
                });
            },
        ));
    }
    if node {
        panel.child(workbench.node_oauth_controls(cx))
    } else {
        panel.child(workbench.oauth_controls(cx))
    }
}

fn body_panel(workbench: &Workbench, body: &Value, cx: &mut Context<Workbench>) -> Div {
    let palette = &workbench.palette;
    let mode = body["mode"].as_str().unwrap_or("none");
    let current = string(&body["contentType"]).to_owned();
    let view = cx.entity().downgrade();
    let content_type_select = Button::new("content-type")
        .outline()
        .small()
        .w(px(206.))
        .h(px(32.))
        .label(content_type_label(&current).to_owned())
        .child(icon("chevron-down", palette.faint, 12.))
        .dropdown_menu(move |mut menu, _, _| {
            for (label, value) in CONTENT_TYPE_PRESETS {
                let view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(value == current.as_str())
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.panel_editor = None;
                                this.set_request_field(
                                    FieldTarget::Body("contentType"),
                                    json!(value),
                                    cx,
                                );
                            });
                        }),
                );
            }
            // A MIME type imported from Postman or cURL stays reachable even though it is
            // not one of the presets.
            if !content_type_is_preset(&current) {
                let view = view.clone();
                let value = current.clone();
                menu = menu.item(PopupMenuItem::new(value.clone()).checked(true).on_click(
                    move |_, _, cx| {
                        let value = value.clone();
                        let _ = view.update(cx, |this, cx| {
                            this.panel_editor = None;
                            this.set_request_field(
                                FieldTarget::Body("contentType"),
                                json!(value),
                                cx,
                            );
                        });
                    },
                ));
            }
            menu
        });
    let mut controls =
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .mb(px(10.))
            .children(
                ["none", "form-data", "urlencoded", "raw"]
                    .into_iter()
                    .map(|label| {
                        let active = label == mode;
                        let border = if active { palette.accent } else { palette.line };
                        div()
                            .id(label)
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(8.))
                            .text_size(px(12.))
                            .cursor_pointer()
                            .text_color(if active { palette.text } else { palette.dim })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.panel_editor = None;
                                this.set_request_field(FieldTarget::Body("mode"), json!(label), cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(13.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(border)
                                    .children(active.then(|| {
                                        div().size(px(5.)).rounded_full().bg(palette.accent)
                                    })),
                            )
                            .child(label)
                    }),
            );
    if mode == "raw" {
        controls = controls
            .child(div().flex_1().min_w_0())
            .child(content_type_select);
    }
    let panel = div().flex().flex_col().min_h_full().child(controls);
    match mode {
        "raw" => panel.child(editable(
            workbench,
            FieldTarget::Body("raw"),
            code_surface(string(&body["raw"]), 132., palette),
            false,
            "Request body",
            cx,
        )),
        "form-data" | "urlencoded" => {
            let table = if mode == "form-data" {
                Table::Multipart
            } else {
                Table::UrlEncoded
            };
            panel
                .child(kv_table(workbench, values(&body["form"]), table, cx))
                .child(add_caption("+ Add field", table, palette, cx))
        }
        _ => panel.child(div().text_size(px(12.)).text_color(palette.faint).child(
            "This request has no body. Switch to form-data, urlencoded, or raw to add one.",
        )),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Table {
    Query,
    Headers,
    Multipart,
    UrlEncoded,
    Path,
}

fn editable(
    workbench: &Workbench,
    target: FieldTarget,
    fallback: Div,
    masked: bool,
    placeholder: &'static str,
    cx: &mut Context<Workbench>,
) -> Div {
    if let Some(input) = workbench.field_input(target) {
        let editor = Input::new(input).appearance(false).small();
        return if matches!(target, FieldTarget::Body("raw") | FieldTarget::Script(_)) {
            div().w_full().child(editor.h(px(132.)))
        } else {
            div().flex_1().min_w_0().child(editor)
        };
    }
    let id = gpui::SharedString::from(format!("{target:?}"));
    div().flex_1().min_w_0().child(
        div()
            .id(id)
            .cursor_text()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.edit_field(target, masked, placeholder, window, cx)
            }))
            .child(fallback),
    )
}

fn kv_table(
    workbench: &Workbench,
    rows: &[Value],
    table: Table,
    cx: &mut Context<Workbench>,
) -> Div {
    let palette = &workbench.palette;
    let is_path = table == Table::Path;
    let has_description = matches!(table, Table::Query | Table::Multipart | Table::UrlEncoded);
    let has_type = table == Table::Multipart;
    let columns = div()
        .flex()
        .items_center()
        .h(px(26.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.faint)
        .children((!is_path).then(|| div().w(px(28.)).flex_none()))
        .child(cell("Key"))
        .children(has_type.then(|| cell("Type").flex_none().w(px(62.))))
        .child(cell("Value"))
        .children(has_description.then(|| cell("Description")))
        .children((!is_path).then(|| div().w(px(23.)).flex_none()));
    let mut table_body = div().flex().flex_col().child(columns);
    for (index, row) in rows.iter().enumerate() {
        let key = string(&row["key"]);
        let enabled = row["enabled"] != false;
        let is_file = has_type && row["type"] == "file";
        let mask_value = workbench.mask_secrets
            && (row["secret"] == true || table == Table::Headers && sensitive_name(key));
        let value = masked_value(string(&row["value"]), mask_value);
        let displayed = if is_file {
            if value.is_empty() {
                "Select file…"
            } else {
                file_name(value)
            }
        } else {
            value
        };
        let description = string(&row["description"]);
        let mut element = div()
            .flex()
            .items_center()
            .h(px(palette.appearance.kv_row))
            .when_some(palette.stripe(index), |row, stripe| row.bg(stripe))
            .border_b_1()
            .border_color(palette.soft_line)
            .font_family(mono())
            .text_size(px(12.))
            .text_color(if enabled { palette.text } else { palette.faint });
        if is_path {
            element = element.child(cell(format!(":{key}")).text_color(palette.dim));
        } else {
            element = element
                .child(
                    div()
                        .id(("toggle-row", index))
                        .cursor_pointer()
                        .child(checkbox(enabled, palette))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_request_field(
                                FieldTarget::Row(table, index, "enabled"),
                                json!(!enabled),
                                cx,
                            )
                        })),
                )
                .child(editable(
                    workbench,
                    FieldTarget::Row(table, index, "key"),
                    cell(key.to_owned()),
                    false,
                    "Key",
                    cx,
                ));
        }
        if has_type {
            element = element.child(
                div()
                    .id(("form-type", index))
                    .w(px(62.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_request_field(
                            FieldTarget::Row(table, index, "type"),
                            json!(if is_file { "text" } else { "file" }),
                            cx,
                        )
                    }))
                    .child(cell(if is_file { "File" } else { "Text" })),
            );
        }
        if is_file {
            let path = string(&row["value"]);
            element = element.child(
                Button::new(("pick-form-file", index))
                    .ghost()
                    .small()
                    .label(displayed.to_owned())
                    .tooltip(path.to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_form_file(window, cx, index);
                    })),
            );
        } else {
            element = element.child(editable(
                workbench,
                FieldTarget::Row(table, index, "value"),
                cell(displayed.to_owned()),
                mask_value,
                "Value",
                cx,
            ));
        }
        if has_description {
            let placeholder = if description.is_empty() {
                cell("Description").text_color(palette.faint)
            } else {
                cell(description.to_owned())
            };
            element = element.child(editable(
                workbench,
                FieldTarget::Row(table, index, "description"),
                placeholder,
                false,
                "Description",
                cx,
            ));
        }
        if !is_path {
            element =
                element.child(
                    div()
                        .id(("remove-row", index))
                        .flex()
                        .justify_center()
                        .w(px(23.))
                        .flex_none()
                        .cursor_pointer()
                        .child(icon("x", palette.faint, 12.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_request_row(table, index, cx)
                        })),
                );
        }
        table_body = table_body.child(element);
    }
    table_body
}

fn checkbox(checked: bool, palette: &Palette) -> Div {
    // State, not action: a warm neutral box keeps the accent for Send, the
    // active request, and one primary button per screen.
    let fill = mix(palette.input, palette.text, 0.8);
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(28.))
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(14.))
                .rounded(px(4.))
                .border_1()
                .border_color(if checked { fill } else { palette.line })
                .bg(if checked { fill } else { palette.input })
                .children(checked.then(|| icon("check", palette.panel, 10.))),
        )
}

fn cell(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .px(px(8.))
        .truncate()
        .child(text.into())
}

fn response_headers(
    headers: &[postlite_core::HeaderPair],
    masked: bool,
    palette: &Palette,
) -> AnyElement {
    div()
        .id("response-header-table")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(14.))
        .py(px(8.))
        .font_family(mono())
        .text_size(px(12.))
        .children(headers.iter().map(|header| {
            div()
                .flex()
                .items_center()
                .min_h(px(28.))
                .border_b_1()
                .border_color(palette.soft_line)
                .child(cell(header.key.clone()).text_color(palette.dim))
                .child(
                    cell(
                        masked_value(&header.value, masked && sensitive_name(&header.key))
                            .to_owned(),
                    )
                    .text_color(palette.text),
                )
        }))
        .into_any_element()
}

pub(super) fn tests_summary(results: &[TestResult]) -> String {
    if results.is_empty() {
        return "No tests ran for this response.".to_owned();
    }
    let failed = results.iter().filter(|result| !result.passed).count();
    let noun = if results.len() == 1 {
        "assertion"
    } else {
        "assertions"
    };
    format!("{} {}, {} failing", results.len(), noun, failed)
}

pub(super) fn tests_rows(results: &[TestResult]) -> Vec<(bool, String, Option<String>)> {
    results
        .iter()
        .map(|result| (result.passed, result.name.clone(), result.message.clone()))
        .collect()
}

fn tests_pane(results: &[TestResult], palette: &Palette) -> AnyElement {
    if results.is_empty() {
        return centered_message("No tests ran for this response.", palette);
    }
    let mut pane = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .p(px(14.))
        .gap(px(6.))
        .text_size(px(12.))
        .child(div().text_color(palette.dim).child(tests_summary(results)));
    for (passed, name, message) in tests_rows(results) {
        let mut row = div()
            .flex()
            .gap(px(8.))
            .text_color(if passed { palette.ok } else { palette.error })
            .child(if passed { "✓" } else { "✕" })
            .child(name);
        if let Some(message) = message.filter(|message| !message.is_empty()) {
            row = row.child(div().text_color(palette.dim).child(message));
        }
        pane = pane.child(row);
    }
    pane.into_any_element()
}

pub(super) fn centered_message(message: impl Into<SharedString>, palette: &Palette) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .text_color(palette.dim)
        .child(message.into())
        .into_any_element()
}

fn idle_response(error: Option<&str>, palette: &Palette) -> AnyElement {
    let card = div().flex().flex_col().items_center().gap(px(8.));
    let card = if let Some(error) = error {
        card.max_w(px(560.))
            .px(px(24.))
            .py(px(18.))
            .border_1()
            .border_color(translucent(palette.error, 0.32))
            .rounded(px(12.))
            .bg(translucent(palette.error, 0.05))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .border_1()
                    .border_color(translucent(palette.error, 0.32))
                    .rounded(px(8.))
                    .bg(translucent(palette.error, 0.12))
                    .child(icon("x", palette.error, 16.)),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Request failed"),
            )
            .child(
                div()
                    .max_w_full()
                    .font_family(mono())
                    .text_size(px(12.))
                    .text_color(palette.error)
                    .child(error.to_owned()),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(palette.dim)
                    .child("Check the URL, connection, and TLS settings, then send again."),
            )
    } else {
        card.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded(px(12.))
                .border_1()
                .border_color(translucent(palette.accent, 0.28))
                .bg(palette.selected)
                .child(icon("braces", palette.accent, 23.)),
        )
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("No response yet"),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(palette.dim)
                .child("Send a request to inspect its response."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .mt(px(2.))
                .text_size(px(11.))
                .text_color(palette.faint)
                .child(keycap("Ctrl", palette))
                .child("+")
                .child(keycap("↵", palette))
                .child(" to send"),
        )
    };
    div()
        .relative()
        .flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .p(px(24.))
        .child(dot_grid(palette))
        .child(card)
        .into_any_element()
}

fn keycap(text: &'static str, palette: &Palette) -> Div {
    div()
        .rounded(px(4.))
        .border_1()
        .border_color(palette.line)
        .bg(palette.hover)
        .px(px(5.))
        .font_family(mono())
        .text_color(palette.dim)
        .child(text)
}

pub(super) fn dot_grid(palette: &Palette) -> impl IntoElement {
    let color = translucent(palette.dim, 0.14);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let step = px(22.);
            let mut y = bounds.origin.y + step / 2.;
            while y < bounds.bottom() {
                let mut x = bounds.origin.x + step / 2.;
                while x < bounds.right() {
                    window.paint_quad(fill(
                        Bounds::new(point(x, y), size(px(1.6), px(1.6))),
                        Hsla::from(color),
                    ));
                    x += step;
                }
                y += step;
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

fn translucent(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

/// Opaque blend of `color` into `base`, for tints that must not stack.
fn mix(base: Rgba, color: Rgba, amount: f32) -> Rgba {
    base.blend(Rgba { a: amount, ..color })
}

fn sensitive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
    ) || ["token", "secret", "key"]
        .into_iter()
        .any(|part| lower.contains(part))
}

fn masked_value(value: &str, mask: bool) -> &str {
    if mask && !value.is_empty() {
        SECRET_MASK
    } else {
        value
    }
}

fn values(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn counted(row: &Value) -> bool {
    row["enabled"] != false && !string(&row["key"]).is_empty()
}

fn format_size(bytes: usize) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} kB", bytes as f64 / 1024.),
        _ => format!("{:.2} MB", bytes as f64 / 1_048_576.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_header_mask_matches_existing_sensitive_names() {
        for key in [
            "Authorization",
            "Proxy-Authorization",
            "cookie",
            "Set-Cookie",
            "X-API-KEY",
            "refresh_TOKEN",
            "secret",
        ] {
            assert_eq!(
                masked_value("private value", sensitive_name(key)),
                SECRET_MASK
            );
        }
        assert_eq!(
            masked_value("visible", sensitive_name("Content-Type")),
            "visible"
        );
        assert_eq!(masked_value("", true), "");
    }

    #[test]
    fn response_size_uses_the_existing_display_units() {
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 kB");
        assert_eq!(format_size(1_048_576), "1.00 MB");
    }

    #[test]
    fn tests_summary_matches_the_webview() {
        assert_eq!(tests_summary(&[]), "No tests ran for this response.");
        let results = vec![
            TestResult {
                name: "one".into(),
                passed: true,
                message: None,
            },
            TestResult {
                name: "two".into(),
                passed: false,
                message: Some("nope".into()),
            },
        ];
        assert_eq!(tests_summary(&results), "2 assertions, 1 failing");
        assert_eq!(
            tests_rows(&results),
            vec![
                (true, "one".to_owned(), None),
                (false, "two".to_owned(), Some("nope".to_owned())),
            ]
        );
    }

    #[test]
    fn raw_content_type_presets_match_the_webview() {
        assert_eq!(
            CONTENT_TYPE_PRESETS,
            [
                ("text", ""),
                ("application/json", "application/json"),
                ("x-www-form-urlencoded", "application/x-www-form-urlencoded"),
                ("text/plain", "text/plain"),
                ("application/xml", "application/xml"),
            ]
        );
    }

    #[test]
    fn a_custom_content_type_keeps_its_own_label() {
        assert_eq!(content_type_label(""), "text");
        assert_eq!(content_type_label("application/json"), "application/json");
        assert_eq!(
            content_type_label("application/vnd.api+json"),
            "application/vnd.api+json"
        );
        assert!(!content_type_is_preset("application/vnd.api+json"));
        assert!(content_type_is_preset("text/plain"));
    }

    #[test]
    fn node_settings_sections_match_the_webview_order() {
        assert_eq!(NODE_SECTIONS, ["Auth", "Variables", "Scripts"]);
        assert_eq!(node_section_label(0), "Auth");
        assert_eq!(node_section_label(2), "Scripts");
    }

    #[test]
    fn form_file_label_keeps_the_webview_basename_fallback() {
        assert_eq!(file_name("C:\\tmp\\report.pdf"), "report.pdf");
        assert_eq!(file_name("/tmp/report.pdf"), "report.pdf");
        assert_eq!(file_name("report.pdf"), "report.pdf");
        assert_eq!(file_name("C:\\tmp\\"), "C:\\tmp\\");
    }

    #[test]
    fn response_tab_data_hides_headers_without_renumbering_the_other_tabs() {
        let (labels, counts, sections) =
            response_tab_data(&json!({"response": {"showHeaders": false}}), 9, 2);
        assert_eq!(labels, ["Pretty", "Raw", "Preview", "Tests"]);
        assert_eq!(counts, [0, 0, 0, 2]);
        assert_eq!(sections, [0, 1, 2, 4]);

        let (labels, counts, sections) = response_tab_data(&json!({}), 9, 2);
        assert_eq!(labels, RESPONSE_TABS);
        assert_eq!(counts, [0, 0, 0, 9, 2]);
        assert_eq!(sections, [0, 1, 2, 3, 4]);
    }
}
