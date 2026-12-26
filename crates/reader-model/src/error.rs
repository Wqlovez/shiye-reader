use serde::{Deserialize, Serialize};
use std::fmt;

/// Stable error codes. The UI maps these to localized messages and actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    UnsupportedFormat,
    EmptyContent,
    SourceUnavailable,
    EncodingRequired,
    BrokenEpub,
    ProtectedContent,
    UnsupportedLayout,
    LimitExceeded,
    NoSpace,
    IndexCorrupt,
    SourceMissing,
    StaleSession,
    InvalidTarget,
    SaveFailed,
    Busy,
    Cancelled,
    ResourceUnavailable,
    NotFound,
    InvalidInput,
    Io,
    Internal,
}

impl ErrorCode {
    pub fn default_retryable(self) -> bool {
        matches!(
            self,
            Self::SourceUnavailable
                | Self::NoSpace
                | Self::SaveFailed
                | Self::ResourceUnavailable
                | Self::Io
                | Self::Internal
        )
    }
}

/// Error object crossing the command boundary.
///
/// `detail` must never contain a private path, a full file name, a digest or a
/// passage from the book. It may mention a chapter number or a resource limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderError {
    pub code: ErrorCode,
    pub phase: String,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ReaderError {
    pub fn new(code: ErrorCode, phase: impl Into<String>) -> Self {
        Self {
            code,
            phase: phase.into(),
            retryable: code.default_retryable(),
            action: None,
            detail: None,
        }
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn with_action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        if !detail.is_empty() {
            self.detail = Some(detail);
        }
        self
    }

    pub fn internal(phase: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, phase).with_detail(detail)
    }
}

impl fmt::Display for ReaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} ({})", self.code, self.phase)?;
        if let Some(detail) = &self.detail {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ReaderError {}

pub type ReaderResult<T> = Result<T, ReaderError>;
