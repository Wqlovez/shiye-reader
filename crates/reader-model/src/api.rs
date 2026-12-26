use crate::{BookFormat, ErrorCode, Locator, ReaderError};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Library
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BookCard {
    pub id: String,
    pub format: BookFormat,
    pub title: String,
    pub author: Option<String>,
    pub encoding: Option<String>,
    pub size_bytes: u64,
    pub revision: u32,
    pub imported_at: i64,
    pub last_opened_at: Option<i64>,
    pub has_cover: bool,
    pub has_progress: bool,
    pub progress: f64,
    pub chapter_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BooksPage {
    pub books: Vec<BookCard>,
    pub next_cursor: Option<String>,
    pub total: usize,
}

// ---------------------------------------------------------------------------
// Reader
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpenBookResponse {
    pub session_id: String,
    pub book_id: String,
    pub title: String,
    pub author: Option<String>,
    pub format: BookFormat,
    pub revision: u32,
    pub locator: Option<Locator>,
    pub first_chunk: u32,
    pub total_units: u64,
    pub chapter_title: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Chunk {
    pub chunk_no: u32,
    pub source_key: String,
    pub occurrence: u32,
    pub is_main: bool,
    pub prev: Option<u32>,
    pub next: Option<u32>,
    pub blocks: Vec<crate::Block>,
    pub main_start: u64,
    pub main_units: u64,
    pub total_units: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TocEntry {
    pub ordinal: u32,
    pub depth: u32,
    pub title: String,
    pub target_id: String,
    pub block_no: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TocPage {
    pub entries: Vec<TocEntry>,
    pub next_cursor: Option<String>,
    pub total: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTarget {
    pub target_id: String,
    pub block_no: u32,
    pub offset_utf16: u32,
    pub chunk_no: u32,
    pub is_main: bool,
    pub source_key: String,
    pub occurrence: u32,
    pub fragment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavePositionResult {
    pub accepted_sequence: u64,
    pub accepted: bool,
    pub progress: f64,
    pub chapter_title: Option<String>,
    pub updated_at: i64,
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Day,
    Paper,
    Night,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FontFamily {
    #[default]
    System,
    Serif,
}

/// How eligible books (EPUB and TXT) lay out their body text. Markdown always
/// uses continuous scroll regardless of the stored preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReadingMode {
    #[default]
    Scroll,
    Paged,
}

/// One global preference object. Values outside the allowed ranges are
/// rejected by `normalized()` instead of being silently clamped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderPreferences {
    pub theme: Theme,
    pub font_size: u8,
    pub line_height: f64,
    pub margin: u16,
    pub font: FontFamily,
    pub reading_mode: ReadingMode,
}

impl Default for ReaderPreferences {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            font_size: 19,
            line_height: 1.75,
            margin: 24,
            font: FontFamily::System,
            reading_mode: ReadingMode::Scroll,
        }
    }
}

impl ReaderPreferences {
    /// Parse a stored `reader.v1` document. A missing `readingMode` is the
    /// normal 1.0 → 1.1 upgrade (defaults to scroll). If only that field is
    /// corrupt, reset it to scroll instead of losing the other preferences.
    pub fn from_stored_json(raw: &str) -> Self {
        let mut value: serde_json::Value = match serde_json::from_str(raw) {
            Ok(value) => value,
            Err(_) => return Self::default(),
        };
        if let Some(object) = value.as_object_mut() {
            let valid_mode = match object.get("readingMode") {
                None => true,
                Some(serde_json::Value::String(mode)) => {
                    matches!(mode.as_str(), "scroll" | "paged")
                }
                _ => false,
            };
            if !valid_mode {
                object.insert(
                    "readingMode".to_string(),
                    serde_json::Value::String("scroll".to_string()),
                );
            }
        }
        serde_json::from_value::<Self>(value)
            .unwrap_or_default()
            .normalized()
            .unwrap_or_default()
    }

    pub fn normalized(mut self) -> Result<Self, ReaderError> {
        if !(14..=32).contains(&self.font_size) {
            return Err(ReaderError::new(ErrorCode::InvalidInput, "settings")
                .with_detail("fontSize must be between 14 and 32"));
        }
        let line_height = self.line_height;
        if !(line_height == 1.5 || line_height == 1.75 || line_height == 2.0) {
            return Err(ReaderError::new(ErrorCode::InvalidInput, "settings")
                .with_detail("lineHeight must be 1.5, 1.75 or 2.0"));
        }
        if ![16, 24, 32].contains(&self.margin) {
            return Err(ReaderError::new(ErrorCode::InvalidInput, "settings")
                .with_detail("margin must be 16, 24 or 32"));
        }
        // Normalize -0.0 and numeric noise to canonical literals.
        self.line_height = if line_height == 1.5 {
            1.5
        } else if line_height == 1.75 {
            1.75
        } else {
            2.0
        };
        Ok(self)
    }
}

// ---------------------------------------------------------------------------
// Import and encoding preview
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportPhase {
    Picking,
    Copying,
    Checking,
    Preview,
    Indexing,
    Committing,
    Ready,
    Existing,
    Cancelled,
    Failed,
}

impl ImportPhase {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Ready | Self::Existing | Self::Cancelled | Self::Failed
        )
    }

    pub fn accepts_cancel(self) -> bool {
        matches!(
            self,
            Self::Picking | Self::Copying | Self::Checking | Self::Preview | Self::Indexing
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportSnapshot {
    pub job_id: String,
    pub event_no: u64,
    pub phase: ImportPhase,
    pub completed: u64,
    pub total: Option<u64>,
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ReaderError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<BookFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default)]
    pub encoding_candidates: Vec<String>,
    #[serde(default)]
    pub format_choices: Vec<BookFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSnippet {
    pub label: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextPreview {
    pub encoding: String,
    pub candidates: Vec<String>,
    pub snippets: Vec<PreviewSnippet>,
    pub format_choices: Vec<BookFormat>,
    pub note: Option<String>,
}

/// What the native picker reports after copying a single document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PickedDocument {
    pub cancelled: bool,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImageBinding {
    pub resource_id: String,
    pub width: u32,
    pub height: u32,
    pub mime: String,
}
