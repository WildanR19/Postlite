//! PDF responses in the Preview tab.
//!
//! The webview handed PDFs to the browser's built-in viewer. An embedded
//! rasterizer was tried and worked, but it cost about 7 MB of binary and a
//! full-page bitmap per response. The browser already has a PDF viewer, so the
//! pane writes the captured bytes to a temp file and opens that instead.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use super::{Workbench, panels, response_ui};

/// The captured bytes of a PDF response, or `None` when they cannot be turned
/// back into a file. A truncated capture is only the head of the document, so
/// no viewer can open it.
fn pdf_bytes(wire: &postlite_core::ResponsePayload) -> Option<Vec<u8>> {
    if wire.truncated {
        return None;
    }
    match &wire.body_b64 {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok(),
        None => Some(wire.body.as_bytes().to_vec()),
    }
}

/// Where the copy handed to the browser lives. The token keeps two responses
/// with the same file name from overwriting each other while the browser still
/// has the first one open.
fn preview_path(dir: &Path, token: &str, name: &str) -> PathBuf {
    dir.join("postlite").join(format!("{token}-{name}"))
}

fn size_label(bytes: usize) -> String {
    let bytes = bytes as f64;
    if bytes >= 1024. * 1024. {
        format!("{:.1} MB", bytes / (1024. * 1024.))
    } else if bytes >= 1024. {
        format!("{:.0} KB", bytes / 1024.)
    } else {
        format!("{bytes:.0} B")
    }
}

impl Workbench {
    pub(super) fn pdf_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let Some(Ok(response)) = self.active_response() else {
            return panels::centered_message("Preview is available for HTML and PDF responses.", p);
        };
        let truncated = response.wire.truncated;
        let mut card = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .max_w(px(420.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(if truncated {
                        "This PDF was captured truncated.".to_owned()
                    } else {
                        format!("PDF response · {}", size_label(response.wire.size_bytes))
                    }),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.dim)
                    .child(if truncated {
                        "Raise the response size limit, or save the response."
                    } else {
                        "The browser opens it with its own PDF viewer."
                    }),
            );
        if !truncated {
            card = card.child(
                Button::new("pdf-open")
                    .primary()
                    .small()
                    .label("Open in browser")
                    .on_click(cx.listener(|this, _, _, cx| this.open_pdf(cx))),
            );
        }
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .child(card)
            .into_any_element()
    }

    /// Write the response to a temp file and hand it to the default viewer.
    /// The write runs off the UI thread; the open has to happen after it.
    fn open_pdf(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(response)) = self.active_response() else {
            return;
        };
        let Some(bytes) = pdf_bytes(&response.wire) else {
            self.error = Some("This PDF was captured truncated, so it cannot open.".into());
            cx.notify();
            return;
        };
        let url = self
            .active_request()
            .and_then(|request| request["url"].as_str())
            .unwrap_or("")
            .to_owned();
        let name = response_ui::response_file_name(&url, "application/pdf");
        let token = uuid::Uuid::new_v4().simple().to_string();
        let path = preview_path(&std::env::temp_dir(), &token[..8], &name);
        let target = path.clone();
        cx.spawn(async move |view, cx| {
            let written = cx
                .background_executor()
                .spawn(async move {
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
                    postlite_core::session::open_path(&target)
                })
                .await;
            let _ = view.update(cx, |this, cx| match written {
                Ok(()) => this.flash_notice("Opened the PDF in your browser.".into(), cx),
                Err(error) => {
                    this.error = Some(format!("Could not open the PDF: {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(body: &str, body_b64: Option<&str>, truncated: bool) -> postlite_core::ResponsePayload {
        postlite_core::ResponsePayload {
            status: 200,
            status_text: "OK".into(),
            headers: Vec::new(),
            body: body.into(),
            body_b64: body_b64.map(str::to_owned),
            truncated,
            elapsed_ms: 0,
            size_bytes: 0,
            error: None,
            note: None,
        }
    }

    #[test]
    fn binary_bodies_come_back_as_their_original_bytes() {
        let payload = wire("", Some("JVBERi0xLjQK"), false);
        assert_eq!(pdf_bytes(&payload).as_deref(), Some(&b"%PDF-1.4\n"[..]));
        let text = wire("plain", None, false);
        assert_eq!(pdf_bytes(&text).as_deref(), Some(&b"plain"[..]));
    }

    #[test]
    fn a_truncated_capture_is_not_opened() {
        assert_eq!(pdf_bytes(&wire("", Some("JVBERi0xLjQK"), true)), None);
    }

    #[test]
    fn the_preview_copy_is_named_after_the_response() {
        let path = preview_path(Path::new("tmp"), "ab12cd34", "report.pdf");
        assert_eq!(path.file_name().unwrap(), "ab12cd34-report.pdf");
        assert!(path.starts_with("tmp"));
    }

    #[test]
    fn sizes_read_the_way_the_rest_of_the_ui_writes_them() {
        assert_eq!(size_label(512), "512 B");
        assert_eq!(size_label(2048), "2 KB");
        assert_eq!(size_label(1_572_864), "1.5 MB");
    }
}
