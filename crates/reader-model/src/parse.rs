use crate::content::Block;
use crate::{BookFormat, ErrorCode, ReaderError, ReaderResult};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    /// Canonical encoding label selected by the user or recorded earlier.
    pub encoding: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceKind {
    Epub,
    Inline,
    Attachment,
}

impl ResourceKind {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Epub => "epub",
            Self::Inline => "inline",
            Self::Attachment => "attachment",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedResource {
    pub resource_id: String,
    pub kind: ResourceKind,
    pub ref_key: String,
    pub mime: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Validated image bytes. `None` marks a Markdown local attachment that
    /// has not been supplied yet.
    #[serde(skip)]
    pub data: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSource {
    pub source_key: String,
    pub occurrence: u32,
    pub is_main: bool,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TocDraft {
    pub depth: u32,
    pub title: String,
    pub source_key: String,
    pub occurrence: u32,
    pub fragment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetDraft {
    pub source_key: String,
    pub occurrence: u32,
    pub fragment: String,
    pub block_no: u32,
    pub offset_utf16: u32,
}

#[derive(Debug, Clone)]
pub struct CoverImage {
    pub data: Vec<u8>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

/// Output of a format adapter after validation. Block numbers are contiguous
/// across all sources, starting at zero.
#[derive(Debug, Clone)]
pub struct ParsedBook {
    pub title: String,
    pub author: Option<String>,
    pub language: Option<String>,
    pub encoding: Option<String>,
    pub sources: Vec<ParsedSource>,
    pub toc: Vec<TocDraft>,
    pub targets: Vec<TargetDraft>,
    pub resources: Vec<ParsedResource>,
    pub cover: Option<CoverImage>,
    pub warnings: Vec<String>,
}

impl ParsedBook {
    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.sources.iter().flat_map(|source| source.blocks.iter())
    }

    pub fn block_count(&self) -> usize {
        self.sources.iter().map(|source| source.blocks.len()).sum()
    }

    pub fn main_block_count(&self) -> usize {
        self.sources
            .iter()
            .filter(|source| source.is_main)
            .map(|source| source.blocks.len())
            .sum()
    }

    pub fn source_index(&self, source_key: &str, occurrence: u32) -> Option<usize> {
        self.sources
            .iter()
            .position(|source| source.source_key == source_key && source.occurrence == occurrence)
    }

    /// Target IDs use the source ordinal that the writer will assign. Keeping
    /// them deterministic means parsers can resolve links before writing.
    pub fn target_id_for(source_key: &str, occurrence: u32, fragment: &str) -> String {
        format!("{occurrence}:{source_key}#{fragment}")
    }

    pub fn validate(&self) -> ReaderResult<()> {
        let mut expected = 0u32;
        let mut block_sources: HashMap<u32, (String, u32, bool)> = HashMap::new();
        let mut source_keys = HashSet::new();
        for source in &self.sources {
            if !source_keys.insert((source.source_key.clone(), source.occurrence)) {
                return Err(ReaderError::internal(
                    "validate",
                    "duplicate source key and occurrence",
                ));
            }
            for block in &source.blocks {
                if block.no != expected {
                    return Err(ReaderError::internal(
                        "validate",
                        "block numbers must be contiguous",
                    ));
                }
                expected += 1;
                block_sources.insert(
                    block.no,
                    (source.source_key.clone(), source.occurrence, source.is_main),
                );
            }
        }
        if expected == 0 {
            return Err(ReaderError::new(ErrorCode::EmptyContent, "validate"));
        }
        let mut target_keys = HashSet::new();
        let mut resources = HashSet::new();
        for resource in &self.resources {
            if !resources.insert(resource.resource_id.as_str()) {
                return Err(ReaderError::internal("validate", "duplicate resource id"));
            }
        }
        for target in &self.targets {
            let Some(&(ref key, occurrence, _)) = block_sources.get(&target.block_no) else {
                return Err(ReaderError::internal(
                    "validate",
                    "target points at missing block",
                ));
            };
            if key != &target.source_key || occurrence != target.occurrence {
                return Err(ReaderError::internal("validate", "target source mismatch"));
            }
            if !target_keys.insert((
                target.source_key.as_str(),
                target.occurrence,
                target.fragment.as_str(),
            )) {
                return Err(ReaderError::internal("validate", "duplicate target"));
            }
        }
        for entry in &self.toc {
            if !target_keys.contains(&(
                entry.source_key.as_str(),
                entry.occurrence,
                entry.fragment.as_str(),
            )) {
                return Err(ReaderError::internal(
                    "validate",
                    "toc points at missing target",
                ));
            }
        }
        Ok(())
    }
}

/// Formats a canonical key used inside parser-only internal link markers.
pub fn target_ref_key(source_key: &str, occurrence: u32, fragment: &str) -> String {
    format!("{occurrence}\u{1f}{source_key}\u{1f}{fragment}")
}

/// Parses a parser-only canonical link key.
pub fn parse_target_ref_key(key: &str) -> Option<(u32, &str, &str)> {
    let mut parts = key.splitn(3, '\u{1f}');
    let occurrence = parts.next()?.parse().ok()?;
    let source_key = parts.next()?;
    let fragment = parts.next()?;
    Some((occurrence, source_key, fragment))
}

/// Returns a supported format hint for an arbitrary name. Kept here so both
/// the native and UI layers share the same extension policy.
pub fn format_hint_from_name(name: &str) -> Option<BookFormat> {
    BookFormat::from_file_name(name)
}
