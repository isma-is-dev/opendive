//! macOS platform adapter for OpenCode Companion.
//!
//! The adapter drives public macOS command line tools (`osascript` with
//! System Events, `open`, `screencapture`, `pbcopy`/`pbpaste` and `cliclick`
//! when installed) instead of linking private frameworks. It compiles on every
//! platform, but every operation returns [`PlatformError::Unsupported`] unless
//! it actually runs on macOS.
//!
//! Experimental: verified by compilation and pure-logic unit tests only; it
//! has not been exercised on a real Mac.

mod applescript;

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use companion_platform::{PlatformBackend, PlatformError, PlatformResult};
use companion_protocol::{
    ActionResult, AxTree, AxTreeOptions, CaptureRequest, FileHit, MonitorInfo, MouseButton,
    PlatformCapabilities, ProcessInfo, Rect, ScreenFrame, SupportLevel, SystemInfo, WindowInfo,
};

use applescript::{
    activate_script, applescript_quote, ax_tree_script, close_window_script, decode_window_id,
    element_navigation_lines, map_osascript_error, maximize_window_script, minimize_window_script,
    move_resize_script, parse_ax_records, parse_displays_json, parse_ps_output,
    parse_window_records, system_events_script, windows_script,
};

const BACKEND_NAME: &str = "macos-cli";

/// macOS computer-use backend driven by public command line tools.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacOsBackend;

impl MacOsBackend {
    pub fn new() -> Self {
        Self
    }
}

fn require_macos() -> PlatformResult<()> {
    if cfg!(target_os = "macos") {
        Ok(())
    } else {
        Err(PlatformError::Unsupported(
            "macOS backend only available on macOS".to_string(),
        ))
    }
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

/// Locate a command line tool in `PATH` (no shell involved).
fn find_tool(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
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

async fn run_osascript(source: &str) -> PlatformResult<String> {
    let output = run_command("osascript", &["-e".to_string(), source.to_string()]).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        return Err(map_osascript_error(&stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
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

fn stdout_text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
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

fn open_application_args(name: &str, extra: &[String]) -> PlatformResult<Vec<String>> {
    let name = validate_name(name)?;
    for argument in extra {
        validate_no_nul(argument, "application argument")?;
    }
    let mut args = vec!["-a".to_string(), name.to_string()];
    if !extra.is_empty() {
        args.push("--args".to_string());
        args.extend(extra.iter().cloned());
    }
    Ok(args)
}

fn open_path_args(path: &str) -> PlatformResult<Vec<String>> {
    let path = validate_path(path)?;
    let mut args = Vec::new();
    if path.starts_with('-') {
        args.push("--".to_string());
    }
    args.push(path.to_string());
    Ok(args)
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

fn parse_memsize_mb(raw: &str) -> Option<u64> {
    let bytes: u64 = raw.trim().parse().ok()?;
    Some(bytes / (1024 * 1024))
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
        "companion-capture-{}-{}.png",
        std::process::id(),
        now_unix_ms()
    ))
}

fn screencapture_args(request: &CaptureRequest, region: Option<Rect>, path: &str) -> Vec<String> {
    let mut args = vec!["-x".to_string()];
    if let Some(window_id) = request.window_id {
        args.push("-l".to_string());
        args.push(window_id.to_string());
    } else if let Some(region) = region {
        args.push("-R".to_string());
        args.push(format!(
            "{},{},{},{}",
            region.x, region.y, region.width, region.height
        ));
    }
    args.push(path.to_string());
    args
}

fn map_screencapture_error(stderr: &str) -> PlatformError {
    let lower = stderr.to_lowercase();
    if lower.contains("permission")
        || lower.contains("not authorized")
        || lower.contains("screen recording")
        || lower.contains("denied")
    {
        PlatformError::OsPermission(
            "macOS Screen Recording permission is required for screencapture (System Settings > Privacy & Security > Screen Recording)"
                .to_string(),
        )
    } else {
        PlatformError::Backend(format!("screencapture failed: {}", stderr.trim()))
    }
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

fn cliclick_click_command(
    x: i32,
    y: i32,
    button: MouseButton,
    count: u32,
) -> PlatformResult<String> {
    if count == 0 || count > 3 {
        return Err(PlatformError::InvalidRequest(
            "click count must be between 1 and 3".to_string(),
        ));
    }
    let prefix = match button {
        MouseButton::Left => match count {
            1 => "c",
            2 => "dc",
            _ => "tc",
        },
        MouseButton::Right => {
            if count != 1 {
                return Err(PlatformError::Unsupported(
                    "cliclick supports only single right clicks".to_string(),
                ));
            }
            "rc"
        }
        MouseButton::Middle => {
            return Err(PlatformError::Unsupported(
                "middle click is not supported by cliclick".to_string(),
            ))
        }
    };
    Ok(format!("{prefix}:{x},{y}"))
}

fn cliclick_modifier(modifier: &str) -> PlatformResult<&'static str> {
    match modifier.trim().to_lowercase().as_str() {
        "cmd" | "command" | "meta" | "win" | "super" => Ok("cmd"),
        "ctrl" | "control" => Ok("ctrl"),
        "alt" | "option" | "opt" => Ok("alt"),
        "shift" => Ok("shift"),
        other => Err(PlatformError::Unsupported(format!(
            "cliclick does not support modifier {other:?}"
        ))),
    }
}

fn cliclick_key_name(key: &str) -> PlatformResult<String> {
    let key = key.trim();
    let lower = key.to_lowercase();
    let mapped = match lower.as_str() {
        "enter" | "return" => "return",
        "tab" => "tab",
        "esc" | "escape" => "escape",
        "space" => "space",
        "backspace" | "delete" => "delete",
        "up" | "arrowup" => "arrow-up",
        "down" | "arrowdown" => "arrow-down",
        "left" | "arrowleft" => "arrow-left",
        "right" | "arrowright" => "arrow-right",
        "home" => "home",
        "end" => "end",
        "pageup" => "page-up",
        "pagedown" => "page-down",
        other => {
            let is_function_key = other.starts_with('f')
                && other.len() <= 3
                && other[1..].chars().all(|c| c.is_ascii_digit());
            if other.chars().count() == 1 || is_function_key {
                other
            } else {
                return Err(PlatformError::Unsupported(format!(
                    "cliclick does not support key {key:?}"
                )));
            }
        }
    };
    Ok(mapped.to_string())
}

fn cliclick_key_script(keys: &[String]) -> PlatformResult<String> {
    if keys.is_empty() {
        return Err(PlatformError::InvalidRequest(
            "keys must not be empty".to_string(),
        ));
    }
    let mut commands = Vec::new();
    for combo in keys {
        let parts: Vec<&str> = combo
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        let Some((key, modifiers)) = parts.split_last() else {
            return Err(PlatformError::InvalidRequest(format!(
                "invalid key combination {combo:?}"
            )));
        };
        let key_name = cliclick_key_name(key)?;
        let mut modifier_names = Vec::new();
        for modifier in modifiers {
            modifier_names.push(cliclick_modifier(modifier)?);
        }
        for modifier in &modifier_names {
            commands.push(format!("kd:{modifier}"));
        }
        commands.push(format!("k:{key_name}"));
        for modifier in modifier_names.iter().rev() {
            commands.push(format!("ku:{modifier}"));
        }
    }
    Ok(commands.join(" "))
}

fn cliclick_drag_args(from_x: i32, from_y: i32, to_x: i32, to_y: i32) -> Vec<String> {
    vec![format!("dd:{from_x},{from_y}"), format!("du:{to_x},{to_y}")]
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

fn move_to_trash(path: &Path) -> PlatformResult<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
        PlatformError::Unsupported("cannot locate the Trash without $HOME".to_string())
    })?;
    let trash = home.join(".Trash");
    std::fs::create_dir_all(&trash)
        .map_err(|error| PlatformError::Backend(format!("failed to create Trash: {error}")))?;
    let name = path
        .file_name()
        .ok_or_else(|| PlatformError::InvalidRequest("path has no file name".to_string()))?
        .to_string_lossy()
        .to_string();
    let mut target = trash.join(&name);
    let mut counter = 1;
    while target.exists() {
        target = trash.join(format!("{name}.{counter}"));
        counter += 1;
    }
    std::fs::rename(path, &target).map_err(|error| {
        PlatformError::Backend(format!(
            "failed to move {} to Trash: {error}",
            path.display()
        ))
    })?;
    Ok(target)
}

#[async_trait]
impl PlatformBackend for MacOsBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        let cliclick = find_tool("cliclick").is_some();
        PlatformCapabilities {
            platform: "macos".to_string(),
            os_version: "unknown (see systemInfo)".to_string(),
            backend: BACKEND_NAME.to_string(),
            accessibility_tree: SupportLevel::Partial,
            screen_capture: SupportLevel::Partial,
            input_injection: SupportLevel::Partial,
            window_management: SupportLevel::Partial,
            clipboard: SupportLevel::Full,
            global_hotkeys: SupportLevel::None,
            ocr: SupportLevel::None,
            notes: vec![
                "experimental; verified only by compilation and pure logic tests; requires macOS Accessibility/Screen Recording permissions".to_string(),
                format!(
                    "input injection requires cliclick in PATH ({})",
                    if cliclick { "detected" } else { "not found" }
                ),
                "accessibility tree is a best-effort AppleScript breadth-first walk; System Events needs Accessibility and Automation permission".to_string(),
                "screen capture uses screencapture and needs Screen Recording permission".to_string(),
                "window management uses System Events; scroll is not implemented; clipboard uses pbcopy/pbpaste".to_string(),
                "Retina screenshots are captured in physical pixels while window coordinates are logical points; scaleFactor is reported as 1.0".to_string(),
            ],
        }
    }

    async fn windows(&self) -> PlatformResult<Vec<WindowInfo>> {
        require_macos()?;
        let output = run_osascript(&windows_script()).await?;
        Ok(parse_window_records(&output))
    }

    async fn active_window(&self) -> PlatformResult<Option<WindowInfo>> {
        require_macos()?;
        let mut windows = self.windows().await?;
        if let Some(position) = windows.iter().position(|window| window.is_foreground) {
            Ok(Some(windows.remove(position)))
        } else {
            Ok(windows.into_iter().next())
        }
    }

    async fn processes(&self) -> PlatformResult<Vec<ProcessInfo>> {
        require_macos()?;
        let output = run_checked("ps", &["-axo".to_string(), "pid=,comm=".to_string()]).await?;
        Ok(parse_ps_output(&stdout_text(&output)))
    }

    async fn open_application(&self, name: &str, args: &[String]) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let open_args = open_application_args(name, args)?;
        run_checked("open", &open_args).await?;
        Ok(action_ok(start, format!("opened application {name}")))
    }

    async fn open_path(&self, path: &str) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let open_args = open_path_args(path)?;
        run_checked("open", &open_args).await?;
        Ok(action_ok(start, format!("opened path {path}")))
    }

    async fn focus_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let window = self.resolve_window(window_id).await?;
        let app = window_app_name(&window)?;
        run_osascript(&activate_script(&app)).await?;
        Ok(action_ok(start, format!("activated {app}")))
    }

    async fn move_window(
        &self,
        window_id: u64,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
    ) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let (app, index) = self.window_target(window_id).await?;
        let script = move_resize_script(&app, index, x, y, width, height)?;
        run_osascript(&script).await?;
        Ok(action_ok(
            start,
            format!("moved window {window_id} to {x},{y}"),
        ))
    }

    async fn minimize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let (app, index) = self.window_target(window_id).await?;
        run_osascript(&minimize_window_script(&app, index)).await?;
        Ok(action_ok(start, format!("minimized window {window_id}")))
    }

    async fn maximize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let (app, index) = self.window_target(window_id).await?;
        run_osascript(&maximize_window_script(&app, index)).await?;
        Ok(action_ok(start, format!("maximized window {window_id}")))
    }

    async fn close_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let (app, index) = self.window_target(window_id).await?;
        run_osascript(&close_window_script(&app, index)).await?;
        Ok(action_ok(start, format!("closed window {window_id}")))
    }

    async fn search_files(
        &self,
        query: &str,
        directory: Option<&str>,
        limit: u32,
    ) -> PlatformResult<Vec<FileHit>> {
        require_macos()?;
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
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
        };
        let query = query.to_string();
        let limit = limit.clamp(1, 1000) as usize;
        tokio::task::spawn_blocking(move || search_files_blocking(&root, &query, limit))
            .await
            .map_err(|error| PlatformError::Backend(format!("file search task failed: {error}")))?
    }

    async fn system_info(&self) -> PlatformResult<SystemInfo> {
        require_macos()?;
        let os_version = match run_command("sw_vers", &["-productVersion".to_string()]).await {
            Ok(output) if output.status.success() => stdout_text(&output).trim().to_string(),
            _ => "unknown".to_string(),
        };
        let hostname = match std::env::var("HOSTNAME")
            .ok()
            .filter(|value| !value.is_empty())
        {
            Some(hostname) => hostname,
            None => match run_command("hostname", &[]).await {
                Ok(output) if output.status.success() => {
                    let hostname = stdout_text(&output).trim().to_string();
                    if hostname.is_empty() {
                        "unknown".to_string()
                    } else {
                        hostname
                    }
                }
                _ => "unknown".to_string(),
            },
        };
        let total_memory_mb =
            match run_command("sysctl", &["-n".to_string(), "hw.memsize".to_string()]).await {
                Ok(output) if output.status.success() => parse_memsize_mb(&stdout_text(&output)),
                _ => None,
            };
        let monitors = self.monitors().await.unwrap_or_default();
        Ok(SystemInfo {
            os: "macOS".to_string(),
            os_version,
            hostname,
            cpu_arch: std::env::consts::ARCH.to_string(),
            total_memory_mb,
            available_memory_mb: None,
            monitors,
            backend: BACKEND_NAME.to_string(),
        })
    }

    async fn monitors(&self) -> PlatformResult<Vec<MonitorInfo>> {
        require_macos()?;
        let output = run_command(
            "system_profiler",
            &["SPDisplaysDataType".to_string(), "-json".to_string()],
        )
        .await?;
        if !output.status.success() {
            return Ok(vec![fallback_monitor()]);
        }
        let monitors = parse_displays_json(&stdout_text(&output));
        if monitors.is_empty() {
            Ok(vec![fallback_monitor()])
        } else {
            Ok(monitors)
        }
    }

    async fn accessibility_tree(
        &self,
        window_id: Option<u64>,
        options: &AxTreeOptions,
    ) -> PlatformResult<AxTree> {
        require_macos()?;
        let max_nodes = options.max_nodes.clamp(1, 2000);
        let max_depth = options.max_depth.clamp(1, 64);
        let window = match window_id {
            Some(window_id) => self.resolve_window(window_id).await?,
            None => self.active_window().await?.ok_or_else(|| {
                PlatformError::NotFound("no active window to inspect".to_string())
            })?,
        };
        let app = window_app_name(&window)?;
        let (_, index) = decode_window_id(window.id).ok_or_else(|| {
            PlatformError::InvalidRequest(format!("invalid window id {}", window.id))
        })?;
        let raw = run_osascript(&ax_tree_script(&app, index, max_depth, max_nodes)).await?;
        let nodes = parse_ax_records(&raw);
        let truncated = nodes.len() as u32 >= max_nodes;
        Ok(AxTree {
            window_id: Some(window.id),
            title: window.title,
            nodes,
            truncated,
            captured_at_unix_ms: now_unix_ms(),
        })
    }

    async fn invoke_element(
        &self,
        window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let (app, index) = self.window_target(window_id).await?;
        let mut lines = element_navigation_lines(runtime_id, &app, index)?;
        lines.push("perform action \"AXPress\" of target".to_string());
        run_osascript(&system_events_script(&lines)).await?;
        Ok(action_ok(start, format!("invoked element {runtime_id}")))
    }

    async fn set_element_value(
        &self,
        window_id: u64,
        runtime_id: &str,
        value: &str,
    ) -> PlatformResult<ActionResult> {
        require_macos()?;
        validate_no_nul(value, "value")?;
        let start = Instant::now();
        let (app, index) = self.window_target(window_id).await?;
        let mut lines = element_navigation_lines(runtime_id, &app, index)?;
        lines.push(format!(
            "set value of target to {}",
            applescript_quote(value)
        ));
        run_osascript(&system_events_script(&lines)).await?;
        Ok(action_ok(start, format!("set value of {runtime_id}")))
    }

    async fn focus_element(
        &self,
        window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let (app, index) = self.window_target(window_id).await?;
        let mut lines = element_navigation_lines(runtime_id, &app, index)?;
        lines.push("set focused of target to true".to_string());
        run_osascript(&system_events_script(&lines)).await?;
        Ok(action_ok(start, format!("focused element {runtime_id}")))
    }

    async fn read_clipboard(&self) -> PlatformResult<String> {
        require_macos()?;
        let output = run_checked("pbpaste", &[]).await?;
        Ok(stdout_text(&output))
    }

    async fn write_clipboard(&self, text: &str) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let output = run_with_stdin("pbcopy", &[], text.as_bytes()).await?;
        if !output.status.success() {
            return Err(PlatformError::Backend(format!(
                "pbcopy failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(action_ok(start, "clipboard updated"))
    }

    async fn move_file(&self, from: &str, to: &str) -> PlatformResult<ActionResult> {
        require_macos()?;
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
        require_macos()?;
        let path = validate_path(path)?;
        let start = Instant::now();
        let path = Path::new(path);
        if path.is_dir() {
            if permanent {
                std::fs::remove_dir_all(path).map_err(|error| {
                    PlatformError::Backend(format!("failed to delete {}: {error}", path.display()))
                })?;
            } else {
                move_to_trash(path)?;
            }
        } else if permanent {
            std::fs::remove_file(path).map_err(|error| {
                PlatformError::Backend(format!("failed to delete {}: {error}", path.display()))
            })?;
        } else {
            move_to_trash(path)?;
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
        require_macos()?;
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
        let path = capture_temp_path();
        let args = screencapture_args(request, region, &path.to_string_lossy());
        let output = run_command("screencapture", &args).await?;
        if !output.status.success() {
            let _ = std::fs::remove_file(&path);
            return Err(map_screencapture_error(&String::from_utf8_lossy(
                &output.stderr,
            )));
        }
        let bytes = std::fs::read(&path).map_err(|error| {
            PlatformError::Backend(format!(
                "screencapture did not produce {}: {error}",
                path.display()
            ))
        })?;
        let _ = std::fs::remove_file(&path);
        let origin = region.map(|region| (region.x, region.y)).unwrap_or((0, 0));
        decode_png_frame(&bytes, request, origin)
    }

    async fn move_pointer(&self, x: i32, y: i32) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let cliclick = cliclick_path()?;
        run_checked(&cliclick, &[format!("m:{x},{y}")]).await?;
        Ok(action_ok(start, format!("pointer moved to {x},{y}")))
    }

    async fn click(
        &self,
        x: i32,
        y: i32,
        button: MouseButton,
        count: u32,
    ) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let command = cliclick_click_command(x, y, button, count)?;
        let cliclick = cliclick_path()?;
        run_checked(&cliclick, &[command]).await?;
        Ok(action_ok(start, format!("clicked {x},{y}")))
    }

    async fn type_text(&self, text: &str) -> PlatformResult<ActionResult> {
        require_macos()?;
        validate_no_nul(text, "text")?;
        if text.is_empty() {
            return Err(PlatformError::InvalidRequest(
                "text must not be empty".to_string(),
            ));
        }
        let start = Instant::now();
        let cliclick = cliclick_path()?;
        run_checked(&cliclick, &[format!("t:{text}")]).await?;
        Ok(action_ok(start, "typed text"))
    }

    async fn press_keys(&self, keys: &[String]) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let script = cliclick_key_script(keys)?;
        let cliclick = cliclick_path()?;
        run_checked(&cliclick, &[script]).await?;
        Ok(action_ok(start, "pressed keys"))
    }

    async fn scroll(
        &self,
        _x: Option<i32>,
        _y: Option<i32>,
        _delta_x: i32,
        _delta_y: i32,
    ) -> PlatformResult<ActionResult> {
        require_macos()?;
        Err(PlatformError::Unsupported(
            "scroll is not implemented by the macOS CLI backend (cliclick has no scroll command)"
                .to_string(),
        ))
    }

    async fn drag(
        &self,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    ) -> PlatformResult<ActionResult> {
        require_macos()?;
        let start = Instant::now();
        let cliclick = cliclick_path()?;
        run_checked(&cliclick, &cliclick_drag_args(from_x, from_y, to_x, to_y)).await?;
        Ok(action_ok(
            start,
            format!("dragged from {from_x},{from_y} to {to_x},{to_y}"),
        ))
    }
}

impl MacOsBackend {
    async fn resolve_window(&self, window_id: u64) -> PlatformResult<WindowInfo> {
        self.windows()
            .await?
            .into_iter()
            .find(|window| window.id == window_id)
            .ok_or_else(|| {
                PlatformError::NotFound(format!(
                    "window {window_id} (it may have closed; ids are pid+index based)"
                ))
            })
    }

    async fn window_target(&self, window_id: u64) -> PlatformResult<(String, u32)> {
        let window = self.resolve_window(window_id).await?;
        let app = window_app_name(&window)?;
        let (_, index) = decode_window_id(window_id).ok_or_else(|| {
            PlatformError::InvalidRequest(format!(
                "window id {window_id} is not a macOS window handle"
            ))
        })?;
        Ok((app, index))
    }
}

fn window_app_name(window: &WindowInfo) -> PlatformResult<String> {
    window
        .process_name
        .clone()
        .filter(|name| !name.is_empty())
        .or_else(|| {
            if window.class_name.is_empty() {
                None
            } else {
                Some(window.class_name.clone())
            }
        })
        .ok_or_else(|| {
            PlatformError::NotFound(format!("window {} has no owning application", window.id))
        })
}

fn cliclick_path() -> PlatformResult<String> {
    find_tool("cliclick")
        .map(|path| path.to_string_lossy().into_owned())
        .ok_or_else(|| {
            PlatformError::Unsupported(
                "input injection requires cliclick in PATH (e.g. brew install cliclick)"
                    .to_string(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_gate_is_honest() {
        if cfg!(target_os = "macos") {
            assert!(require_macos().is_ok());
        } else {
            match require_macos() {
                Err(PlatformError::Unsupported(message)) => {
                    assert!(message.contains("only available on macOS"));
                }
                other => panic!("expected Unsupported, got {other:?}"),
            }
        }
    }

    #[test]
    fn capabilities_are_honest() {
        let capabilities = MacOsBackend::new().capabilities();
        assert_eq!(capabilities.platform, "macos");
        assert_eq!(capabilities.backend, "macos-cli");
        assert_eq!(capabilities.accessibility_tree, SupportLevel::Partial);
        assert_eq!(capabilities.screen_capture, SupportLevel::Partial);
        assert_eq!(capabilities.input_injection, SupportLevel::Partial);
        assert_eq!(capabilities.window_management, SupportLevel::Partial);
        assert_eq!(capabilities.clipboard, SupportLevel::Full);
        assert_eq!(capabilities.global_hotkeys, SupportLevel::None);
        assert_eq!(capabilities.ocr, SupportLevel::None);
        assert!(capabilities
            .notes
            .iter()
            .any(|note| note
                .contains("experimental; verified only by compilation and pure logic tests")));
        assert!(capabilities
            .notes
            .iter()
            .any(|note| note.contains("cliclick")));
    }

    #[test]
    fn open_arguments_are_validated() {
        assert_eq!(
            open_application_args("Safari", &[]).unwrap(),
            vec!["-a", "Safari"]
        );
        assert_eq!(
            open_application_args("Terminal", &["--new-window".to_string()]).unwrap(),
            vec!["-a", "Terminal", "--args", "--new-window"]
        );
        assert!(open_application_args("", &[]).is_err());
        assert!(open_application_args("Sa\0fari", &[]).is_err());
        assert!(open_application_args("Safari", &["bad\0arg".to_string()]).is_err());
        assert_eq!(open_path_args("/tmp/file").unwrap(), vec!["/tmp/file"]);
        assert_eq!(open_path_args("-dash").unwrap(), vec!["--", "-dash"]);
        assert!(open_path_args("  ").is_err());
    }

    #[test]
    fn screencapture_arguments_are_built() {
        let plain = CaptureRequest::default();
        let path = "/tmp/shot.png";
        assert_eq!(screencapture_args(&plain, None, path), vec!["-x", path]);

        let region = CaptureRequest {
            region: Some(Rect::new(10, 20, 300, 200)),
            ..CaptureRequest::default()
        };
        assert_eq!(
            screencapture_args(&region, Some(Rect::new(10, 20, 300, 200)), path),
            vec!["-x", "-R", "10,20,300,200", path]
        );

        let window = CaptureRequest {
            window_id: Some(42),
            ..CaptureRequest::default()
        };
        assert_eq!(
            screencapture_args(&window, Some(Rect::new(1, 2, 3, 4)), path),
            vec!["-x", "-l", "42", path]
        );
    }

    #[test]
    fn memory_sizes_are_parsed() {
        assert_eq!(parse_memsize_mb("17179869184"), Some(16384));
        assert_eq!(parse_memsize_mb("not a number"), None);
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn png_frames_are_decoded() {
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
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
                monitor: Some(1),
                ..CaptureRequest::default()
            },
            (10, 20),
        )
        .unwrap();
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 2);
        assert_eq!(frame.rgba.len(), 16);
        assert_eq!(frame.monitor_id, Some(1));
        assert_eq!((frame.origin_x, frame.origin_y), (10, 20));
        assert_eq!(frame.content_hash.len(), 64);
        assert_eq!(frame.pixel(0, 0), Some([255, 0, 0, 255]));

        assert!(decode_png_frame(b"not a png", &CaptureRequest::default(), (0, 0)).is_err());
    }

    #[test]
    fn cliclick_commands_are_built() {
        assert_eq!(
            cliclick_click_command(10, 20, MouseButton::Left, 1).unwrap(),
            "c:10,20"
        );
        assert_eq!(
            cliclick_click_command(10, 20, MouseButton::Left, 2).unwrap(),
            "dc:10,20"
        );
        assert_eq!(
            cliclick_click_command(10, 20, MouseButton::Left, 3).unwrap(),
            "tc:10,20"
        );
        assert_eq!(
            cliclick_click_command(10, 20, MouseButton::Right, 1).unwrap(),
            "rc:10,20"
        );
        assert!(cliclick_click_command(10, 20, MouseButton::Middle, 1).is_err());
        assert!(cliclick_click_command(10, 20, MouseButton::Left, 0).is_err());
        assert_eq!(
            cliclick_key_script(&["cmd+shift+t".to_string()]).unwrap(),
            "kd:cmd kd:shift k:t ku:shift ku:cmd"
        );
        assert!(cliclick_key_script(&["cmd+hyper+t".to_string()]).is_err());
        assert_eq!(cliclick_drag_args(1, 2, 3, 4), vec!["dd:1,2", "du:3,4"]);
    }

    #[tokio::test]
    async fn methods_are_unsupported_off_macos() {
        if cfg!(target_os = "macos") {
            return;
        }
        let backend = MacOsBackend::new();
        match backend.windows().await {
            Err(PlatformError::Unsupported(message)) => {
                assert!(message.contains("only available on macOS"));
            }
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
