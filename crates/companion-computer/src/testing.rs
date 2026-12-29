//! Deterministic in-memory platform backend for tests, benchmarks and the
//! `--dry-run` demo mode. It never touches the real desktop.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use async_trait::async_trait;
use companion_platform::{PlatformBackend, PlatformError, PlatformResult};
use companion_protocol::{
    now_unix_ms, ActionResult, AxNode, AxTree, AxTreeOptions, CaptureRequest, FileHit, MonitorInfo,
    MouseButton, PlatformCapabilities, ProcessInfo, Rect, ScreenFrame, SupportLevel, SystemInfo,
    WindowInfo,
};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct MockWindow {
    pub id: u64,
    pub title: String,
    pub class_name: String,
    pub pid: u32,
    pub bounds: Rect,
    pub minimized: bool,
}

#[derive(Debug)]
struct MockState {
    windows: Vec<MockWindow>,
    active_window_id: Option<u64>,
    clipboard: String,
    opened_apps: Vec<String>,
    last_app_dispatch: Option<Instant>,
    input_log: Vec<String>,
    screen_seed: u64,
    screen_size: (u32, u32),
    monitors: Vec<MonitorInfo>,
    pointers: Vec<(i32, i32)>,
    user_pointer: Option<(i32, i32)>,
    scrolls: Vec<(i32, i32)>,
    ax_nodes: Vec<AxNode>,
    next_window_id: u64,
    fail_next: Option<String>,
}

/// In-memory platform backend. All operations are deterministic and safe.
pub struct MockPlatform {
    state: Mutex<MockState>,
}

impl Default for MockPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl MockPlatform {
    pub fn new() -> Self {
        let monitor = MonitorInfo {
            id: 1,
            name: "Mock Monitor".into(),
            bounds: Rect::new(0, 0, 1920, 1080),
            work_area: Rect::new(0, 0, 1920, 1040),
            scale_factor: 1.0,
            is_primary: true,
        };
        let windows = vec![
            MockWindow {
                id: 100,
                title: "Mock Editor".into(),
                class_name: "Notepad".into(),
                pid: 4242,
                bounds: Rect::new(100, 100, 800, 600),
                minimized: false,
            },
            MockWindow {
                id: 200,
                title: "Mock Browser".into(),
                class_name: "Browser".into(),
                pid: 4243,
                bounds: Rect::new(200, 150, 1000, 700),
                minimized: false,
            },
        ];
        let ax_nodes = vec![
            AxNode {
                runtime_id: "42,10".into(),
                role: "Window".into(),
                name: "Mock Editor".into(),
                value: None,
                description: None,
                automation_id: Some("main".into()),
                class_name: Some("Notepad".into()),
                bounds: Some(Rect::new(100, 100, 800, 600)),
                enabled: true,
                focused: true,
                offscreen: false,
                depth: 0,
                patterns: vec!["window".into()],
            },
            AxNode {
                runtime_id: "42,11".into(),
                role: "Button".into(),
                name: "Save".into(),
                value: None,
                description: Some("Save the document".into()),
                automation_id: Some("saveButton".into()),
                class_name: Some("Button".into()),
                bounds: Some(Rect::new(820, 110, 60, 28)),
                enabled: true,
                focused: false,
                offscreen: false,
                depth: 1,
                patterns: vec!["invoke".into()],
            },
            AxNode {
                runtime_id: "42,12".into(),
                role: "Edit".into(),
                name: "Document".into(),
                value: Some("hello".into()),
                description: None,
                automation_id: Some("editor".into()),
                class_name: Some("Edit".into()),
                bounds: Some(Rect::new(120, 150, 700, 400)),
                enabled: true,
                focused: false,
                offscreen: false,
                depth: 1,
                patterns: vec!["value".into(), "text".into()],
            },
        ];
        Self {
            state: Mutex::new(MockState {
                windows,
                active_window_id: Some(100),
                clipboard: String::new(),
                opened_apps: Vec::new(),
                last_app_dispatch: None,
                input_log: Vec::new(),
                screen_seed: 0,
                screen_size: (320, 200),
                monitors: vec![monitor],
                pointers: Vec::new(),
                user_pointer: None,
                scrolls: Vec::new(),
                ax_nodes,
                next_window_id: 1000,
                fail_next: None,
            }),
        }
    }

    pub fn add_window(&self, window: MockWindow) -> u64 {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let id = if window.id == 0 {
            let id = state.next_window_id;
            state.next_window_id += 1;
            id
        } else {
            window.id
        };
        let mut w = window;
        w.id = id;
        state.windows.push(w);
        id
    }

    pub fn set_user_pointer(&self, point: Option<(i32, i32)>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .user_pointer = point;
    }

    pub fn set_active_window(&self, id: u64) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_window_id = Some(id);
    }

    pub fn opened_apps(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .opened_apps
            .clone()
    }

    /// Monotonic time when the mock accepted an application launch, before
    /// any post-action verification, storage or UI completion notification.
    pub fn last_app_dispatch(&self) -> Option<Instant> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_app_dispatch
    }

    pub fn input_log(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .input_log
            .clone()
    }

    pub fn set_screen_seed(&self, seed: u64) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .screen_seed = seed;
    }

    pub fn screen_seed(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .screen_seed
    }

    pub fn ax_nodes_snapshot(&self) -> Vec<AxNode> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ax_nodes
            .clone()
    }

    pub fn set_ax_value(&self, runtime_id: &str, value: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(node) = state
            .ax_nodes
            .iter_mut()
            .find(|n| n.runtime_id == runtime_id)
        {
            node.value = Some(value.to_string());
            true
        } else {
            false
        }
    }

    pub fn ax_value(&self, runtime_id: &str) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .ax_nodes
            .iter()
            .find(|n| n.runtime_id == runtime_id)
            .and_then(|n| n.value.clone())
    }

    pub fn invoke_count(&self, runtime_id: &str) -> usize {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let target = format!("invoke {runtime_id}");
        state
            .input_log
            .iter()
            .filter(|line| *line == &target)
            .count()
    }

    pub fn inject_failure(&self, message: Option<&str>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fail_next = message.map(|s| s.to_string());
    }

    fn take_failure(state: &mut MockState) -> Option<String> {
        state.fail_next.take()
    }

    fn window_info(state: &MockState, w: &MockWindow) -> WindowInfo {
        WindowInfo {
            id: w.id,
            title: w.title.clone(),
            class_name: w.class_name.clone(),
            process_name: Some(format!("{}.exe", w.class_name.to_lowercase())),
            pid: w.pid,
            bounds: w.bounds,
            monitor_id: Some(1),
            is_foreground: state.active_window_id == Some(w.id),
            minimized: w.minimized,
            is_cloaked: false,
        }
    }
}

fn ok(message: impl Into<String>) -> ActionResult {
    ActionResult {
        ok: true,
        data: serde_json::Value::Null,
        message: message.into(),
        duration_ms: 0,
    }
}

fn unsupported<T>(what: &str) -> PlatformResult<T> {
    Err(PlatformError::Unsupported(format!("mock backend: {what}")))
}

#[async_trait]
impl PlatformBackend for MockPlatform {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            platform: std::env::consts::OS.into(),
            os_version: "mock".into(),
            backend: "mock".into(),
            accessibility_tree: SupportLevel::Full,
            screen_capture: SupportLevel::Full,
            input_injection: SupportLevel::Full,
            window_management: SupportLevel::Full,
            clipboard: SupportLevel::Full,
            global_hotkeys: SupportLevel::None,
            ocr: SupportLevel::None,
            notes: vec!["deterministic in-memory backend for tests and --dry-run".into()],
        }
    }

    async fn windows(&self) -> PlatformResult<Vec<WindowInfo>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(msg) = Self::take_failure(&mut state) {
            return Err(PlatformError::Backend(msg));
        }
        Ok(state
            .windows
            .iter()
            .map(|w| Self::window_info(&state, w))
            .collect())
    }

    async fn active_window(&self) -> PlatformResult<Option<WindowInfo>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(state
            .windows
            .iter()
            .find(|w| Some(w.id) == state.active_window_id)
            .map(|w| Self::window_info(&state, w)))
    }

    async fn processes(&self) -> PlatformResult<Vec<ProcessInfo>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen: HashMap<u32, String> = HashMap::new();
        for w in &state.windows {
            seen.entry(w.pid)
                .or_insert_with(|| format!("{}.exe", w.class_name.to_lowercase()));
        }
        Ok(seen
            .into_iter()
            .map(|(pid, name)| ProcessInfo {
                pid,
                name,
                exe: None,
            })
            .collect())
    }

    async fn open_application(&self, name: &str, args: &[String]) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(msg) = Self::take_failure(&mut state) {
            return Err(PlatformError::Backend(msg));
        }
        let mut entry = name.to_string();
        for arg in args {
            entry.push(' ');
            entry.push_str(arg);
        }
        state.last_app_dispatch = Some(Instant::now());
        state.opened_apps.push(entry.clone());
        let id = state.next_window_id;
        state.next_window_id += 1;
        state.windows.push(MockWindow {
            id,
            title: format!("{name} (mock)"),
            class_name: "OpenedApp".into(),
            pid: 5000 + (id % 1000) as u32,
            bounds: Rect::new(50, 50, 1024, 720),
            minimized: false,
        });
        Ok(ok(format!("opened mock application '{entry}'")))
    }

    async fn open_path(&self, path: &str) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.opened_apps.push(format!("path:{path}"));
        Ok(ok(format!("opened path '{path}'")))
    }

    async fn focus_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(msg) = Self::take_failure(&mut state) {
            return Err(PlatformError::Backend(msg));
        }
        if !state.windows.iter().any(|w| w.id == window_id) {
            return Err(PlatformError::NotFound(format!("window {window_id}")));
        }
        state.active_window_id = Some(window_id);
        state.input_log.push(format!("focus {window_id}"));
        Ok(ok(format!("focused window {window_id}")))
    }

    async fn move_window(
        &self,
        window_id: u64,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
    ) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let window = state
            .windows
            .iter_mut()
            .find(|w| w.id == window_id)
            .ok_or_else(|| PlatformError::NotFound(format!("window {window_id}")))?;
        window.bounds.x = x;
        window.bounds.y = y;
        window.bounds.width = width.unwrap_or(window.bounds.width);
        window.bounds.height = height.unwrap_or(window.bounds.height);
        Ok(ok(format!("moved window {window_id}")))
    }

    async fn minimize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let window = state
            .windows
            .iter_mut()
            .find(|w| w.id == window_id)
            .ok_or_else(|| PlatformError::NotFound(format!("window {window_id}")))?;
        window.minimized = true;
        Ok(ok(format!("minimized window {window_id}")))
    }

    async fn maximize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let window = state
            .windows
            .iter_mut()
            .find(|w| w.id == window_id)
            .ok_or_else(|| PlatformError::NotFound(format!("window {window_id}")))?;
        window.minimized = false;
        window.bounds = Rect::new(0, 0, 1920, 1040);
        Ok(ok(format!("maximized window {window_id}")))
    }

    async fn close_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.windows.len();
        state.windows.retain(|w| w.id != window_id);
        if state.windows.len() == before {
            return Err(PlatformError::NotFound(format!("window {window_id}")));
        }
        if state.active_window_id == Some(window_id) {
            state.active_window_id = state.windows.first().map(|w| w.id);
        }
        Ok(ok(format!("closed window {window_id}")))
    }

    async fn search_files(
        &self,
        query: &str,
        directory: Option<&str>,
        limit: u32,
    ) -> PlatformResult<Vec<FileHit>> {
        let base = directory
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let q = query.to_ascii_lowercase();
        let mut hits = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&base) {
            for entry in entries.flatten().take(limit.max(1) as usize * 4) {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.to_ascii_lowercase().contains(&q) {
                    let meta = entry.metadata().ok();
                    hits.push(FileHit {
                        path: entry.path().to_string_lossy().to_string(),
                        name,
                        is_dir: meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                        size_bytes: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                        modified_unix_ms: None,
                    });
                    if hits.len() >= limit.max(1) as usize {
                        break;
                    }
                }
            }
        }
        Ok(hits)
    }

    async fn system_info(&self) -> PlatformResult<SystemInfo> {
        Ok(SystemInfo {
            os: "Mock OS".into(),
            os_version: "1.0".into(),
            hostname: "mock-host".into(),
            cpu_arch: std::env::consts::ARCH.into(),
            total_memory_mb: Some(32768),
            available_memory_mb: Some(16384),
            monitors: self.monitors().await?,
            backend: "mock".into(),
        })
    }

    async fn monitors(&self) -> PlatformResult<Vec<MonitorInfo>> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .monitors
            .clone())
    }

    async fn accessibility_tree(
        &self,
        window_id: Option<u64>,
        options: &AxTreeOptions,
    ) -> PlatformResult<AxTree> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let title = window_id
            .and_then(|id| {
                state
                    .windows
                    .iter()
                    .find(|w| w.id == id)
                    .map(|w| w.title.clone())
            })
            .or_else(|| {
                state.active_window_id.and_then(|id| {
                    state
                        .windows
                        .iter()
                        .find(|w| w.id == id)
                        .map(|w| w.title.clone())
                })
            })
            .unwrap_or_else(|| "Mock Window".into());
        let mut nodes: Vec<AxNode> = state
            .ax_nodes
            .iter()
            .filter(|n| n.depth <= options.max_depth)
            .take(options.max_nodes as usize)
            .cloned()
            .collect();
        let truncated = state.ax_nodes.len() > nodes.len();
        // Ensure root title matches the requested window for cleaner tests.
        if let Some(root) = nodes.first_mut() {
            root.name = title.clone();
        }
        Ok(AxTree {
            window_id,
            title,
            nodes,
            truncated,
            captured_at_unix_ms: now_unix_ms(),
        })
    }

    async fn invoke_element(
        &self,
        _window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(node) = state
            .ax_nodes
            .iter()
            .find(|n| n.runtime_id == runtime_id)
            .cloned()
        else {
            return Err(PlatformError::NotFound(format!("element {runtime_id}")));
        };
        if !node.patterns.iter().any(|p| p == "invoke") {
            return Err(PlatformError::Backend(format!(
                "element {runtime_id} does not support invoke"
            )));
        }
        state.input_log.push(format!("invoke {runtime_id}"));
        Ok(ok(format!("invoked '{runtime_id}' ({})", node.name)))
    }

    async fn set_element_value(
        &self,
        _window_id: u64,
        runtime_id: &str,
        value: &str,
    ) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(node) = state
            .ax_nodes
            .iter_mut()
            .find(|n| n.runtime_id == runtime_id)
        else {
            return Err(PlatformError::NotFound(format!("element {runtime_id}")));
        };
        if !node.patterns.iter().any(|p| p == "value") {
            return Err(PlatformError::Backend(format!(
                "element {runtime_id} does not support value"
            )));
        }
        node.value = Some(value.to_string());
        state.input_log.push(format!("set_value {runtime_id}"));
        Ok(ok(format!("set value of '{runtime_id}'")))
    }

    async fn focus_element(
        &self,
        _window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.ax_nodes.iter().any(|n| n.runtime_id == runtime_id) {
            return Err(PlatformError::NotFound(format!("element {runtime_id}")));
        }
        for node in &mut state.ax_nodes {
            node.focused = node.runtime_id == runtime_id;
        }
        state.input_log.push(format!("focus_element {runtime_id}"));
        Ok(ok(format!("focused element '{runtime_id}'")))
    }

    async fn element_bounds(
        &self,
        _window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<Option<Rect>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(state
            .ax_nodes
            .iter()
            .find(|n| n.runtime_id == runtime_id)
            .and_then(|n| n.bounds))
    }

    async fn focused_element_bounds(&self) -> PlatformResult<Option<Rect>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bounds) = state
            .ax_nodes
            .iter()
            .find(|n| n.focused)
            .and_then(|n| n.bounds)
        {
            return Ok(Some(bounds));
        }
        Ok(state
            .active_window_id
            .and_then(|id| state.windows.iter().find(|w| w.id == id))
            .map(|w| w.bounds))
    }

    async fn read_clipboard(&self) -> PlatformResult<String> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clipboard
            .clone())
    }

    async fn write_clipboard(&self, text: &str) -> PlatformResult<ActionResult> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clipboard = text.to_string();
        Ok(ok("clipboard updated (mock)"))
    }

    async fn move_file(&self, from: &str, to: &str) -> PlatformResult<ActionResult> {
        std::fs::rename(from, to)
            .map_err(|e| PlatformError::Backend(format!("move failed: {e}")))?;
        Ok(ok(format!("moved '{from}' to '{to}'")))
    }

    async fn delete_file(&self, path: &str, _permanent: bool) -> PlatformResult<ActionResult> {
        let p = std::path::Path::new(path);
        if p.is_dir() {
            std::fs::remove_dir_all(p)
                .map_err(|e| PlatformError::Backend(format!("delete failed: {e}")))?;
        } else {
            std::fs::remove_file(p)
                .map_err(|e| PlatformError::Backend(format!("delete failed: {e}")))?;
        }
        Ok(ok(format!("deleted '{path}'")))
    }

    async fn capture_screen(&self, _request: &CaptureRequest) -> PlatformResult<ScreenFrame> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(msg) = state.fail_next.clone() {
            return Err(PlatformError::Backend(msg));
        }
        let (width, height) = state.screen_size;
        let seed = state.screen_seed;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (i as u32) % width;
            let y = (i as u32) / width;
            px[0] = ((x + seed as u32) % 256) as u8;
            px[1] = ((y + seed as u32) % 256) as u8;
            px[2] = (seed % 256) as u8;
            px[3] = 255;
        }
        let mut hasher = Sha256::new();
        hasher.update(&rgba);
        let content_hash = hex::encode(hasher.finalize());
        Ok(ScreenFrame {
            width,
            height,
            scale_factor: 1.0,
            monitor_id: Some(1),
            window_id: None,
            captured_at_unix_ms: now_unix_ms(),
            origin_x: 0,
            origin_y: 0,
            content_hash,
            rgba,
        })
    }

    async fn pointer_position(&self) -> PlatformResult<Option<(i32, i32)>> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .user_pointer)
    }

    async fn move_pointer(&self, x: i32, y: i32) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pointers.push((x, y));
        state.input_log.push(format!("move_pointer {x},{y}"));
        Ok(ok(format!("pointer moved to ({x},{y}) (mock)")))
    }

    async fn click(
        &self,
        x: i32,
        y: i32,
        button: MouseButton,
        count: u32,
    ) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .input_log
            .push(format!("click {button:?} x{count} at {x},{y}"));
        Ok(ok(format!("clicked at ({x},{y}) (mock)")))
    }

    async fn type_text(&self, text: &str) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.input_log.push(format!("type {text}"));
        Ok(ok(format!("typed {} chars (mock)", text.chars().count())))
    }

    async fn press_keys(&self, keys: &[String]) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.input_log.push(format!("keys {}", keys.join("+")));
        Ok(ok(format!("pressed {} (mock)", keys.join("+"))))
    }

    async fn scroll(
        &self,
        x: Option<i32>,
        y: Option<i32>,
        delta_x: i32,
        delta_y: i32,
    ) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(x), Some(y)) = (x, y) {
            state.pointers.push((x, y));
        }
        state.scrolls.push((delta_x, delta_y));
        state.input_log.push(format!("scroll {delta_x},{delta_y}"));
        Ok(ok(format!("scrolled ({delta_x},{delta_y}) (mock)")))
    }

    async fn drag(
        &self,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    ) -> PlatformResult<ActionResult> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .input_log
            .push(format!("drag {from_x},{from_y}->{to_x},{to_y}"));
        Ok(ok(format!(
            "dragged from ({from_x},{from_y}) to ({to_x},{to_y}) (mock)"
        )))
    }
}

// Explicitly mark unsupported operations helper as used for future adapters.
#[allow(dead_code)]
fn _unsupported_marker() {
    let _ = unsupported::<()>;
}
