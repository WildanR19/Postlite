//! The PDF preview tab: renders one page off the UI thread and shows it with
//! simple page navigation.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use base64::Engine as _;
use gpui::{
    AnyElement, Context, ImageSource, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, img, px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use super::{Workbench, panels, pdf_preview, response_ui};

pub(super) struct PdfState {
    /// Identifies the bytes this state belongs to, so a stale render cannot
    /// overwrite a newer response.
    fingerprint: u64,
    /// The page this state was rendered for. A request past the end clamps, and
    /// this records the page that was actually drawn so the next refresh does
    /// not render it again.
    page: usize,
    /// `None` while the render is in flight.
    result: Option<Result<pdf_preview::Preview, String>>,
}

impl Workbench {
    /// Start rendering when the Preview tab shows an untruncated PDF response.
    /// Repeated calls for the same response are no-ops.
    pub(super) fn ensure_pdf_preview(&mut self, cx: &mut Context<Self>) {
        if self.res_section != 2 {
            return;
        }
        let Some(Ok(response)) = self.active_response() else {
            self.pdf = None;
            return;
        };
        let is_pdf = response_ui::content_type(&response.wire);
        if !is_pdf_preview(is_pdf, response.wire.truncated) {
            self.pdf = None;
            return;
        }
        let bytes = match &response.wire.body_b64 {
            Some(encoded) => base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok(),
            None => Some(response.wire.body.as_bytes().to_vec()),
        };
        let Some(bytes) = bytes else {
            self.pdf = Some(PdfState {
                fingerprint: 0,
                page: 0,
                result: Some(Err("The PDF body could not be decoded.".into())),
            });
            return;
        };
        let page = self.pdf_page;
        let fingerprint = fingerprint(&bytes);
        if self
            .pdf
            .as_ref()
            .is_some_and(|state| state.fingerprint == fingerprint && state.page == page)
        {
            return;
        }
        self.pdf = Some(PdfState {
            fingerprint,
            page,
            result: None,
        });
        cx.spawn(async move |view, cx| {
            let rendered = cx
                .background_executor()
                .spawn(async move { pdf_preview::render(&bytes, page) })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this
                    .pdf
                    .as_ref()
                    .is_some_and(|state| state.fingerprint == fingerprint && state.page == page)
                {
                    let drawn = match &rendered {
                        Ok(preview) => {
                            this.pdf_page = preview.page;
                            preview.page
                        }
                        Err(_) => page,
                    };
                    this.pdf = Some(PdfState {
                        fingerprint,
                        page: drawn,
                        result: Some(rendered),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_pdf_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let pages = self
            .pdf
            .as_ref()
            .and_then(|state| state.result.as_ref())
            .and_then(|result| result.as_ref().ok())
            .map(|preview| preview.pages)
            .unwrap_or(0);
        if page >= pages || page == self.pdf_page {
            return;
        }
        self.pdf_page = page;
        self.ensure_pdf_preview(cx);
        cx.notify();
    }

    pub(super) fn pdf_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let preview = match self.pdf.as_ref() {
            Some(PdfState {
                result: Some(Ok(preview)),
                ..
            }) => preview,
            Some(PdfState {
                result: Some(Err(error)),
                ..
            }) => return panels::centered_message(error.clone(), p),
            _ => return panels::centered_message("Rendering the PDF…", p),
        };
        let (page, pages) = (preview.page, preview.pages);
        let previous = (page > 0).then(|| {
            Button::new("pdf-previous")
                .ghost()
                .small()
                .label("Previous")
                .on_click(cx.listener(|this, _, _, cx| {
                    let page = this.pdf_page.saturating_sub(1);
                    this.set_pdf_page(page, cx);
                }))
        });
        let next = (page + 1 < pages).then(|| {
            Button::new("pdf-next")
                .ghost()
                .small()
                .label("Next")
                .on_click(cx.listener(|this, _, _, cx| {
                    let page = this.pdf_page + 1;
                    this.set_pdf_page(page, cx);
                }))
        });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(div().text_size(px(11.)).text_color(p.dim).child(format!(
                        "Page {} of {}",
                        page + 1,
                        pages
                    )))
                    .child(div().flex_1())
                    .children(previous)
                    .children(next),
            )
            .child(
                div()
                    .id("pdf-preview")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .child(img(ImageSource::Render(preview.image.clone())).w_full()),
            )
            .into_any_element()
    }
}

/// Whether the Preview tab should rasterize this response. A truncated body is
/// only the first slice of the file, so it cannot be parsed as a PDF.
fn is_pdf_preview(mime: Option<&str>, truncated: bool) -> bool {
    !truncated && mime.is_some_and(|mime| mime.eq_ignore_ascii_case("application/pdf"))
}

/// Identity of a response body. Hashing the ends is enough to notice a new
/// response without walking megabytes on the UI thread.
fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.len().hash(&mut hasher);
    let edge = 1024.min(bytes.len());
    bytes[..edge].hash(&mut hasher);
    bytes[bytes.len() - edge..].hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_untruncated_pdf_responses_are_previewed() {
        assert!(is_pdf_preview(Some("application/pdf"), false));
        assert!(is_pdf_preview(Some("Application/PDF"), false));
        assert!(!is_pdf_preview(Some("application/pdf"), true));
        assert!(!is_pdf_preview(Some("text/html"), false));
        assert!(!is_pdf_preview(None, false));
    }

    #[test]
    fn the_fingerprint_changes_with_the_bytes() {
        let first = fingerprint(b"one");
        assert_eq!(first, fingerprint(b"one"));
        assert_ne!(first, fingerprint(b"two"));
        assert_ne!(fingerprint(b"one"), fingerprint(b"one and a bit more"));
    }
}
