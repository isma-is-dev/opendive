//! Visual perception for OpenCode Companion.
//!
//! This crate is deliberately tiered: the cheapest, most deterministic work
//! happens first and no screenshot is ever persisted.
//!
//! - [`diff`]: tile-hash frame signatures and region extraction.
//! - [`store`]: the latest observation token and freshness checks. Only a
//!   token and frame geometry are kept, never pixels.
//! - [`ocr`]: OCR adapters (Tesseract CLI, Windows OCR, mock) plus PNG
//!   encoding shared with grounding.
//! - [`grounding`]: a vision-model grounding adapter speaking the
//!   OpenAI-compatible chat-completions protocol, with an OCR short-circuit.
//! - [`engine`]: a bounded continuous perception loop that adapts its polling
//!   interval, publishes `ScreenChanged` events only on real changes and backs
//!   off on capture errors.

pub mod diff;
pub mod engine;
pub mod grounding;
pub mod ocr;
pub mod store;

#[cfg(test)]
mod test_support;

pub use diff::{hamming_distance, DiffResult, FrameDiffConfig, FrameDiffer, FrameSignature};
pub use engine::{
    FrameSource, PerceptionConfig, PerceptionEngine, PerceptionMetrics, PerceptionSnapshot,
    PlatformFrameSource,
};
pub use grounding::{
    locate_with_ocr, GroundingBox, GroundingEngine, OpenAiCompatibleGrounder,
};
pub use ocr::{
    encode_png, MockOcr, OcrBlock, OcrEngine, OcrResult, TesseractCliOcr, WindowsOcr,
};
pub use store::{ObservationStore, StoredObservation};

use thiserror::Error;

/// Errors raised by perception adapters and the perception engine.
///
/// Platform failures keep their human-readable cause but are flattened into
/// [`PerceptionError::Backend`] so this crate does not leak platform-specific
/// error types into the runtime.
#[derive(Debug, Error)]
pub enum PerceptionError {
    /// A capture or platform operation failed.
    #[error("perception backend error: {0}")]
    Backend(String),
    /// The requested capability is not available on this platform or setup.
    #[error("perception capability unsupported: {0}")]
    Unsupported(String),
    /// The caller supplied malformed data (frame buffer, config, URL, ...).
    #[error("invalid perception input: {0}")]
    InvalidInput(String),
    /// An adapter exceeded its deadline.
    #[error("perception operation timed out: {0}")]
    Timeout(String),
    /// Local I/O failed (socket, temp file, process spawn, ...).
    #[error("perception i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// The HTTP endpoint returned an error or an unreadable response.
    #[error("perception http error: {0}")]
    Http(String),
    /// A JSON payload could not be encoded or decoded.
    #[error("perception json error: {0}")]
    Json(#[from] serde_json::Error),
    /// OCR failed or produced an unusable result.
    #[error("ocr error: {0}")]
    Ocr(String),
    /// Visual grounding failed or produced an unusable result.
    #[error("grounding error: {0}")]
    Grounding(String),
}
