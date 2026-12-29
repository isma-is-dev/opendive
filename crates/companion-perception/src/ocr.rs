//! OCR adapters and PNG encoding.
//!
//! OCR is the second perception tier: it is slower and fuzzier than the
//! accessibility tree, but it works on custom-drawn UIs. Screenshots are
//! written to a short-lived temporary file only because the external tools
//! require a path; nothing is persisted and the temp file is deleted on drop.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use companion_protocol::{Rect, ScreenFrame};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::PerceptionError;

/// One OCR word with its screen-space rectangle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrBlock {
    /// Recognised text.
    pub text: String,
    /// Bounding box in screen coordinates (frame origin included).
    pub rect: Rect,
    /// Engine confidence in `0.0..=1.0`, when the engine reports one.
    pub confidence: Option<f32>,
}

/// Result of one OCR pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrResult {
    /// Full text, words joined per line and lines joined with `\n`.
    pub text: String,
    /// Word-level blocks (empty when the engine only returned plain text).
    pub blocks: Vec<OcrBlock>,
    /// Human-readable engine name, e.g. `"tesseract"`.
    pub engine: String,
    /// Wall-clock duration of the pass.
    pub duration_ms: u64,
}

/// Pluggable OCR backend. Implementations must be safe to call concurrently.
#[async_trait]
pub trait OcrEngine: Send + Sync {
    /// Stable short name used in logs and capability reports.
    fn name(&self) -> &str;
    /// Recognise text in `frame`.
    async fn recognize(&self, frame: &ScreenFrame) -> Result<OcrResult, PerceptionError>;
}

/// Encode a frame as PNG. Fails when the buffer does not match the declared
/// dimensions instead of silently reading out of bounds.
pub fn encode_png(frame: &ScreenFrame) -> Result<Vec<u8>, PerceptionError> {
    if frame.width == 0 || frame.height == 0 {
        return Err(PerceptionError::InvalidInput(
            "cannot encode a zero-sized frame".into(),
        ));
    }
    let expected = frame.width as usize * frame.height as usize * 4;
    if frame.rgba.len() < expected {
        return Err(PerceptionError::InvalidInput(format!(
            "frame buffer is {} bytes but {}x{} RGBA needs {}",
            frame.rgba.len(),
            frame.width,
            frame.height,
            expected
        )));
    }
    let image =
        image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba[..expected].to_vec())
            .ok_or_else(|| PerceptionError::InvalidInput("invalid frame dimensions".into()))?;
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|err| PerceptionError::Backend(format!("png encoding failed: {err}")))?;
    Ok(out.into_inner())
}

/// Parsed Tesseract TSV output.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTsv {
    /// Words joined per text line.
    pub text: String,
    /// Word-level blocks with origin-adjusted rectangles.
    pub blocks: Vec<OcrBlock>,
}

/// Parse Tesseract TSV (`--psm 6 tsv`): keep level-5 word rows with text and a
/// non-negative confidence, join words into lines and offset rectangles by the
/// frame origin. Malformed rows are skipped, never panicking.
pub fn parse_tsv(tsv: &str, origin: (i32, i32)) -> ParsedTsv {
    fn flush(lines: &mut Vec<String>, words: &mut Vec<String>) {
        if !words.is_empty() {
            lines.push(words.join(" "));
            words.clear();
        }
    }

    let mut blocks = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut current_key: Option<(u32, u32, u32)> = None;
    let mut current_words: Vec<String> = Vec::new();

    for line in tsv.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 12 || fields[0].trim() == "level" {
            continue;
        }
        let Ok(level) = fields[0].trim().parse::<u32>() else {
            continue;
        };
        if level != 5 {
            continue;
        }
        let block = fields[2].trim().parse::<u32>().unwrap_or(0);
        let par = fields[3].trim().parse::<u32>().unwrap_or(0);
        let line_num = fields[4].trim().parse::<u32>().unwrap_or(0);
        let left = fields[6].trim().parse::<i32>().unwrap_or(0);
        let top = fields[7].trim().parse::<i32>().unwrap_or(0);
        let width = fields[8].trim().parse::<i32>().unwrap_or(0);
        let height = fields[9].trim().parse::<i32>().unwrap_or(0);
        let confidence = fields[10].trim().parse::<f32>().unwrap_or(-1.0);
        let text = fields[11..].join("\t");
        let text = text.trim();
        if text.is_empty() || confidence < 0.0 {
            continue;
        }
        let key = (block, par, line_num);
        if current_key != Some(key) {
            flush(&mut lines, &mut current_words);
            current_key = Some(key);
        }
        current_words.push(text.to_string());
        blocks.push(OcrBlock {
            text: text.to_string(),
            rect: Rect::new(origin.0 + left, origin.1 + top, width, height),
            confidence: Some((confidence / 100.0).clamp(0.0, 1.0)),
        });
    }
    flush(&mut lines, &mut current_words);
    ParsedTsv {
        text: lines.join("\n"),
        blocks,
    }
}

/// Tesseract command-line OCR adapter.
#[derive(Debug, Clone)]
pub struct TesseractCliOcr {
    language: String,
    binary: Option<PathBuf>,
    timeout: Duration,
}

impl TesseractCliOcr {
    /// `language` defaults to `eng` when `None` or blank.
    pub fn new(language: Option<String>) -> Self {
        Self {
            language: language
                .filter(|language| !language.trim().is_empty())
                .unwrap_or_else(|| "eng".to_string()),
            binary: None,
            timeout: Duration::from_secs(20),
        }
    }

    /// Use an explicit binary instead of searching `PATH`.
    pub fn with_binary(mut self, binary: impl Into<PathBuf>) -> Self {
        self.binary = Some(binary.into());
        self
    }

    /// Override the per-invocation deadline (20 s by default).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Locate `tesseract` on `PATH` without an external crate. On Windows only
    /// `tesseract.exe` is considered.
    pub fn detect() -> Option<PathBuf> {
        let path_var = std::env::var_os("PATH")?;
        for directory in std::env::split_paths(&path_var) {
            let candidate = if cfg!(windows) {
                directory.join("tesseract.exe")
            } else {
                directory.join("tesseract")
            };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn resolve_binary(&self) -> Result<PathBuf, PerceptionError> {
        match self.binary.clone().or_else(Self::detect) {
            Some(path) if path.is_file() => Ok(path),
            Some(path) => Err(PerceptionError::Unsupported(format!(
                "tesseract binary not found at {}",
                path.display()
            ))),
            None => Err(PerceptionError::Unsupported(
                "tesseract executable not found on PATH; install Tesseract OCR to enable OCR"
                    .into(),
            )),
        }
    }

    async fn run(
        &self,
        binary: &Path,
        image: &Path,
        tsv: bool,
    ) -> Result<std::process::Output, PerceptionError> {
        let mut command = Command::new(binary);
        command
            .arg(image)
            .arg("stdout")
            .arg("-l")
            .arg(&self.language)
            .arg("--psm")
            .arg("6");
        if tsv {
            command.arg("tsv");
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        match tokio::time::timeout(self.timeout, command.output()).await {
            Ok(output) => output.map_err(PerceptionError::from),
            Err(_) => Err(PerceptionError::Timeout(format!(
                "tesseract did not finish within {} ms",
                self.timeout.as_millis()
            ))),
        }
    }
}

#[async_trait]
impl OcrEngine for TesseractCliOcr {
    fn name(&self) -> &str {
        "tesseract"
    }

    async fn recognize(&self, frame: &ScreenFrame) -> Result<OcrResult, PerceptionError> {
        let started = Instant::now();
        let binary = self.resolve_binary()?;
        let png = encode_png(frame)?;
        let temp = tempfile::Builder::new()
            .prefix("companion-ocr-")
            .suffix(".png")
            .tempfile()
            .map_err(PerceptionError::from)?;
        std::fs::write(temp.path(), &png)?;
        let origin = (frame.origin_x, frame.origin_y);

        let tsv_output = self.run(&binary, temp.path(), true).await?;
        if tsv_output.status.success() {
            let stdout = String::from_utf8_lossy(&tsv_output.stdout);
            let parsed = parse_tsv(&stdout, origin);
            if !parsed.blocks.is_empty() || !parsed.text.is_empty() {
                return Ok(OcrResult {
                    text: parsed.text,
                    blocks: parsed.blocks,
                    engine: self.name().to_string(),
                    duration_ms: started.elapsed().as_millis() as u64,
                });
            }
        }

        // Older tesseract builds may not emit TSV; retry with plain stdout.
        let plain = self.run(&binary, temp.path(), false).await?;
        if !plain.status.success() {
            let stderr = String::from_utf8_lossy(&plain.stderr);
            return Err(PerceptionError::Ocr(format!(
                "tesseract failed: {}",
                stderr.trim()
            )));
        }
        let text = String::from_utf8_lossy(&plain.stdout).trim().to_string();
        Ok(OcrResult {
            text,
            blocks: Vec::new(),
            engine: self.name().to_string(),
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Windows built-in OCR adapter (WinRT `Windows.Media.Ocr`).
///
/// Uses the OCR language pack installed for the current user. The frame is
/// encoded as a short-lived temporary PNG (deleted on drop), decoded with
/// `BitmapDecoder` and recognized with `OcrEngine`; word rectangles are
/// offset by the frame origin to screen coordinates. Runs on a blocking task
/// because the WinRT async calls are awaited synchronously inside the worker.
/// On non-Windows targets it reports [`PerceptionError::Unsupported`].
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsOcr;

impl WindowsOcr {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(target_os = "windows")]
fn recognize_windows_frame(frame: &ScreenFrame) -> Result<(String, Vec<OcrBlock>), String> {
    use windows::core::HSTRING;
    use windows::Graphics::Imaging::BitmapDecoder;
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::{FileAccessMode, StorageFile};

    let png = encode_png(frame).map_err(|e| e.to_string())?;
    let temp = tempfile::Builder::new()
        .prefix("companion-winocr-")
        .suffix(".png")
        .tempfile()
        .map_err(|e| format!("could not create a temporary PNG: {e}"))?;
    std::fs::write(temp.path(), &png)
        .map_err(|e| format!("could not write the temporary PNG: {e}"))?;
    let path_h = HSTRING::from(temp.path().to_string_lossy().as_ref());
    let file = StorageFile::GetFileFromPathAsync(&path_h)
        .map_err(|e| format!("Windows OCR could not open the frame: {e}"))?
        .get()
        .map_err(|e| format!("Windows OCR could not open the frame: {e}"))?;
    let stream = file
        .OpenAsync(FileAccessMode::Read)
        .map_err(|e| format!("Windows OCR could not read the frame: {e}"))?
        .get()
        .map_err(|e| format!("Windows OCR could not read the frame: {e}"))?;
    let decoder = BitmapDecoder::CreateAsync(&stream)
        .map_err(|e| format!("Windows OCR could not decode the frame: {e}"))?
        .get()
        .map_err(|e| format!("Windows OCR could not decode the frame: {e}"))?;
    let bitmap = decoder
        .GetSoftwareBitmapAsync()
        .map_err(|e| format!("Windows OCR could not prepare the bitmap: {e}"))?
        .get()
        .map_err(|e| format!("Windows OCR could not prepare the bitmap: {e}"))?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|e| format!("Windows OCR is not available (no OCR language pack?): {e}"))?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("Windows OCR failed: {e}"))?
        .get()
        .map_err(|e| format!("Windows OCR failed: {e}"))?;
    let mut lines_text: Vec<String> = Vec::new();
    let mut blocks = Vec::new();
    let lines = result
        .Lines()
        .map_err(|e| format!("Windows OCR could not read lines: {e}"))?;
    for line in &lines {
        let text = line
            .Text()
            .map_err(|e| format!("Windows OCR could not read line text: {e}"))?
            .to_string();
        if !text.trim().is_empty() {
            lines_text.push(text);
        }
        let words = line
            .Words()
            .map_err(|e| format!("Windows OCR could not read words: {e}"))?;
        for word in &words {
            let word_text = word
                .Text()
                .map_err(|e| format!("Windows OCR could not read word text: {e}"))?
                .to_string();
            let rect = word
                .BoundingRect()
                .map_err(|e| format!("Windows OCR could not read word bounds: {e}"))?;
            blocks.push(OcrBlock {
                text: word_text,
                rect: Rect::new(
                    frame.origin_x + rect.X.round() as i32,
                    frame.origin_y + rect.Y.round() as i32,
                    rect.Width.round().max(1.0) as i32,
                    rect.Height.round().max(1.0) as i32,
                ),
                confidence: None,
            });
        }
    }
    drop(temp);
    Ok((lines_text.join("\n"), blocks))
}

#[async_trait]
impl OcrEngine for WindowsOcr {
    fn name(&self) -> &str {
        "windows-ocr"
    }

    #[cfg(not(target_os = "windows"))]
    async fn recognize(&self, _frame: &ScreenFrame) -> Result<OcrResult, PerceptionError> {
        Err(PerceptionError::Unsupported(
            "Windows.Media.Ocr is only available on Windows; use TesseractCliOcr".into(),
        ))
    }

    #[cfg(target_os = "windows")]
    async fn recognize(&self, frame: &ScreenFrame) -> Result<OcrResult, PerceptionError> {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = frame;
            Err(PerceptionError::Unsupported(
                "Windows.Media.Ocr is only available on Windows; use TesseractCliOcr".into(),
            ))
        }
        #[cfg(target_os = "windows")]
        {
            let started = Instant::now();
            let frame = frame.clone();
            let (text, blocks) =
                tokio::task::spawn_blocking(move || recognize_windows_frame(&frame))
                    .await
                    .map_err(|e| PerceptionError::Backend(format!("Windows OCR task failed: {e}")))?
                    .map_err(PerceptionError::Backend)?;
            Ok(OcrResult {
                text,
                blocks,
                engine: "windows-ocr".into(),
                duration_ms: started.elapsed().as_millis() as u64,
            })
        }
    }
}

/// Deterministic OCR double for tests and offline demos: returns the same
/// canned result for every frame.
#[derive(Debug, Clone)]
pub struct MockOcr {
    result: OcrResult,
}

impl MockOcr {
    pub fn new(result: OcrResult) -> Self {
        Self { result }
    }

    /// Convenience constructor for a text-only result.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self::new(OcrResult {
            text: text.into(),
            blocks: Vec::new(),
            engine: "mock".into(),
            duration_ms: 0,
        })
    }

    /// Convenience constructor with pre-built word blocks.
    pub fn from_blocks(text: impl Into<String>, blocks: Vec<OcrBlock>) -> Self {
        Self::new(OcrResult {
            text: text.into(),
            blocks,
            engine: "mock".into(),
            duration_ms: 0,
        })
    }
}

#[async_trait]
impl OcrEngine for MockOcr {
    fn name(&self) -> &str {
        "mock"
    }

    async fn recognize(&self, _frame: &ScreenFrame) -> Result<OcrResult, PerceptionError> {
        Ok(self.result.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;

    const SAMPLE_TSV: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t128\t96\t-1\t
5\t1\t1\t1\t1\t1\t10\t20\t30\t12\t96.5\tHello
5\t1\t1\t1\t1\t2\t45\t20\t40\t12\t90\tworld
5\t1\t2\t1\t1\t1\t10\t40\t20\t10\t-1\t
5\t1\t2\t1\t2\t1\t10\t60\t25\t10\t88\tSecond
";

    #[test]
    fn parse_tsv_keeps_words_and_joins_lines() {
        let parsed = parse_tsv(SAMPLE_TSV, (0, 0));
        assert_eq!(parsed.text, "Hello world\nSecond");
        assert_eq!(parsed.blocks.len(), 3);
        assert_eq!(parsed.blocks[0].text, "Hello");
        assert_eq!(parsed.blocks[0].rect, Rect::new(10, 20, 30, 12));
        assert_eq!(parsed.blocks[1].text, "world");
        assert_eq!(parsed.blocks[2].text, "Second");
        let confidence = parsed.blocks[0].confidence.expect("confidence");
        assert!((confidence - 0.965).abs() < 1e-3);
    }

    #[test]
    fn parse_tsv_offsets_by_origin_and_skips_garbage() {
        let parsed = parse_tsv(SAMPLE_TSV, (5, 7));
        assert_eq!(parsed.blocks[0].rect, Rect::new(15, 27, 30, 12));
        assert!(parse_tsv("not a tsv\n5\tbroken", (0, 0)).blocks.is_empty());
    }

    #[test]
    fn encode_png_roundtrips_frame_geometry() {
        let frame = test_support::frame(8, 6);
        let png = encode_png(&frame).expect("png");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        let decoded = image::load_from_memory(&png).expect("decode");
        assert_eq!(decoded.width(), 8);
        assert_eq!(decoded.height(), 6);
    }

    #[test]
    fn encode_png_rejects_short_buffers() {
        let mut frame = test_support::frame(8, 6);
        frame.rgba.truncate(10);
        match encode_png(&frame) {
            Err(PerceptionError::InvalidInput(_)) => {}
            other => panic!("expected invalid input, got {other:?}"),
        }
    }

    #[test]
    fn detect_never_panics() {
        // May be Some or None depending on the machine; just exercise the lookup.
        let _ = TesseractCliOcr::detect();
    }

    #[tokio::test]
    async fn missing_tesseract_binary_is_unsupported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ocr = TesseractCliOcr::new(None).with_binary(dir.path().join("does-not-exist"));
        let frame = test_support::frame(4, 4);
        match ocr.recognize(&frame).await {
            Err(PerceptionError::Unsupported(message)) => {
                assert!(message.contains("tesseract"));
            }
            other => panic!("expected unsupported, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn windows_ocr_handles_a_blank_frame() {
        let ocr = WindowsOcr::new();
        assert_eq!(ocr.name(), "windows-ocr");
        let frame = test_support::frame(4, 4);
        match ocr.recognize(&frame).await {
            Ok(result) => {
                assert_eq!(result.engine, "windows-ocr");
                assert!(result.text.trim().is_empty());
            }
            // Real Windows OCR on a blank tiny frame may report a decoder or
            // language-pack error; both are honest failures, never success
            // with invented text. On non-Windows targets it must be Unsupported.
            Err(PerceptionError::Backend(_)) if cfg!(target_os = "windows") => {}
            Err(PerceptionError::Unsupported(_)) if !cfg!(target_os = "windows") => {}
            other => panic!("unexpected Windows OCR result: {other:?}"),
        }
    }

    #[tokio::test]
    async fn mock_ocr_returns_its_fixed_result() {
        let ocr = MockOcr::from_blocks(
            "Save",
            vec![OcrBlock {
                text: "Save".into(),
                rect: Rect::new(1, 2, 3, 4),
                confidence: Some(0.5),
            }],
        );
        assert_eq!(ocr.name(), "mock");
        let result = ocr
            .recognize(&test_support::frame(4, 4))
            .await
            .expect("mock");
        assert_eq!(result.text, "Save");
        assert_eq!(result.blocks.len(), 1);
    }
}
