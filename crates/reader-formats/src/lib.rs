pub mod epub;
pub mod image_support;
pub mod md;
pub mod text;
pub mod xml;

pub use epub::{has_epub_mimetype, parse_epub};
pub use image_support::*;
pub use md::parse_md;
pub use text::*;

use reader_model::*;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Entry point used by the core and by standalone parser tests.
pub fn parse_book(
    format: BookFormat,
    path: &Path,
    options: &ParseOptions,
    cancel: &AtomicBool,
    display_name: &str,
) -> ReaderResult<ParsedBook> {
    match format {
        BookFormat::Md => parse_md(path, options, cancel, display_name),
        BookFormat::Txt => parse_txt(path, options, cancel, display_name),
        BookFormat::Epub => parse_epub(path, options, cancel, display_name),
    }
}

/// Decodes the beginning and middle samples for the encoding confirmation
/// dialog. Markdown/TXT only; callers reject other formats before getting here.
pub fn preview_text(
    path: &Path,
    encoding: &str,
    format_choices: Vec<BookFormat>,
) -> ReaderResult<TextPreview> {
    let canonical = canonical_encoding_label(encoding).ok_or_else(|| {
        ReaderError::new(ErrorCode::InvalidInput, "preview").with_detail("unsupported encoding")
    })?;
    let snippets = preview_text_samples(path, &canonical)?;
    Ok(TextPreview {
        encoding: canonical,
        candidates: Vec::new(),
        snippets,
        format_choices,
        note: Some("仅显示开头与中段片段，确认后会完整解码；选错时可随时重新选择。".into()),
    })
}
