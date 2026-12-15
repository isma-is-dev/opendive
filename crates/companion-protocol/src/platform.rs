use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.width && py < self.y + self.height
    }

    pub fn center(&self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }

    pub fn area(&self) -> i64 {
        self.width.max(0) as i64 * self.height.max(0) as i64
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub process_name: Option<String>,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub bounds: Rect,
    #[serde(default)]
    pub monitor_id: Option<u32>,
    #[serde(default)]
    pub is_foreground: bool,
    #[serde(default)]
    pub minimized: bool,
    #[serde(default)]
    pub is_cloaked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub bounds: Rect,
    pub work_area: Rect,
    pub scale_factor: f64,
    pub is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    #[serde(default)]
    pub exe: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHit {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub os: String,
    pub os_version: String,
    pub hostname: String,
    pub cpu_arch: String,
    pub total_memory_mb: Option<u64>,
    pub available_memory_mb: Option<u64>,
    pub monitors: Vec<MonitorInfo>,
    pub backend: String,
}

/// A node in a semantic accessibility tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxNode {
    /// Platform-stable runtime identifier, used for semantic invocation.
    pub runtime_id: String,
    pub role: String,
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub automation_id: Option<String>,
    #[serde(default)]
    pub class_name: Option<String>,
    #[serde(default)]
    pub bounds: Option<Rect>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub offscreen: bool,
    #[serde(default)]
    pub depth: u32,
    /// Supported control patterns, e.g. "invoke", "value", "toggle", "selection_item".
    #[serde(default)]
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxTree {
    pub window_id: Option<u64>,
    pub title: String,
    pub nodes: Vec<AxNode>,
    pub truncated: bool,
    pub captured_at_unix_ms: u64,
}

impl AxTree {
    /// Compact text representation intended to be passed to a model as
    /// untrusted observation data.
    pub fn to_summary(&self, max_nodes: usize) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "window: {:?} \"{}\" ({} nodes{})\n",
            self.window_id,
            self.title,
            self.nodes.len(),
            if self.truncated { ", truncated" } else { "" }
        ));
        for node in self.nodes.iter().take(max_nodes) {
            let indent = "  ".repeat((node.depth as usize).min(12));
            let value = node
                .value
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|v| format!(" value={:?}", v.chars().take(80).collect::<String>()))
                .unwrap_or_default();
            let bounds = node
                .bounds
                .map(|b| format!(" @{},{} {}x{}", b.x, b.y, b.width, b.height))
                .unwrap_or_default();
            let enabled = if node.enabled { "" } else { " disabled" };
            out.push_str(&format!(
                "{indent}[{}] {} name={:?}{}{}{} id={}{}\n",
                node.runtime_id,
                node.role,
                node.name.chars().take(120).collect::<String>(),
                value,
                bounds,
                enabled,
                node.automation_id.as_deref().unwrap_or("-"),
                if node.patterns.is_empty() {
                    String::new()
                } else {
                    format!(" patterns={}", node.patterns.join(","))
                }
            ));
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxTreeOptions {
    pub max_depth: u32,
    pub max_nodes: u32,
}

impl Default for AxTreeOptions {
    fn default() -> Self {
        Self {
            max_depth: 12,
            max_nodes: 400,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRequest {
    #[serde(default)]
    pub monitor: Option<u32>,
    #[serde(default)]
    pub window_id: Option<u64>,
    #[serde(default)]
    pub region: Option<Rect>,
}

/// Raw screen frame. Pixel data is intentionally skipped by serde; UI previews
/// use a separate encoded representation so frames never end up in logs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenFrame {
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    #[serde(default)]
    pub monitor_id: Option<u32>,
    #[serde(default)]
    pub window_id: Option<u64>,
    pub captured_at_unix_ms: u64,
    pub origin_x: i32,
    pub origin_y: i32,
    pub content_hash: String,
    #[serde(skip)]
    pub rgba: Vec<u8>,
}

impl ScreenFrame {
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y * self.width + x) * 4) as usize;
        self.rgba
            .get(idx..idx + 4)
            .map(|p| [p[0], p[1], p[2], p[3]])
    }

    /// Screenshot coordinates are physical pixels; map from logical to physical
    /// using the frame's scale factor and origin.
    pub fn rect_to_pixels(&self, logical: Rect) -> Rect {
        Rect::new(
            logical.x - self.origin_x,
            logical.y - self.origin_y,
            logical.width,
            logical.height,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorFrameInfo {
    pub id: u32,
    pub name: String,
    pub bounds: Rect,
    pub work_area: Rect,
    pub scale_factor: f64,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportLevel {
    /// Implemented and verified on this platform.
    Full,
    /// Implemented with documented limitations or not yet verified here.
    Partial,
    /// Not available on this platform/backend.
    None,
}

impl SupportLevel {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Partial => "partial",
            Self::None => "unavailable",
        }
    }
}

/// Capability matrix reported by a platform backend. It is surfaced verbatim
/// in the UI and docs so limitations are never hidden.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilities {
    pub platform: String,
    pub os_version: String,
    pub backend: String,
    pub accessibility_tree: SupportLevel,
    pub screen_capture: SupportLevel,
    pub input_injection: SupportLevel,
    pub window_management: SupportLevel,
    pub clipboard: SupportLevel,
    pub global_hotkeys: SupportLevel,
    pub ocr: SupportLevel,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub ok: bool,
    /// Structured data for the caller/model, e.g. window list or file hits.
    #[serde(default)]
    pub data: serde_json::Value,
    /// Human-readable status message.
    pub message: String,
    pub duration_ms: u64,
}
