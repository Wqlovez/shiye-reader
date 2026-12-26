//! Shared, dependency-light domain types for the reader.
//!
//! The native crates and the WebAssembly UI both compile this crate. It must
//! never depend on a platform, a database, a DOM or an async runtime.

pub mod api;
pub mod content;
pub mod error;
pub mod parse;

pub use api::*;
pub use content::*;
pub use error::*;
pub use parse::*;

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// The three formats supported by the first release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BookFormat {
    Md,
    Txt,
    Epub,
}

impl BookFormat {
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            "md" | "markdown" => Some(Self::Md),
            "txt" => Some(Self::Txt),
            "epub" => Some(Self::Epub),
            _ => None,
        }
    }

    pub fn from_file_name(name: &str) -> Option<Self> {
        let extension = std::path::Path::new(name).extension()?.to_str()?;
        Self::from_extension(extension)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Md => "md",
            Self::Txt => "txt",
            Self::Epub => "epub",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Md => "MD",
            Self::Txt => "TXT",
            Self::Epub => "EPUB",
        }
    }

    pub fn max_source_bytes(self) -> u64 {
        match self {
            Self::Md => 8 * 1024 * 1024,
            Self::Txt => 100 * 1024 * 1024,
            Self::Epub => 200 * 1024 * 1024,
        }
    }
}

impl fmt::Display for BookFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BookFormat {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Ok(Self::Md),
            "txt" | "text" => Ok(Self::Txt),
            "epub" => Ok(Self::Epub),
            _ => Err(()),
        }
    }
}

/// Returns the original display name without any directory component.
///
/// This is only used as a title fallback and for display in the import
/// snapshot; it is never joined to a filesystem path.
pub fn display_file_name(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let last = normalized.rsplit('/').next().unwrap_or(raw).trim();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control() && *c != '\u{202e}' && *c != '\u{202d}')
        .take(180)
        .collect();
    if cleaned.is_empty() {
        "未命名文件".to_string()
    } else {
        cleaned
    }
}

pub fn title_from_file_name(name: &str) -> String {
    let display = display_file_name(name);
    let stem = std::path::Path::new(&display)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(&display)
        .trim();
    if stem.is_empty() {
        "未命名".to_string()
    } else {
        stem.chars().take(120).collect()
    }
}

/// Stable validation-friendly book format used in the UI and database checks.
pub fn is_uuid_like(value: &str) -> bool {
    uuid_like(value)
}

fn uuid_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            if *byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}
