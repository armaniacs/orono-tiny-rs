use std::path::PathBuf;

use thiserror::Error;

use crate::types::RuntimeKind;

/// Errors returned by [`crate::OronoOcr`] and configuration validation.
#[derive(Debug, Error)]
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

    /// Failed while downloading or caching model files.
    #[error("model download failed: {0}")]
    Download(String),

    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
