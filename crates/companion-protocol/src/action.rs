use std::fmt;

use serde::{Deserialize, Serialize};

use crate::permission::RiskLevel;
use crate::platform::Rect;

/// A direct browser search is an ordinary OpenPath action. The query
/// can only become one encoded parameter on a fixed HTTPS endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchEngine {
    DuckDuckGo,
    Google,
    Bing,
}

impl SearchEngine {
    pub fn name(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Google => "Google",
            Self::Bing => "Bing",
        }
    }

    pub fn open_query(self, query: &str) -> Action {
        let endpoint = match self {
            Self::DuckDuckGo => "https://duckduckgo.com/",
            Self::Google => "https://www.google.com/search",
            Self::Bing => "https://www.bing.com/search",
        };
        let params = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", query)
            .finish();
        Action::OpenPath {
            path: format!("{endpoint}?{params}"),
        }
    }
}

/// Semantic category of an action. Policies and grants are expressed over
/// categories so that a user never grants raw, unbounded power by accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionCategory {
    // Deterministic, level 0
    OpenApplication,
    OpenPath,
    ListWindows,
    ListProcesses,
    FocusWindow,
    MoveWindow,
    MinimizeWindow,
    MaximizeWindow,
    CloseWindow,
    SearchFiles,
    ReadSystemInfo,
    ReadClipboard,
    WriteClipboard,
    MoveFile,
    DeleteFile,
    // Semantic, level 1
    ReadAccessibilityTree,
    InvokeElement,
    SetElementValue,
    FocusElement,
    // Visual, level 2
    CaptureScreen,
    OcrScreen,
    Click,
    MovePointer,
    TypeText,
    PressKeys,
    Scroll,
    Drag,
    // Assistance
    Speak,
    Guide,
    // High-impact actions (never auto-approved)
    SendMessage,
    PublishContent,
    SharePrivate,
    InstallSoftware,
    Purchase,
    PrivilegedAction,
    DisableSecurityControl,
    CaptureCredentials,
    // Extension tools
    CustomTool,
}

impl ActionCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenApplication => "open_application",
            Self::OpenPath => "open_path",
            Self::ListWindows => "list_windows",
            Self::ListProcesses => "list_processes",
            Self::FocusWindow => "focus_window",
            Self::MoveWindow => "move_window",
            Self::MinimizeWindow => "minimize_window",
            Self::MaximizeWindow => "maximize_window",
            Self::CloseWindow => "close_window",
            Self::SearchFiles => "search_files",
            Self::ReadSystemInfo => "read_system_info",
            Self::ReadClipboard => "read_clipboard",
            Self::WriteClipboard => "write_clipboard",
            Self::MoveFile => "move_file",
            Self::DeleteFile => "delete_file",
            Self::ReadAccessibilityTree => "read_accessibility_tree",
            Self::InvokeElement => "invoke_element",
            Self::SetElementValue => "set_element_value",
            Self::FocusElement => "focus_element",
            Self::CaptureScreen => "capture_screen",
            Self::OcrScreen => "ocr_screen",
            Self::Click => "click",
            Self::MovePointer => "move_pointer",
            Self::TypeText => "type_text",
            Self::PressKeys => "press_keys",
            Self::Scroll => "scroll",
            Self::Drag => "drag",
            Self::Speak => "speak",
            Self::Guide => "guide",
            Self::SendMessage => "send_message",
            Self::PublishContent => "publish_content",
            Self::SharePrivate => "share_private",
            Self::InstallSoftware => "install_software",
            Self::Purchase => "purchase",
            Self::PrivilegedAction => "privileged_action",
            Self::DisableSecurityControl => "disable_security_control",
            Self::CaptureCredentials => "capture_credentials",
            Self::CustomTool => "custom_tool",
        }
    }

    /// Categories that are blocked unconditionally by the default policy.
    pub fn is_always_blocked(&self) -> bool {
        matches!(
            self,
            Self::DisableSecurityControl | Self::CaptureCredentials
        )
    }

    pub fn all() -> &'static [ActionCategory] {
        &[
            Self::OpenApplication,
            Self::OpenPath,
            Self::ListWindows,
            Self::ListProcesses,
            Self::FocusWindow,
            Self::MoveWindow,
            Self::MinimizeWindow,
            Self::MaximizeWindow,
            Self::CloseWindow,
            Self::SearchFiles,
            Self::ReadSystemInfo,
            Self::ReadClipboard,
            Self::WriteClipboard,
            Self::MoveFile,
            Self::DeleteFile,
            Self::ReadAccessibilityTree,
            Self::InvokeElement,
            Self::SetElementValue,
            Self::FocusElement,
            Self::CaptureScreen,
            Self::OcrScreen,
            Self::Click,
            Self::MovePointer,
            Self::TypeText,
            Self::PressKeys,
            Self::Scroll,
            Self::Drag,
            Self::Speak,
            Self::Guide,
            Self::SendMessage,
            Self::PublishContent,
            Self::SharePrivate,
            Self::InstallSoftware,
            Self::Purchase,
            Self::PrivilegedAction,
            Self::DisableSecurityControl,
            Self::CaptureCredentials,
            Self::CustomTool,
        ]
    }
}

impl fmt::Display for ActionCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    OpenApplication {
        name: String,
        args: Vec<String>,
    },
    OpenPath {
        path: String,
    },
    ListWindows,
    ListProcesses,
    FocusWindow {
        window_id: u64,
    },
    MoveWindow {
        window_id: u64,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
    },
    MinimizeWindow {
        window_id: u64,
    },
    MaximizeWindow {
        window_id: u64,
    },
    CloseWindow {
        window_id: u64,
    },
    SearchFiles {
        query: String,
        directory: Option<String>,
        limit: u32,
    },
    ReadSystemInfo,
    ReadClipboard,
    WriteClipboard {
        text: String,
    },
    MoveFile {
        from: String,
        to: String,
    },
    DeleteFile {
        path: String,
        permanent: bool,
    },

    ReadAccessibilityTree {
        window_id: Option<u64>,
        max_depth: u32,
        max_nodes: u32,
    },
    InvokeElement {
        window_id: u64,
        runtime_id: String,
    },
    SetElementValue {
        window_id: u64,
        runtime_id: String,
        value: String,
    },
    FocusElement {
        window_id: u64,
        runtime_id: String,
    },

    CaptureScreen {
        monitor: Option<u32>,
        window_id: Option<u64>,
        region: Option<Rect>,
    },
    OcrScreen {
        monitor: Option<u32>,
        window_id: Option<u64>,
        region: Option<Rect>,
    },
    /// Read-only visual highlight, using a user-enabled local grounder.
    LocateVisual {
        target: String,
    },
    Click {
        x: i32,
        y: i32,
        button: MouseButton,
        count: u32,
    },
    MovePointer {
        x: i32,
        y: i32,
    },
    TypeText {
        text: String,
    },
    PressKeys {
        keys: Vec<String>,
    },
    Scroll {
        x: Option<i32>,
        y: Option<i32>,
        delta_x: i32,
        delta_y: i32,
    },
    Drag {
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    },

    Speak {
        text: String,
    },
    Guide {
        instruction: String,
    },

    SendMessage {
        channel: String,
        recipient: String,
        text: String,
    },
    PublishContent {
        target: String,
        content: String,
    },
    SharePrivate {
        destination: String,
        description: String,
    },
    InstallSoftware {
        package: String,
    },
    Purchase {
        vendor: String,
        item: String,
        amount: Option<String>,
    },
    PrivilegedAction {
        description: String,
    },
    DisableSecurityControl {
        control: String,
    },
    CaptureCredentials {
        target: String,
    },

    CustomTool {
        plugin: String,
        tool: String,
        arguments: serde_json::Value,
    },
}

impl Action {
    pub fn category(&self) -> ActionCategory {
        match self {
            Self::OpenApplication { .. } => ActionCategory::OpenApplication,
            Self::OpenPath { .. } => ActionCategory::OpenPath,
            Self::ListWindows => ActionCategory::ListWindows,
            Self::ListProcesses => ActionCategory::ListProcesses,
            Self::FocusWindow { .. } => ActionCategory::FocusWindow,
            Self::MoveWindow { .. } => ActionCategory::MoveWindow,
            Self::MinimizeWindow { .. } => ActionCategory::MinimizeWindow,
            Self::MaximizeWindow { .. } => ActionCategory::MaximizeWindow,
            Self::CloseWindow { .. } => ActionCategory::CloseWindow,
            Self::SearchFiles { .. } => ActionCategory::SearchFiles,
            Self::ReadSystemInfo => ActionCategory::ReadSystemInfo,
            Self::ReadClipboard => ActionCategory::ReadClipboard,
            Self::WriteClipboard { .. } => ActionCategory::WriteClipboard,
            Self::MoveFile { .. } => ActionCategory::MoveFile,
            Self::DeleteFile { .. } => ActionCategory::DeleteFile,
            Self::ReadAccessibilityTree { .. } => ActionCategory::ReadAccessibilityTree,
            Self::InvokeElement { .. } => ActionCategory::InvokeElement,
            Self::SetElementValue { .. } => ActionCategory::SetElementValue,
            Self::FocusElement { .. } => ActionCategory::FocusElement,
            Self::CaptureScreen { .. } => ActionCategory::CaptureScreen,
            Self::OcrScreen { .. } => ActionCategory::OcrScreen,
            Self::LocateVisual { .. } => ActionCategory::CaptureScreen,
            Self::Click { .. } => ActionCategory::Click,
            Self::MovePointer { .. } => ActionCategory::MovePointer,
            Self::TypeText { .. } => ActionCategory::TypeText,
            Self::PressKeys { .. } => ActionCategory::PressKeys,
            Self::Scroll { .. } => ActionCategory::Scroll,
            Self::Drag { .. } => ActionCategory::Drag,
            Self::Speak { .. } => ActionCategory::Speak,
            Self::Guide { .. } => ActionCategory::Guide,
            Self::SendMessage { .. } => ActionCategory::SendMessage,
            Self::PublishContent { .. } => ActionCategory::PublishContent,
            Self::SharePrivate { .. } => ActionCategory::SharePrivate,
            Self::InstallSoftware { .. } => ActionCategory::InstallSoftware,
            Self::Purchase { .. } => ActionCategory::Purchase,
            Self::PrivilegedAction { .. } => ActionCategory::PrivilegedAction,
            Self::DisableSecurityControl { .. } => ActionCategory::DisableSecurityControl,
            Self::CaptureCredentials { .. } => ActionCategory::CaptureCredentials,
            Self::CustomTool { .. } => ActionCategory::CustomTool,
        }
    }

    /// Baseline risk used by the permission engine before policy overrides.
    pub fn risk(&self) -> RiskLevel {
        match self {
            Self::ListWindows
            | Self::ListProcesses
            | Self::SearchFiles { .. }
            | Self::ReadSystemInfo
            | Self::ReadClipboard
            | Self::ReadAccessibilityTree { .. }
            | Self::OcrScreen { .. }
            | Self::LocateVisual { .. }
            | Self::CaptureScreen { .. } => RiskLevel::ReadOnly,

            Self::OpenApplication { .. }
            | Self::OpenPath { .. }
            | Self::FocusWindow { .. }
            | Self::MoveWindow { .. }
            | Self::MinimizeWindow { .. }
            | Self::MaximizeWindow { .. }
            | Self::InvokeElement { .. }
            | Self::SetElementValue { .. }
            | Self::FocusElement { .. }
            | Self::Click { .. }
            | Self::MovePointer { .. }
            | Self::TypeText { .. }
            | Self::PressKeys { .. }
            | Self::Scroll { .. }
            | Self::Drag { .. }
            | Self::Speak { .. }
            | Self::Guide { .. } => RiskLevel::Low,

            Self::CloseWindow { .. }
            | Self::WriteClipboard { .. }
            | Self::MoveFile { .. }
            | Self::CustomTool { .. } => RiskLevel::Modifying,

            Self::DeleteFile {
                permanent: false, ..
            }
            | Self::SendMessage { .. }
            | Self::PublishContent { .. }
            | Self::SharePrivate { .. }
            | Self::InstallSoftware { .. } => RiskLevel::Sensitive,

            Self::DeleteFile {
                permanent: true, ..
            } => RiskLevel::Destructive,

            Self::Purchase { .. }
            | Self::PrivilegedAction { .. }
            | Self::DisableSecurityControl { .. }
            | Self::CaptureCredentials { .. } => RiskLevel::Privileged,
        }
    }

    /// Human-readable one-line summary shown in confirmations and logs.
    pub fn summary(&self) -> String {
        match self {
            Self::OpenApplication { name, .. } => format!("Open application '{name}'"),
            Self::OpenPath { path } => format!("Open '{path}'"),
            Self::ListWindows => "List open windows".into(),
            Self::ListProcesses => "List running processes".into(),
            Self::FocusWindow { window_id } => format!("Focus window {window_id}"),
            Self::MoveWindow {
                window_id,
                x,
                y,
                width,
                height,
            } => {
                format!(
                    "Move/resize window {window_id} to ({x},{y}) size {:?}x{:?}",
                    width, height
                )
            }
            Self::MinimizeWindow { window_id } => format!("Minimize window {window_id}"),
            Self::MaximizeWindow { window_id } => format!("Maximize window {window_id}"),
            Self::CloseWindow { window_id } => format!("Close window {window_id}"),
            Self::SearchFiles {
                query, directory, ..
            } => {
                format!(
                    "Search files for '{query}' in {}",
                    directory.as_deref().unwrap_or("home")
                )
            }
            Self::ReadSystemInfo => "Read system information".into(),
            Self::ReadClipboard => "Read clipboard text".into(),
            Self::WriteClipboard { text } => {
                format!("Replace clipboard with {} characters", text.chars().count())
            }
            Self::MoveFile { from, to } => format!("Move '{from}' to '{to}'"),
            Self::DeleteFile { path, permanent } => {
                if *permanent {
                    format!("Permanently delete '{path}'")
                } else {
                    format!("Delete '{path}'")
                }
            }
            Self::ReadAccessibilityTree { window_id, .. } => {
                format!("Read accessibility tree of window {:?}", window_id)
            }
            Self::InvokeElement {
                window_id,
                runtime_id,
            } => {
                format!("Activate element {runtime_id} in window {window_id}")
            }
            Self::SetElementValue {
                window_id,
                runtime_id,
                value,
            } => format!(
                "Set element {runtime_id} in window {window_id} to '{}'",
                truncate(value, 60)
            ),
            Self::FocusElement {
                window_id,
                runtime_id,
            } => {
                format!("Focus element {runtime_id} in window {window_id}")
            }
            Self::CaptureScreen {
                monitor, window_id, ..
            } => {
                format!(
                    "Capture screen (monitor {:?}, window {:?})",
                    monitor, window_id
                )
            }
            Self::OcrScreen {
                monitor, window_id, ..
            } => {
                format!(
                    "Read text on screen (monitor {:?}, window {:?})",
                    monitor, window_id
                )
            }
            Self::LocateVisual { target } => {
                format!("Highlight a visual target: {}", truncate(target, 80))
            }
            Self::Click {
                x,
                y,
                button,
                count,
            } => format!("{button:?} click x{count} at ({x},{y})"),
            Self::MovePointer { x, y } => format!("Move pointer to ({x},{y})"),
            Self::TypeText { text } => format!("Type '{}'", truncate(text, 80)),
            Self::PressKeys { keys } => format!("Press keys: {}", keys.join("+")),
            Self::Scroll {
                delta_x, delta_y, ..
            } => format!("Scroll by ({delta_x},{delta_y})"),
            Self::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            } => {
                format!("Drag from ({from_x},{from_y}) to ({to_x},{to_y})")
            }
            Self::Speak { text } => format!("Speak '{}'", truncate(text, 80)),
            Self::Guide { instruction } => {
                format!("Show guidance for: {}", truncate(instruction, 80))
            }
            Self::SendMessage {
                channel, recipient, ..
            } => {
                format!("Send message via {channel} to '{recipient}'")
            }
            Self::PublishContent { target, .. } => format!("Publish content to '{target}'"),
            Self::SharePrivate { destination, .. } => {
                format!("Share private information with '{destination}'")
            }
            Self::InstallSoftware { package } => format!("Install software '{package}'"),
            Self::Purchase {
                vendor,
                item,
                amount,
            } => {
                format!(
                    "Purchase '{item}' from '{vendor}'{}",
                    amount
                        .as_ref()
                        .map(|a| format!(" ({a})"))
                        .unwrap_or_default()
                )
            }
            Self::PrivilegedAction { description } => format!("Privileged action: {description}"),
            Self::DisableSecurityControl { control } => {
                format!("Disable security control '{control}'")
            }
            Self::CaptureCredentials { target } => format!("Capture credentials from '{target}'"),
            Self::CustomTool { plugin, tool, .. } => {
                format!("Tool '{tool}' from plugin '{plugin}'")
            }
        }
    }

    /// Consequences text used in confirmation prompts.
    pub fn consequences(&self) -> String {
        match self {
            Self::DeleteFile { permanent: true, path } => {
                format!("'{path}' will be permanently deleted. This cannot be undone.")
            }
            Self::DeleteFile { path, permanent: false } => {
                format!("'{path}' will be removed (moved to trash when supported).")
            }
            Self::SendMessage { channel, recipient, text } => {
                format!("A message of {} characters will be sent through {channel} to '{recipient}'. Sending is external and irreversible.", text.chars().count())
            }
            Self::PublishContent { target, .. } => {
                format!("Content will be published publicly on '{target}'. Other people may see it.")
            }
            Self::SharePrivate { destination, .. } => {
                format!("Private information will be shared with '{destination}'.")
            }
            Self::InstallSoftware { package } => {
                format!("'{package}' will be installed on this computer, executing third-party code.")
            }
            Self::Purchase { vendor, item, amount } => format!(
                "A purchase of '{item}' from '{vendor}'{} will be attempted and may incur a real charge.",
                amount.as_ref().map(|a| format!(" for {a}")).unwrap_or_default()
            ),
            Self::PrivilegedAction { description } => {
                format!("Privileged operation with system-wide impact: {description}")
            }
            Self::DisableSecurityControl { control } => {
                format!("This would disable a security control ('{control}') and is blocked by default.")
            }
            Self::CaptureCredentials { target } => {
                format!("This would read credentials from '{target}' and is blocked by default.")
            }
            Self::CloseWindow { .. } => "The window will close; unsaved changes may be lost.".into(),
            Self::MoveFile { from, to } => format!("'{from}' will be moved to '{to}'."),
            Self::CustomTool { plugin, tool, .. } => {
                format!("Extension '{plugin}' will run tool '{tool}'. Extensions act with the capabilities they declared.")
            }
            other => format!("{} takes effect on this computer.", other.summary()),
        }
    }

    /// Validate structural invariants before the action reaches any executor.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::OpenApplication { name, .. } if name.trim().is_empty() => {
                Err("application name is empty".into())
            }
            Self::OpenPath { path }
            | Self::SearchFiles {
                directory: Some(path),
                ..
            } if path.trim().is_empty() => Err("path is empty".into()),
            Self::SearchFiles { query, .. } if query.trim().is_empty() => {
                Err("search query is empty".into())
            }
            Self::MoveFile { from, to } if from == to => {
                Err("source and destination are identical".into())
            }
            Self::SearchFiles { limit, .. } if *limit == 0 || *limit > 1000 => {
                Err("search limit must be between 1 and 1000".into())
            }
            Self::ReadAccessibilityTree { max_nodes, .. }
                if *max_nodes == 0 || *max_nodes > 5000 =>
            {
                Err("max_nodes must be between 1 and 5000".into())
            }
            Self::ReadAccessibilityTree { max_depth, .. } if *max_depth == 0 || *max_depth > 64 => {
                Err("max_depth must be between 1 and 64".into())
            }
            Self::Click { count, .. } if *count == 0 || *count > 3 => {
                Err("click count must be between 1 and 3".into())
            }
            Self::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            } if from_x == to_x && from_y == to_y => Err("drag start and end are identical".into()),
            Self::PressKeys { keys } if keys.is_empty() => Err("no keys specified".into()),
            Self::PressKeys { keys } if keys.len() > 4 => {
                Err("at most 4 keys may be held together".into())
            }
            Self::SetElementValue { runtime_id, .. }
            | Self::InvokeElement { runtime_id, .. }
            | Self::FocusElement { runtime_id, .. }
                if runtime_id.trim().is_empty() =>
            {
                Err("element runtime_id is empty".into())
            }
            Self::CustomTool { plugin, tool, .. }
                if plugin.trim().is_empty() || tool.trim().is_empty() =>
            {
                Err("plugin or tool name is empty".into())
            }
            Self::LocateVisual { target } if target.trim().is_empty() || target.len() > 1024 => {
                Err("visual target must contain 1..1024 bytes".into())
            }
            Self::Guide { instruction } if instruction.trim().is_empty() => {
                Err("guide instruction is empty".into())
            }
            Self::Speak { text } if text.trim().is_empty() => Err("speech text is empty".into()),
            _ => Ok(()),
        }
    }

    /// Whether the action can be executed by the built-in platform executor.
    /// High-impact actions are policy-addressable (they can be classified and
    /// confirmed) but are not directly executable without a dedicated tool.
    pub fn is_builtin_executable(&self) -> bool {
        !matches!(
            self,
            Self::SendMessage { .. }
                | Self::PublishContent { .. }
                | Self::SharePrivate { .. }
                | Self::InstallSoftware { .. }
                | Self::Purchase { .. }
                | Self::PrivilegedAction { .. }
                | Self::DisableSecurityControl { .. }
                | Self::CaptureCredentials { .. }
                | Self::CustomTool { .. }
                | Self::Guide { .. }
        )
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut out: String = value.chars().take(max_chars).collect();
    if value.chars().count() > max_chars {
        out.push('…');
    }
    out
}
