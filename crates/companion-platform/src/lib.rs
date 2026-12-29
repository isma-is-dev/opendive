//! Platform abstraction shared by the Windows, macOS and Linux adapters.
//!
//! Every capability is explicit: adapters report a [`PlatformCapabilities`]
//! matrix and return [`PlatformError::Unsupported`] for anything they cannot
//! do, so the UI and planner can degrade gracefully instead of pretending.

use async_trait::async_trait;
use companion_protocol::{
    ActionResult, AxTree, AxTreeOptions, CaptureRequest, FileHit, MonitorInfo, MouseButton,
    PlatformCapabilities, ProcessInfo, Rect, ScreenFrame, SystemInfo, WindowInfo,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("unsupported on this platform/backend: {0}")]
    Unsupported(String),
    #[error("operating system denied the required permission: {0}")]
    OsPermission(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("platform backend error: {0}")]
    Backend(String),
    #[error("stale context: {0}")]
    Stale(String),
    #[error("operation cancelled")]
    Cancelled,
}

pub type PlatformResult<T> = Result<T, PlatformError>;

/// Ephemeral input snapshot. No key codes, text or input history.
#[derive(Clone, Copy)]
pub struct InputActivity {
    pub pointer: (i32, i32),
    pub last_input_tick: u32,
}

/// Full computer-use backend contract. Implementations must be safe to call
/// concurrently; expensive blocking work should run on a blocking thread.
#[async_trait]
pub trait PlatformBackend: Send + Sync {
    fn capabilities(&self) -> PlatformCapabilities;

    /// A cheap sample during the pre-action wait, when supported.
    fn input_activity(&self) -> PlatformResult<Option<InputActivity>> {
        Ok(None)
    }

    // Deterministic (level 0)
    async fn windows(&self) -> PlatformResult<Vec<WindowInfo>>;
    async fn active_window(&self) -> PlatformResult<Option<WindowInfo>>;
    async fn processes(&self) -> PlatformResult<Vec<ProcessInfo>>;
    async fn open_application(&self, name: &str, args: &[String]) -> PlatformResult<ActionResult>;
    async fn open_path(&self, path: &str) -> PlatformResult<ActionResult>;
    async fn focus_window(&self, window_id: u64) -> PlatformResult<ActionResult>;
    async fn move_window(
        &self,
        window_id: u64,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
    ) -> PlatformResult<ActionResult>;
    async fn minimize_window(&self, window_id: u64) -> PlatformResult<ActionResult>;
    async fn maximize_window(&self, window_id: u64) -> PlatformResult<ActionResult>;
    async fn close_window(&self, window_id: u64) -> PlatformResult<ActionResult>;
    async fn search_files(
        &self,
        query: &str,
        directory: Option<&str>,
        limit: u32,
    ) -> PlatformResult<Vec<FileHit>>;
    async fn system_info(&self) -> PlatformResult<SystemInfo>;
    async fn monitors(&self) -> PlatformResult<Vec<MonitorInfo>>;

    // Semantic (level 1)
    async fn accessibility_tree(
        &self,
        window_id: Option<u64>,
        options: &AxTreeOptions,
    ) -> PlatformResult<AxTree>;
    /// Visible, enabled (runtime id, accessible label) pairs for a role.
    /// Implementations must not read field values or return a partial list
    /// after exhausting their search budget.
    async fn focus_labels(
        &self,
        _window_id: u64,
        _role: &str,
    ) -> PlatformResult<Vec<(String, String)>> {
        Err(PlatformError::Unsupported("focus by label".into()))
    }
    async fn invoke_element(
        &self,
        window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<ActionResult>;
    async fn set_element_value(
        &self,
        window_id: u64,
        runtime_id: &str,
        value: &str,
    ) -> PlatformResult<ActionResult>;
    async fn focus_element(&self, window_id: u64, runtime_id: &str)
        -> PlatformResult<ActionResult>;

    /// Best-effort screen bounds (physical pixels) of a semantic UI element.
    /// Used by the Live HUD to move the visible agent cursor to the element
    /// the agent is focusing/invoking/typing into. Backends may return None.
    async fn element_bounds(
        &self,
        _window_id: u64,
        _runtime_id: &str,
    ) -> PlatformResult<Option<Rect>> {
        Ok(None)
    }

    /// Best-effort screen bounds (physical pixels) of the currently focused
    /// UI element (for keyboard actions whose target is implicit focus).
    async fn focused_element_bounds(&self) -> PlatformResult<Option<Rect>> {
        Ok(None)
    }

    // Clipboard and files
    async fn read_clipboard(&self) -> PlatformResult<String>;
    async fn write_clipboard(&self, text: &str) -> PlatformResult<ActionResult>;
    async fn move_file(&self, from: &str, to: &str) -> PlatformResult<ActionResult>;
    async fn delete_file(&self, path: &str, permanent: bool) -> PlatformResult<ActionResult>;

    // Visual (level 2)
    async fn capture_screen(&self, request: &CaptureRequest) -> PlatformResult<ScreenFrame>;
    /// Best-effort live cursor position. Only queried during a user-authorized
    /// agent planning interval for takeover detection; no key monitoring.
    async fn pointer_position(&self) -> PlatformResult<Option<(i32, i32)>> {
        Ok(None)
    }

    async fn move_pointer(&self, x: i32, y: i32) -> PlatformResult<ActionResult>;
    async fn click(
        &self,
        x: i32,
        y: i32,
        button: MouseButton,
        count: u32,
    ) -> PlatformResult<ActionResult>;
    async fn type_text(&self, text: &str) -> PlatformResult<ActionResult>;
    async fn press_keys(&self, keys: &[String]) -> PlatformResult<ActionResult>;
    async fn scroll(
        &self,
        x: Option<i32>,
        y: Option<i32>,
        delta_x: i32,
        delta_y: i32,
    ) -> PlatformResult<ActionResult>;
    async fn drag(
        &self,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    ) -> PlatformResult<ActionResult>;
}

/// Helper to obtain a human readable backend summary for a capability matrix
/// without requiring the backend to expose internals.
pub fn describe_matrix(caps: &PlatformCapabilities) -> String {
    format!(
        "{} ({}) — accessibility: {}, capture: {}, input: {}, windows: {}, clipboard: {}, hotkeys: {}, ocr: {}",
        caps.platform,
        caps.backend,
        caps.accessibility_tree.label(),
        caps.screen_capture.label(),
        caps.input_injection.label(),
        caps.window_management.label(),
        caps.clipboard.label(),
        caps.global_hotkeys.label(),
        caps.ocr.label(),
    )
}
