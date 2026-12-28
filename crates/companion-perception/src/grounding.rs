//! Visual grounding adapters.
//!
//! Grounding asks a vision-language model *where* an element is. The adapter
//! speaks the OpenAI-compatible chat-completions protocol, so it works with
//! Ollama (`http://127.0.0.1:11434/v1`), llama.cpp's `llama-server` and hosted
//! compatible endpoints. Only plain `http://` is supported: this crate
//! deliberately pulls in no TLS stack.
//!
//! [`locate_with_ocr`] prefers cheap OCR text matching and only calls the
//! (slow, expensive) grounding model when OCR cannot satisfy the instruction.

use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use companion_protocol::{Rect, ScreenFrame};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ocr::{encode_png, OcrEngine};
use crate::PerceptionError;

const HTTP_TIMEOUT: Duration = Duration::from_secs(60);

const SYSTEM_PROMPT: &str = "You are a visual grounding engine for a desktop screenshot. \
Locate the UI element the user describes. Answer with ONLY a JSON array (no prose, no markdown) \
of objects with the keys label, x, y, width, height and confidence. \
x/y/width/height are pixel coordinates in the provided image with (0,0) at the top-left. \
Return [] when nothing matches.";

/// A located UI element.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroundingBox {
    /// Human-readable label for the element.
    pub label: String,
    /// Bounding box in screen coordinates (frame origin included).
    pub rect: Rect,
    /// Model confidence in `0.0..=1.0`, when reported.
    pub confidence: Option<f32>,
}

/// Pluggable visual grounding backend.
#[async_trait]
pub trait GroundingEngine: Send + Sync {
    /// Stable short name used in logs and capability reports.
    fn name(&self) -> &str;
    /// Locate the element described by `instruction` in `frame`.
    async fn locate(
        &self,
        frame: &ScreenFrame,
        instruction: &str,
    ) -> Result<Vec<GroundingBox>, PerceptionError>;
}

/// Grounding adapter for OpenAI-compatible `/chat/completions` endpoints that
/// accept image content (Ollama, llama.cpp server, compatible gateways).
#[derive(Debug, Clone)]
pub struct OpenAiCompatibleGrounder {
    base_url: String,
    api_key: Option<String>,
    model: String,
}

impl OpenAiCompatibleGrounder {
    /// `base_url` is the API root, e.g. `http://127.0.0.1:11434/v1`.
    pub fn new(base_url: String, api_key: Option<String>, model: String) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            model,
        }
    }

    fn completions_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }
}

#[async_trait]
impl GroundingEngine for OpenAiCompatibleGrounder {
    fn name(&self) -> &str {
        "openai-compatible-grounder"
    }

    async fn locate(
        &self,
        frame: &ScreenFrame,
        instruction: &str,
    ) -> Result<Vec<GroundingBox>, PerceptionError> {
        let instruction = instruction.trim();
        if instruction.is_empty() {
            return Err(PerceptionError::InvalidInput(
                "grounding instruction is empty".into(),
            ));
        }
        let png = encode_png(frame)?;
        let image = base64::engine::general_purpose::STANDARD.encode(png);
        let body = json!({
            "model": self.model,
            "temperature": 0,
            "stream": false,
            "messages": [
                { "role": "system", "content": SYSTEM_PROMPT },
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "text",
                            "text": format!("{instruction}\nImage size: {}x{} pixels.", frame.width, frame.height)
                        },
                        {
                            "type": "image_url",
                            "image_url": { "url": format!("data:image/png;base64,{image}") }
                        }
                    ]
                }
            ]
        });
        let response =
            http_post_json(&self.completions_url(), self.api_key.as_deref(), &body).await?;
        let content = extract_message_content(&response)?;
        parse_boxes(
            &content,
            (frame.origin_x, frame.origin_y),
            (frame.width, frame.height),
        )
    }
}

/// Local-only point grounding for an independently installed Echo Vision 1
/// llama-server instance. Unlike generic box models, the checkpoint answers on
/// a 000..999 grid. This returns a one-pixel marker, not a measured element box.
/// No input injection or automatic click is performed.
#[derive(Debug, Clone)]
pub struct EchoVisionGrounder {
    port: u16,
    model: String,
}

impl EchoVisionGrounder {
    /// The caller explicitly selects a local port and model alias. A literal
    /// loopback address prevents remote screenshot transmission or DNS lookup.
    pub fn new(port: u16, model: String) -> Result<Self, PerceptionError> {
        if port == 0 || model.trim().is_empty() {
            return Err(PerceptionError::InvalidInput(
                "local vision requires a nonzero port and model alias".into(),
            ));
        }
        Ok(Self { port, model })
    }
}

#[async_trait]
impl GroundingEngine for EchoVisionGrounder {
    fn name(&self) -> &str {
        "echo-vision-local"
    }

    async fn locate(
        &self,
        frame: &ScreenFrame,
        instruction: &str,
    ) -> Result<Vec<GroundingBox>, PerceptionError> {
        let instruction = instruction.trim();
        if instruction.is_empty() || instruction.len() > 1024 {
            return Err(PerceptionError::InvalidInput(
                "grounding instruction must contain 1..1024 bytes".into(),
            ));
        }
        // Keep the frame in memory. PNG is lossless and already supported
        // by the existing OpenAI-compatible image transport.
        if frame.width == 0
            || frame.height == 0
            || frame.width > 8192
            || frame.height > 8192
            || u64::from(frame.width) * u64::from(frame.height) > 16 * 1024 * 1024
        {
            return Err(PerceptionError::InvalidInput(
                "unsupported local vision frame dimensions".into(),
            ));
        }
        let png = encode_png(frame)?;
        let image = base64::engine::general_purpose::STANDARD.encode(png);
        let body = json!({
            "model": self.model,
            "temperature": 0,
            "stream": false,
            "max_tokens": 16,
            "chat_template_kwargs": { "enable_thinking": false },
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{image}") } },
                    { "type": "text", "text": format!("Click point for: {instruction}") }
                ]
            }]
        });
        let response = http_post_json(
            &format!("http://127.0.0.1:{}/v1/chat/completions", self.port),
            None,
            &body,
        )
        .await
        .map_err(|_| PerceptionError::Http("local vision server request failed".into()))?;
        let text = extract_message_content(&response)
            .map_err(|_| PerceptionError::Grounding("missing local vision answer".into()))?;
        let rect = parse_echo_point(&text, frame)?;
        Ok(vec![GroundingBox {
            label: instruction.into(),
            rect,
            confidence: None,
        }])
    }
}

/// Strict point decoding. Reject prose, multiple points, negatives and values
/// outside the documented three-digit grid. Never clamp hallucinated output
/// into a valid click; a malformed prediction is a failed observation.
fn parse_echo_point(content: &str, frame: &ScreenFrame) -> Result<Rect, PerceptionError> {
    let invalid = || PerceptionError::Grounding("invalid normalized local vision point".into());
    let mut parts = content.split_whitespace();
    let parse = |token: Option<&str>| -> Result<u64, PerceptionError> {
        let token = token.ok_or_else(invalid)?;
        if token.len() != 3 || !token.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid());
        }
        token.parse::<u64>().map_err(|_| invalid())
    };
    let x = parse(parts.next())?;
    let y = parse(parts.next())?;
    if parts.next().is_some() || frame.width == 0 || frame.height == 0 {
        return Err(invalid());
    }
    let project = |value: u64, extent: u32, origin: i32| -> Result<i32, PerceptionError> {
        let offset = i32::try_from((2 * value + 1) * u64::from(extent) / 2000)
            .map_err(|_| invalid())?;
        origin.checked_add(offset).ok_or_else(invalid)
    };
    Ok(Rect::new(
        project(x, frame.width, frame.origin_x)?,
        project(y, frame.height, frame.origin_y)?,
        1,
        1,
    ))
}

/// Ground one explicitly selected PNG file. No screen capture, storage,
/// provider credentials or OS input are involved. The file is bounded before
/// decoding and its pixels are sent only to the selected local server.
pub async fn locate_echo_vision_png(
    path: &std::path::Path,
    port: u16,
    model: String,
    instruction: &str,
) -> Result<Vec<GroundingBox>, PerceptionError> {
    use std::io::Read;

    const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    locate_echo_vision_png_bytes(&bytes, port, model, instruction).await
}

/// Same opt-in image operation for desktop IPC. Bytes are not written to disk.
pub async fn locate_echo_vision_png_bytes(
    bytes: &[u8],
    port: u16,
    model: String,
    instruction: &str,
) -> Result<Vec<GroundingBox>, PerceptionError> {
    const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
    const MAX_PIXELS: u64 = 16 * 1024 * 1024;
    let grounder = EchoVisionGrounder::new(port, model)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(PerceptionError::InvalidInput("PNG exceeds 16 MiB".into()));
    }
    let reader = || {
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png)
    };
    let (width, height) = reader()
        .into_dimensions()
        .map_err(|_| PerceptionError::InvalidInput("invalid PNG".into()))?;
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err(PerceptionError::InvalidInput(
            "PNG dimensions exceed local vision limits".into(),
        ));
    }
    let rgba = reader()
        .decode()
        .map_err(|_| PerceptionError::InvalidInput("could not decode PNG".into()))?
        .to_rgba8()
        .into_raw();
    let frame = ScreenFrame {
        width,
        height,
        scale_factor: 1.0,
        monitor_id: None,
        window_id: None,
        captured_at_unix_ms: 0,
        origin_x: 0,
        origin_y: 0,
        content_hash: String::new(),
        rgba,
    };
    grounder.locate(&frame, instruction).await
}

/// Parse the model's textual answer into boxes.
///
/// Accepts a bare JSON array or one wrapped in a ```json fence, clamps every
/// rectangle to the frame, converts image-local coordinates to screen
/// coordinates by adding `frame_origin`, and rejects empty or unusable output.
pub fn parse_boxes(
    content: &str,
    frame_origin: (i32, i32),
    frame_size: (u32, u32),
) -> Result<Vec<GroundingBox>, PerceptionError> {
    #[derive(Deserialize)]
    struct RawBox {
        #[serde(default)]
        label: String,
        x: f64,
        y: f64,
        #[serde(default)]
        width: f64,
        #[serde(default)]
        height: f64,
        #[serde(default)]
        confidence: Option<f64>,
    }

    let stripped = strip_code_fences(content);
    let raw: Vec<RawBox> = match serde_json::from_str(stripped) {
        Ok(boxes) => boxes,
        Err(primary) => {
            // Be lenient about prose around the array, strict about its shape.
            match (stripped.find('['), stripped.rfind(']')) {
                (Some(start), Some(end)) if end > start => {
                    serde_json::from_str(&stripped[start..=end]).map_err(|_| {
                        PerceptionError::Grounding(format!("invalid grounding JSON: {primary}"))
                    })?
                }
                _ => {
                    return Err(PerceptionError::Grounding(format!(
                        "invalid grounding JSON: {primary}"
                    )))
                }
            }
        }
    };
    if raw.is_empty() {
        return Err(PerceptionError::Grounding(
            "grounder returned no boxes".into(),
        ));
    }

    let (origin_x, origin_y) = frame_origin;
    let frame_width = f64::from(frame_size.0);
    let frame_height = f64::from(frame_size.1);
    let mut boxes = Vec::new();
    for item in raw {
        let label = item.label.trim();
        if label.is_empty()
            || !item.x.is_finite()
            || !item.y.is_finite()
            || !item.width.is_finite()
            || !item.height.is_finite()
        {
            continue;
        }
        let local_x = item.x.clamp(0.0, frame_width);
        let local_y = item.y.clamp(0.0, frame_height);
        let width = item.width.clamp(0.0, frame_width - local_x).floor() as i32;
        let height = item.height.clamp(0.0, frame_height - local_y).floor() as i32;
        if width <= 0 || height <= 0 {
            continue;
        }
        boxes.push(GroundingBox {
            label: label.to_string(),
            rect: Rect::new(
                origin_x + local_x.floor() as i32,
                origin_y + local_y.floor() as i32,
                width,
                height,
            ),
            confidence: item
                .confidence
                .filter(|confidence| confidence.is_finite())
                .map(|confidence| confidence.clamp(0.0, 1.0) as f32),
        });
    }
    if boxes.is_empty() {
        return Err(PerceptionError::Grounding(
            "grounder returned no usable boxes".into(),
        ));
    }
    Ok(boxes)
}

/// OCR first, grounding second.
///
/// If any OCR block contains the instruction (case-insensitive, whitespace
/// normalised, instructions shorter than three characters never match), those
/// blocks are returned with source `"ocr"` and the grounder is not called.
/// Otherwise the grounder is used and the source is `"grounding"`.
pub async fn locate_with_ocr(
    ocr: &dyn OcrEngine,
    grounder: &dyn GroundingEngine,
    frame: &ScreenFrame,
    instruction: &str,
) -> Result<(Vec<GroundingBox>, &'static str), PerceptionError> {
    let needle = normalize(instruction);
    if needle.chars().count() >= 3 {
        match ocr.recognize(frame).await {
            Ok(result) => {
                let matches: Vec<GroundingBox> = result
                    .blocks
                    .iter()
                    .filter(|block| normalize(&block.text).contains(&needle))
                    .map(|block| GroundingBox {
                        label: block.text.clone(),
                        rect: block.rect,
                        confidence: block.confidence,
                    })
                    .collect();
                if !matches.is_empty() {
                    return Ok((matches, "ocr"));
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, "ocr pre-pass failed; falling back to grounding");
            }
        }
    }
    let boxes = grounder.locate(frame, instruction).await?;
    Ok((boxes, "grounding"))
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_code_fences(content: &str) -> &str {
    let trimmed = content.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        let rest = rest.trim_start();
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim();
        }
        return rest.trim();
    }
    trimmed
}

fn extract_message_content(value: &Value) -> Result<String, PerceptionError> {
    let content = value.pointer("/choices/0/message/content").ok_or_else(|| {
        PerceptionError::Grounding(
            "grounding response is missing choices[0].message.content".into(),
        )
    })?;
    match content {
        Value::String(text) => Ok(text.clone()),
        Value::Array(parts) => {
            let mut text = String::new();
            for part in parts {
                if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(chunk);
                }
            }
            if text.is_empty() {
                Err(PerceptionError::Grounding(
                    "grounding response content has no text".into(),
                ))
            } else {
                Ok(text)
            }
        }
        Value::Null => Err(PerceptionError::Grounding(
            "grounding response content is null".into(),
        )),
        other => Err(PerceptionError::Grounding(format!(
            "unexpected grounding content type: {other}"
        ))),
    }
}

/// Minimal HTTP/1.1 transport: POST JSON and read the whole response.
///
/// The workspace does not depend on an HTTP client in this crate, and the
/// grounding endpoint is a local plain-HTTP service, so a small TCP exchange
/// with `Connection: close` is sufficient. HTTPS endpoints are rejected with
/// [`PerceptionError::Unsupported`].
async fn http_post_json(
    url: &str,
    api_key: Option<&str>,
    body: &Value,
) -> Result<Value, PerceptionError> {
    let target = parse_http_url(url)?;
    let api_key = api_key.map(str::trim).filter(|key| !key.is_empty());
    if let Some(key) = api_key {
        if key.chars().any(char::is_control) {
            return Err(PerceptionError::InvalidInput(
                "grounding api key contains control characters".into(),
            ));
        }
    }
    let payload = serde_json::to_vec(body)?;
    let mut request = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        target.path,
        target.authority,
        payload.len()
    );
    if let Some(key) = api_key {
        request.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    request.push_str("\r\n");

    let exchange = async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream =
            tokio::net::TcpStream::connect((target.host.as_str(), target.port)).await?;
        stream.write_all(request.as_bytes()).await?;
        stream.write_all(&payload).await?;
        stream.flush().await?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await?;
        Ok::<Vec<u8>, std::io::Error>(response)
    };
    let response = tokio::time::timeout(HTTP_TIMEOUT, exchange)
        .await
        .map_err(|_| PerceptionError::Timeout(format!("grounding request to {url} timed out")))??;

    let (status, response_body) = parse_http_response(&response)?;
    if !(200..300).contains(&status) {
        let snippet: String = String::from_utf8_lossy(&response_body)
            .chars()
            .take(300)
            .collect();
        return Err(PerceptionError::Http(format!(
            "HTTP {status} from grounding endpoint: {snippet}"
        )));
    }
    serde_json::from_slice(&response_body).map_err(PerceptionError::from)
}

struct HttpUrl {
    authority: String,
    host: String,
    port: u16,
    path: String,
}

fn parse_http_url(url: &str) -> Result<HttpUrl, PerceptionError> {
    if url
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(PerceptionError::InvalidInput(format!(
            "grounding endpoint URL '{url}' contains whitespace or control characters"
        )));
    }
    let rest = url.strip_prefix("http://").ok_or_else(|| {
        PerceptionError::Unsupported(format!(
            "only plain http:// grounding endpoints are supported, got '{url}'"
        ))
    })?;
    if rest.is_empty() {
        return Err(PerceptionError::InvalidInput(
            "grounding endpoint URL is empty".into(),
        ));
    }
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], rest[index..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err(PerceptionError::InvalidInput(format!(
            "grounding endpoint URL '{url}' has no host"
        )));
    }
    let (host, port) = split_authority(authority)?;
    Ok(HttpUrl {
        authority: authority.to_string(),
        host,
        port,
        path,
    })
}

fn split_authority(authority: &str) -> Result<(String, u16), PerceptionError> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']').ok_or_else(|| {
            PerceptionError::InvalidInput(format!("invalid IPv6 authority '{authority}'"))
        })?;
        let host = &rest[..end];
        let port = match rest[end + 1..].strip_prefix(':') {
            Some(port) => port.parse::<u16>().map_err(|_| {
                PerceptionError::InvalidInput(format!("invalid port in '{authority}'"))
            })?,
            None => 80,
        };
        return Ok((host.to_string(), port));
    }
    if authority.matches(':').count() == 1 {
        let (host, port) = authority.rsplit_once(':').expect("one colon");
        let port = port
            .parse::<u16>()
            .map_err(|_| PerceptionError::InvalidInput(format!("invalid port in '{authority}'")))?;
        if host.is_empty() {
            return Err(PerceptionError::InvalidInput(format!(
                "invalid authority '{authority}'"
            )));
        }
        return Ok((host.to_string(), port));
    }
    Ok((authority.to_string(), 80))
}

fn parse_http_response(response: &[u8]) -> Result<(u16, Vec<u8>), PerceptionError> {
    let header_end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| {
            PerceptionError::Http("malformed HTTP response: missing header terminator".into())
        })?;
    let headers = std::str::from_utf8(&response[..header_end])
        .map_err(|_| PerceptionError::Http("malformed HTTP response headers".into()))?;
    let status_line = headers
        .lines()
        .next()
        .ok_or_else(|| PerceptionError::Http("empty HTTP response".into()))?;
    let mut parts = status_line.split_whitespace();
    let _version = parts.next();
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| {
            PerceptionError::Http(format!("malformed HTTP status line '{status_line}'"))
        })?;
    let body = &response[header_end + 4..];
    let lower = headers.to_ascii_lowercase();
    let body = if lower.contains("transfer-encoding: chunked") {
        decode_chunked(body)?
    } else {
        body.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, PerceptionError> {
    let mut out = Vec::new();
    let mut position = 0;
    loop {
        let line_end = body[position..]
            .windows(2)
            .position(|window| window == b"\r\n")
            .map(|offset| position + offset)
            .ok_or_else(|| PerceptionError::Http("truncated chunked body".into()))?;
        let size_line = std::str::from_utf8(&body[position..line_end])
            .map_err(|_| PerceptionError::Http("invalid chunk size line".into()))?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| PerceptionError::Http(format!("invalid chunk size '{size_hex}'")))?;
        position = line_end + 2;
        if size == 0 {
            break;
        }
        if position + size > body.len() {
            return Err(PerceptionError::Http("truncated chunk data".into()));
        }
        out.extend_from_slice(&body[position..position + size]);
        position += size;
        if body.get(position..position + 2) == Some(b"\r\n") {
            position += 2;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use axum::{routing::post, Json, Router};
    use serde_json::json;

    use super::*;
    use crate::ocr::{MockOcr, OcrBlock};
    use crate::test_support;

    async fn spawn(app: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}/v1"), handle)
    }

    async fn good_handler() -> Json<Value> {
        Json(json!({
            "id": "chatcmpl-test",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "[{\"label\":\"Submit\",\"x\":5,\"y\":6,\"width\":20,\"height\":10,\"confidence\":0.8}]"
                },
                "finish_reason": "stop"
            }]
        }))
    }

    async fn invalid_json_handler() -> Json<Value> {
        Json(json!({
            "choices": [{ "message": { "role": "assistant", "content": "I could not find it, sorry." } }]
        }))
    }

    async fn failure_handler() -> axum::http::StatusCode {
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    }

    #[test]
    fn parse_boxes_clamps_and_offsets_to_screen_coordinates() {
        let content = r#"[{"label":"OK","x":10,"y":20,"width":30,"height":12,"confidence":0.9},
                          {"label":"Out","x":999,"y":-5,"width":50,"height":50}]"#;
        let boxes = parse_boxes(content, (100, 200), (64, 48)).expect("boxes");
        assert_eq!(boxes.len(), 1);
        assert_eq!(boxes[0].label, "OK");
        assert_eq!(boxes[0].rect, Rect::new(110, 220, 30, 12));
        assert!((boxes[0].confidence.expect("confidence") - 0.9).abs() < 1e-6);
    }

    #[test]
    fn parse_boxes_accepts_fenced_and_prose_wrapped_arrays() {
        let fenced = "\u{60}\u{60}\u{60}json\n[{\"label\":\"A\",\"x\":1,\"y\":2,\"width\":3,\"height\":4}]\n\u{60}\u{60}\u{60}";
        let boxes = parse_boxes(fenced, (0, 0), (100, 100)).expect("fenced");
        assert_eq!(boxes[0].rect, Rect::new(1, 2, 3, 4));
        assert_eq!(boxes[0].confidence, None);

        let prose =
            "Here it is: [{\"label\":\"B\",\"x\":5,\"y\":5,\"width\":5,\"height\":5}] done.";
        let boxes = parse_boxes(prose, (0, 0), (100, 100)).expect("prose");
        assert_eq!(boxes[0].label, "B");
    }

    #[test]
    fn parse_boxes_rejects_invalid_and_empty_answers() {
        assert!(matches!(
            parse_boxes("no boxes here", (0, 0), (10, 10)),
            Err(PerceptionError::Grounding(_))
        ));
        assert!(matches!(
            parse_boxes("[]", (0, 0), (10, 10)),
            Err(PerceptionError::Grounding(_))
        ));
        assert!(matches!(
            parse_boxes(
                r#"[{"label":"X","x":100,"y":0,"width":5,"height":5}]"#,
                (0, 0),
                (64, 48)
            ),
            Err(PerceptionError::Grounding(_))
        ));
    }

    #[tokio::test]
    async fn grounder_posts_and_parses_an_openai_compatible_response() {
        let app = Router::new().route("/v1/chat/completions", post(good_handler));
        let (base_url, handle) = spawn(app).await;
        let grounder = OpenAiCompatibleGrounder::new(base_url, None, "mock-vlm".into());
        let frame = test_support::frame(64, 48);
        let boxes = grounder
            .locate(&frame, "the submit button")
            .await
            .expect("locate");
        assert_eq!(boxes.len(), 1);
        assert_eq!(boxes[0].label, "Submit");
        assert_eq!(boxes[0].rect, Rect::new(5, 6, 20, 10));
        handle.abort();
    }

    #[tokio::test]
    async fn grounder_reports_http_failures() {
        let app = Router::new().route("/v1/chat/completions", post(failure_handler));
        let (base_url, handle) = spawn(app).await;
        let grounder =
            OpenAiCompatibleGrounder::new(base_url, Some("secret".into()), "mock-vlm".into());
        let frame = test_support::frame(32, 32);
        match grounder.locate(&frame, "anything").await {
            Err(PerceptionError::Http(_)) => {}
            other => panic!("expected http error, got {other:?}"),
        }
        handle.abort();
    }

    #[tokio::test]
    async fn https_endpoints_are_rejected() {
        let grounder =
            OpenAiCompatibleGrounder::new("https://example.com/v1".into(), None, "m".into());
        match grounder
            .locate(&test_support::frame(8, 8), "anything")
            .await
        {
            Err(PerceptionError::Unsupported(message)) => assert!(message.contains("http://")),
            other => panic!("expected unsupported, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn grounder_rejects_non_json_model_output() {
        let app = Router::new().route("/v1/chat/completions", post(invalid_json_handler));
        let (base_url, handle) = spawn(app).await;
        let grounder = OpenAiCompatibleGrounder::new(base_url, None, "mock-vlm".into());
        let frame = test_support::frame(32, 32);
        match grounder.locate(&frame, "anything").await {
            Err(PerceptionError::Grounding(_)) => {}
            other => panic!("expected grounding error, got {other:?}"),
        }
        handle.abort();
    }

    #[test]
    fn echo_point_projects_normalized_grid_and_negative_origins() {
        let frame = test_support::with_origin(test_support::frame(100, 50), -100, 200);
        assert_eq!(
            parse_echo_point("500 500", &frame).unwrap(),
            Rect::new(-50, 225, 1, 1)
        );
        assert_eq!(
            parse_echo_point("000 999", &frame).unwrap(),
            Rect::new(-100, 249, 1, 1)
        );
        let large = test_support::frame(1920, 1080);
        assert_eq!(
            parse_echo_point("999 999", &large).unwrap(),
            Rect::new(1919, 1079, 1, 1)
        );
    }

    #[test]
    fn echo_point_rejects_malformed_or_ambiguous_answers() {
        let frame = test_support::frame(100, 50);
        for bad in [
            "1000 500",
            "-01 500",
            "50 500",
            "123",
            "123 456 789",
            "click 123 456",
            "",
        ] {
            assert!(parse_echo_point(bad, &frame).is_err(), "{bad}");
        }
        assert!(EchoVisionGrounder::new(0, "test".into()).is_err());
    }

    #[tokio::test]
    async fn echo_adapter_uses_local_server_and_point_protocol() {
        async fn handler(Json(body): Json<Value>) -> Json<Value> {
            assert_eq!(body["model"], "echo-vision-1");
            assert_eq!(
                body["messages"][0]["content"][1]["text"],
                "Click point for: Save"
            );
            assert!(body["messages"][0]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,"));
            Json(json!({ "choices": [{ "message": { "content": "500 250" } }] }))
        }
        let app = Router::new().route("/v1/chat/completions", post(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let grounder = EchoVisionGrounder::new(port, "echo-vision-1".into()).unwrap();
        let boxes = grounder
            .locate(&test_support::frame(100, 40), "Save")
            .await
            .unwrap();
        assert_eq!(boxes[0].rect, Rect::new(50, 10, 1, 1));
        assert_eq!(boxes[0].confidence, None);
        handle.abort();
    }

    struct CountingGrounder {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl GroundingEngine for CountingGrounder {
        fn name(&self) -> &str {
            "counting"
        }
        async fn locate(
            &self,
            _frame: &ScreenFrame,
            _instruction: &str,
        ) -> Result<Vec<GroundingBox>, PerceptionError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![GroundingBox {
                label: "grounded".into(),
                rect: Rect::new(0, 0, 10, 10),
                confidence: None,
            }])
        }
    }

    fn ocr_with(text: &str) -> MockOcr {
        MockOcr::from_blocks(
            text,
            vec![OcrBlock {
                text: text.into(),
                rect: Rect::new(10, 10, 50, 20),
                confidence: Some(0.9),
            }],
        )
    }

    #[tokio::test]
    async fn locate_with_ocr_short_circuits_the_grounder() {
        let ocr = ocr_with("Submit order");
        let calls = Arc::new(AtomicUsize::new(0));
        let grounder = CountingGrounder {
            calls: calls.clone(),
        };
        let frame = test_support::frame(64, 64);
        let (boxes, source) = locate_with_ocr(&ocr, &grounder, &frame, "submit")
            .await
            .expect("locate");
        assert_eq!(source, "ocr");
        assert_eq!(boxes.len(), 1);
        assert_eq!(boxes[0].label, "Submit order");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn locate_with_ocr_falls_back_to_grounding() {
        let ocr = ocr_with("Cancel");
        let calls = Arc::new(AtomicUsize::new(0));
        let grounder = CountingGrounder {
            calls: calls.clone(),
        };
        let frame = test_support::frame(64, 64);
        let (boxes, source) = locate_with_ocr(&ocr, &grounder, &frame, "submit")
            .await
            .expect("locate");
        assert_eq!(source, "grounding");
        assert_eq!(boxes[0].label, "grounded");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn locate_with_ocr_ignores_too_short_instructions() {
        let ocr = ocr_with("Submit");
        let calls = Arc::new(AtomicUsize::new(0));
        let grounder = CountingGrounder {
            calls: calls.clone(),
        };
        let frame = test_support::frame(64, 64);
        let (_, source) = locate_with_ocr(&ocr, &grounder, &frame, "ab")
            .await
            .expect("locate");
        assert_eq!(source, "grounding");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
