use super::Workbench;
use crate::{codegen, curl, prepare};
use gpui::{AppContext, ClipboardItem, Context, ParentElement, Styled, Window, div, px};
use gpui_component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use serde_json::Value;

/// The Code sheet keeps the selected target next to the generated snippet so changing the target
/// regenerates the text in place instead of reopening the sheet.
struct CodeSheet {
    payload: Result<Value, String>,
    target: &'static str,
    code: String,
}

impl CodeSheet {
    fn select(&mut self, target: &'static str) {
        self.target = target;
        self.code = match &self.payload {
            Ok(payload) => codegen::to_code(payload, target).unwrap_or_else(|error| error),
            Err(error) => error.clone(),
        };
    }
}

impl Workbench {
    pub(super) fn open_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_url(cx);
        let Some(request) = self.active_request() else {
            return;
        };
        let workspace = self.workspace();
        let located = request["id"]
            .as_str()
            .and_then(|id| workspace.find_request(id));
        let collection = located.as_ref().map(|node| node.collection);
        let ancestors = located
            .as_ref()
            .map(|node| node.ancestors.as_slice())
            .unwrap_or_default();
        let environment = collection.and_then(|node| self.bound_environment(node));
        let payload = prepare::preview(
            request,
            collection,
            ancestors,
            environment,
            &self.doc.settings,
            &workspace.id,
        )
        .map(|mut payload| {
            if let Ok(Some(config)) =
                prepare::oauth_config(request, collection, ancestors, &workspace.id)
                && let Some(token) = self.session.oauth.cached(&config)
            {
                crate::http::add_bearer(&mut payload, &token);
            }
            payload
        });
        let sheet_state = cx.new(|_| {
            let mut sheet = CodeSheet {
                payload,
                target: "curl",
                code: String::new(),
            };
            sheet.select("curl");
            sheet
        });
        let initial = sheet_state.read(cx).code.clone();
        let editor = cx.new(|cx| InputState::new(window, cx).multi_line(true).soft_wrap(true));
        editor.update(cx, |input, cx| input.set_value(&initial, window, cx));
        let view = cx.entity().downgrade();
        window.open_sheet(cx, move |sheet, _, cx| {
            let weak = view.clone();
            let code = sheet_state.clone();
            let editor = editor.clone();
            let label = codegen::CODE_TARGETS
                .iter()
                .find(|(id, _)| *id == code.read(cx).target)
                .map_or("Code", |(_, label)| label);
            sheet.title("Code").size(px(390.)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        Button::new("code-target")
                            .outline()
                            .small()
                            .label(label)
                            .dropdown_menu({
                                let targets = code.clone();
                                let target_editor = editor.clone();
                                move |mut menu, _, cx| {
                                    for (id, text) in codegen::CODE_TARGETS {
                                        let sheet = targets.clone();
                                        let editor = target_editor.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(text)
                                                .checked(sheet.read(cx).target == id)
                                                .on_click(move |_, window, cx| {
                                                    sheet.update(cx, |sheet, cx| {
                                                        sheet.select(id);
                                                        cx.notify();
                                                    });
                                                    let code = sheet.read(cx).code.clone();
                                                    editor.update(cx, |input, cx| {
                                                        input.set_value(&code, window, cx);
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                }
                            }),
                    )
                    .child(Input::new(&editor).h(px(320.)).disabled(true))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child({
                                let code = code.clone();
                                Button::new("copy-code")
                                    .primary()
                                    .small()
                                    .label("Copy")
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code.read(cx).code.clone(),
                                        ))
                                    })
                            })
                            .child({
                                let code = code.clone();
                                let weak = weak.clone();
                                Button::new("export-code")
                                    .outline()
                                    .small()
                                    .label("Export")
                                    .on_click(move |_, _, cx| {
                                        let sheet = code.read(cx);
                                        let name = format!(
                                            "postlite-request.{}",
                                            codegen::extension(sheet.target)
                                        );
                                        let snippet = sheet.code.clone();
                                        let _ = weak.update(cx, |view, cx| {
                                            view.export_snippet(snippet, &name, cx)
                                        });
                                    })
                            })
                            .child(
                                Button::new("import-curl")
                                    .outline()
                                    .small()
                                    .label("Import cURL")
                                    .on_click(move |_, window, cx| {
                                        let _ = weak.update(cx, |view, cx| {
                                            view.open_curl_import(window, cx)
                                        });
                                    }),
                            ),
                    ),
            )
        });
    }

    /// Save a generated snippet under the user's chosen path.
    pub(super) fn export_snippet(&mut self, code: String, name: &str, cx: &mut Context<Self>) {
        let location = crate::export_path::last_dir();
        let picker = cx.prompt_for_new_path(&location, Some(name));
        cx.spawn(async move |entity, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) => {
                    let target = path.clone();
                    let written = cx
                        .background_executor()
                        .spawn(async move {
                            std::fs::write(&target, code).map_err(|error| {
                                format!("Could not export {}: {error}", target.display())
                            })
                        })
                        .await;
                    if written.is_ok() {
                        crate::export_path::remember(&path);
                    }
                    written
                }
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => Err(format!("Could not open Save As: {error}")),
            };
            let _ = entity.update(cx, |view, cx| {
                view.error = result.err();
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_curl_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .placeholder("Paste a cURL command")
        });
        let error = cx.new(|_| String::new());
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let state = input.clone();
            let status = error.clone();
            let view = weak.clone();
            dialog
                .title("Import cURL")
                .width(px(680.))
                .confirm()
                .child(Input::new(&input).h(px(215.)))
                .child(div().text_size(px(12.)).child(error.read(cx).clone()))
                .on_ok(move |_, window, cx| {
                    let command = state.read(cx).value();
                    match curl::import(&command) {
                        Ok(import) => {
                            let _ = view.update(cx, |this, cx| {
                                this.open_tab(import.request, window, cx);
                                if !import.skipped.is_empty() {
                                    this.error = Some(format!(
                                        "cURL imported. Not carried over: {}",
                                        import.skipped.join(", ")
                                    ));
                                }
                                cx.notify();
                            });
                            window.close_sheet(cx);
                            true
                        }
                        Err(message) => {
                            status.update(cx, |error, cx| {
                                *error = message;
                                cx.notify();
                            });
                            cx.refresh_windows();
                            false
                        }
                    }
                })
        });
    }
}
