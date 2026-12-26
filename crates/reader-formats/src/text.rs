use reader_model::*;
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use unicode_segmentation::UnicodeSegmentation;

const READ_CHUNK: usize = 64 * 1024;
const MAX_TXT_DECODED_BYTES: usize = 320 * 1024 * 1024;
pub const MAX_MD_DECODED_BYTES: usize = 16 * 1024 * 1024;
pub const TXT_HEADING_GRAPHEMES: usize = 64;
pub const TXT_GAP_GRAPHEMES: usize = 4_096;
const TXT_POSITION_STEP: u64 = 20_000;
const TXT_SHORT_BOOK_GRAPHEMES: u64 = 12_000;

#[derive(Debug, Clone)]
pub struct TextDetection {
    pub encoding: Option<String>,
    pub confident: bool,
    pub candidates: Vec<String>,
    pub looks_binary: bool,
}

pub fn canonical_encoding_label(label: &str) -> Option<String> {
    let encoding = encoding_rs::Encoding::for_label(label.trim().as_bytes())?;
    Some(encoding.name().to_ascii_lowercase())
}

pub fn supported_encoding_label(label: &str) -> Option<&'static encoding_rs::Encoding> {
    encoding_rs::Encoding::for_label(label.trim().as_bytes())
}

fn extension_is_utf16_le(sample: &[u8]) -> bool {
    let pairs = sample.len() / 2;
    if pairs < 4 {
        return false;
    }
    let zeros = (0..pairs).filter(|i| sample[i * 2] == 0).count();
    zeros * 4 >= pairs
}

fn extension_is_utf16_be(sample: &[u8]) -> bool {
    let pairs = sample.len() / 2;
    if pairs < 4 {
        return false;
    }
    let zeros = (0..pairs).filter(|i| sample[i * 2 + 1] == 0).count();
    zeros * 4 >= pairs
}

fn utf8_chunk_validation(path: &Path, cancel: &AtomicBool) -> Result<Utf8Scan, std::io::Error> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut carry: Vec<u8> = Vec::new();
    let mut scan = Utf8Scan::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(scan);
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        let mut chunk = Vec::with_capacity(carry.len() + read);
        chunk.extend_from_slice(&carry);
        chunk.extend_from_slice(&buffer[..read]);
        carry.clear();
        let mut consumed = 0usize;
        while consumed < chunk.len() {
            match std::str::from_utf8(&chunk[consumed..]) {
                Ok(text) => {
                    scan.observe(text);
                    consumed = chunk.len();
                }
                Err(error) => {
                    let valid_end = consumed + error.valid_up_to();
                    if let Ok(text) = std::str::from_utf8(&chunk[consumed..valid_end]) {
                        scan.observe(text);
                    }
                    match error.error_len() {
                        Some(_) => {
                            scan.valid = false;
                            return Ok(scan);
                        }
                        None => {
                            carry.extend_from_slice(&chunk[valid_end..]);
                            consumed = chunk.len();
                        }
                    }
                }
            }
        }
    }
    if !carry.is_empty() {
        scan.valid = false;
    }
    Ok(scan)
}

struct Utf8Scan {
    valid: bool,
    total: u64,
    controls: u64,
    nul: u64,
    non_whitespace: u64,
}

impl Utf8Scan {
    fn new() -> Self {
        Self {
            valid: true,
            total: 0,
            controls: 0,
            nul: 0,
            non_whitespace: 0,
        }
    }

    fn observe(&mut self, text: &str) {
        for ch in text.chars() {
            self.total += 1;
            if ch == '\0' {
                self.nul += 1;
            }
            if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
                self.controls += 1;
            }
            if !ch.is_whitespace() {
                self.non_whitespace += 1;
            }
        }
    }
}

/// Detects whether a TXT/Markdown source is plausible text and proposes an
/// encoding. Only BOM-marked UTF-8/UTF-16, strict UTF-8 and clean ASCII are
/// considered confident. Legacy Chinese encodings always require preview.
pub fn detect_text(path: &Path) -> reader_model::ReaderResult<TextDetection> {
    let cancel = AtomicBool::new(false);
    let mut file = File::open(path).map_err(|error| {
        ReaderError::new(ErrorCode::SourceUnavailable, "detect").with_detail(error.to_string())
    })?;
    let mut head = [0u8; 4096];
    let head_len = file.read(&mut head).unwrap_or(0);
    let sample = &head[..head_len];

    // BOMs: UTF-8, UTF-16LE, UTF-16BE. UTF-32 is outside the supported set.
    if sample.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Ok(TextDetection {
            encoding: Some("utf-8".into()),
            confident: true,
            candidates: candidates_with_first("utf-8"),
            looks_binary: false,
        });
    }
    if sample.starts_with(&[0xFF, 0xFE]) {
        return Ok(TextDetection {
            encoding: Some("utf-16le".into()),
            confident: true,
            candidates: candidates_with_first("utf-16le"),
            looks_binary: false,
        });
    }
    if sample.starts_with(&[0xFE, 0xFF]) {
        return Ok(TextDetection {
            encoding: Some("utf-16be".into()),
            confident: true,
            candidates: candidates_with_first("utf-16be"),
            looks_binary: false,
        });
    }

    let mut scan = utf8_chunk_validation(path, &cancel).map_err(|error| {
        ReaderError::new(ErrorCode::SourceUnavailable, "detect").with_detail(error.to_string())
    })?;
    if scan.valid && scan.nul == 0 {
        let ratio = if scan.total == 0 {
            0.0
        } else {
            scan.controls as f64 / scan.total as f64
        };
        if ratio < 0.02 {
            return Ok(TextDetection {
                encoding: Some("utf-8".into()),
                confident: true,
                candidates: candidates_with_first("utf-8"),
                looks_binary: false,
            });
        }
        return Ok(TextDetection {
            encoding: Some("utf-8".into()),
            confident: false,
            candidates: candidates_with_first("utf-8"),
            looks_binary: scan.nul > 0,
        });
    }

    // A NUL pattern that alternates every other byte is suspicious UTF-16,
    // not an arbitrary binary. Present it for confirmation rather than
    // silently rejecting a valid Chinese TXT file.
    if extension_is_utf16_le(sample) || extension_is_utf16_be(sample) {
        let first = if extension_is_utf16_le(sample) {
            "utf-16le"
        } else {
            "utf-16be"
        };
        return Ok(TextDetection {
            encoding: Some(first.into()),
            confident: false,
            candidates: candidates_with_first(first),
            looks_binary: false,
        });
    }

    if sample.iter().filter(|byte| **byte == 0).count() > 0 || has_many_control_bytes(sample) {
        return Ok(TextDetection {
            encoding: None,
            confident: false,
            candidates: Vec::new(),
            looks_binary: true,
        });
    }

    // chardetng gets the whole file in chunks so long novels are judged by
    // more than their first paragraph.
    let mut detector = chardetng::EncodingDetector::new();
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
    file.seek(SeekFrom::Start(0)).ok();
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut total = 0u64;
    let mut utf16_zeros_le = 0u64;
    let mut utf16_zeros_be = 0u64;
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(value) => value,
            Err(error) => {
                return Err(ReaderError::new(ErrorCode::SourceUnavailable, "detect")
                    .with_detail(error.to_string()))
            }
        };
        let chunk = &buffer[..read];
        detector.feed(chunk, total + read as u64 >= file_len);
        for (index, byte) in chunk.iter().enumerate() {
            if *byte == 0 {
                if index % 2 == 0 {
                    utf16_zeros_le += 1;
                } else {
                    utf16_zeros_be += 1;
                }
            }
        }
        total += read as u64;
        if total > 8 * 1024 * 1024 {
            // Enough evidence for detection; full validation still happens
            // during decoding.
            break;
        }
    }
    let _ = (utf16_zeros_le, utf16_zeros_be);
    let guessed = detector.guess(None, true);
    let guessed_name = guessed.name().to_ascii_lowercase();
    let preferred = match guessed_name.as_str() {
        "gbk" | "gb18030" => "gb18030",
        "big5" => "big5",
        "utf-16le" => "utf-16le",
        "utf-16be" => "utf-16be",
        "utf-8" => "gb18030",
        other => other,
    };
    // Only expose labels supported by encoding_rs; unknown guesses fall back
    // to the two most useful encodings for this product's audience.
    let preferred = if supported_encoding_label(preferred).is_some() {
        preferred
    } else {
        "gb18030"
    };
    Ok(TextDetection {
        encoding: Some(preferred.to_string()),
        confident: false,
        candidates: candidates_with_first(preferred),
        looks_binary: false,
    })
}

fn has_many_control_bytes(sample: &[u8]) -> bool {
    if sample.is_empty() {
        return false;
    }
    let controls = sample
        .iter()
        .filter(|byte| **byte < 0x20 && !matches!(**byte, b'\n' | b'\r' | b'\t' | 0x0c | 0x1b))
        .count();
    controls * 20 > sample.len()
}

fn candidates_with_first(first: &str) -> Vec<String> {
    let mut values = vec![first.to_string()];
    for item in ["utf-8", "gb18030", "gbk", "big5", "utf-16le", "utf-16be"] {
        if !values.iter().any(|value| value == item) {
            values.push(item.to_string());
        }
    }
    values.truncate(6);
    values
}

fn read_without_bom(
    path: &Path,
    encoding_label: &str,
) -> reader_model::ReaderResult<(File, usize, &'static encoding_rs::Encoding)> {
    let encoding = supported_encoding_label(encoding_label).ok_or_else(|| {
        ReaderError::new(ErrorCode::InvalidInput, "decode")
            .with_detail("unsupported encoding label")
    })?;
    let mut file = File::open(path).map_err(|error| {
        ReaderError::new(ErrorCode::SourceUnavailable, "decode").with_detail(error.to_string())
    })?;
    let mut head = [0u8; 4];
    let read = file.read(&mut head).unwrap_or(0);
    let mut skip = 0usize;
    if read >= 3 && head[..3] == [0xEF, 0xBB, 0xBF] && encoding.name().eq_ignore_ascii_case("UTF-8")
    {
        skip = 3;
    } else if read >= 2
        && head[..2] == [0xFF, 0xFE]
        && encoding.name().eq_ignore_ascii_case("UTF-16LE")
    {
        skip = 2;
    } else if read >= 2
        && head[..2] == [0xFE, 0xFF]
        && encoding.name().eq_ignore_ascii_case("UTF-16BE")
    {
        skip = 2;
    }
    file.seek(SeekFrom::Start(skip as u64)).map_err(|error| {
        ReaderError::new(ErrorCode::SourceUnavailable, "decode").with_detail(error.to_string())
    })?;
    Ok((file, skip, encoding))
}

pub struct DecodedText {
    pub text: String,
    pub encoding: String,
    pub had_errors: bool,
}

/// Decodes a complete source into memory. Markdown uses this; TXT uses the
/// line-streaming variant below so a 100 MiB book never needs two full copies.
pub fn decode_all(
    path: &Path,
    encoding_label: &str,
    max_decoded_bytes: usize,
    cancel: &AtomicBool,
) -> reader_model::ReaderResult<DecodedText> {
    let (mut file, _, encoding) = read_without_bom(path, encoding_label)?;
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut output = String::new();
    let mut had_errors = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReaderError::new(ErrorCode::Cancelled, "decode"));
        }
        let read = file.read(&mut buffer).map_err(|error| {
            ReaderError::new(ErrorCode::SourceUnavailable, "decode").with_detail(error.to_string())
        })?;
        let last = read == 0;
        let input = &buffer[..read];
        let mut chunk_output = String::with_capacity(read * 4 + 64);
        let (_result, consumed, errors) = decoder.decode_to_string(input, &mut chunk_output, last);
        debug_assert_eq!(
            consumed,
            input.len(),
            "decoder output capacity must fit the worst-case expansion"
        );
        had_errors |= errors;
        output.push_str(&chunk_output);
        if output.len() > max_decoded_bytes {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "decode")
                .with_detail("decoded text exceeds the configured limit"));
        }
        if last {
            break;
        }
    }
    Ok(DecodedText {
        text: output,
        encoding: encoding.name().to_ascii_lowercase(),
        had_errors,
    })
}

/// Streams a text file through an incremental decoder and a line accumulator.
/// `on_line` receives logical lines without the line terminator; CRLF and lone
/// CR are normalized to LF. A final line without a newline is delivered too.
pub fn stream_lines(
    path: &Path,
    encoding_label: &str,
    max_decoded_bytes: usize,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str) -> reader_model::ReaderResult<()>,
) -> reader_model::ReaderResult<(String, bool)> {
    let (mut file, _, encoding) = read_without_bom(path, encoding_label)?;
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut current = String::new();
    let mut last_was_cr = false;
    let mut decoded_bytes = 0usize;
    let mut had_errors = false;
    let mut any_bytes = false;
    let mut line_count = 0usize;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReaderError::new(ErrorCode::Cancelled, "decode"));
        }
        let read = file.read(&mut buffer).map_err(|error| {
            ReaderError::new(ErrorCode::SourceUnavailable, "decode").with_detail(error.to_string())
        })?;
        if read > 0 {
            any_bytes = true;
        }
        let last = read == 0;
        let mut chunk_output = String::with_capacity(read * 4 + 64);
        let (_result, consumed, errors) =
            decoder.decode_to_string(&buffer[..read], &mut chunk_output, last);
        debug_assert_eq!(
            consumed, read,
            "decoder output capacity must fit the worst-case expansion"
        );
        had_errors |= errors;
        decoded_bytes += chunk_output.len();
        if decoded_bytes > max_decoded_bytes {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "decode")
                .with_detail("decoded text exceeds the configured limit"));
        }
        for ch in chunk_output.chars() {
            if ch == '\r' {
                on_line(&current)?;
                current.clear();
                line_count += 1;
                last_was_cr = true;
            } else if ch == '\n' {
                if last_was_cr {
                    last_was_cr = false;
                } else {
                    on_line(&current)?;
                    current.clear();
                    line_count += 1;
                }
            } else {
                last_was_cr = false;
                current.push(ch);
            }
            if line_count % 128 == 0 && cancel.load(Ordering::Relaxed) {
                return Err(ReaderError::new(ErrorCode::Cancelled, "decode"));
            }
        }
        if last {
            break;
        }
    }
    if !current.is_empty() {
        on_line(&current)?;
    } else if !any_bytes {
        // Empty source: no line at all.
    }
    Ok((encoding.name().to_ascii_lowercase(), had_errors))
}

/// Decodes two short samples for the encoding chooser: the beginning and a
/// window around the middle of the file. Replacement characters are tolerated
/// here because this is a preview, not saved book content.
pub fn preview_text_samples(
    path: &Path,
    encoding_label: &str,
) -> reader_model::ReaderResult<Vec<PreviewSnippet>> {
    let encoding = supported_encoding_label(encoding_label).ok_or_else(|| {
        ReaderError::new(ErrorCode::InvalidInput, "preview")
            .with_detail("unsupported encoding label")
    })?;
    let metadata = std::fs::metadata(path).map_err(|error| {
        ReaderError::new(ErrorCode::SourceUnavailable, "preview").with_detail(error.to_string())
    })?;
    let size = metadata.len();
    let _ = read_without_bom(path, encoding_label)?;
    let (_, _, _) = read_without_bom(path, encoding_label)?;
    let (file, skip, _) = read_without_bom(path, encoding_label)?;
    drop(file);

    let read_window = |start: u64, length: usize| -> Vec<u8> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(_) => return Vec::new(),
        };
        if file.seek(SeekFrom::Start(start)).is_err() {
            return Vec::new();
        }
        let mut bytes = vec![0u8; length];
        let read = file.read(&mut bytes).unwrap_or(0);
        bytes.truncate(read);
        bytes
    };
    let decode_window = |bytes: &[u8]| -> String {
        let mut decoder = encoding.new_decoder_without_bom_handling();
        // encoding_rs treats the String's spare capacity as the output limit
        // and never reallocates it. Give every window the worst-case size.
        let mut output = String::with_capacity(bytes.len() * 4 + 64);
        let _ = decoder.decode_to_string(bytes, &mut output, true);
        // A window may start in the middle of a sequence. Remove a leading
        // replacement character and trailing partial replacement noise.
        let mut text: String = output.chars().filter(|ch| *ch != '\u{FEFF}').collect();
        if text.starts_with('\u{FFFD}') {
            text.remove(0);
        }
        if text.ends_with('\u{FFFD}') {
            text.pop();
        }
        text = text.replace("\r\n", "\n").replace('\r', "\n");
        text.chars().take(520).collect()
    };

    let head_bytes = read_window(skip as u64, 6_000);
    let mut head = if encoding.name().eq_ignore_ascii_case("UTF-16LE")
        || encoding.name().eq_ignore_ascii_case("UTF-16BE")
    {
        // A UTF-16 window must contain a whole number of code units.
        let mut value = head_bytes;
        if value.len() % 2 == 1 {
            value.pop();
        }
        decode_window(&value)
    } else {
        decode_window(&head_bytes)
    };
    head = head.trim_start_matches('\n').to_string();

    let mut middle = String::new();
    if size > 80 {
        let mut start = size / 2;
        if encoding.name().eq_ignore_ascii_case("UTF-16LE")
            || encoding.name().eq_ignore_ascii_case("UTF-16BE")
        {
            start -= start % 2;
        }
        let bytes = read_window(start, 6_000);
        middle = decode_window(&bytes);
        if middle.starts_with('\u{FFFD}') {
            middle.remove(0);
        }
    }

    Ok(vec![
        PreviewSnippet {
            label: "开头".into(),
            text: head,
        },
        PreviewSnippet {
            label: "中段".into(),
            text: middle,
        },
    ])
}

pub fn split_by_graphemes(text: &str, max_graphemes: usize) -> Vec<(String, bool)> {
    let max = max_graphemes.max(1);
    let count = text.graphemes(true).count();
    if count <= max {
        return vec![(text.to_string(), false)];
    }
    let mut result = Vec::new();
    let mut current = String::new();
    let mut in_piece = 0usize;
    for grapheme in text.graphemes(true) {
        current.push_str(grapheme);
        in_piece += 1;
        if in_piece == max {
            result.push((std::mem::take(&mut current), !result.is_empty()));
            in_piece = 0;
        }
    }
    if !current.is_empty() {
        result.push((current, !result.is_empty()));
    }
    result
}

pub fn split_by_utf16(text: &str, max_units: usize) -> Vec<(String, bool)> {
    if text.encode_utf16().count() <= max_units {
        return vec![(text.to_string(), false)];
    }
    let mut result = Vec::new();
    let mut current = String::new();
    let mut units = 0usize;
    for grapheme in text.graphemes(true) {
        let grapheme_units = grapheme.encode_utf16().count();
        if units > 0 && units + grapheme_units > max_units {
            result.push((std::mem::take(&mut current), !result.is_empty()));
            units = 0;
        }
        current.push_str(grapheme);
        units += grapheme_units;
    }
    if !current.is_empty() {
        result.push((current, !result.is_empty()));
    }
    result
}

// ---------------------------------------------------------------------------
// TXT adapter
// ---------------------------------------------------------------------------

fn heading_regexes() -> &'static [regex::Regex] {
    static REGEXES: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    REGEXES.get_or_init(|| {
        [
            r"^第[0-9０-９零〇一二两三四五六七八九十百千万]+[章回卷节部篇集](?:[\s:：、·—\-].*)?$",
            r"^(?:卷|篇)[0-9０-９零〇一二两三四五六七八九十百千万]+(?:[\s:：、·—\-].*)?$",
            r"^(?:序言|序章|楔子|引子|前言|后记|尾声|终章|番外)(?:[\s:：、·—\-].*)?$",
            r"(?i)^(?:chapter|part|prologue|epilogue|book|prologue|afterword)\s+(?:[0-9]+|[ivxlcdm]+)(?:[\s:：.\-—].*)?$",
        ]
        .into_iter()
        .map(|pattern| regex::Regex::new(pattern).expect("static heading regex"))
        .collect()
    })
}

pub fn is_txt_heading(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.graphemes(true).count() > TXT_HEADING_GRAPHEMES {
        return false;
    }
    if trimmed
        .chars()
        .any(|ch| matches!(ch, '。' | '！' | '？' | '；' | '，'))
    {
        return false;
    }
    heading_regexes()
        .iter()
        .any(|regex| regex.is_match(trimmed))
}

pub fn parse_txt(
    path: &Path,
    options: &ParseOptions,
    cancel: &AtomicBool,
    display_name: &str,
) -> reader_model::ReaderResult<ParsedBook> {
    let size = std::fs::metadata(path)
        .map_err(|error| {
            ReaderError::new(ErrorCode::SourceUnavailable, "txt").with_detail(error.to_string())
        })?
        .len();
    if size > BookFormat::Txt.max_source_bytes() {
        return Err(ReaderError::new(ErrorCode::LimitExceeded, "txt")
            .with_detail("TXT source exceeds 100 MiB"));
    }
    if size == 0 {
        return Err(ReaderError::new(ErrorCode::EmptyContent, "txt").with_detail("空文件"));
    }
    let encoding = if let Some(selected) = &options.encoding {
        supported_encoding_label(selected)
            .ok_or_else(|| {
                ReaderError::new(ErrorCode::InvalidInput, "txt").with_detail("unsupported encoding")
            })?
            .name()
            .to_ascii_lowercase()
    } else {
        let detection = detect_text(path)?;
        if detection.looks_binary {
            return Err(ReaderError::new(ErrorCode::UnsupportedFormat, "txt")
                .with_detail("文件包含二进制数据"));
        }
        if !detection.confident {
            return Err(ReaderError::new(ErrorCode::EncodingRequired, "txt"));
        }
        detection.encoding.unwrap_or_else(|| "utf-8".to_string())
    };

    let mut sources: Vec<ParsedSource> = Vec::new();
    let mut target_specs: Vec<(String, u32)> = Vec::new();
    let mut toc: Vec<TocDraft> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    let mut heading_count = 0usize;
    let mut emitted_opener = false;
    let mut total_graphemes = 0u64;
    let mut boundaries: Vec<(u64, u32)> = Vec::new();
    let mut has_visible_text = false;

    let (encoding, had_errors) =
        stream_lines(path, &encoding, MAX_TXT_DECODED_BYTES, cancel, |line| {
            let no = blocks.len() as u32;
            let is_heading = is_txt_heading(line);
            if is_heading {
                if heading_count == 0 && no > 0 && !emitted_opener {
                    toc.push(TocDraft {
                        depth: 0,
                        title: "开篇".into(),
                        source_key: "main".into(),
                        occurrence: 0,
                        fragment: String::new(),
                    });
                    emitted_opener = true;
                }
                let title: String = line.trim().to_string();
                let fragment = format!("h{heading_count}");
                heading_count += 1;
                toc.push(TocDraft {
                    depth: 0,
                    title: title.clone(),
                    source_key: "main".into(),
                    occurrence: 0,
                    fragment: fragment.clone(),
                });
                target_specs.push((fragment, no));
                let graphemes = title.graphemes(true).count() as u64;
                boundaries.push((total_graphemes, no));
                total_graphemes += graphemes;
                if !title.trim().is_empty() {
                    has_visible_text = true;
                }
                blocks.push(Block::new(
                    no,
                    BlockKind::Heading {
                        level: 1,
                        inlines: vec![Inline::text(title)],
                    },
                ));
            } else {
                let graphemes = line.graphemes(true).count() as u64;
                let pieces = split_by_graphemes(line, TXT_GAP_GRAPHEMES);
                let mut first_piece = true;
                for (piece, continued) in pieces {
                    let block_no = blocks.len() as u32;
                    if first_piece {
                        boundaries.push((total_graphemes, block_no));
                        first_piece = false;
                    }
                    if piece.chars().any(|ch| !ch.is_whitespace()) {
                        has_visible_text = true;
                    }
                    let inlines = if piece.is_empty() {
                        Vec::new()
                    } else {
                        vec![Inline::text(piece)]
                    };
                    let mut block = Block::new(block_no, BlockKind::Paragraph { inlines });
                    block.continuation = continued;
                    blocks.push(block);
                }
                total_graphemes += graphemes;
            }
            Ok(())
        })?;
    if had_errors {
        return Err(ReaderError::new(ErrorCode::InvalidInput, "txt")
            .with_detail("所选编码无法完整解码，请换一种编码"));
    }
    if blocks.is_empty() || !has_visible_text {
        return Err(
            ReaderError::new(ErrorCode::EmptyContent, "txt").with_detail("没有可显示的正文")
        );
    }

    // Validate any headings after the last line, then build fallback TOC.
    if heading_count == 0 {
        if total_graphemes <= TXT_SHORT_BOOK_GRAPHEMES {
            toc.push(TocDraft {
                depth: 0,
                title: "全文".into(),
                source_key: "main".into(),
                occurrence: 0,
                fragment: String::new(),
            });
        } else {
            let mut next_threshold = TXT_POSITION_STEP;
            let mut ordinal = 1usize;
            toc.push(TocDraft {
                depth: 0,
                title: "位置 1".into(),
                source_key: "main".into(),
                occurrence: 0,
                fragment: String::new(),
            });
            for (start, block_no) in boundaries.iter().copied() {
                while start >= next_threshold {
                    let title = format!("位置 {}", ordinal + 1);
                    let fragment = format!("pos-{}", ordinal + 1);
                    toc.push(TocDraft {
                        depth: 0,
                        title,
                        source_key: "main".into(),
                        occurrence: 0,
                        fragment: fragment.clone(),
                    });
                    target_specs.push((fragment, block_no));
                    ordinal += 1;
                    next_threshold += TXT_POSITION_STEP;
                }
            }
        }
    }
    // Remove duplicate target specs while keeping the first anchor.
    let mut seen = HashSet::new();
    let mut targets = vec![TargetDraft {
        source_key: "main".into(),
        occurrence: 0,
        fragment: String::new(),
        block_no: 0,
        offset_utf16: 0,
    }];
    for (fragment, block_no) in target_specs {
        if seen.insert(fragment.clone()) {
            targets.push(TargetDraft {
                source_key: "main".into(),
                occurrence: 0,
                fragment,
                block_no,
                offset_utf16: 0,
            });
        }
    }

    sources.push(ParsedSource {
        source_key: "main".into(),
        occurrence: 0,
        is_main: true,
        blocks,
    });
    let book = ParsedBook {
        title: title_from_file_name(display_name),
        author: None,
        language: None,
        encoding: Some(encoding),
        sources,
        toc,
        targets,
        resources: Vec::new(),
        cover: None,
        warnings: Vec::new(),
    };
    book.validate()?;
    Ok(book)
}
