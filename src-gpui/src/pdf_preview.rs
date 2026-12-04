//! Rasterizes PDF responses for the preview tab.
//!
//! The webview handed PDFs to the browser's built-in viewer. GPUI has no
//! embedded browser, so the page is rendered on the CPU with hayro and drawn
//! as an image. Rendering happens off the UI thread — one page at a time.

use std::sync::Arc;

use gpui::RenderImage;

/// Preferred scale: PDF points are 72 dpi, so 1.5 keeps text readable on a
/// typical HiDPI pane without rendering huge bitmaps.
pub const PREFERRED_SCALE: f32 = 1.5;
/// Longest side of a rendered page, in pixels.
pub const MAX_DIMENSION: f32 = 2600.;

pub struct Preview {
    /// The page that was actually rendered; requests past the end clamp.
    pub page: usize,
    pub pages: usize,
    pub width: u32,
    pub height: u32,
    pub image: Arc<RenderImage>,
}

/// Pick a scale that keeps the rendered page under [`MAX_DIMENSION`] on its
/// longest side.
pub fn scale_for(width: f32, height: f32) -> f32 {
    let longest = width.max(height);
    if longest <= 0. {
        return PREFERRED_SCALE;
    }
    (MAX_DIMENSION / longest).min(PREFERRED_SCALE)
}

pub fn render(bytes: &[u8], page: usize) -> Result<Preview, String> {
    let pdf = hayro::hayro_syntax::Pdf::new(bytes.to_vec())
        .map_err(|error| format!("Could not read the PDF: {error:?}"))?;
    let pages = pdf.pages();
    let count = pages.len();
    if count == 0 {
        return Err("The PDF has no pages.".into());
    }
    let page = page.min(count - 1);
    let target = &pages[page];
    let (width, height) = target.render_dimensions();
    let scale = scale_for(width, height);
    let settings = hayro::PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
    };
    let cache = hayro::RenderCache::new();
    let interpreter = hayro::hayro_interpret::InterpreterSettings::default();
    let rendered = hayro::render(
        target,
        &cache,
        &interpreter,
        &hayro::RenderSettings::default(),
        &settings,
    );

    let (width, height) = (rendered.width() as u32, rendered.height() as u32);
    let mut rgba = rendered.data_as_u8_slice().to_vec();
    // vello stores premultiplied RGBA. The white background makes alpha 255
    // everywhere in practice, but un-premultiply anyway so a transparent
    // page cannot come out darkened.
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = pixel[3];
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255) / alpha as u32).min(255) as u8;
            }
        }
    }
    let buffer = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "The rendered page had an unexpected size.".to_owned())?;

    Ok(Preview {
        page,
        pages: count,
        width,
        height,
        image: Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
    })
}

/// A minimal one-page PDF with a valid xref table, used by the tests.
#[cfg(test)]
fn sample_pdf() -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] \
         /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        "<< /Length 33 >>\nstream\nBT /F1 12 Tf 20 40 Td (Hello) Tj ET\nendstream",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{}\nendobj\n", index + 1, body));
    }
    let start_xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for offset in offsets {
        out.push_str(&format!("{offset:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start_xref}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_fits_the_longest_side() {
        assert_eq!(scale_for(612., 792.), PREFERRED_SCALE);
        let huge = scale_for(4000., 3000.);
        assert!(huge < 1., "{huge}");
        assert!((4000. * huge - MAX_DIMENSION).abs() < 1.);
        assert_eq!(scale_for(0., 0.), PREFERRED_SCALE);
    }

    #[test]
    fn a_pdf_renders_its_first_page() {
        let preview = render(&sample_pdf(), 0).unwrap();
        assert_eq!(preview.pages, 1);
        assert_eq!(preview.page, 0);
        assert_eq!(preview.width, 300);
        assert_eq!(preview.height, 150);
        assert_eq!(
            preview.image.size(0).width.0,
            preview.width as i32,
            "the image matches the pixmap"
        );
    }

    #[test]
    fn a_page_past_the_end_clamps_to_the_last_page() {
        let preview = render(&sample_pdf(), 9).unwrap();
        assert_eq!(preview.page, 0);
    }

    #[test]
    fn broken_input_reports_an_error() {
        assert!(render(b"not a pdf", 0).is_err());
    }
}
