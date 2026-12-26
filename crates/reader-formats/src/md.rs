use crate::image_support::{
    mime_for_kind, sniff_image_kind, validate_image_bytes, IMAGE_MAX_COMPRESSED_BYTES,
};
use crate::text::{
    decode_all, detect_text, split_by_utf16, supported_encoding_label, MAX_MD_DECODED_BYTES,
};
use base64::Engine as _;
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use reader_model::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_INLINE_BLOCK_UNITS: usize = 16_000;
const MAX_CODE_BLOCK_UNITS: usize = 16_000;

#[derive(Default)]
struct StyleDepth {
    emphasis: u8,
    strong: u8,
    strike: u8,
}

struct LinkCtx {
    dest: String,
    text: String,
    style: InlineStyle,
}

struct ImageCtx {
    dest: String,
    title: String,
    alt: String,
}

struct ItemCtx {
    marker: String,
    ordered: bool,
    depth: u8,
    checked: Option<bool>,
    emitted: bool,
}

struct ListCtx {
    next: u64,
    ordered: bool,
}

enum Active {
    Paragraph(Vec<Inline>),
    Heading { level: u8, inlines: Vec<Inline> },
}

struct CodeDraft {
    language: Option<String>,
    text: String,
}

struct TableDraft {
    align: Vec<ColumnAlign>,
    header: Vec<Vec<Inline>>,
    rows: Vec<Vec<Vec<Inline>>>,
    current_row: Vec<Vec<Inline>>,
    in_head: bool,
}

struct MdBuilder {
    blocks: Vec<Block>,
    toc: Vec<TocDraft>,
    target_specs: Vec<(String, u32, u32)>,
    anchors: HashMap<String, String>,
    used_fragments: HashSet<String>,
    resources: Vec<ParsedResource>,
    resource_by_ref: HashMap<String, String>,
    resource_counter: u32,
    lists: Vec<ListCtx>,
    items: Vec<ItemCtx>,
    quote_depth: usize,
    footnote_depth: usize,
    active: Option<Active>,
    code: Option<CodeDraft>,
    table: Option<TableDraft>,
    cell: Option<Vec<Inline>>,
    link: Option<LinkCtx>,
    image: Option<ImageCtx>,
    style: StyleDepth,
    html_block: Option<String>,
    warnings: Vec<String>,
    first_h1: Option<String>,
    saw_content_block: bool,
}

impl MdBuilder {
    fn new() -> Self {
        Self {
            blocks: Vec::new(),
            toc: Vec::new(),
            target_specs: Vec::new(),
            anchors: HashMap::new(),
            used_fragments: HashSet::new(),
            resources: Vec::new(),
            resource_by_ref: HashMap::new(),
            resource_counter: 0,
            lists: Vec::new(),
            items: Vec::new(),
            quote_depth: 0,
            footnote_depth: 0,
            active: None,
            code: None,
            table: None,
            cell: None,
            link: None,
            image: None,
            style: StyleDepth::default(),
            html_block: None,
            warnings: Vec::new(),
            first_h1: None,
            saw_content_block: false,
        }
    }

    fn current_style(&self) -> InlineStyle {
        InlineStyle {
            bold: self.style.strong > 0,
            italic: self.style.emphasis > 0,
            strike: self.style.strike > 0,
            ..InlineStyle::default()
        }
    }

    fn ensure_paragraph(&mut self) {
        if self.active.is_none() && self.cell.is_none() {
            self.active = Some(Active::Paragraph(Vec::new()));
        }
    }

    fn sink_mut(&mut self) -> &mut Vec<Inline> {
        if self.cell.is_some() {
            return self.cell.as_mut().expect("cell sink");
        }
        if self.active.is_none() {
            self.active = Some(Active::Paragraph(Vec::new()));
        }
        match self.active.as_mut().expect("active block") {
            Active::Paragraph(inlines) => inlines,
            Active::Heading { inlines, .. } => inlines,
        }
    }

    fn emit_inline(&mut self, inline: Inline) {
        if let Some(link) = &mut self.link {
            let (text, style) = match &inline {
                Inline::Text { text, style } | Inline::Link { text, style, .. } => {
                    (text.clone(), *style)
                }
                Inline::FootnoteRef { label, .. } => (label.clone(), InlineStyle::default()),
                Inline::Image { alt, .. } => (alt.clone(), InlineStyle::default()),
            };
            if !text.is_empty() {
                link.text.push_str(&text);
                link.style.merge(style);
            }
            return;
        }
        if let Some(image) = &mut self.image {
            image.alt.push_str(&inline.plain_text());
            return;
        }
        self.sink_mut().push(inline);
    }

    fn emit_text(&mut self, text: &str, style: InlineStyle) {
        if let Some(image) = &mut self.image {
            image.alt.push_str(text);
            return;
        }
        if let Some(link) = &mut self.link {
            if !text.is_empty() {
                link.text.push_str(text);
                link.style.merge(style);
            }
            return;
        }
        if text.is_empty() {
            return;
        }
        push_text(self.sink_mut(), text, style);
    }

    fn active_is_paragraph(&self) -> bool {
        matches!(self.active, Some(Active::Paragraph(_)))
    }

    fn flush_paragraph(&mut self) {
        if !self.active_is_paragraph() {
            return;
        }
        if let Some(Active::Paragraph(inlines)) = self.active.take() {
            self.finish_paragraph(inlines);
        }
    }

    fn trim_inline_tail(inlines: &mut Vec<Inline>) {
        loop {
            match inlines.last_mut() {
                Some(Inline::Text { text, .. }) => {
                    let trimmed = text.trim_end().len();
                    text.truncate(trimmed);
                    if text.is_empty() {
                        inlines.pop();
                        continue;
                    }
                    break;
                }
                Some(Inline::Link { text, .. }) => {
                    let trimmed = text.trim_end().len();
                    text.truncate(trimmed);
                    if text.is_empty() {
                        inlines.pop();
                        continue;
                    }
                    break;
                }
                _ => break,
            }
        }
    }

    fn push_simple_block(&mut self, mut block: Block) -> u32 {
        let no = self.blocks.len() as u32;
        block.no = no;
        self.blocks.push(block);
        self.saw_content_block = true;
        no
    }

    fn finish_paragraph(&mut self, mut inlines: Vec<Inline>) {
        // Drop whitespace-only inlines before deciding whether the block has
        // content. Keep intentional line breaks and inline images.
        Self::trim_inline_tail(&mut inlines);
        let has_content = inlines.iter().any(|inline| match inline {
            Inline::Text { text, .. } => !text.trim().is_empty(),
            _ => true,
        });
        if !has_content {
            return;
        }

        if inlines.len() == 1 && matches!(inlines[0], Inline::Image { .. }) {
            if let Inline::Image {
                resource_id,
                alt,
                width,
                height,
                ref_key,
                remote,
                bindable,
            } = inlines.remove(0)
            {
                let block = Block::new(
                    self.blocks.len() as u32,
                    BlockKind::Image {
                        resource_id,
                        alt,
                        width,
                        height,
                        ref_key,
                        remote,
                        bindable,
                    },
                );
                self.push_simple_block(block);
                return;
            }
        }

        // Very large paragraphs are split at grapheme boundaries. The first
        // piece preserves list/quote semantics, later pieces are marked as
        // continuations so CSS adds no paragraph spacing.
        let units = inlines_units(&inlines) as usize;
        if units > MAX_INLINE_BLOCK_UNITS {
            let plain = inlines_text(&inlines);
            let pieces = split_by_utf16(&plain, MAX_INLINE_BLOCK_UNITS);
            let total = pieces.len();
            for (index, (text, _)) in pieces.into_iter().enumerate() {
                let piece_inlines = vec![Inline::text(text)];
                self.emit_styled_paragraph(piece_inlines, index > 0, index + 1 == total);
            }
            return;
        }
        self.emit_styled_paragraph(inlines, false, true);
    }

    fn emit_styled_paragraph(
        &mut self,
        inlines: Vec<Inline>,
        continuation: bool,
        last_piece: bool,
    ) {
        let no = self.blocks.len() as u32;
        let mut block = if !self.items.is_empty() {
            let top = self.items.last_mut().expect("item");
            let is_first = !top.emitted;
            if is_first {
                top.emitted = true;
            }
            let (marker, ordered, depth, checked) = if is_first {
                (top.marker.clone(), top.ordered, top.depth, top.checked)
            } else {
                (String::new(), top.ordered, top.depth, None)
            };
            Block::new(
                no,
                BlockKind::ListItem {
                    ordered,
                    depth,
                    marker,
                    inlines,
                    checked,
                },
            )
        } else if self.quote_depth > 0 {
            Block::new(no, BlockKind::Quote { inlines })
        } else {
            Block::new(no, BlockKind::Paragraph { inlines })
        };
        block.continuation = continuation;
        // `last_piece` is currently not stored: spacing between continuation
        // blocks is handled entirely by the `continuation` flag.
        let _ = last_piece;
        self.push_simple_block(block);
    }

    fn slugify(title: &str) -> String {
        let mut slug = String::new();
        let mut last_dash = false;
        for ch in title.trim().chars().flat_map(char::to_lowercase) {
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                slug.push(ch);
                last_dash = ch == '-';
            } else if ch.is_whitespace() && !last_dash && !slug.is_empty() {
                slug.push('-');
                last_dash = true;
            }
        }
        let trimmed = slug.trim_matches('-').to_string();
        let result: String = trimmed.chars().take(80).collect();
        if result.is_empty() {
            "section".into()
        } else {
            result
        }
    }

    fn unique_fragment(&mut self, base: &str) -> String {
        if self.used_fragments.insert(base.to_string()) {
            return base.to_string();
        }
        let mut suffix = 1u32;
        loop {
            let candidate = format!("{base}-{suffix}");
            if self.used_fragments.insert(candidate.clone()) {
                return candidate;
            }
            suffix += 1;
        }
    }

    fn finish_heading(&mut self) {
        let Some(Active::Heading { level, mut inlines }) = self.active.take() else {
            return;
        };
        Self::trim_inline_tail(&mut inlines);
        let title = inlines_text(&inlines).trim().to_string();
        if title.is_empty() {
            return;
        }
        let base = Self::slugify(&title);
        let fragment = self.unique_fragment(&base);
        self.anchors.entry(base).or_insert_with(|| fragment.clone());
        self.anchors.insert(fragment.clone(), fragment.clone());
        if level == 1 && self.first_h1.is_none() {
            self.first_h1 = Some(title.clone());
        }
        let no = self.blocks.len() as u32;
        self.target_specs.push((fragment.clone(), no, 0));
        self.toc.push(TocDraft {
            depth: (level.saturating_sub(1)) as u32,
            title: title.clone(),
            source_key: "main".into(),
            occurrence: 0,
            fragment,
        });
        let block = Block::new(no, BlockKind::Heading { level, inlines });
        self.push_simple_block(block);
    }

    fn finish_code(&mut self) {
        let Some(code) = self.code.take() else { return };
        let mut text = code.text;
        if text.ends_with('\n') {
            text.pop();
            if text.ends_with('\r') {
                text.pop();
            }
        }
        let language = code
            .language
            .map(|value| value.trim().trim_start_matches('.').to_string())
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(32).collect::<String>());
        let mut pieces: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut current_units = 0usize;
        for line in text.split_inclusive('\n') {
            let line_units = line.encode_utf16().count();
            if line_units > MAX_CODE_BLOCK_UNITS {
                if !current.is_empty() {
                    pieces.push(std::mem::take(&mut current));
                    current_units = 0;
                }
                for (part, _) in split_by_utf16(line, MAX_CODE_BLOCK_UNITS) {
                    pieces.push(part);
                }
                continue;
            }
            if current_units > 0 && current_units + line_units > MAX_CODE_BLOCK_UNITS {
                pieces.push(std::mem::take(&mut current));
                current_units = 0;
            }
            current.push_str(line);
            current_units += line_units;
        }
        if !current.is_empty() || pieces.is_empty() {
            pieces.push(current);
        }
        let total = pieces.len();
        for (index, piece) in pieces.into_iter().enumerate() {
            let no = self.blocks.len() as u32;
            let mut block = Block::new(
                no,
                BlockKind::Code {
                    language: if index == 0 { language.clone() } else { None },
                    text: piece,
                },
            );
            block.continuation = index > 0;
            let _ = total;
            self.push_simple_block(block);
        }
    }

    fn finish_table(&mut self) {
        let Some(table) = self.table.take() else {
            return;
        };
        let TableDraft {
            align,
            header,
            rows,
            ..
        } = table;
        if header.is_empty() && rows.is_empty() {
            return;
        }
        // Split large tables by rows. Repeated headers deliberately appear in
        // each chunk; the UI marks continuation chunks so they add no spacing.
        const TABLE_CHUNK_BYTES: usize = 40_000;
        let mut chunks: Vec<Vec<Vec<Vec<Inline>>>> = Vec::new();
        let mut current: Vec<Vec<Vec<Inline>>> = Vec::new();
        let header_size = serde_json::to_string(&header).map(|v| v.len()).unwrap_or(0);
        let mut current_size = header_size + 256;
        for row in rows {
            let row_size = serde_json::to_string(&row).map(|v| v.len()).unwrap_or(0);
            if !current.is_empty() && current_size + row_size > TABLE_CHUNK_BYTES {
                chunks.push(std::mem::take(&mut current));
                current_size = header_size + 256;
            }
            current.push(row);
            current_size += row_size;
        }
        if !current.is_empty() || chunks.is_empty() {
            chunks.push(current);
        }
        let chunk_count = chunks.len();
        for (index, chunk_rows) in chunks.into_iter().enumerate() {
            let no = self.blocks.len() as u32;
            let mut block = Block::new(
                no,
                BlockKind::Table {
                    align: align.clone(),
                    header: header.clone(),
                    rows: chunk_rows,
                },
            );
            block.continuation = index > 0;
            let _ = chunk_count;
            self.push_simple_block(block);
        }
    }

    fn resolve_relative_md_ref(dest: &str) -> Option<String> {
        let without_fragment = dest.split(['#', '?']).next().unwrap_or(dest).trim();
        if without_fragment.is_empty() || without_fragment.contains('\\') {
            return None;
        }
        let decoded = percent_decode_str(without_fragment)
            .decode_utf8()
            .ok()?
            .to_string();
        if decoded.contains('\0') || decoded.starts_with('/') {
            return None;
        }
        // A colon in the first segment is a URI scheme or a Windows drive.
        if let Some(first) = decoded.split('/').next() {
            if first.contains(':') {
                return None;
            }
        }
        let mut stack: Vec<&str> = Vec::new();
        for segment in decoded.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    stack.pop()?;
                }
                value => stack.push(value),
            }
        }
        if stack.is_empty() {
            return None;
        }
        Some(stack.join("/"))
    }

    fn make_image_inline(&mut self, dest: &str, alt: &str, title: &str) -> Inline {
        let dest = dest.trim();
        let alt = if alt.trim().is_empty() {
            if title.trim().is_empty() {
                "图片".to_string()
            } else {
                title.trim().to_string()
            }
        } else {
            alt.to_string()
        };
        let lower = dest.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
        {
            return Inline::Image {
                resource_id: None,
                alt,
                width: None,
                height: None,
                ref_key: None,
                remote: true,
                bindable: false,
            };
        }
        if lower.starts_with("data:") {
            return self.make_data_uri_image(dest, alt);
        }
        let Some(normalized) = Self::resolve_relative_md_ref(dest) else {
            self.warnings.push("已隐藏不安全的本地图片引用".into());
            return Inline::Image {
                resource_id: None,
                alt,
                width: None,
                height: None,
                ref_key: None,
                remote: false,
                bindable: false,
            };
        };
        let id = if let Some(existing) = self.resource_by_ref.get(&normalized) {
            existing.clone()
        } else {
            let id = format!("r{}", self.resource_counter);
            self.resource_counter += 1;
            self.resource_by_ref.insert(normalized.clone(), id.clone());
            self.resources.push(ParsedResource {
                resource_id: id.clone(),
                kind: ResourceKind::Attachment,
                ref_key: normalized.clone(),
                mime: None,
                width: None,
                height: None,
                data: None,
            });
            id
        };
        Inline::Image {
            resource_id: Some(id),
            alt,
            width: None,
            height: None,
            ref_key: Some(normalized),
            remote: false,
            bindable: true,
        }
    }

    fn make_data_uri_image(&mut self, dest: &str, alt: String) -> Inline {
        let fallback = || Inline::Image {
            resource_id: None,
            alt: alt.clone(),
            width: None,
            height: None,
            ref_key: None,
            remote: false,
            bindable: false,
        };
        let Some(rest) = dest.strip_prefix("data:") else {
            return fallback();
        };
        let Some((meta, payload)) = rest.split_once(',') else {
            return fallback();
        };
        let Some(encoding) = meta.strip_suffix(";base64") else {
            self.warnings.push("已忽略非 base64 的内嵌图片".into());
            return fallback();
        };
        let Some(declared_mime) = encoding.split(';').next() else {
            return fallback();
        };
        if !matches!(declared_mime, "image/png" | "image/jpeg" | "image/webp") {
            self.warnings.push("已忽略不受支持的内嵌图片类型".into());
            return fallback();
        }
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload.as_bytes()) else {
            self.warnings.push("已忽略无法解码的内嵌图片".into());
            return fallback();
        };
        let meta_result = match validate_image_bytes(&bytes, IMAGE_MAX_COMPRESSED_BYTES) {
            Ok(meta) => meta,
            Err(_) => {
                self.warnings.push("已忽略损坏或超限的内嵌图片".into());
                return fallback();
            }
        };
        if let Some(kind) = sniff_image_kind(&bytes) {
            let _ = mime_for_kind(kind);
        }
        let id = format!("r{}", self.resource_counter);
        self.resource_counter += 1;
        self.resources.push(ParsedResource {
            resource_id: id.clone(),
            kind: ResourceKind::Inline,
            ref_key: format!("md-data-{id}"),
            mime: Some(meta_result.mime),
            width: Some(meta_result.width),
            height: Some(meta_result.height),
            data: Some(bytes),
        });
        Inline::Image {
            resource_id: Some(id),
            alt,
            width: Some(meta_result.width),
            height: Some(meta_result.height),
            ref_key: None,
            remote: false,
            bindable: false,
        }
    }

    fn end_link(&mut self) {
        let Some(link) = self.link.take() else { return };
        if link.text.is_empty() {
            return;
        }
        let dest = link.dest.trim().to_string();
        let (href, bind_none) = if dest.starts_with('#') {
            let fragment = percent_decode_str(&dest[1..])
                .decode_utf8_lossy()
                .to_string();
            (
                Some(format!(
                    "reader-target:{}",
                    target_ref_key("main", 0, &fragment)
                )),
                false,
            )
        } else if dest.starts_with("http://")
            || dest.starts_with("https://")
            || dest.starts_with("mailto:")
        {
            (Some(dest), false)
        } else {
            // Relative links to other files are outside the single-document
            // scope; do not offer them as local or executable URLs.
            (None, true)
        };
        let _ = bind_none;
        let inline = Inline::Link {
            text: link.text,
            style: link.style,
            href,
            target_id: None,
        };
        self.sink_mut().push(inline);
    }

    fn handle_event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => {
                if let Some(code) = &mut self.code {
                    code.text.push_str(&text);
                } else if let Some(html) = &mut self.html_block {
                    html.push_str(&text);
                } else {
                    let style = self.current_style();
                    self.emit_text(&text, style);
                }
            }
            Event::Code(text) => {
                if let Some(code) = &mut self.code {
                    code.text.push_str(&text);
                } else {
                    let mut style = self.current_style();
                    style.code = true;
                    self.emit_inline(Inline::styled_text(text.into_string(), style));
                }
            }
            Event::Html(text) => {
                if let Some(html) = &mut self.html_block {
                    html.push_str(&text);
                } else {
                    self.ensure_paragraph();
                    self.emit_text(&text, self.current_style());
                }
            }
            Event::InlineHtml(text) => {
                self.emit_text(&text, self.current_style());
            }
            Event::FootnoteReference(label) => {
                self.emit_inline(Inline::FootnoteRef {
                    label: label.into_string(),
                    target_id: None,
                });
            }
            Event::SoftBreak => {
                if self.code.is_none() && self.html_block.is_none() {
                    self.emit_text(" ", self.current_style());
                }
            }
            Event::HardBreak => {
                if self.code.is_none() && self.html_block.is_none() {
                    self.emit_text("\n", self.current_style());
                }
            }
            Event::Rule => {
                self.flush_paragraph();
                let block = Block::new(self.blocks.len() as u32, BlockKind::ThematicBreak {});
                self.push_simple_block(block);
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = self.items.last_mut() {
                    item.checked = Some(checked);
                }
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                self.emit_text(&text, self.current_style());
            }
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                if self.code.is_none() && self.table.is_none() && self.cell.is_none() {
                    self.flush_paragraph();
                    self.active = Some(Active::Paragraph(Vec::new()));
                }
            }
            Tag::Heading { level, .. } => {
                self.flush_paragraph();
                self.active = Some(Active::Heading {
                    level: heading_level(level),
                    inlines: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => {
                self.flush_paragraph();
                self.quote_depth += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush_paragraph();
                let language = match kind {
                    CodeBlockKind::Indented => None,
                    CodeBlockKind::Fenced(info) => {
                        let first = info.split_whitespace().next().unwrap_or("");
                        if first.is_empty() {
                            None
                        } else {
                            Some(first.to_string())
                        }
                    }
                };
                self.code = Some(CodeDraft {
                    language,
                    text: String::new(),
                });
            }
            Tag::HtmlBlock => {
                self.flush_paragraph();
                self.html_block = Some(String::new());
            }
            Tag::List(first) => {
                self.flush_paragraph();
                self.lists.push(ListCtx {
                    next: first.unwrap_or(1),
                    ordered: first.is_some(),
                });
            }
            Tag::Item => {
                self.flush_paragraph();
                let ordered = self.lists.last().map(|list| list.ordered).unwrap_or(false);
                self.push_item(ordered);
            }
            Tag::FootnoteDefinition(label) => {
                self.flush_paragraph();
                self.footnote_depth += 1;
                let key = format!("fn:{label}");
                let base = format!("fn-{}", Self::slugify(&label));
                let fragment = self.unique_fragment(&base);
                self.anchors.insert(key, fragment.clone());
                let no = self.blocks.len() as u32;
                self.target_specs.push((fragment, no, 0));
                let title = format!("注释 {label}");
                let block = Block::new(
                    no,
                    BlockKind::Heading {
                        level: 6,
                        inlines: vec![Inline::text(title)],
                    },
                );
                self.push_simple_block(block);
            }
            Tag::Table(alignments) => {
                self.flush_paragraph();
                let align = alignments
                    .into_iter()
                    .map(|value| match value {
                        Alignment::None => ColumnAlign::None,
                        Alignment::Left => ColumnAlign::Left,
                        Alignment::Center => ColumnAlign::Center,
                        Alignment::Right => ColumnAlign::Right,
                    })
                    .collect();
                self.table = Some(TableDraft {
                    align,
                    header: Vec::new(),
                    rows: Vec::new(),
                    current_row: Vec::new(),
                    in_head: false,
                });
            }
            Tag::TableHead => {
                if let Some(table) = &mut self.table {
                    table.in_head = true;
                }
            }
            Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.current_row.clear();
                }
            }
            Tag::TableCell => {
                self.cell = Some(Vec::new());
            }
            Tag::Emphasis => {
                self.style.emphasis = self.style.emphasis.saturating_add(1);
            }
            Tag::Strong => {
                self.style.strong = self.style.strong.saturating_add(1);
            }
            Tag::Strikethrough => {
                self.style.strike = self.style.strike.saturating_add(1);
            }
            Tag::Superscript | Tag::Subscript => {}
            Tag::Link {
                dest_url, title, ..
            } => {
                self.link = Some(LinkCtx {
                    dest: dest_url.into_string(),
                    text: String::new(),
                    style: self.current_style(),
                });
                let _ = title;
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                self.image = Some(ImageCtx {
                    dest: dest_url.into_string(),
                    title: title.into_string(),
                    alt: String::new(),
                });
            }
            Tag::MetadataBlock(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                if self.code.is_none() && self.html_block.is_none() && self.cell.is_none() {
                    self.flush_paragraph();
                }
            }
            TagEnd::Heading(_) => {
                self.finish_heading();
            }
            TagEnd::BlockQuote(_) => {
                self.flush_paragraph();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                self.finish_code();
            }
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html_block.take() {
                    let trimmed = html.trim_end_matches('\n').to_string();
                    if !trimmed.is_empty() {
                        let block = Block::new(
                            self.blocks.len() as u32,
                            BlockKind::Paragraph {
                                inlines: vec![Inline::text(trimmed)],
                            },
                        );
                        self.push_simple_block(block);
                    }
                }
            }
            TagEnd::List(_) => {
                self.flush_paragraph();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush_paragraph();
                self.items.pop();
            }
            TagEnd::FootnoteDefinition => {
                self.flush_paragraph();
                self.footnote_depth = self.footnote_depth.saturating_sub(1);
            }
            TagEnd::TableHead => {
                if let Some(table) = &mut self.table {
                    table.in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    if !table.current_row.is_empty() {
                        let row = std::mem::take(&mut table.current_row);
                        table.rows.push(row);
                    }
                }
            }
            TagEnd::TableCell => {
                let mut cell = self.cell.take().unwrap_or_default();
                Self::trim_inline_tail(&mut cell);
                if let Some(table) = &mut self.table {
                    if table.in_head {
                        table.header.push(cell);
                    } else {
                        table.current_row.push(cell);
                    }
                }
            }
            TagEnd::Table => {
                self.finish_table();
            }
            TagEnd::Emphasis => {
                self.style.emphasis = self.style.emphasis.saturating_sub(1);
            }
            TagEnd::Strong => {
                self.style.strong = self.style.strong.saturating_sub(1);
            }
            TagEnd::Strikethrough => {
                self.style.strike = self.style.strike.saturating_sub(1);
            }
            TagEnd::Superscript | TagEnd::Subscript => {}
            TagEnd::Link => {
                self.end_link();
            }
            TagEnd::Image => {
                if let Some(image) = self.image.take() {
                    let inline = self.make_image_inline(&image.dest, &image.alt, &image.title);
                    self.emit_inline(inline);
                }
            }
            TagEnd::MetadataBlock(_)
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition => {}
        }
    }

    fn finalize(
        mut self,
        encoding: String,
        fallback_title: String,
    ) -> reader_model::ReaderResult<ParsedBook> {
        self.flush_paragraph();
        if self.code.is_some() {
            self.finish_code();
        }
        if self.table.is_some() {
            self.finish_table();
        }
        if self.blocks.is_empty() {
            return Err(ReaderError::new(ErrorCode::EmptyContent, "markdown")
                .with_detail("没有可显示的正文"));
        }
        // The source start target always exists.
        let mut targets = vec![TargetDraft {
            source_key: "main".into(),
            occurrence: 0,
            fragment: String::new(),
            block_no: 0,
            offset_utf16: 0,
        }];
        let mut seen = HashSet::new();
        for (fragment, block_no, offset) in self.target_specs.drain(..) {
            if seen.insert(fragment.clone()) {
                targets.push(TargetDraft {
                    source_key: "main".into(),
                    occurrence: 0,
                    fragment,
                    block_no,
                    offset_utf16: offset,
                });
            }
        }
        // Resolve internal heading links and footnote references.
        let anchors = self.anchors;
        let resolve_fragment = |fragment: &str| -> Option<String> {
            anchors.get(fragment).map(|actual| format!("1:{actual}"))
        };
        for block in &mut self.blocks {
            match &mut block.kind {
                BlockKind::Heading { inlines, .. }
                | BlockKind::Paragraph { inlines }
                | BlockKind::Quote { inlines }
                | BlockKind::ListItem { inlines, .. } => {
                    resolve_md_inlines(inlines, &resolve_fragment)
                }
                BlockKind::Table { header, rows, .. } => {
                    for cell in header {
                        resolve_md_inlines(cell, &resolve_fragment);
                    }
                    for row in rows {
                        for cell in row {
                            resolve_md_inlines(cell, &resolve_fragment);
                        }
                    }
                }
                _ => {}
            }
        }
        let title = self
            .first_h1
            .take()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| title_from_file_name(&fallback_title));
        let book = ParsedBook {
            title: title.chars().take(160).collect(),
            author: None,
            language: None,
            encoding: Some(encoding),
            sources: vec![ParsedSource {
                source_key: "main".into(),
                occurrence: 0,
                is_main: true,
                blocks: self.blocks,
            }],
            toc: self.toc,
            targets,
            resources: self.resources,
            cover: None,
            warnings: self.warnings,
        };
        book.validate()?;
        Ok(book)
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn resolve_md_inlines(inlines: &mut [Inline], resolve: &impl Fn(&str) -> Option<String>) {
    for inline in inlines {
        match inline {
            Inline::Link {
                href, target_id, ..
            } => {
                if let Some(key) = href
                    .as_deref()
                    .and_then(|value| value.strip_prefix("reader-target:"))
                {
                    if let Some((_, _, fragment)) = parse_target_ref_key(key) {
                        *target_id = resolve(fragment);
                    }
                    *href = None;
                }
            }
            Inline::FootnoteRef { label, target_id } => {
                *target_id = resolve(&format!("fn:{label}"));
            }
            _ => {}
        }
    }
}

// The Tag::Item handler needs the ordered flag from the enclosing list. A
// small side table avoids adding another field to every list entry.
impl MdBuilder {
    fn push_item(&mut self, ordered: bool) {
        let depth = self.lists.len().saturating_sub(1) as u8;
        let (marker, ordered) = if let Some(list) = self.lists.last_mut() {
            if ordered {
                let marker = format!("{}.", list.next);
                list.next += 1;
                (marker, true)
            } else {
                ("•".to_string(), false)
            }
        } else {
            ("•".to_string(), false)
        };
        self.items.push(ItemCtx {
            marker,
            ordered,
            depth,
            checked: None,
            emitted: false,
        });
    }
}

/// Parse Markdown using CommonMark + tables, strikethrough, task lists and
/// footnotes. Raw HTML stays escaped text and is never mounted as markup.
pub fn parse_md(
    path: &Path,
    options: &ParseOptions,
    cancel: &AtomicBool,
    display_name: &str,
) -> reader_model::ReaderResult<ParsedBook> {
    let size = std::fs::metadata(path)
        .map_err(|error| {
            ReaderError::new(ErrorCode::SourceUnavailable, "markdown")
                .with_detail(error.to_string())
        })?
        .len();
    if size > BookFormat::Md.max_source_bytes() {
        return Err(ReaderError::new(ErrorCode::LimitExceeded, "markdown")
            .with_detail("Markdown source exceeds 8 MiB"));
    }
    if size == 0 {
        return Err(ReaderError::new(ErrorCode::EmptyContent, "markdown").with_detail("空文件"));
    }
    let encoding = if let Some(selected) = &options.encoding {
        supported_encoding_label(selected)
            .ok_or_else(|| {
                ReaderError::new(ErrorCode::InvalidInput, "markdown")
                    .with_detail("unsupported encoding")
            })?
            .name()
            .to_ascii_lowercase()
    } else {
        let detection = detect_text(path)?;
        if detection.looks_binary {
            return Err(ReaderError::new(ErrorCode::UnsupportedFormat, "markdown")
                .with_detail("文件包含二进制数据"));
        }
        if !detection.confident {
            return Err(ReaderError::new(ErrorCode::EncodingRequired, "markdown"));
        }
        detection.encoding.unwrap_or_else(|| "utf-8".to_string())
    };
    let decoded = decode_all(path, &encoding, MAX_MD_DECODED_BYTES, cancel)?;
    if decoded.had_errors {
        return Err(ReaderError::new(ErrorCode::InvalidInput, "markdown")
            .with_detail("所选编码无法完整解码，请换一种编码"));
    }
    let mut options_md = Options::empty();
    options_md.insert(Options::ENABLE_TABLES);
    options_md.insert(Options::ENABLE_STRIKETHROUGH);
    options_md.insert(Options::ENABLE_TASKLISTS);
    options_md.insert(Options::ENABLE_FOOTNOTES);
    let parser = Parser::new_ext(&decoded.text, options_md);
    let mut builder = MdBuilder::new();
    for (event_index, event) in parser.enumerate() {
        if event_index % 512 == 0 && cancel.load(Ordering::Relaxed) {
            return Err(ReaderError::new(ErrorCode::Cancelled, "markdown"));
        }
        builder.handle_event(event);
    }
    builder.finalize(decoded.encoding, display_name.to_string())
}
