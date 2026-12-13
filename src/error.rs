use std::path::PathBuf;

use thiserror::Error;

use crate::types::RuntimeKind;

/// Errors returned by [`crate::OronoOcr`] and configuration validation.
///
/// New variants may be added in minor releases; match with a wildcard arm.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OronoError {
    /// Configuration parameters failed validation.
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    /// A required model or vocabulary file was not found on disk.
    #[error("missing required model file: {0}")]
    MissingModelFile(PathBuf),

    /// A model or vocabulary file did not match its expected SHA-256 digest.
    #[error("SHA-256 mismatch for {file}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        /// File name or logical role that failed verification.
        file: String,
        /// Expected lowercase hexadecimal SHA-256 digest.
        expected: String,
        /// Actual computed lowercase hexadecimal SHA-256 digest.
        actual: String,
    },

    /// The `vocab.json` file failed structure or length validation.
    #[error("invalid vocabulary: {0}")]
    InvalidVocab(String),

    /// A model file is structurally unusable (for example empty), detected before any
    /// inference backend is involved.
    #[error("invalid model file {file}: {reason}")]
    ModelFormat {
        /// File name that failed the structural check.
        file: String,
        /// Why the file was rejected.
        reason: String,
    },

    /// Requested inference runtime is not enabled in this build.
    #[error("inference runtime {0:?} is not enabled in this build")]
    UnsupportedRuntime(RuntimeKind),

    /// Failed to initialize an ONNX inference backend.
    #[error("backend initialization failed: {0}")]
    BackendInit(String),

    /// Failed while running model inference.
    #[error("inference execution failed: {0}")]
    Inference(String),

    /// Model output tensor dimensions did not match the Orono Tiny contract.
    #[error("unexpected output tensor shape: expected {expected}, got {actual}")]
    UnexpectedOutputShape {
        /// Human-readable expected shape description.
        expected: String,
        /// Human-readable actual shape description.
        actual: String,
    },

    /// The input image exceeds the supported side length or pixel count.
    #[error(
        "input image {width}x{height} exceeds the supported limit \
         (max side {max_side} px, max {max_pixels} pixels)"
    )]
    InputTooLarge {
        /// Image width in pixels.
        width: u32,
        /// Image height in pixels.
        height: u32,
        /// Maximum accepted length of either side in pixels.
        max_side: u32,
        /// Maximum accepted `width * height`.
        max_pixels: u64,
    },

    /// The input would require more transient memory than the internal budget allows.
    #[error("input exceeds the memory budget: {0}")]
    BudgetExceeded(String),

    /// Failed while downloading or caching model files.
    #[error("model download failed: {0}")]
    Download(String),

    /// Filesystem I/O error with the failing operation and path.
    #[error("I/O error while {operation} `{}`: {source}", path.display())]
    Io {
        /// Short description of the failed operation (for example `reading model file`).
        operation: &'static str,
        /// Path the operation was applied to.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}

impl OronoError {
    #[cfg_attr(not(feature = "download"), allow(dead_code))]
    pub(crate) fn io(
        operation: &'static str,
        path: impl Into<PathBuf>,
        source: std::io::Error,
    ) -> Self {
        Self::Io {
            operation,
            path: path.into(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_error_display_contains_operation_and_path() {
        let err = OronoError::io(
            "reading model file",
            "/tmp/x/model.onnx",
            std::io::Error::other("boom"),
        );
        let msg = err.to_string();
        assert!(msg.contains("reading model file"));
        assert!(msg.contains("/tmp/x/model.onnx"));
        assert!(msg.contains("boom"));
        assert!(std::error::Error::source(&err).is_some());
    }
}
