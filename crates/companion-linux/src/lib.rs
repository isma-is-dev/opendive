//! Linux platform adapter for OpenCode Companion.
//!
//! The adapter shells out to the usual X11/Wayland desktop tools (`wmctrl`,
//! `xdotool`, `grim`, `import`, `wl-copy`, `ydotool`, `wtype`, ...). It detects
//! the session type and which tools exist, reports an honest capability matrix
//! and returns [`PlatformError::Unsupported`] for everything it cannot do.
//! It compiles on every platform, but every operation is Unsupported unless it
//! actually runs on Linux.
//!
//! Experimental: verified by compilation and pure-logic unit tests only; it
//! has not been exercised on a real Linux desktop.

mod commands;
mod env;
mod parse;

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use companion_platform::{PlatformBackend, PlatformError, PlatformResult};
use companion_protocol::{
    ActionResult, AxTree, AxTreeOptions, CaptureRequest, FileHit, MonitorInfo, MouseButton,
    PlatformCapabilities, ProcessInfo, Rect, ScreenFrame, SupportLevel, SystemInfo, WindowInfo,
};

use commands::{
    gnome_screenshot_args, grim_args, import_args, scrot_args, wtype_key_args, wtype_text_args,
    xdotool_click_args, xdotool_drag_args, xdotool_key_args, xdotool_move_args,
    xdotool_scroll_args, xdotool_type_args, ydotool_click_args, ydotool_move_args,
};
use env::{detect_session, find_tool, SessionType, ToolSet};
use parse::{
    parse_meminfo_mb, parse_os_release_pretty, parse_wmctrl_lp_line, parse_xprop_active_window,
    parse_xrandr_query, utc_timestamp,
};

/// Linux computer-use backend with X11/Wayland capability detection.
#[derive(Debug, Clone)]
pub struct LinuxBackend {
    session: SessionType,
    tools: ToolSet,
    os_version: String,
}

impl LinuxBackend {
    pub fn new() -> Self {
        Self {
            session: detect_session(|key| std::env::var(key).ok()),
            tools: ToolSet::detect(),
            os_version: read_os_version(),
        }
    }

    /// Construct a backend with explicit detection results (used by tests and
    /// by embedders that already know the session/tool situation).
    pub fn with_parts(session: SessionType, tools: ToolSet) -> Self {
        Self {
            session,
            tools,
            os_version: read_os_version(),
        }
    }

    pub fn session(&self) -> SessionType {
        self.session
    }

    pub fn tools(&self) -> &ToolSet {
        &self.tools
    }

    fn backend_name(&self) -> &'static str {
        match self.session {
            SessionType::Wayland => "linux-wayland-cli",
            SessionType::X11 => "linux-x11-cli",
            SessionType::Headless => "linux-headless-cli",
        }
    }

    fn require_x11_wmctrl(&self) -> PlatformResult<()> {
        if self.session != SessionType::X11 {
            return Err(PlatformError::Unsupported(format!(
                "window management requires an X11 session (current: {}); Wayland compositors do not expose a standard window-control protocol and wmctrl only sees XWayland windows",
                self.session.label()
            )));
        }
        if !self.tools.wmctrl {
            return Err(PlatformError::Unsupported(
                "wmctrl not found; install wmctrl for X11 window management".to_string(),
            ));
        }
        Ok(())
    }

    async fn active_window_id(&self) -> Option<u64> {
        if self.tools.xprop {
            if let Ok(output) = run_command(
                "xprop",
                &["-root".to_string(), "_NET_ACTIVE_WINDOW".to_string()],
            )
            .await
            {
                if output.status.success() {
                    if let Some(id) = parse_xprop_active_window(&stdout_text(&output)) {
                        return Some(id);
                    }
                }
            }
        }
        if self.tools.xdotool {
            if let Ok(output) = run_command("xdotool", &["getactivewindow".to_string()]).await {
                if output.status.success() {
                    return stdout_text(&output).trim().parse().ok();
                }
            }
        }
        None
    }

    fn clipboard_read_command(&self) -> Option<(&'static str, Vec<String>)> {
        match self.session {
            SessionType::Wayland if self.tools.wl_paste => {
                Some(("wl-paste", vec!["--no-newline".to_string()]))
            }
            SessionType::X11 if self.tools.xclip => Some((
                "xclip",
                vec![
                    "-selection".to_string(),
                    "clipboard".to_string(),
                    "-o".to_string(),
                ],
            )),
            SessionType::X11 if self.tools.xsel => Some((
                "xsel",
                vec!["--clipboard".to_string(), "--output".to_string()],
            )),
            _ => None,
        }
    }

    fn clipboard_write_command(&self) -> Option<(&'static str, Vec<String>)> {
        match self.session {
            SessionType::Wayland if self.tools.wl_copy => Some(("wl-copy", Vec::new())),
            SessionType::X11 if self.tools.xclip => Some((
                "xclip",
                vec![
                    "-selection".to_string(),
                    "clipboard".to_string(),
                    "-i".to_string(),
                ],
            )),
            SessionType::X11 if self.tools.xsel => Some((
                "xsel",
                vec!["--clipboard".to_string(), "--input".to_string()],
            )),
            _ => None,
        }
    }

    fn clipboard_unsupported(&self) -> PlatformError {
        match self.session {
            SessionType::Wayland => PlatformError::Unsupported(
                "clipboard on Wayland requires wl-clipboard (wl-copy/wl-paste)".to_string(),
            ),
            SessionType::X11 => {
                PlatformError::Unsupported("clipboard on X11 requires xclip or xsel".to_string())
            }
            SessionType::Headless => PlatformError::Unsupported(
                "clipboard requires a Wayland or X11 session".to_string(),
            ),
        }
    }

    fn input_unsupported(&self, what: &str) -> PlatformError {
        match self.session {
            SessionType::Wayland => PlatformError::Unsupported(format!(
                "{what} requires ydotool or wtype on Wayland (ydotool needs a running ydotoold daemon)"
            )),
            SessionType::X11 => {
                PlatformError::Unsupported(format!("{what} requires xdotool on X11"))
            }
            SessionType::Headless => PlatformError::Unsupported(format!(
                "{what} requires a Wayland or X11 session"
            )),
        }
    }

    fn x11_capture_command(
        &self,
        request: &CaptureRequest,
        region: Option<Rect>,
        path: &str,
    ) -> PlatformResult<(&'static str, Vec<String>)> {
        if self.tools.import {
            Ok(("import", import_args(request.window_id, region, path)))
        } else if self.tools.scrot {
            if request.window_id.is_some() {
                return Err(PlatformError::Unsupported(
                    "scrot cannot capture a window by id; install ImageMagick (import)".to_string(),
                ));
            }
            Ok(("scrot", scrot_args(region, path)))
        } else if self.tools.gnome_screenshot {
            if request.window_id.is_some() || region.is_some() {
                return Err(PlatformError::Unsupported(
                    "gnome-screenshot fallback captures the full screen only; install ImageMagick (import) for region or window capture"
                        .to_string(),
                ));
            }
            Ok(("gnome-screenshot", gnome_screenshot_args(path)))
        } else {
            Err(PlatformError::Unsupported(
                "no supported screenshot tool found; install imagemagick (import), scrot or gnome-screenshot"
                    .to_string(),
            ))
        }
    }
}

impl Default for LinuxBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn require_linux() -> PlatformResult<()> {
    if cfg!(target_os = "linux") {
        Ok(())
    } else {
        Err(PlatformError::Unsupported(
            "Linux backend only available on Linux".to_string(),
        ))
    }
}

fn read_os_version() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| parse_os_release_pretty(&text))
        .unwrap_or_else(|| "unknown".to_string())
}

fn validate_no_nul(value: &str, label: &str) -> PlatformResult<()> {
    if value.contains('\0') {
        Err(PlatformError::InvalidRequest(format!(
            "{label} must not contain NUL"
        )))
    } else {
        Ok(())
    }
}

fn validate_name(name: &str) -> PlatformResult<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PlatformError::InvalidRequest(
            "application name must not be empty".to_string(),
        ));
    }
    validate_no_nul(name, "application name")?;
    Ok(name)
}

fn validate_path(path: &str) -> PlatformResult<&str> {
    if path.trim().is_empty() {
        return Err(PlatformError::InvalidRequest(
            "path must not be empty".to_string(),
        ));
    }
    validate_no_nul(path, "path")?;
    Ok(path)
}

fn validate_rect(rect: Rect) -> PlatformResult<Rect> {
    if rect.width <= 0 || rect.height <= 0 {
        return Err(PlatformError::InvalidRequest(
            "capture region must have a positive width and height".to_string(),
        ));
    }
    Ok(rect)
}

fn validate_window_id(window_id: u64) -> PlatformResult<()> {
    if window_id == 0 {
        return Err(PlatformError::InvalidRequest(
            "window id must not be zero".to_string(),
        ));
    }
    Ok(())
}

fn hex_window_id(window_id: u64) -> String {
    format!("0x{window_id:x}")
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn action_ok(start: Instant, message: impl Into<String>) -> ActionResult {
    ActionResult {
        ok: true,
        data: serde_json::Value::Null,
        message: message.into(),
        duration_ms: start.elapsed().as_millis() as u64,
    }
}

fn stdout_text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

async fn run_command(program: &str, args: &[String]) -> PlatformResult<std::process::Output> {
    tokio::process::Command::new(program)
        .args(args)
        .output()
        .await
        .map_err(|error| PlatformError::Backend(format!("failed to run {program}: {error}")))
}

async fn run_checked(program: &str, args: &[String]) -> PlatformResult<std::process::Output> {
    let output = run_command(program, args).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(PlatformError::Backend(format!(
            "{program} failed: {stderr}"
        )));
    }
    Ok(output)
}

async fn run_with_stdin(
    program: &str,
    args: &[String],
    input: &[u8],
) -> PlatformResult<std::process::Output> {
    use tokio::io::AsyncWriteExt;

    let mut child = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| PlatformError::Backend(format!("failed to run {program}: {error}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).await.map_err(|error| {
            PlatformError::Backend(format!("failed to write to {program}: {error}"))
        })?;
    }
    child
        .wait_with_output()
        .await
        .map_err(|error| PlatformError::Backend(format!("failed to wait for {program}: {error}")))
}

fn fallback_monitor() -> MonitorInfo {
    let bounds = Rect::new(0, 0, 1920, 1080);
    MonitorInfo {
        id: 0,
        name: "primary (inferred 1920x1080)".to_string(),
        bounds,
        work_area: bounds,
        scale_factor: 1.0,
        is_primary: true,
    }
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn capture_temp_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "companion-linux-capture-{}-{}.png",
        std::process::id(),
        now_unix_ms()
    ))
}

fn decode_png_frame(
    bytes: &[u8],
    request: &CaptureRequest,
    origin: (i32, i32),
) -> PlatformResult<ScreenFrame> {
    let image = image::load_from_memory(bytes).map_err(|error| {
        PlatformError::Backend(format!("failed to decode screenshot PNG: {error}"))
    })?;
    let rgba = image.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    if width == 0 || height == 0 {
        return Err(PlatformError::Backend(
            "screenshot had zero dimensions".to_string(),
        ));
    }
    let raw = rgba.into_raw();
    let content_hash = sha256_hex(&raw);
    Ok(ScreenFrame {
        width,
        height,
        scale_factor: 1.0,
        monitor_id: request.monitor,
        window_id: request.window_id,
        captured_at_unix_ms: now_unix_ms(),
        origin_x: origin.0,
        origin_y: origin.1,
        content_hash,
        rgba: raw,
    })
}

fn search_files_blocking(root: &Path, query: &str, limit: usize) -> PlatformResult<Vec<FileHit>> {
    let needle = query.to_lowercase();
    let mut hits = Vec::new();
    let walker = walkdir::WalkDir::new(root)
        .max_depth(16)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
        });
    for entry in walker {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.to_lowercase().contains(&needle) {
            continue;
        }
        let metadata = entry.metadata().ok();
        hits.push(FileHit {
            path: entry.path().to_string_lossy().to_string(),
            name,
            is_dir: entry.file_type().is_dir(),
            size_bytes: metadata
                .as_ref()
                .filter(|metadata| metadata.is_file())
                .map(|metadata| metadata.len())
                .unwrap_or(0),
            modified_unix_ms: metadata
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as u64),
        });
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}

#[async_trait]
impl PlatformBackend for LinuxBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        let tools = &self.tools;
        let screen_capture = match self.session {
            SessionType::Wayland if tools.grim => SupportLevel::Partial,
            SessionType::X11 if tools.import || tools.scrot || tools.gnome_screenshot => {
                SupportLevel::Partial
            }
            _ => SupportLevel::None,
        };
        let input_injection = match self.session {
            SessionType::Wayland if tools.ydotool || tools.wtype => SupportLevel::Partial,
            SessionType::X11 if tools.xdotool => SupportLevel::Partial,
            _ => SupportLevel::None,
        };
        let window_management = if self.session == SessionType::X11 && tools.wmctrl {
            SupportLevel::Partial
        } else {
            SupportLevel::None
        };
        let clipboard = match self.session {
            SessionType::Wayland if tools.wl_copy && tools.wl_paste => SupportLevel::Full,
            SessionType::X11 if tools.xclip || tools.xsel => SupportLevel::Full,
            _ => SupportLevel::None,
        };
        let mut notes = vec![
            format!("session detected: {}", self.session.label()),
            "experimental; verified only by compilation and pure logic tests; not yet verified on a real Linux desktop".to_string(),
            "AT-SPI accessibility adapter is not implemented; semantic tree, invoke, set-value and focus are unavailable (use visual capture plus coordinate input)".to_string(),
            "HiDPI scale factors are reported as 1.0; screen coordinates are not scaled".to_string(),
        ];
        match self.session {
            SessionType::Wayland => {
                notes.push("Wayland: no standard window-control protocol; window management is unavailable (wmctrl only sees XWayland windows)".to_string());
                notes.push("Wayland: screenshots use grim, clipboard uses wl-clipboard, input uses ydotool/wtype; monitor enumeration falls back to one inferred 1920x1080 display".to_string());
            }
            SessionType::X11 => {
                notes.push("X11: window management requires wmctrl; input injection requires xdotool; screenshots use import/scrot/gnome-screenshot".to_string());
                notes.push(
                    "wmctrl minimize/maximize support depends on the window manager".to_string(),
                );
            }
            SessionType::Headless => {
                notes.push(
                    "no DISPLAY or WAYLAND_DISPLAY detected; most actions return Unsupported"
                        .to_string(),
                );
            }
        }
        if tools.ydotool {
            notes.push(
                "ydotool requires a running ydotoold daemon and access to /dev/uinput".to_string(),
            );
        }
        PlatformCapabilities {
            platform: "linux".to_string(),
            os_version: self.os_version.clone(),
            backend: self.backend_name().to_string(),
            accessibility_tree: SupportLevel::None,
            screen_capture,
            input_injection,
            window_management,
            clipboard,
            global_hotkeys: SupportLevel::None,
            ocr: SupportLevel::None,
            notes,
        }
    }

    async fn windows(&self) -> PlatformResult<Vec<WindowInfo>> {
        require_linux()?;
        self.require_x11_wmctrl()?;
        let output = run_checked("wmctrl", &["-lpG".to_string()]).await?;
        let mut windows: Vec<WindowInfo> = stdout_text(&output)
            .lines()
            .filter_map(parse_wmctrl_lp_line)
            .collect();
        if let Some(active) = self.active_window_id().await {
            for window in &mut windows {
                window.is_foreground = window.id == active;
            }
        }
        Ok(windows)
    }

    async fn active_window(&self) -> PlatformResult<Option<WindowInfo>> {
        require_linux()?;
        self.require_x11_wmctrl()?;
        let windows = self.windows().await?;
        Ok(windows.into_iter().find(|window| window.is_foreground))
    }

    async fn processes(&self) -> PlatformResult<Vec<ProcessInfo>> {
        require_linux()?;
        let output = run_checked("ps", &["-eo".to_string(), "pid=,comm=".to_string()]).await?;
        Ok(stdout_text(&output)
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() {
                    return None;
                }
                let (pid, comm) = line.split_once(char::is_whitespace)?;
                let pid: u32 = pid.trim().parse().ok()?;
                let comm = comm.trim();
                if comm.is_empty() {
                    return None;
                }
                let name = Path::new(comm)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| comm.to_string());
                Some(ProcessInfo {
                    pid,
                    name,
                    exe: Some(comm.to_string()),
                })
            })
            .collect())
    }

    async fn open_application(&self, name: &str, args: &[String]) -> PlatformResult<ActionResult> {
        require_linux()?;
        let start = Instant::now();
        let name = validate_name(name)?;
        for argument in args {
            validate_no_nul(argument, "application argument")?;
        }
        if let Some(binary) = find_tool(name) {
            let mut command = tokio::process::Command::new(&binary);
            command.args(args);
            let mut child = command.spawn().map_err(|error| {
                PlatformError::Backend(format!("failed to launch {}: {error}", binary.display()))
            })?;
            let pid = child.id().unwrap_or(0);
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            return Ok(action_ok(start, format!("launched {name} (pid {pid})")));
        }
        if self.tools.gtk_launch {
            if !args.is_empty() {
                return Err(PlatformError::InvalidRequest(
                    "gtk-launch cannot pass extra arguments; install the application binary in PATH to pass args"
                        .to_string(),
                ));
            }
            run_checked("gtk-launch", &[name.to_string()]).await?;
            return Ok(action_ok(
                start,
                format!("launched desktop entry {name} via gtk-launch"),
            ));
        }
        Err(PlatformError::NotFound(format!(
            "application {name:?} was not found in PATH and gtk-launch is unavailable"
        )))
    }

    async fn open_path(&self, path: &str) -> PlatformResult<ActionResult> {
        require_linux()?;
        let start = Instant::now();
        let path = validate_path(path)?;
        if !self.tools.xdg_open {
            return Err(PlatformError::Unsupported(
                "xdg-open not found; install xdg-utils".to_string(),
            ));
        }
        let mut child = tokio::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|error| PlatformError::Backend(format!("failed to run xdg-open: {error}")))?;
        let pid = child.id().unwrap_or(0);
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(action_ok(
            start,
            format!("opened {path} with xdg-open (pid {pid})"),
        ))
    }

    async fn focus_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_linux()?;
        self.require_x11_wmctrl()?;
        validate_window_id(window_id)?;
        let start = Instant::now();
        run_checked(
            "wmctrl",
            &["-i".to_string(), "-a".to_string(), hex_window_id(window_id)],
        )
        .await?;
        Ok(action_ok(start, format!("focused window {window_id}")))
    }

    async fn move_window(
        &self,
        window_id: u64,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
    ) -> PlatformResult<ActionResult> {
        require_linux()?;
        self.require_x11_wmctrl()?;
        validate_window_id(window_id)?;
        let start = Instant::now();
        let current = self
            .windows()
            .await?
            .into_iter()
            .find(|window| window.id == window_id)
            .ok_or_else(|| PlatformError::NotFound(format!("window {window_id}")))?;
        let width = width.unwrap_or(current.bounds.width);
        let height = height.unwrap_or(current.bounds.height);
        if width <= 0 || height <= 0 {
            return Err(PlatformError::InvalidRequest(
                "width and height must be greater than zero".to_string(),
            ));
        }
        run_checked(
            "wmctrl",
            &[
                "-i".to_string(),
                "-r".to_string(),
                hex_window_id(window_id),
                "-e".to_string(),
                format!("0,{x},{y},{width},{height}"),
            ],
        )
        .await?;
        Ok(action_ok(
            start,
            format!("moved window {window_id} to {x},{y} ({width}x{height})"),
        ))
    }

    async fn minimize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_linux()?;
        self.require_x11_wmctrl()?;
        validate_window_id(window_id)?;
        let start = Instant::now();
        run_checked(
            "wmctrl",
            &[
                "-i".to_string(),
                "-r".to_string(),
                hex_window_id(window_id),
                "-b".to_string(),
                "add,hidden".to_string(),
            ],
        )
        .await?;
        Ok(action_ok(start, format!("minimized window {window_id}")))
    }

    async fn maximize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_linux()?;
        self.require_x11_wmctrl()?;
        validate_window_id(window_id)?;
        let start = Instant::now();
        run_checked(
            "wmctrl",
            &[
                "-i".to_string(),
                "-r".to_string(),
                hex_window_id(window_id),
                "-b".to_string(),
                "add,maximized_vert,maximized_horz".to_string(),
            ],
        )
        .await?;
        Ok(action_ok(start, format!("maximized window {window_id}")))
    }

    async fn close_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_linux()?;
        self.require_x11_wmctrl()?;
        validate_window_id(window_id)?;
        let start = Instant::now();
        run_checked(
            "wmctrl",
            &["-i".to_string(), "-c".to_string(), hex_window_id(window_id)],
        )
        .await?;
        Ok(action_ok(start, format!("closed window {window_id}")))
    }

    async fn search_files(
        &self,
        query: &str,
        directory: Option<&str>,
        limit: u32,
    ) -> PlatformResult<Vec<FileHit>> {
        require_linux()?;
        let query = query.trim();
        if query.is_empty() {
            return Err(PlatformError::InvalidRequest(
                "search query must not be empty".to_string(),
            ));
        }
        let root = match directory {
            Some(directory) => {
                let root = PathBuf::from(directory);
                if !root.is_dir() {
                    return Err(PlatformError::NotFound(format!(
                        "directory {}",
                        root.display()
                    )));
                }
                root
            }
            None => std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))),
        };
        let query = query.to_string();
        let limit = limit.clamp(1, 1000) as usize;
        tokio::task::spawn_blocking(move || search_files_blocking(&root, &query, limit))
            .await
            .map_err(|error| PlatformError::Backend(format!("file search task failed: {error}")))?
    }

    async fn system_info(&self) -> PlatformResult<SystemInfo> {
        require_linux()?;
        let hostname = std::env::var("HOSTNAME")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::fs::read_to_string("/etc/hostname")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_else(|| "unknown".to_string());
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let monitors = self.monitors().await.unwrap_or_default();
        Ok(SystemInfo {
            os: "Linux".to_string(),
            os_version: self.os_version.clone(),
            hostname,
            cpu_arch: std::env::consts::ARCH.to_string(),
            total_memory_mb: parse_meminfo_mb(&meminfo, "MemTotal"),
            available_memory_mb: parse_meminfo_mb(&meminfo, "MemAvailable"),
            monitors,
            backend: self.backend_name().to_string(),
        })
    }

    async fn monitors(&self) -> PlatformResult<Vec<MonitorInfo>> {
        require_linux()?;
        if self.session != SessionType::Wayland && self.tools.xrandr {
            if let Ok(output) = run_command("xrandr", &["--query".to_string()]).await {
                if output.status.success() {
                    let monitors = parse_xrandr_query(&stdout_text(&output));
                    if !monitors.is_empty() {
                        return Ok(monitors);
                    }
                }
            }
        }
        Ok(vec![fallback_monitor()])
    }

    async fn accessibility_tree(
        &self,
        _window_id: Option<u64>,
        _options: &AxTreeOptions,
    ) -> PlatformResult<AxTree> {
        require_linux()?;
        Err(PlatformError::Unsupported(
            "AT-SPI adapter not implemented; use visual tools".to_string(),
        ))
    }

    async fn invoke_element(
        &self,
        _window_id: u64,
        _runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        require_linux()?;
        Err(PlatformError::Unsupported(
            "AT-SPI adapter not implemented; semantic element actions are unavailable".to_string(),
        ))
    }

    async fn set_element_value(
        &self,
        _window_id: u64,
        _runtime_id: &str,
        _value: &str,
    ) -> PlatformResult<ActionResult> {
        require_linux()?;
        Err(PlatformError::Unsupported(
            "AT-SPI adapter not implemented; semantic element actions are unavailable".to_string(),
        ))
    }

    async fn focus_element(
        &self,
        _window_id: u64,
        _runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        require_linux()?;
        Err(PlatformError::Unsupported(
            "AT-SPI adapter not implemented; semantic element actions are unavailable".to_string(),
        ))
    }

    async fn read_clipboard(&self) -> PlatformResult<String> {
        require_linux()?;
        let (program, args) = self
            .clipboard_read_command()
            .ok_or_else(|| self.clipboard_unsupported())?;
        let output = run_checked(program, &args).await?;
        Ok(stdout_text(&output))
    }

    async fn write_clipboard(&self, text: &str) -> PlatformResult<ActionResult> {
        require_linux()?;
        let start = Instant::now();
        let (program, args) = self
            .clipboard_write_command()
            .ok_or_else(|| self.clipboard_unsupported())?;
        let output = run_with_stdin(program, &args, text.as_bytes()).await?;
        if !output.status.success() {
            return Err(PlatformError::Backend(format!(
                "{program} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(action_ok(start, "clipboard updated"))
    }

    async fn move_file(&self, from: &str, to: &str) -> PlatformResult<ActionResult> {
        require_linux()?;
        let from = validate_path(from)?;
        let to = validate_path(to)?;
        let start = Instant::now();
        match std::fs::rename(from, to) {
            Ok(()) => {}
            Err(rename_error) => {
                let source = Path::new(from);
                if source.is_file() {
                    std::fs::copy(source, to).map_err(|error| {
                        PlatformError::Backend(format!("failed to copy {from}: {error}"))
                    })?;
                    std::fs::remove_file(source).map_err(|error| {
                        PlatformError::Backend(format!("failed to remove {from}: {error}"))
                    })?;
                } else {
                    return Err(PlatformError::Backend(format!(
                        "failed to move {from} to {to}: {rename_error}"
                    )));
                }
            }
        }
        Ok(action_ok(start, format!("moved {from} to {to}")))
    }

    async fn delete_file(&self, path: &str, permanent: bool) -> PlatformResult<ActionResult> {
        require_linux()?;
        let path = validate_path(path)?;
        let start = Instant::now();
        let path = Path::new(path);
        if permanent {
            if path.is_dir() {
                std::fs::remove_dir_all(path).map_err(|error| {
                    PlatformError::Backend(format!("failed to delete {}: {error}", path.display()))
                })?;
            } else {
                std::fs::remove_file(path).map_err(|error| {
                    PlatformError::Backend(format!("failed to delete {}: {error}", path.display()))
                })?;
            }
        } else {
            move_to_trash_linux(path)?;
        }
        Ok(action_ok(
            start,
            format!(
                "deleted {} ({})",
                path.display(),
                if permanent {
                    "permanent"
                } else {
                    "moved to Trash"
                }
            ),
        ))
    }

    async fn capture_screen(&self, request: &CaptureRequest) -> PlatformResult<ScreenFrame> {
        require_linux()?;
        if request.region.is_some() && request.window_id.is_some() {
            return Err(PlatformError::InvalidRequest(
                "region and windowId cannot be combined".to_string(),
            ));
        }
        let region = if let Some(region) = request.region {
            Some(validate_rect(region)?)
        } else if request.window_id.is_none() {
            match request.monitor {
                Some(monitor_id) => self
                    .monitors()
                    .await
                    .ok()
                    .and_then(|monitors| monitors.into_iter().find(|m| m.id == monitor_id))
                    .map(|monitor| monitor.bounds),
                None => None,
            }
        } else {
            None
        };
        let origin = region.map(|region| (region.x, region.y)).unwrap_or((0, 0));
        match self.session {
            SessionType::Wayland => {
                if !self.tools.grim {
                    return Err(PlatformError::Unsupported(
                        "grim not found; install grim for Wayland screen capture".to_string(),
                    ));
                }
                if request.window_id.is_some() {
                    return Err(PlatformError::Unsupported(
                        "grim cannot capture a window by id; pass a region or monitor".to_string(),
                    ));
                }
                let output = run_checked("grim", &grim_args(region)).await?;
                decode_png_frame(&output.stdout, request, origin)
            }
            SessionType::X11 => {
                let path = capture_temp_path();
                let path_text = path.to_string_lossy().to_string();
                let (program, args) = self.x11_capture_command(request, region, &path_text)?;
                let output = run_command(program, &args).await?;
                if !output.status.success() {
                    let _ = std::fs::remove_file(&path);
                    return Err(PlatformError::Backend(format!(
                        "{program} failed: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )));
                }
                let bytes = std::fs::read(&path).map_err(|error| {
                    PlatformError::Backend(format!(
                        "{program} did not produce {}: {error}",
                        path.display()
                    ))
                })?;
                let _ = std::fs::remove_file(&path);
                decode_png_frame(&bytes, request, origin)
            }
            SessionType::Headless => Err(PlatformError::Unsupported(
                "screen capture requires an X11 or Wayland session".to_string(),
            )),
        }
    }

    async fn move_pointer(&self, x: i32, y: i32) -> PlatformResult<ActionResult> {
        require_linux()?;
        let start = Instant::now();
        if self.session == SessionType::Wayland && self.tools.ydotool {
            run_checked("ydotool", &ydotool_move_args(x, y)).await?;
        } else if self.tools.xdotool {
            run_checked("xdotool", &xdotool_move_args(x, y)).await?;
        } else {
            return Err(self.input_unsupported("pointer movement"));
        }
        Ok(action_ok(start, format!("pointer moved to {x},{y}")))
    }

    async fn click(
        &self,
        x: i32,
        y: i32,
        button: MouseButton,
        count: u32,
    ) -> PlatformResult<ActionResult> {
        require_linux()?;
        if count == 0 {
            return Err(PlatformError::InvalidRequest(
                "click count must be at least 1".to_string(),
            ));
        }
        let count = count.min(10);
        let start = Instant::now();
        if self.session == SessionType::Wayland && self.tools.ydotool {
            run_checked("ydotool", &ydotool_move_args(x, y)).await?;
            for _ in 0..count {
                run_checked("ydotool", &ydotool_click_args(button)).await?;
            }
        } else if self.tools.xdotool {
            run_checked("xdotool", &xdotool_click_args(x, y, button, count)).await?;
        } else {
            return Err(self.input_unsupported("clicking"));
        }
        Ok(action_ok(start, format!("clicked {x},{y}")))
    }

    async fn type_text(&self, text: &str) -> PlatformResult<ActionResult> {
        require_linux()?;
        validate_no_nul(text, "text")?;
        if text.is_empty() {
            return Err(PlatformError::InvalidRequest(
                "text must not be empty".to_string(),
            ));
        }
        let start = Instant::now();
        if self.session == SessionType::Wayland && self.tools.wtype {
            run_checked("wtype", &wtype_text_args(text)).await?;
        } else if self.tools.xdotool {
            run_checked("xdotool", &xdotool_type_args(text)).await?;
        } else {
            return Err(self.input_unsupported("typing"));
        }
        Ok(action_ok(start, "typed text"))
    }

    async fn press_keys(&self, keys: &[String]) -> PlatformResult<ActionResult> {
        require_linux()?;
        let start = Instant::now();
        if self.session == SessionType::Wayland && self.tools.wtype {
            let args = wtype_key_args(keys).map_err(PlatformError::Unsupported)?;
            run_checked("wtype", &args).await?;
        } else if self.tools.xdotool {
            run_checked("xdotool", &xdotool_key_args(keys)).await?;
        } else {
            return Err(self.input_unsupported("pressing keys"));
        }
        Ok(action_ok(start, "pressed keys"))
    }

    async fn scroll(
        &self,
        _x: Option<i32>,
        _y: Option<i32>,
        delta_x: i32,
        delta_y: i32,
    ) -> PlatformResult<ActionResult> {
        require_linux()?;
        if delta_x == 0 && delta_y == 0 {
            return Err(PlatformError::InvalidRequest(
                "deltaX and deltaY are both zero".to_string(),
            ));
        }
        let start = Instant::now();
        if self.tools.xdotool {
            run_checked("xdotool", &xdotool_scroll_args(delta_x, delta_y)).await?;
        } else {
            return Err(PlatformError::Unsupported(
                "scrolling requires xdotool (X11/XWayland); no Wayland scroll tool is implemented"
                    .to_string(),
            ));
        }
        Ok(action_ok(start, "scrolled"))
    }

    async fn drag(
        &self,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    ) -> PlatformResult<ActionResult> {
        require_linux()?;
        let start = Instant::now();
        if self.tools.xdotool {
            run_checked("xdotool", &xdotool_drag_args(from_x, from_y, to_x, to_y)).await?;
        } else {
            return Err(PlatformError::Unsupported(
                "drag requires xdotool (X11/XWayland); no Wayland drag tool is implemented"
                    .to_string(),
            ));
        }
        Ok(action_ok(
            start,
            format!("dragged from {from_x},{from_y} to {to_x},{to_y}"),
        ))
    }
}

fn move_to_trash_linux(path: &Path) -> PlatformResult<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
        PlatformError::Unsupported("cannot locate the Trash without $HOME".to_string())
    })?;
    let trash = home.join(".local/share/Trash");
    let files = trash.join("files");
    let info = trash.join("info");
    std::fs::create_dir_all(&files)
        .map_err(|error| PlatformError::Backend(format!("failed to create Trash: {error}")))?;
    std::fs::create_dir_all(&info)
        .map_err(|error| PlatformError::Backend(format!("failed to create Trash: {error}")))?;
    let name = path
        .file_name()
        .ok_or_else(|| PlatformError::InvalidRequest("path has no file name".to_string()))?
        .to_string_lossy()
        .to_string();
    let mut target = files.join(&name);
    let mut counter = 1;
    while target.exists() {
        target = files.join(format!("{name}.{counter}"));
        counter += 1;
    }
    std::fs::rename(path, &target).map_err(|error| {
        PlatformError::Backend(format!(
            "failed to move {} to Trash: {error}",
            path.display()
        ))
    })?;
    let target_name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| name.clone());
    let info_path = info.join(format!("{target_name}.trashinfo"));
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let contents = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        path.to_string_lossy().replace('\n', " "),
        utc_timestamp(seconds)
    );
    // The .trashinfo file is best effort; the file itself is already moved.
    let _ = std::fs::write(info_path, contents);
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_tools() -> ToolSet {
        ToolSet {
            wmctrl: true,
            xdotool: true,
            xrandr: true,
            xprop: true,
            grim: true,
            import: true,
            scrot: true,
            gnome_screenshot: true,
            wl_copy: true,
            wl_paste: true,
            xclip: true,
            xsel: true,
            ydotool: true,
            wtype: true,
            gtk_launch: true,
            xdg_open: true,
        }
    }

    #[test]
    fn platform_gate_is_honest() {
        if cfg!(target_os = "linux") {
            assert!(require_linux().is_ok());
        } else {
            match require_linux() {
                Err(PlatformError::Unsupported(message)) => {
                    assert!(message.contains("only available on Linux"));
                }
                other => panic!("expected Unsupported, got {other:?}"),
            }
        }
    }

    #[test]
    fn x11_capabilities_are_honest() {
        let backend = LinuxBackend::with_parts(SessionType::X11, all_tools());
        let capabilities = backend.capabilities();
        assert_eq!(capabilities.platform, "linux");
        assert_eq!(capabilities.backend, "linux-x11-cli");
        assert_eq!(capabilities.accessibility_tree, SupportLevel::None);
        assert_eq!(capabilities.screen_capture, SupportLevel::Partial);
        assert_eq!(capabilities.input_injection, SupportLevel::Partial);
        assert_eq!(capabilities.window_management, SupportLevel::Partial);
        assert_eq!(capabilities.clipboard, SupportLevel::Full);
        assert_eq!(capabilities.global_hotkeys, SupportLevel::None);
        assert_eq!(capabilities.ocr, SupportLevel::None);
        assert!(capabilities
            .notes
            .iter()
            .any(|note| note.contains("AT-SPI accessibility adapter is not implemented")));
        assert!(capabilities
            .notes
            .iter()
            .any(|note| note
                .contains("experimental; verified only by compilation and pure logic tests")));
    }

    #[test]
    fn wayland_capabilities_are_honest() {
        let backend = LinuxBackend::with_parts(SessionType::Wayland, all_tools());
        let capabilities = backend.capabilities();
        assert_eq!(capabilities.backend, "linux-wayland-cli");
        assert_eq!(capabilities.accessibility_tree, SupportLevel::None);
        assert_eq!(capabilities.window_management, SupportLevel::None);
        assert_eq!(capabilities.screen_capture, SupportLevel::Partial);
        assert_eq!(capabilities.input_injection, SupportLevel::Partial);
        assert_eq!(capabilities.clipboard, SupportLevel::Full);
        assert!(capabilities
            .notes
            .iter()
            .any(|note| note.contains("Wayland")));
    }

    #[test]
    fn headless_capabilities_are_all_unavailable() {
        let backend = LinuxBackend::with_parts(SessionType::Headless, all_tools());
        let capabilities = backend.capabilities();
        assert_eq!(capabilities.backend, "linux-headless-cli");
        assert_eq!(capabilities.accessibility_tree, SupportLevel::None);
        assert_eq!(capabilities.screen_capture, SupportLevel::None);
        assert_eq!(capabilities.input_injection, SupportLevel::None);
        assert_eq!(capabilities.window_management, SupportLevel::None);
        assert_eq!(capabilities.clipboard, SupportLevel::None);
    }

    #[test]
    fn missing_tools_lower_capabilities() {
        let backend = LinuxBackend::with_parts(SessionType::X11, ToolSet::default());
        let capabilities = backend.capabilities();
        assert_eq!(capabilities.screen_capture, SupportLevel::None);
        assert_eq!(capabilities.input_injection, SupportLevel::None);
        assert_eq!(capabilities.window_management, SupportLevel::None);
        assert_eq!(capabilities.clipboard, SupportLevel::None);
    }

    #[test]
    fn window_management_requires_x11_and_wmctrl() {
        let wayland = LinuxBackend::with_parts(SessionType::Wayland, all_tools());
        assert!(wayland.require_x11_wmctrl().is_err());

        let x11_no_wmctrl = LinuxBackend::with_parts(
            SessionType::X11,
            ToolSet {
                wmctrl: false,
                ..all_tools()
            },
        );
        assert!(x11_no_wmctrl.require_x11_wmctrl().is_err());

        let x11 = LinuxBackend::with_parts(SessionType::X11, all_tools());
        assert!(x11.require_x11_wmctrl().is_ok());
    }

    #[test]
    fn clipboard_tools_follow_session_and_tools() {
        let x11 = LinuxBackend::with_parts(
            SessionType::X11,
            ToolSet {
                xclip: true,
                ..ToolSet::default()
            },
        );
        assert_eq!(
            x11.clipboard_read_command().map(|(program, _)| program),
            Some("xclip")
        );
        assert_eq!(
            x11.clipboard_write_command().map(|(program, _)| program),
            Some("xclip")
        );

        let wayland_without_wl_clipboard = LinuxBackend::with_parts(
            SessionType::Wayland,
            ToolSet {
                xclip: true,
                ..ToolSet::default()
            },
        );
        assert!(wayland_without_wl_clipboard
            .clipboard_read_command()
            .is_none());

        let wayland = LinuxBackend::with_parts(
            SessionType::Wayland,
            ToolSet {
                wl_copy: true,
                wl_paste: true,
                ..ToolSet::default()
            },
        );
        assert_eq!(
            wayland.clipboard_read_command().map(|(program, _)| program),
            Some("wl-paste")
        );
        assert_eq!(
            wayland
                .clipboard_write_command()
                .map(|(program, _)| program),
            Some("wl-copy")
        );

        let headless = LinuxBackend::with_parts(SessionType::Headless, all_tools());
        assert!(headless.clipboard_read_command().is_none());
    }

    #[test]
    fn capture_tool_preference_is_honest() {
        let request = CaptureRequest::default();
        let backend = LinuxBackend::with_parts(
            SessionType::X11,
            ToolSet {
                import: true,
                ..ToolSet::default()
            },
        );
        let (program, _) = backend
            .x11_capture_command(&request, None, "/tmp/a.png")
            .unwrap();
        assert_eq!(program, "import");

        let backend = LinuxBackend::with_parts(
            SessionType::X11,
            ToolSet {
                scrot: true,
                ..ToolSet::default()
            },
        );
        let window_request = CaptureRequest {
            window_id: Some(1),
            ..CaptureRequest::default()
        };
        assert!(backend
            .x11_capture_command(&window_request, None, "/tmp/a.png")
            .is_err());

        let backend = LinuxBackend::with_parts(SessionType::X11, ToolSet::default());
        assert!(backend
            .x11_capture_command(&request, None, "/tmp/a.png")
            .is_err());
    }

    #[test]
    fn window_ids_are_formatted() {
        assert_eq!(hex_window_id(0x0460_0007), "0x4600007");
        assert!(validate_window_id(0).is_err());
        assert!(validate_window_id(1).is_ok());
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn png_frames_are_decoded() {
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let frame = decode_png_frame(
            &bytes,
            &CaptureRequest {
                monitor: Some(2),
                ..CaptureRequest::default()
            },
            (5, 6),
        )
        .unwrap();
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 2);
        assert_eq!(frame.monitor_id, Some(2));
        assert_eq!((frame.origin_x, frame.origin_y), (5, 6));
        assert_eq!(frame.pixel(1, 1), Some([0, 255, 0, 255]));
        assert!(decode_png_frame(b"nope", &CaptureRequest::default(), (0, 0)).is_err());
    }

    #[tokio::test]
    async fn methods_are_unsupported_off_linux() {
        if cfg!(target_os = "linux") {
            return;
        }
        let backend = LinuxBackend::new();
        match backend.windows().await {
            Err(PlatformError::Unsupported(message)) => {
                assert!(message.contains("only available on Linux"));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
        match backend
            .accessibility_tree(None, &AxTreeOptions::default())
            .await
        {
            Err(PlatformError::Unsupported(_)) => {}
            other => panic!("expected Unsupported, got {other:?}"),
        }
        match backend.read_clipboard().await {
            Err(PlatformError::Unsupported(_)) => {}
            other => panic!("expected Unsupported, got {other:?}"),
        }
        match backend.capture_screen(&CaptureRequest::default()).await {
            Err(PlatformError::Unsupported(_)) => {}
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }
}
