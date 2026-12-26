use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

fn is_false(value: &bool) -> bool {
    !*value
}

/// Non-structural inline styling. Nested emphasis is flattened into these
/// flags, which keeps canonical text and DOM offset mapping unambiguous.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineStyle {
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub underline: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub strike: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub code: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sup: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sub: bool,
}

impl InlineStyle {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    pub fn merge(&mut self, other: InlineStyle) {
        self.bold |= other.bold;
        self.italic |= other.italic;
        self.underline |= other.underline;
        self.strike |= other.strike;
        self.code |= other.code;
        self.sup |= other.sup;
        self.sub |= other.sub;
    }
}

/// Flat inline content. `text` is always rendered as a text node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Inline {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "InlineStyle::is_plain")]
        style: InlineStyle,
    },
    Link {
        text: String,
        #[serde(default, skip_serializing_if = "InlineStyle::is_plain")]
        style: InlineStyle,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        href: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_id: Option<String>,
    },
    FootnoteRef {
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_id: Option<String>,
    },
    Image {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resource_id: Option<String>,
        alt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ref_key: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        remote: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        bindable: bool,
    },
}

impl Inline {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            style: InlineStyle::default(),
        }
    }

    pub fn styled_text(text: impl Into<String>, style: InlineStyle) -> Self {
        Self::Text {
            text: text.into(),
            style,
        }
    }

    /// Appends the canonical text. The DOM renderer and locator mapping rely
    /// on exactly the same rules.
    pub fn canonical_text(&self, out: &mut String) {
        match self {
            Self::Text { text, .. } | Self::Link { text, .. } => out.push_str(text),
            Self::FootnoteRef { label, .. } => out.push_str(label),
            Self::Image { .. } => out.push('\u{FFFC}'),
        }
    }

    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        self.canonical_text(&mut out);
        out
    }
}

pub fn inlines_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        inline.canonical_text(&mut out);
    }
    out
}

pub fn inlines_units(inlines: &[Inline]) -> u64 {
    inlines
        .iter()
        .map(|inline| {
            inlines_text(std::slice::from_ref(inline))
                .encode_utf16()
                .count() as u64
        })
        .sum()
}

/// UTF-16 code-unit length of a string, matching JavaScript `String.length`.
pub fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// Returns whether `offset_utf16` is a legal boundary in `text`.
pub fn is_utf16_boundary(text: &str, offset_utf16: u32) -> bool {
    let target = offset_utf16 as usize;
    if target > utf16_len(text) {
        return false;
    }
    let mut units = 0usize;
    for ch in text.chars() {
        if units == target {
            return true;
        }
        units += ch.len_utf16();
        if units > target {
            return false;
        }
    }
    units == target
}

/// Snaps an arbitrary UTF-16 index to the nearest preceding grapheme
/// boundary. This is used when persisting or restoring DOM-derived offsets.
pub fn snap_utf16_to_grapheme(text: &str, offset_utf16: u32) -> u32 {
    let target = offset_utf16.min(utf16_len(text) as u32) as usize;
    let mut units = 0usize;
    for grapheme in text.graphemes(true) {
        let next = units + grapheme.encode_utf16().count();
        if target < next {
            return units as u32;
        }
        units = next;
    }
    units as u32
}

/// Returns a short prefix measured in graphemes, as specified for locator
/// quotes (at most 32 graphemes).
pub fn grapheme_quote_at(text: &str, offset_utf16: u32, max_graphemes: usize) -> String {
    let target = offset_utf16.min(utf16_len(text) as u32) as usize;
    let mut units = 0usize;
    let mut out = String::new();
    let mut count = 0usize;
    for grapheme in text.graphemes(true) {
        if units >= target && count < max_graphemes {
            out.push_str(grapheme);
            count += 1;
        }
        units += grapheme.encode_utf16().count();
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColumnAlign {
    #[default]
    None,
    Left,
    Center,
    Right,
}

/// Semantic block kinds. All derived content is data; none of it is HTML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BlockKind {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph {
        inlines: Vec<Inline>,
    },
    Quote {
        inlines: Vec<Inline>,
    },
    ListItem {
        ordered: bool,
        depth: u8,
        marker: String,
        inlines: Vec<Inline>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked: Option<bool>,
    },
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        text: String,
    },
    Table {
        #[serde(default)]
        align: Vec<ColumnAlign>,
        #[serde(default)]
        header: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Image {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resource_id: Option<String>,
        alt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ref_key: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        remote: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        bindable: bool,
    },
    ThematicBreak {},
}

impl BlockKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Heading { .. } => "heading",
            Self::Paragraph { .. } => "paragraph",
            Self::Quote { .. } => "quote",
            Self::ListItem { .. } => "list_item",
            Self::Code { .. } => "code",
            Self::Table { .. } => "table",
            Self::Image { .. } => "image",
            Self::ThematicBreak { .. } => "thematic_break",
        }
    }

    pub fn inlines(&self) -> Option<&[Inline]> {
        match self {
            Self::Heading { inlines, .. }
            | Self::Paragraph { inlines }
            | Self::Quote { inlines }
            | Self::ListItem { inlines, .. } => Some(inlines),
            _ => None,
        }
    }

    pub fn inlines_mut(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Self::Heading { inlines, .. }
            | Self::Paragraph { inlines }
            | Self::Quote { inlines }
            | Self::ListItem { inlines, .. } => Some(inlines),
            _ => None,
        }
    }
}

/// A block in the flattened reading stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub no: u32,
    #[serde(flatten)]
    pub kind: BlockKind,
    /// A continuation block is visually joined to the previous one and adds
    /// no extra spacing. Used for oversized paragraphs, code and tables.
    #[serde(default, skip_serializing_if = "is_false")]
    pub continuation: bool,
    #[serde(rename = "textAlign", default, skip_serializing_if = "Option::is_none")]
    pub text_align: Option<ColumnAlign>,
}

/// Stable reading position. `offset_utf16` is relative to the block's
/// canonical text; `quote` is stored only on the device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Locator {
    #[serde(default = "default_locator_version")]
    pub v: u8,
    pub revision: u32,
    pub source_key: String,
    pub occurrence: u32,
    pub block_no: u32,
    pub offset_utf16: u32,
    #[serde(default)]
    pub quote: String,
    pub progress: f64,
}

fn default_locator_version() -> u8 {
    1
}

impl Locator {
    pub fn progress_clamped(&self) -> f64 {
        if self.progress.is_finite() {
            self.progress.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

impl Block {
    pub fn new(no: u32, kind: BlockKind) -> Self {
        Self {
            no,
            kind,
            continuation: false,
            text_align: None,
        }
    }

    pub fn canonical_text(&self) -> String {
        match &self.kind {
            BlockKind::Heading { inlines, .. }
            | BlockKind::Paragraph { inlines }
            | BlockKind::Quote { inlines }
            | BlockKind::ListItem { inlines, .. } => inlines_text(inlines),
            BlockKind::Code { text, .. } => text.clone(),
            BlockKind::Table { header, rows, .. } => table_text(header, rows),
            BlockKind::Image { .. } => "\u{FFFC}".to_string(),
            BlockKind::ThematicBreak {} => String::new(),
        }
    }

    /// Main-text progress weight: at least one UTF-16 code unit per block.
    pub fn units(&self) -> u64 {
        (self.canonical_text().encode_utf16().count() as u64).max(1)
    }
}

/// Canonical table text: cells joined with a tab, rows with a newline. The
/// header row is included, decorative markers and layout never are.
pub fn table_text(header: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>]) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !header.is_empty() {
        lines.push(
            header
                .iter()
                .map(|cell| inlines_text(cell))
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    for row in rows {
        lines.push(
            row.iter()
                .map(|cell| inlines_text(cell))
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    lines.join("\n")
}

/// Appends styled text to the last inline when possible, keeping the data
/// stream compact for large TXT files.
pub fn push_text(inlines: &mut Vec<Inline>, text: &str, style: InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(Inline::Text {
        text: previous,
        style: previous_style,
    }) = inlines.last_mut()
    {
        if *previous_style == style {
            previous.push_str(text);
            return;
        }
    }
    inlines.push(Inline::styled_text(text, style));
}

/// Updates all inline links so internal reference strings become target IDs.
/// `resolve` returns a target ID for a canonical reference key.
pub fn resolve_link_refs_inlines(
    inlines: &mut [Inline],
    mut resolve: impl FnMut(&str) -> Option<String>,
) {
    for inline in inlines {
        if let Inline::Link {
            href, target_id, ..
        } = inline
        {
            if let Some(key) = href
                .as_deref()
                .and_then(|value| value.strip_prefix("reader-target:"))
            {
                if let Some(resolved) = resolve(key) {
                    *target_id = Some(resolved);
                    *href = None;
                } else {
                    // An unresolved in-book link is not an external URL. Keep
                    // it visibly disabled rather than offering to open it.
                    *href = None;
                }
            }
        }
    }
}

pub fn resolve_link_refs(blocks: &mut [Block], mut resolve: impl FnMut(&str) -> Option<String>) {
    for block in blocks {
        match &mut block.kind {
            BlockKind::Heading { inlines, .. }
            | BlockKind::Paragraph { inlines }
            | BlockKind::Quote { inlines }
            | BlockKind::ListItem { inlines, .. } => {
                resolve_link_refs_inlines(inlines, &mut resolve)
            }
            BlockKind::Table { header, rows, .. } => {
                for cell in header.iter_mut() {
                    resolve_link_refs_inlines(cell, &mut resolve);
                }
                for row in rows.iter_mut() {
                    for cell in row.iter_mut() {
                        resolve_link_refs_inlines(cell, &mut resolve);
                    }
                }
            }
            _ => {}
        }
    }
}
