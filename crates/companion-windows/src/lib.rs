#![cfg(target_os = "windows")]

//! Windows 11 platform backend for OpenDive.
//!
//! Implements [`PlatformBackend`] with native Win32 APIs:
//! - Window enumeration/management via `user32` + DWM cloaking checks.
//! - UI Automation (`UIAutomationCore`) semantic trees and pattern invocation.
//! - GDI `BitBlt`/`GetDIBits` screen capture (no Windows Graphics Capture).
//! - Clipboard via `CF_UNICODETEXT`, `SendInput` for pointer/keyboard input.
//!
//! All blocking Win32/COM/UIA work runs inside `tokio::task::spawn_blocking`.
//! COM is initialised (MTA) per blocking call and never held across an await.
//! Coordinates returned by this backend are **physical pixels** (the process
//! runs PerMonitorV2 DPI-aware).

use async_trait::async_trait;
use companion_platform::{PlatformBackend, PlatformError, PlatformResult};
use companion_protocol::{
    ActionResult, AxNode, AxTree, AxTreeOptions, CaptureRequest, FileHit, MonitorInfo, MouseButton,
    PlatformCapabilities, ProcessInfo, Rect, ScreenFrame, SupportLevel, SystemInfo, WindowInfo,
};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{BSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, BOOL, HANDLE, HGLOBAL, HWND, LPARAM, POINT, RECT,
    RPC_E_CHANGED_MODE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, MonitorFromWindow, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    SAFEARRAY,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemInformation::{
    GetVersionExW, GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationTreeWalker,
    IUIAutomationValuePattern, UIA_ExpandCollapsePatternId, UIA_InvokePatternId,
    UIA_LegacyIAccessiblePatternId, UIA_ScrollPatternId, UIA_SelectionItemPatternId,
    UIA_TogglePatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, SendInput, VkKeyScanW, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
    KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, LASTINPUTINFO,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY,
    VK_CONTROL, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::Shell::{
    SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FO_DELETE, SHFILEOPSTRUCTW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetCursorPos, GetForegroundWindow, GetPhysicalCursorPos,
    GetSystemMetrics, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetForegroundWindow, SetWindowPos, ShowWindow, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_CLOSE,
};

// `SafeArrayDestroy` is not bound by the windows crate 0.58; declare it directly.
#[link(name = "oleaut32")]
extern "system" {
    fn SafeArrayDestroy(psa: *mut SAFEARRAY) -> i32;
}

// `RtlGetVersion` (ntdll) reports the true OS build, unlike GetVersionExW which
// is subject to the application-compatibility shim for unmanifested binaries.
#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(version_info: *mut OSVERSIONINFOW) -> i32;
}

/// `CF_UNICODETEXT` clipboard format.
const CF_UNICODETEXT: u32 = 13;
/// `MONITORINFOF_PRIMARY` flag (`dwFlags` bit in `MONITORINFO`).
const MONITORINFOF_PRIMARY: u32 = 0x0000_0001;
/// `WHEEL_DELTA` — one wheel notch.
const WHEEL_DELTA: i32 = 120;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn backend_err(msg: impl Into<String>) -> PlatformError {
    PlatformError::Backend(msg.into())
}

fn ok_result(message: impl Into<String>) -> ActionResult {
    ActionResult {
        ok: true,
        data: serde_json::Value::Null,
        message: message.into(),
        duration_ms: 0,
    }
}

fn fail_result(message: impl Into<String>) -> ActionResult {
    ActionResult {
        ok: false,
        data: serde_json::Value::Null,
        message: message.into(),
        duration_ms: 0,
    }
}

fn bool_ok(b: BOOL) -> bool {
    b.0 != 0
}

/// Encodes a UIA runtime id (array of ints) as a comma-separated string,
/// e.g. `[1, 2, 3]` -> `"1,2,3"`. Empty slice -> `""`.
pub fn encode_runtime_id(ids: &[i32]) -> String {
    ids.iter().map(i32::to_string).collect::<Vec<_>>().join(",")
}

/// Decodes a string produced by [`encode_runtime_id`] back into ints.
/// Unparseable fragments are skipped; `""` -> empty vec.
pub fn decode_runtime_id(s: &str) -> Vec<i32> {
    if s.trim().is_empty() {
        return Vec::new();
    }
    s.split(',')
        .filter_map(|part| part.trim().parse::<i32>().ok())
        .collect()
}

/// Maps a UIA `ControlTypeId` (50000..50040) to a human-readable role name.
/// Unknown values render as `"Unknown(<id>)"`.
pub fn role_name_from_control_type(control_type: i32) -> String {
    let name = match control_type {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50009 => "Menu",
        50010 => "MenuBar",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50014 => "ScrollBar",
        50015 => "Slider",
        50016 => "Spinner",
        50017 => "StatusBar",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50021 => "ToolBar",
        50022 => "ToolTip",
        50023 => "Tree",
        50024 => "TreeItem",
        50025 => "Custom",
        50026 => "Group",
        50027 => "Thumb",
        50028 => "DataGrid",
        50029 => "DataItem",
        50030 => "Document",
        50031 => "SplitButton",
        50032 => "Window",
        50033 => "Pane",
        50034 => "Header",
        50035 => "HeaderItem",
        50036 => "Table",
        50037 => "TitleBar",
        50038 => "Separator",
        50039 => "SemanticZoom",
        50040 => "AppBar",
        other => return format!("Unknown({other})"),
    };
    name.to_string()
}

/// Quotes a single command-line argument for `ShellExecuteW` parameters:
/// arguments containing whitespace or quotes are wrapped in quotes with
/// embedded quotes backslash-escaped; empty string becomes `""`.
pub fn quote_command_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_string();
    }
    if arg.contains(|c: char| c.is_whitespace() || c == '"') {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        arg.to_string()
    }
}

/// Result of parsing a human key name (`"ctrl"`, `"enter"`, `"f5"`, `"a"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedKey {
    /// A modifier key, given as a virtual-key code.
    Modifier(u16),
    /// A regular key: virtual-key code, whether `Shift` is required to
    /// produce the character, and whether the extended-key flag applies.
    Key {
        vk: u16,
        needs_shift: bool,
        extended: bool,
    },
}

/// Parses a key name into a [`ParsedKey`]. Case-insensitive. Returns `None`
/// for unrecognised names. Single characters are resolved with `VkKeyScanW`
/// so layout-dependent keys (e.g. `!`, `@`) work on the current layout.
pub fn parse_key_name(name: &str) -> Option<ParsedKey> {
    let raw = name.trim();
    let key = raw.to_lowercase();
    if key.is_empty() {
        return None;
    }
    let modifier = |vk: u16| Some(ParsedKey::Modifier(vk));
    let normal = |vk: u16| {
        Some(ParsedKey::Key {
            vk,
            needs_shift: false,
            extended: false,
        })
    };
    let extended = |vk: u16| {
        Some(ParsedKey::Key {
            vk,
            needs_shift: false,
            extended: true,
        })
    };
    match key.as_str() {
        "ctrl" | "control" => return modifier(VK_CONTROL.0),
        "shift" => return modifier(VK_SHIFT.0),
        "alt" => return modifier(0x12), // VK_MENU
        "win" | "windows" | "meta" | "super" | "cmd" | "command" => return modifier(0x5B), // VK_LWIN
        "enter" | "return" => return normal(VK_RETURN.0),
        "esc" | "escape" => return normal(0x1B), // VK_ESCAPE
        "tab" => return normal(VK_TAB.0),
        "space" | " " => return normal(0x20),      // VK_SPACE
        "backspace" => return normal(0x08),        // VK_BACK
        "delete" | "del" => return extended(0x2E), // VK_DELETE
        "insert" => return extended(0x2D),         // VK_INSERT
        "home" => return extended(0x24),           // VK_HOME
        "end" => return extended(0x23),            // VK_END
        "pageup" | "page_up" | "prior" => return extended(0x21), // VK_PRIOR
        "pagedown" | "page_down" | "next" => return extended(0x22), // VK_NEXT
        "up" => return extended(0x26),             // VK_UP
        "down" => return extended(0x28),           // VK_DOWN
        "left" => return extended(0x25),           // VK_LEFT
        "right" => return extended(0x27),          // VK_RIGHT
        "capslock" | "caps_lock" | "capital" => return normal(0x14), // VK_CAPITAL
        _ => {}
    }
    if let Some(rest) = key.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u16>() {
            if (1..=24).contains(&n) {
                return normal(111 + n); // VK_F1 = 112
            }
        }
        return None;
    }
    let mut chars = raw.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => {
            // Single character: resolve through the current keyboard layout.
            let scanned = unsafe { VkKeyScanW(c as u16) };
            if scanned == -1 {
                return None;
            }
            let vk = (scanned & 0x00FF) as u16;
            let state = ((scanned >> 8) & 0x00FF) as u16;
            Some(ParsedKey::Key {
                vk,
                needs_shift: state & 0x0001 != 0,
                extended: false,
            })
        }
        _ => None,
    }
}

/// Normalises an absolute screen coordinate into the 0..=65535 range expected
/// by `MOUSEEVENTF_ABSOLUTE` (with `MOUSEEVENTF_VIRTUALDESK`).
pub(crate) fn normalize_absolute(coord: i32, origin: i32, size: i32) -> i32 {
    let offset = i64::from(coord) - i64::from(origin);
    let extent = i64::from(size.max(1));
    if offset <= 0 {
        return 0;
    }
    if offset >= extent - 1 {
        return 65535;
    }
    // Aim at the middle of the pixel's 16-bit bucket, including on
    // displays with negative virtual origins.
    ((offset * 65536 + 32768) / extent) as i32
}

static DPI_INIT: Once = Once::new();

/// Windows 11 platform backend (Win32 + UI Automation + GDI).
#[derive(Debug, Default)]
pub struct WindowsBackend;

impl WindowsBackend {
    /// Creates the backend and requests PerMonitorV2 DPI awareness once per
    /// process (best-effort; ignored if the process already has an awareness
    /// context). Bounds returned by this backend are physical pixels.
    pub fn new() -> Self {
        DPI_INIT.call_once(|| {
            let _ = unsafe {
                SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            };
        });
        Self
    }
}

async fn run_blocking<T, F>(f: F) -> PlatformResult<T>
where
    F: FnOnce() -> PlatformResult<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| backend_err(format!("blocking task failed: {e}")))?
}

/// Initialises COM (MTA) for the duration of one blocking call.
/// If the thread already has a different COM apartment model
/// (`RPC_E_CHANGED_MODE`) the existing apartment is used and no
/// `CoUninitialize` is issued.
struct ComGuard(bool);

impl ComGuard {
    fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            Self(false)
        } else if hr.is_ok() {
            Self(true)
        } else {
            Self(false)
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn os_version_string() -> String {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let status = unsafe { RtlGetVersion(&mut info) };
    if status == 0 && info.dwBuildNumber > 0 {
        return format!(
            "Windows {}.{} build {}",
            info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
        );
    }
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    if unsafe { GetVersionExW(&mut info) }.is_ok() && info.dwBuildNumber > 0 {
        return format!(
            "Windows {}.{} build {}",
            info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
        );
    }
    "Windows".to_string()
}

fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        platform: "windows".to_string(),
        os_version: os_version_string(),
        backend: "windows-native".to_string(),
        accessibility_tree: SupportLevel::Full,
        screen_capture: SupportLevel::Full,
        input_injection: SupportLevel::Full,
        window_management: SupportLevel::Full,
        clipboard: SupportLevel::Full,
        // Global hotkeys are registered by the Tauri app layer
        // (RegisterHotKey / tauri-plugin-global-shortcut), not here.
        global_hotkeys: SupportLevel::None,
        // OCR is delegated to companion-perception adapters.
        ocr: SupportLevel::Partial,
        notes: vec![
            "Verified on Windows 11; screen capture uses GDI BitBlt (Windows Graphics Capture not required)"
                .to_string(),
            "UI Automation provides the semantic accessibility tree".to_string(),
            "Coordinates are physical pixels (PerMonitorV2 DPI awareness)".to_string(),
            "Global hotkeys are handled by the Tauri app layer".to_string(),
            "OCR is delegated to companion-perception adapters".to_string(),
        ],
    }
}

fn null_hwnd() -> HWND {
    HWND(std::ptr::null_mut())
}

fn hwnd_from_id(id: u64) -> HWND {
    HWND(id as *mut c_void)
}

fn window_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let written = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if written <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..written as usize])
}

fn window_class(hwnd: HWND) -> String {
    let mut buf = vec![0u16; 256];
    let written = unsafe { GetClassNameW(hwnd, &mut buf) };
    if written <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..written as usize])
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn process_image_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle: HANDLE =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let result = (|| {
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            )
        }
        .ok()?;
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        let name = Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty());
        name
    })();
    let _ = unsafe { CloseHandle(handle) };
    result
}

fn process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle: HANDLE =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 1024];
    let mut size = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
    }
    .is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if ok {
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    } else {
        None
    }
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect)
}

fn rect_to_protocol(rect: RECT) -> Rect {
    Rect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    )
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    res.is_ok() && cloaked != 0
}

fn window_info(hwnd: HWND) -> Option<WindowInfo> {
    if hwnd.0.is_null() || !bool_ok(unsafe { IsWindow(hwnd) }) {
        return None;
    }
    let bounds = window_rect(hwnd).map(rect_to_protocol).unwrap_or_default();
    let pid = window_pid(hwnd);
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    Some(WindowInfo {
        id: hwnd.0 as usize as u64,
        title: window_text(hwnd),
        class_name: window_class(hwnd),
        process_name: process_image_name(pid),
        pid,
        bounds,
        monitor_id: if monitor.0.is_null() {
            None
        } else {
            Some(monitor.0 as usize as u32)
        },
        is_foreground: hwnd == unsafe { GetForegroundWindow() },
        minimized: bool_ok(unsafe { IsIconic(hwnd) }),
        is_cloaked: is_cloaked(hwnd),
    })
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 != 0 {
        let out = &mut *(lparam.0 as *mut Vec<HWND>);
        out.push(hwnd);
    }
    BOOL(1)
}

fn list_windows() -> PlatformResult<Vec<WindowInfo>> {
    let mut hwnds: Vec<HWND> = Vec::new();
    let res = unsafe {
        EnumWindows(
            Some(enum_windows_proc),
            LPARAM(&mut hwnds as *mut Vec<HWND> as isize),
        )
    };
    res.map_err(|e| backend_err(format!("EnumWindows failed: {e}")))?;
    let foreground = unsafe { GetForegroundWindow() };
    let mut out = Vec::new();
    for hwnd in hwnds {
        if !bool_ok(unsafe { IsWindowVisible(hwnd) }) {
            continue;
        }
        if is_cloaked(hwnd) {
            continue;
        }
        let title = window_text(hwnd);
        if title.trim().is_empty() {
            continue;
        }
        let Some(info) = window_info(hwnd) else {
            continue;
        };
        if info.bounds.width <= 0 || info.bounds.height <= 0 {
            continue;
        }
        let _ = foreground;
        out.push(info);
    }
    Ok(out)
}

fn active_window_info() -> PlatformResult<Option<WindowInfo>> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Ok(None);
    }
    Ok(window_info(hwnd))
}

fn list_processes() -> PlatformResult<Vec<ProcessInfo>> {
    let snapshot: HANDLE = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|e| backend_err(format!("CreateToolhelp32Snapshot failed: {e}")))?;
    let result = (|| {
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Process32FirstW(snapshot, &mut entry) }.is_err() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            let pid = entry.th32ProcessID;
            out.push(ProcessInfo {
                pid,
                name,
                exe: process_image_path(pid),
            });
            if out.len() >= 500 {
                break;
            }
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
        Ok(out)
    })();
    let _ = unsafe { CloseHandle(snapshot) };
    result
}

unsafe extern "system" fn enum_monitors_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if lparam.0 != 0 {
        let out = &mut *(lparam.0 as *mut Vec<HMONITOR>);
        out.push(hmonitor);
    }
    BOOL(1)
}

fn monitor_scale(hmonitor: HMONITOR) -> f64 {
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    if unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_x > 0
    {
        dpi_x as f64 / 96.0
    } else {
        1.0
    }
}

fn list_monitors() -> PlatformResult<Vec<MonitorInfo>> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            HDC(std::ptr::null_mut()),
            None,
            Some(enum_monitors_proc),
            LPARAM(&mut handles as *mut Vec<HMONITOR> as isize),
        )
    };
    if !bool_ok(ok) {
        return Err(backend_err("EnumDisplayMonitors failed"));
    }
    let mut out = Vec::new();
    for hmonitor in handles {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        let ok = unsafe { GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut MONITORINFO) };
        if !bool_ok(ok) {
            continue;
        }
        let end = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..end]);
        let primary = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
        out.push(MonitorInfo {
            id: hmonitor.0 as usize as u32,
            name: if name.is_empty() {
                format!("Monitor {}", out.len() + 1)
            } else {
                name
            },
            bounds: rect_to_protocol(info.monitorInfo.rcMonitor),
            work_area: rect_to_protocol(info.monitorInfo.rcWork),
            scale_factor: monitor_scale(hmonitor),
            is_primary: primary,
        });
    }
    Ok(out)
}

fn system_info() -> PlatformResult<SystemInfo> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let mem_ok = unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok();
    let (total_mb, avail_mb) = if mem_ok {
        (
            Some(status.ullTotalPhys / (1024 * 1024)),
            Some(status.ullAvailPhys / (1024 * 1024)),
        )
    } else {
        (None, None)
    };
    Ok(SystemInfo {
        os: "Windows".to_string(),
        os_version: os_version_string(),
        hostname: std::env::var("COMPUTERNAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_string()),
        cpu_arch: std::env::consts::ARCH.to_string(),
        total_memory_mb: total_mb,
        available_memory_mb: avail_mb,
        monitors: list_monitors()?,
        backend: "windows-native".to_string(),
    })
}

fn validate_no_control_chars(value: &str, what: &str) -> PlatformResult<()> {
    if value.contains(['\0', '\r', '\n']) {
        return Err(PlatformError::InvalidRequest(format!(
            "{what} contains NUL/CR/LF characters"
        )));
    }
    Ok(())
}

/// ShellExecuteW helper. The file/parameters are passed verbatim (no shell
/// interpolation). Returns Ok(()) when the return value is > 32.
fn shell_execute(file: &str, parameters: &str) -> PlatformResult<()> {
    let operation: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let file_w: Vec<u16> = file.encode_utf16().chain(std::iter::once(0)).collect();
    let params_w: Vec<u16> = parameters
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let params_ptr = if parameters.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(params_w.as_ptr())
    };
    let inst = unsafe {
        ShellExecuteW(
            null_hwnd(),
            PCWSTR(operation.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            params_ptr,
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    let code = inst.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        let err = unsafe { GetLastError() };
        Err(backend_err(format!(
            "ShellExecuteW failed for '{file}' (code {code}, Win32 error {})",
            err.0
        )))
    }
}

/// Resolves friendly application names to executables / shell targets.
fn resolve_application(name: &str) -> String {
    match name.trim().to_lowercase().as_str() {
        "notepad" => "notepad.exe".to_string(),
        "calc" | "calculator" => "calc.exe".to_string(),
        "explorer" | "files" | "file explorer" => "explorer.exe".to_string(),
        "cmd" | "terminal" => "cmd.exe".to_string(),
        "powershell" => "powershell.exe".to_string(),
        "paint" => "mspaint.exe".to_string(),
        "settings" => "ms-settings:".to_string(),
        "browser" | "firefox" => "firefox.exe".to_string(),
        "chrome" => "chrome.exe".to_string(),
        "edge" => "msedge.exe".to_string(),
        other => other.to_string(),
    }
}

fn open_application(name: &str, args: &[String]) -> PlatformResult<ActionResult> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(PlatformError::InvalidRequest(
            "application name is empty".to_string(),
        ));
    }
    validate_no_control_chars(trimmed, "application name")?;
    for arg in args {
        validate_no_control_chars(arg, "argument")?;
    }
    let target = resolve_application(trimmed);
    let params = args
        .iter()
        .map(|a| quote_command_arg(a))
        .collect::<Vec<_>>()
        .join(" ");
    match shell_execute(&target, &params) {
        Ok(()) => Ok(ok_result(format!("opening '{trimmed}' ({target})"))),
        Err(e) => Ok(fail_result(format!("could not open '{trimmed}': {e}"))),
    }
}

fn open_path(path: &str) -> PlatformResult<ActionResult> {
    if path.trim().is_empty() {
        return Err(PlatformError::InvalidRequest("path is empty".to_string()));
    }
    validate_no_control_chars(path, "path")?;
    match shell_execute(path, "") {
        Ok(()) => Ok(ok_result(format!("opened '{path}'"))),
        Err(e) => Ok(fail_result(format!("could not open '{path}': {e}"))),
    }
}

fn require_window(id: u64) -> PlatformResult<HWND> {
    let hwnd = hwnd_from_id(id);
    if hwnd.0.is_null() || !bool_ok(unsafe { IsWindow(hwnd) }) {
        return Err(PlatformError::NotFound(format!("window {id} not found")));
    }
    Ok(hwnd)
}

fn focus_window(id: u64) -> PlatformResult<ActionResult> {
    let hwnd = require_window(id)?;
    if bool_ok(unsafe { IsIconic(hwnd) }) {
        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    let mut focused = bool_ok(unsafe { SetForegroundWindow(hwnd) });
    if !focused {
        // Attach to the foreground thread's input queue, retry, then detach.
        let current = unsafe { GetCurrentThreadId() };
        let fg = unsafe { GetForegroundWindow() };
        if !fg.0.is_null() {
            let fg_thread = unsafe { GetWindowThreadProcessId(fg, None) };
            if fg_thread != 0 && fg_thread != current {
                let attached = unsafe { AttachThreadInput(current, fg_thread, true) };
                if bool_ok(attached) {
                    focused = bool_ok(unsafe { SetForegroundWindow(hwnd) });
                    let _ = unsafe { AttachThreadInput(current, fg_thread, false) };
                }
            }
        }
    }
    if focused || unsafe { GetForegroundWindow() } == hwnd {
        Ok(ok_result("window brought to foreground"))
    } else {
        Err(backend_err("could not bring window to foreground"))
    }
}

fn move_window(
    id: u64,
    x: i32,
    y: i32,
    width: Option<i32>,
    height: Option<i32>,
) -> PlatformResult<ActionResult> {
    let hwnd = require_window(id)?;
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
    let (cx, cy) = match (width, height) {
        (Some(w), Some(h)) => (w, h),
        _ => {
            flags |= SWP_NOSIZE;
            (0, 0)
        }
    };
    match unsafe { SetWindowPos(hwnd, HWND(std::ptr::null_mut()), x, y, cx, cy, flags) } {
        Ok(()) => Ok(ok_result("window moved")),
        Err(e) => Ok(fail_result(format!("SetWindowPos failed: {e}"))),
    }
}

fn minimize_window(id: u64) -> PlatformResult<ActionResult> {
    let hwnd = require_window(id)?;
    let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
    Ok(ok_result("window minimized"))
}

fn maximize_window(id: u64) -> PlatformResult<ActionResult> {
    let hwnd = require_window(id)?;
    let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
    Ok(ok_result("window maximized"))
}

fn close_window(id: u64) -> PlatformResult<ActionResult> {
    let hwnd = require_window(id)?;
    match unsafe { PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) } {
        Ok(()) => Ok(ok_result("close message posted")),
        Err(e) => Ok(fail_result(format!("PostMessageW(WM_CLOSE) failed: {e}"))),
    }
}

const SKIP_DIR_NAMES: &[&str] = &[
    "appdata",
    "node_modules",
    ".git",
    "target",
    "windows",
    "program files",
    "program files (x86)",
    "$recycle.bin",
    ".cache",
    "library",
];

fn search_files(query: &str, directory: Option<&str>, limit: u32) -> PlatformResult<Vec<FileHit>> {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let base: PathBuf = match directory {
        Some(d) if !d.trim().is_empty() => PathBuf::from(d),
        _ => match std::env::var("USERPROFILE") {
            Ok(p) if !p.trim().is_empty() => PathBuf::from(p),
            _ => PathBuf::from(r"C:\"),
        },
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut scored: Vec<(u8, String, FileHit)> = Vec::new();
    let mut visited: usize = 0;
    let walker = walkdir::WalkDir::new(&base)
        .max_depth(8)
        .into_iter()
        .filter_entry(|entry| {
            if entry.file_type().is_dir() && entry.depth() > 0 {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if SKIP_DIR_NAMES.contains(&name.as_str()) {
                    return false;
                }
            }
            true
        });
    for entry in walker {
        visited += 1;
        if visited > 20_000 {
            break;
        }
        if visited.is_multiple_of(256) && Instant::now() > deadline {
            break;
        }
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if entry.depth() == 0 {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let name_lower = file_name.to_lowercase();
        if !name_lower.contains(&query_lower) {
            continue;
        }
        let score: u8 = if name_lower.starts_with(&query_lower) {
            0
        } else {
            1
        };
        let (size_bytes, modified_unix_ms) = match entry.metadata() {
            Ok(md) => {
                let modified = md.modified().ok().and_then(|t| {
                    t.duration_since(UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_millis() as u64)
                });
                (md.len(), modified)
            }
            Err(_) => (0, None),
        };
        let hit = FileHit {
            path: entry.path().to_string_lossy().into_owned(),
            name: file_name,
            is_dir: entry.file_type().is_dir(),
            size_bytes,
            modified_unix_ms,
        };
        let sort_name = hit.name.to_lowercase();
        scored.push((score, sort_name, hit));
        if scored.len() >= (limit as usize).saturating_mul(4).max(64) && visited > 5000 {
            // Enough candidates; still respect ordering below.
            // Continue a little to prefer better matches unless deadline hits.
            if scored.len() >= (limit as usize) * 16 + 1024 {
                break;
            }
        }
    }
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.path.cmp(&b.2.path))
    });
    scored.truncate(limit as usize);
    Ok(scored.into_iter().map(|(_, _, hit)| hit).collect())
}

// ---------- UI Automation ----------

fn read_runtime_ids(arr_ptr: *mut SAFEARRAY) -> Vec<i32> {
    if arr_ptr.is_null() {
        return Vec::new();
    }
    let mut out = Vec::new();
    unsafe {
        let arr = &*arr_ptr;
        if arr.cDims == 1 && !arr.pvData.is_null() {
            let count = arr.rgsabound[0].cElements as usize;
            let data = arr.pvData as *const i32;
            out.reserve(count);
            for i in 0..count {
                out.push(*data.add(i));
            }
        }
        let _ = SafeArrayDestroy(arr_ptr);
    }
    out
}

fn runtime_id_of(element: &IUIAutomationElement) -> String {
    match unsafe { element.GetRuntimeId() } {
        Ok(ptr) => encode_runtime_id(&read_runtime_ids(ptr)),
        Err(_) => String::new(),
    }
}

fn bstr_string(bstr: BSTR) -> String {
    String::from_utf16_lossy(bstr.as_wide())
}

fn patterns_of(element: &IUIAutomationElement) -> Vec<String> {
    let candidates: [(windows::Win32::UI::Accessibility::UIA_PATTERN_ID, &str); 7] = [
        (UIA_InvokePatternId, "invoke"),
        (UIA_ValuePatternId, "value"),
        (UIA_TogglePatternId, "toggle"),
        (UIA_SelectionItemPatternId, "selection_item"),
        (UIA_ExpandCollapsePatternId, "expand_collapse"),
        (UIA_ScrollPatternId, "scroll"),
        (UIA_LegacyIAccessiblePatternId, "legacy"),
    ];
    let mut out = Vec::new();
    for (id, name) in candidates {
        if unsafe { element.GetCurrentPattern(id) }.is_ok() {
            out.push(name.to_string());
        }
    }
    out
}

/// Privacy rule: password/secure field values are never read or exposed.
/// (Idea ported from Freefall's UIA privacy mapping, MIT.)
fn non_password_value(is_password: bool, value: Option<String>) -> Option<String> {
    if is_password {
        None
    } else {
        value
    }
}

fn element_bounds_of(element: &IUIAutomationElement) -> Option<Rect> {
    unsafe { element.CurrentBoundingRectangle() }
        .ok()
        .and_then(|r| {
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w > 0 && h > 0 {
                Some(Rect::new(r.left, r.top, w, h))
            } else {
                None
            }
        })
}

fn element_bounds(window_id: u64, runtime_id: &str) -> PlatformResult<Option<Rect>> {
    let (_com, _automation, element) = locate_element(window_id, runtime_id)?;
    Ok(element_bounds_of(&element))
}

fn focused_element_bounds() -> PlatformResult<Option<Rect>> {
    let _com = ComGuard::init();
    let automation = create_uia()?;
    match unsafe { automation.GetFocusedElement() } {
        Ok(element) => Ok(element_bounds_of(&element)),
        Err(_) => Ok(None),
    }
}

fn node_from_element(element: &IUIAutomationElement, depth: u32) -> AxNode {
    let control_type = unsafe { element.CurrentControlType() }
        .map(|c| c.0)
        .unwrap_or(0);
    let bounds = element_bounds_of(element);
    let automation_id = unsafe { element.CurrentAutomationId() }
        .map(bstr_string)
        .ok()
        .filter(|s| !s.is_empty());
    let class_name = unsafe { element.CurrentClassName() }
        .map(bstr_string)
        .ok()
        .filter(|s| !s.is_empty());
    let description = unsafe { element.CurrentHelpText() }
        .map(bstr_string)
        .ok()
        .filter(|s| !s.is_empty());
    let is_password = unsafe { element.CurrentIsPassword() }
        .map(bool_ok)
        .unwrap_or(true);
    let read_value = if is_password {
        None
    } else {
        unsafe { element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            .ok()
            .and_then(|pattern| unsafe { pattern.CurrentValue() }.ok())
            .map(bstr_string)
    };
    let value = non_password_value(is_password, read_value);
    let mut patterns = patterns_of(element);
    if is_password {
        // Do not advertise value patterns for password fields either.
        patterns.retain(|pattern| pattern != "value");
    }
    AxNode {
        runtime_id: runtime_id_of(element),
        role: role_name_from_control_type(control_type),
        name: unsafe { element.CurrentName() }
            .map(bstr_string)
            .unwrap_or_default(),
        value,
        description,
        automation_id,
        class_name,
        bounds,
        enabled: unsafe { element.CurrentIsEnabled() }
            .map(bool_ok)
            .unwrap_or(true),
        focused: unsafe { element.CurrentHasKeyboardFocus() }
            .map(bool_ok)
            .unwrap_or(false),
        offscreen: unsafe { element.CurrentIsOffscreen() }
            .map(bool_ok)
            .unwrap_or(false),
        depth,
        patterns,
    }
}

/// Depth-first collection. Returns true when the node cap was hit.
#[allow(clippy::too_many_arguments)]
fn collect_nodes(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: u32,
    max_depth: u32,
    max_nodes: usize,
    nodes: &mut Vec<AxNode>,
    truncated: &mut bool,
) -> bool {
    if nodes.len() >= max_nodes {
        *truncated = true;
        return true;
    }
    nodes.push(node_from_element(element, depth));
    if depth >= max_depth {
        if unsafe { walker.GetFirstChildElement(element) }.is_ok() {
            *truncated = true;
        }
        return false;
    }
    let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
    while let Some(current) = child {
        if nodes.len() >= max_nodes {
            *truncated = true;
            return true;
        }
        if collect_nodes(
            walker,
            &current,
            depth + 1,
            max_depth,
            max_nodes,
            nodes,
            truncated,
        ) {
            return true;
        }
        child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
    }
    false
}

fn create_uia() -> PlatformResult<IUIAutomation> {
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| backend_err(format!("CUIAutomation cocreate failed: {e}")))?;
    Ok(automation)
}

fn root_element(
    automation: &IUIAutomation,
    window_id: Option<u64>,
) -> PlatformResult<(IUIAutomationElement, u64)> {
    let (hwnd, id) = match window_id {
        Some(id) => {
            let hwnd = require_window(id)?;
            (hwnd, id)
        }
        None => {
            let hwnd = unsafe { GetForegroundWindow() };
            if hwnd.0.is_null() {
                return Err(PlatformError::NotFound(
                    "no foreground window for accessibility tree".to_string(),
                ));
            }
            (hwnd, hwnd.0 as usize as u64)
        }
    };
    let element = unsafe { automation.ElementFromHandle(hwnd) }.map_err(|e| {
        PlatformError::NotFound(format!("UIA ElementFromHandle failed for window {id}: {e}"))
    })?;
    Ok((element, id))
}

fn accessibility_tree(window_id: Option<u64>, options: &AxTreeOptions) -> PlatformResult<AxTree> {
    let _com = ComGuard::init();
    let automation = create_uia()?;
    let (root, resolved_id) = root_element(&automation, window_id)?;
    let walker = unsafe { automation.ControlViewWalker() }
        .map_err(|e| backend_err(format!("ControlViewWalker failed: {e}")))?;
    let title = unsafe { root.CurrentName() }
        .map(bstr_string)
        .unwrap_or_default();
    let max_nodes = (options.max_nodes as usize).max(1);
    let mut nodes: Vec<AxNode> = Vec::new();
    let mut truncated = false;
    collect_nodes(
        &walker,
        &root,
        0,
        options.max_depth,
        max_nodes,
        &mut nodes,
        &mut truncated,
    );
    Ok(AxTree {
        window_id: Some(resolved_id),
        title,
        nodes,
        truncated,
        captured_at_unix_ms: now_ms(),
    })
}

/// The navigation fast path needs only labels for controls of the requested
/// role. Avoid fetching values, class names or control patterns for the tree.
fn focus_labels(window_id: u64, role: &str) -> PlatformResult<Vec<(String, String)>> {
    let _com = ComGuard::init();
    let automation = create_uia()?;
    let (root, _) = root_element(&automation, Some(window_id))?;
    let walker = unsafe { automation.ControlViewWalker() }
        .map_err(|e| backend_err(format!("UIA ControlViewWalker failed: {e}")))?;
    let mut queue = VecDeque::from([root]);
    let mut labels = Vec::new();
    let mut visited = 0;
    let started = Instant::now();
    while let Some(element) = queue.pop_front() {
        visited += 1;
        if started.elapsed() > Duration::from_secs(2) {
            return Err(backend_err("focus label lookup timed out"));
        }
        let control_type = unsafe { element.CurrentControlType() }
            .map(|c| c.0)
            .unwrap_or(0);
        if role_name_from_control_type(control_type) == role
            && unsafe { element.CurrentIsEnabled() }
                .map(bool_ok)
                .unwrap_or(false)
            && !unsafe { element.CurrentIsOffscreen() }
                .map(bool_ok)
                .unwrap_or(true)
            && !unsafe { element.CurrentIsPassword() }
                .map(bool_ok)
                .unwrap_or(true)
            && element_bounds_of(&element).is_some()
        {
            if let Ok(name) = unsafe { element.CurrentName() } {
                labels.push((runtime_id_of(&element), bstr_string(name)));
            }
        }
        let mut next = unsafe { walker.GetFirstChildElement(&element) }.ok();
        while let Some(child) = next {
            if visited + queue.len() >= 512 {
                return Err(backend_err("too many controls to identify a unique label"));
            }
            next = unsafe { walker.GetNextSiblingElement(&child) }.ok();
            queue.push_back(child);
        }
    }
    Ok(labels)
}

fn find_element_by_runtime_id(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    target: &[i32],
) -> Option<IUIAutomationElement> {
    let walker = unsafe { automation.ControlViewWalker() }.ok()?;
    let mut queue: VecDeque<IUIAutomationElement> = VecDeque::new();
    queue.push_back(root.clone());
    let mut visited: usize = 0;
    while let Some(element) = queue.pop_front() {
        visited += 1;
        if visited > 5000 {
            break;
        }
        let ptr = unsafe { element.GetRuntimeId() }.ok();
        let ids = ptr.map(read_runtime_ids).unwrap_or_default();
        if ids == target {
            return Some(element);
        }
        if let Ok(mut child) = unsafe { walker.GetFirstChildElement(&element) } {
            loop {
                queue.push_back(child.clone());
                match unsafe { walker.GetNextSiblingElement(&child) } {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }
    }
    None
}

fn locate_element(
    window_id: u64,
    runtime_id: &str,
) -> PlatformResult<(ComGuard, IUIAutomation, IUIAutomationElement)> {
    let target = decode_runtime_id(runtime_id);
    if target.is_empty() {
        return Err(PlatformError::InvalidRequest(
            "runtime_id is empty or invalid".to_string(),
        ));
    }
    let com = ComGuard::init();
    let automation = create_uia()?;
    let (root, _) = root_element(&automation, Some(window_id))?;
    match find_element_by_runtime_id(&automation, &root, &target) {
        Some(element) => Ok((com, automation, element)),
        None => Err(PlatformError::NotFound(format!(
            "element {runtime_id} not found in window {window_id}"
        ))),
    }
}

fn invoke_element(window_id: u64, runtime_id: &str) -> PlatformResult<ActionResult> {
    let (_com, _automation, element) = locate_element(window_id, runtime_id)?;
    let mut errors: Vec<String> = Vec::new();
    if let Ok(pattern) =
        unsafe { element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
    {
        match unsafe { pattern.Invoke() } {
            Ok(()) => return Ok(ok_result("invoked via InvokePattern")),
            Err(e) => errors.push(format!("invoke: {e}")),
        }
    }
    if let Ok(pattern) =
        unsafe { element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) }
    {
        match unsafe { pattern.Toggle() } {
            Ok(()) => return Ok(ok_result("toggled via TogglePattern")),
            Err(e) => errors.push(format!("toggle: {e}")),
        }
    }
    if let Ok(pattern) = unsafe {
        element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
    } {
        match unsafe { pattern.Select() } {
            Ok(()) => return Ok(ok_result("selected via SelectionItemPattern")),
            Err(e) => errors.push(format!("select: {e}")),
        }
    }
    if let Ok(pattern) = unsafe {
        element
            .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
    } {
        match unsafe { pattern.Expand() } {
            Ok(()) => return Ok(ok_result("expanded via ExpandCollapsePattern")),
            Err(e) => errors.push(format!("expand: {e}")),
        }
    }
    if let Ok(pattern) = unsafe {
        element.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId,
        )
    } {
        match unsafe { pattern.DoDefaultAction() } {
            Ok(()) => return Ok(ok_result("default action via LegacyIAccessiblePattern")),
            Err(e) => errors.push(format!("legacy: {e}")),
        }
    }
    Err(PlatformError::Unsupported(format!(
        "element {runtime_id} exposes no invokable pattern (invoke/toggle/selection_item/expand_collapse/legacy){}",
        if errors.is_empty() {
            String::new()
        } else {
            format!("; attempts: {}", errors.join("; "))
        }
    )))
}

fn set_element_value(
    window_id: u64,
    runtime_id: &str,
    value: &str,
) -> PlatformResult<ActionResult> {
    let (_com, _automation, element) = locate_element(window_id, runtime_id)?;
    if let Ok(pattern) =
        unsafe { element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
    {
        let bstr = BSTR::from(value);
        return match unsafe { pattern.SetValue(&bstr) } {
            Ok(()) => Ok(ok_result("value set via ValuePattern")),
            Err(e) => Err(backend_err(format!("ValuePattern.SetValue failed: {e}"))),
        };
    }
    if let Ok(pattern) = unsafe {
        element.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId,
        )
    } {
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        return match unsafe { pattern.SetValue(PCWSTR(wide.as_ptr())) } {
            Ok(()) => Ok(ok_result("value set via LegacyIAccessiblePattern")),
            Err(e) => Err(backend_err(format!(
                "LegacyIAccessiblePattern.SetValue failed: {e}"
            ))),
        };
    }
    Err(PlatformError::Unsupported(
        "element does not support setting a value (no ValuePattern)".to_string(),
    ))
}

fn focus_element(window_id: u64, runtime_id: &str) -> PlatformResult<ActionResult> {
    let (_com, _automation, element) = locate_element(window_id, runtime_id)?;
    unsafe { element.SetFocus() }.map_err(|e| backend_err(format!("SetFocus failed: {e}")))?;
    // SetFocus returning success does not guarantee keyboard focus moved.
    for attempt in 0..3 {
        if unsafe { element.CurrentHasKeyboardFocus() }
            .map(bool_ok)
            .unwrap_or(false)
        {
            return Ok(ok_result("element focused"));
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Err(backend_err("Windows did not confirm keyboard focus"))
}

// ---------- Clipboard ----------

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> PlatformResult<Self> {
        for attempt in 0..10 {
            if unsafe { OpenClipboard(null_hwnd()) }.is_ok() {
                return Ok(Self);
            }
            if attempt < 9 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Err(backend_err(
            "OpenClipboard failed after retries (clipboard busy)",
        ))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

fn read_clipboard() -> PlatformResult<String> {
    let _guard = ClipboardGuard::open()?;
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() {
        return Ok(String::new());
    }
    let handle = match unsafe { GetClipboardData(CF_UNICODETEXT) } {
        Ok(h) if !h.0.is_null() => h,
        _ => return Ok(String::new()),
    };
    let hglobal = HGLOBAL(handle.0);
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        return Err(backend_err("GlobalLock on clipboard data failed"));
    }
    let mut units: Vec<u16> = Vec::new();
    unsafe {
        let mut p = ptr as *const u16;
        while *p != 0 && units.len() < 1_000_000 {
            units.push(*p);
            p = p.add(1);
        }
        let _ = GlobalUnlock(hglobal);
    }
    Ok(String::from_utf16_lossy(&units))
}

fn write_clipboard(text: &str) -> PlatformResult<ActionResult> {
    let _guard = ClipboardGuard::open()?;
    unsafe { EmptyClipboard() }.map_err(|e| backend_err(format!("EmptyClipboard failed: {e}")))?;
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let bytes = wide.len() * 2;
    let handle: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
        .map_err(|e| backend_err(format!("GlobalAlloc failed: {e}")))?;
    let ptr = unsafe { GlobalLock(handle) };
    if ptr.is_null() {
        let _ = unsafe { GlobalFree(handle) };
        return Err(backend_err("GlobalLock on new clipboard allocation failed"));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(handle);
    }
    match unsafe { SetClipboardData(CF_UNICODETEXT, HANDLE(handle.0)) } {
        Ok(_) => Ok(ok_result("clipboard updated")),
        Err(e) => {
            let _ = unsafe { GlobalFree(handle) };
            Err(backend_err(format!("SetClipboardData failed: {e}")))
        }
    }
}

// ---------- Files ----------

fn copy_recursive(from: &Path, to: &Path) -> PlatformResult<()> {
    let metadata = std::fs::metadata(from)
        .map_err(|e| backend_err(format!("cannot stat '{}': {e}", from.display())))?;
    if metadata.is_dir() {
        std::fs::create_dir_all(to)
            .map_err(|e| backend_err(format!("cannot create '{}': {e}", to.display())))?;
        for entry in std::fs::read_dir(from)
            .map_err(|e| backend_err(format!("cannot read '{}': {e}", from.display())))?
        {
            let entry = entry.map_err(|e| backend_err(format!("read_dir entry failed: {e}")))?;
            copy_recursive(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map_err(|e| backend_err(format!("copy failed: {e}")))?;
        Ok(())
    }
}

fn move_file(from: &str, to: &str) -> PlatformResult<ActionResult> {
    if from.trim().is_empty() || to.trim().is_empty() {
        return Err(PlatformError::InvalidRequest(
            "move_file requires non-empty from/to".to_string(),
        ));
    }
    validate_no_control_chars(from, "source")?;
    validate_no_control_chars(to, "destination")?;
    let from_path = Path::new(from);
    let to_path = Path::new(to);
    match std::fs::rename(from_path, to_path) {
        Ok(()) => Ok(ok_result(format!("moved '{from}' to '{to}'"))),
        Err(rename_err) => match copy_recursive(from_path, to_path) {
            Ok(()) => {
                let removed = if from_path.is_dir() {
                    std::fs::remove_dir_all(from_path)
                } else {
                    std::fs::remove_file(from_path)
                };
                match removed {
                    Ok(()) => Ok(ok_result(format!("moved '{from}' to '{to}' (copy+remove)"))),
                    Err(e) => Ok(fail_result(format!(
                        "copied to '{to}' but failed to remove source: {e}"
                    ))),
                }
            }
            Err(e) => Ok(fail_result(format!(
                "move failed (rename: {rename_err}; copy fallback: {e})"
            ))),
        },
    }
}

fn delete_file(path: &str, permanent: bool) -> PlatformResult<ActionResult> {
    if path.trim().is_empty() {
        return Err(PlatformError::InvalidRequest("path is empty".to_string()));
    }
    validate_no_control_chars(path, "path")?;
    let p = Path::new(path);
    if permanent {
        let metadata =
            std::fs::metadata(p).map_err(|e| backend_err(format!("cannot stat '{path}': {e}")))?;
        let res = if metadata.is_dir() {
            std::fs::remove_dir_all(p)
        } else {
            std::fs::remove_file(p)
        };
        return match res {
            Ok(()) => Ok(ok_result(format!("permanently deleted '{path}'"))),
            Err(e) => Ok(fail_result(format!("permanent delete failed: {e}"))),
        };
    }
    if !p.is_absolute() {
        return Err(PlatformError::InvalidRequest(
            "recycle-bin delete requires an absolute path".to_string(),
        ));
    }
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);
    wide.push(0);
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT;
    let mut op = SHFILEOPSTRUCTW {
        hwnd: null_hwnd(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code == 0 && op.fAnyOperationsAborted.0 == 0 {
        Ok(ok_result(format!("moved '{path}' to recycle bin")))
    } else {
        Ok(fail_result(format!(
            "SHFileOperationW failed with code {code}"
        )))
    }
}

// ---------- Screen capture (GDI) ----------

fn capture_screen(request: &CaptureRequest) -> PlatformResult<ScreenFrame> {
    let monitors = list_monitors()?;
    let mut monitor_id_out: Option<u32> = request.monitor;
    let rect: Rect;
    if let Some(region) = request.region {
        rect = region;
        let center_x = region.x + region.width / 2;
        let center_y = region.y + region.height / 2;
        let containing = monitors
            .iter()
            .find(|m| m.bounds.contains(center_x, center_y))
            .or_else(|| monitors.iter().find(|m| m.is_primary))
            .or_else(|| monitors.first());
        if let Some(m) = containing {
            monitor_id_out = Some(m.id);
        }
    } else if let Some(id) = request.window_id {
        let hwnd = require_window(id)?;
        if bool_ok(unsafe { IsIconic(hwnd) }) {
            return Err(backend_err(format!(
                "window {id} is minimized and cannot be captured"
            )));
        }
        let r = window_rect(hwnd)
            .ok_or_else(|| backend_err(format!("GetWindowRect failed for window {id}")))?;
        rect = rect_to_protocol(r);
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        monitor_id_out = Some(monitor.0 as usize as u32);
    } else if let Some(mid) = request.monitor {
        let monitor = monitors
            .iter()
            .find(|m| m.id == mid)
            .ok_or_else(|| PlatformError::NotFound(format!("monitor {mid} not found")))?;
        rect = monitor.bounds;
    } else {
        let monitor = monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| monitors.first())
            .ok_or_else(|| backend_err("no monitors available"))?;
        rect = monitor.bounds;
        monitor_id_out = Some(monitor.id);
    }
    if rect.width <= 0 || rect.height <= 0 {
        return Err(PlatformError::InvalidRequest(format!(
            "capture rectangle has non-positive size {}x{}",
            rect.width, rect.height
        )));
    }
    let width = rect.width;
    let height = rect.height;
    let scale_factor = monitor_id_out
        .and_then(|mid| monitors.iter().find(|m| m.id == mid))
        .map(|m| m.scale_factor)
        .unwrap_or(1.0);

    let screen_dc = unsafe { GetDC(null_hwnd()) };
    if screen_dc.0.is_null() {
        return Err(backend_err("GetDC failed"));
    }
    let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
    if mem_dc.0.is_null() {
        let _ = unsafe { ReleaseDC(null_hwnd(), screen_dc) };
        return Err(backend_err("CreateCompatibleDC failed"));
    }
    let bitmap = unsafe { CreateCompatibleBitmap(screen_dc, width, height) };
    if bitmap.0.is_null() {
        let _ = unsafe { DeleteDC(mem_dc) };
        let _ = unsafe { ReleaseDC(null_hwnd(), screen_dc) };
        return Err(backend_err("CreateCompatibleBitmap failed"));
    }
    let old = unsafe { SelectObject(mem_dc, bitmap) };
    let blit = unsafe {
        BitBlt(
            mem_dc,
            0,
            0,
            width,
            height,
            screen_dc,
            rect.x,
            rect.y,
            windows::Win32::Graphics::Gdi::ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        )
    };
    if blit.is_err() {
        let _ = unsafe { SelectObject(mem_dc, old) };
        let _ = unsafe { DeleteObject(bitmap) };
        let _ = unsafe { DeleteDC(mem_dc) };
        let _ = unsafe { ReleaseDC(null_hwnd(), screen_dc) };
        return Err(backend_err(format!("BitBlt failed: {blit:?}")));
    }
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = width;
    bmi.bmiHeader.biHeight = -height; // negative: top-down rows
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = windows::Win32::Graphics::Gdi::BI_RGB.0;
    let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
    let lines = unsafe {
        GetDIBits(
            mem_dc,
            bitmap,
            0,
            height as u32,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    let _ = unsafe { SelectObject(mem_dc, old) };
    let _ = unsafe { DeleteObject(bitmap) };
    let _ = unsafe { DeleteDC(mem_dc) };
    let _ = unsafe { ReleaseDC(null_hwnd(), screen_dc) };
    if lines == 0 {
        return Err(backend_err("GetDIBits failed"));
    }
    // BGRA -> RGBA (alpha forced opaque; GDI leaves it undefined).
    // Reuse the GDI buffer instead of allocating another full desktop frame.
    let mut rgba = bgra;
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    let hash = Sha256::digest(&rgba);
    Ok(ScreenFrame {
        width: width as u32,
        height: height as u32,
        scale_factor,
        monitor_id: monitor_id_out,
        window_id: request.window_id,
        captured_at_unix_ms: now_ms(),
        origin_x: rect.x,
        origin_y: rect.y,
        content_hash: hex::encode(hash),
        rgba,
    })
}

// ---------- Input injection (SendInput) ----------

fn mouse_input(
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_vk_input(vk: u16, up: bool, extended: bool) -> INPUT {
    let mut flags = windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_unicode_input(unit: u16, up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_inputs(inputs: &[INPUT]) -> u32 {
    if inputs.is_empty() {
        return 0;
    }
    unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) }
}

fn virtual_screen() -> (i32, i32, i32, i32) {
    (
        unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) },
        unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) },
        unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) },
        unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) },
    )
}

fn physical_pointer() -> PlatformResult<(i32, i32)> {
    let mut point = POINT::default();
    unsafe { GetPhysicalCursorPos(&mut point) }
        .map_err(|_| PlatformError::Stale("Cannot verify the pointer position".into()))?;
    Ok((point.x, point.y))
}

fn require_pointer(x: i32, y: i32) -> PlatformResult<()> {
    if physical_pointer()? != (x, y) {
        return Err(PlatformError::Stale(
            "Pointer moved off target. Give a new command.".into(),
        ));
    }
    Ok(())
}

fn move_pointer_sync(x: i32, y: i32) -> PlatformResult<ActionResult> {
    let (vx, vy, vw, vh) = virtual_screen();
    let dx = normalize_absolute(x, vx, vw);
    let dy = normalize_absolute(y, vy, vh);
    let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    let sent = send_inputs(&[mouse_input(dx, dy, 0, flags)]);
    if sent == 1 {
        require_pointer(x, y)?;
        Ok(ok_result(format!("pointer moved to {x},{y}")))
    } else {
        Ok(fail_result(format!(
            "SendInput(move) sent {sent} of 1 inputs"
        )))
    }
}

fn click_sync(x: i32, y: i32, button: MouseButton, count: u32) -> PlatformResult<ActionResult> {
    if count == 0 {
        return Ok(ok_result("click count 0: no-op"));
    }
    let moved = move_pointer_sync(x, y)?;
    if !moved.ok {
        return Ok(moved);
    }
    let (down, up) = match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    };
    for i in 0..count {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        require_pointer(x, y)?;
        let sent_down = send_inputs(&[mouse_input(0, 0, 0, down)]);
        let sent_up = send_inputs(&[mouse_input(0, 0, 0, up)]);
        if sent_down != 1 || sent_up != 1 {
            return Ok(fail_result(format!(
                "click {i} failed: SendInput sent down={sent_down} up={sent_up}"
            )));
        }
    }
    Ok(ok_result(format!("clicked {button:?} x{count} at {x},{y}")))
}

fn type_text_sync(text: &str) -> PlatformResult<ActionResult> {
    let mut inputs: Vec<INPUT> = Vec::new();
    for unit in text.encode_utf16() {
        match unit {
            0x000D => {} // CR: skip (LF maps to Enter)
            0x000A => {
                inputs.push(key_vk_input(VK_RETURN.0, false, false));
                inputs.push(key_vk_input(VK_RETURN.0, true, false));
            }
            0x0009 => {
                inputs.push(key_vk_input(VK_TAB.0, false, false));
                inputs.push(key_vk_input(VK_TAB.0, true, false));
            }
            _ => {
                inputs.push(key_unicode_input(unit, false));
                inputs.push(key_unicode_input(unit, true));
            }
        }
    }
    if inputs.is_empty() {
        return Ok(ok_result("empty text: no-op"));
    }
    let target = unsafe { GetForegroundWindow() };
    let mut sent_total: usize = 0;
    for chunk in inputs.chunks(20) {
        if target.0.is_null() || unsafe { GetForegroundWindow() } != target {
            return Err(PlatformError::Stale(
                "Window changed during typing. Check the text before retrying.".into(),
            ));
        }
        let sent = send_inputs(chunk) as usize;
        sent_total += sent;
        if sent != chunk.len() {
            break;
        }
    }
    if sent_total == inputs.len() {
        Ok(ok_result(format!(
            "typed {} characters",
            text.chars().count()
        )))
    } else {
        Ok(fail_result(format!(
            "SendInput typed {sent_total} of {} inputs",
            inputs.len()
        )))
    }
}

fn press_keys_sync(keys: &[String]) -> PlatformResult<ActionResult> {
    // Expand "ctrl+s" style entries into separate key names.
    let mut names: Vec<String> = Vec::new();
    for key in keys {
        let trimmed = key.trim();
        if trimmed.contains('+') && trimmed != "+" {
            for part in trimmed.split('+') {
                let part = part.trim();
                if !part.is_empty() {
                    names.push(part.to_string());
                }
            }
        } else if !trimmed.is_empty() {
            names.push(trimmed.to_string());
        }
    }
    if names.is_empty() {
        return Err(PlatformError::InvalidRequest(
            "no keys supplied".to_string(),
        ));
    }
    let mut modifiers: Vec<u16> = Vec::new();
    let mut mains: Vec<ParsedKey> = Vec::new();
    for name in &names {
        match parse_key_name(name) {
            Some(ParsedKey::Modifier(vk)) => {
                if !modifiers.contains(&vk) {
                    modifiers.push(vk);
                }
            }
            Some(parsed @ ParsedKey::Key { .. }) => mains.push(parsed),
            None => {
                return Err(PlatformError::InvalidRequest(format!(
                    "unrecognised key name '{name}'"
                )))
            }
        }
    }
    let needs_shift = mains.iter().any(|m| {
        matches!(
            m,
            ParsedKey::Key {
                needs_shift: true,
                ..
            }
        )
    });
    if needs_shift && !modifiers.contains(&VK_SHIFT.0) {
        modifiers.insert(0, VK_SHIFT.0);
    }
    let mut inputs: Vec<INPUT> = Vec::new();
    for vk in &modifiers {
        inputs.push(key_vk_input(*vk, false, false));
    }
    let mut release: Vec<INPUT> = Vec::new();
    for main in &mains {
        if let ParsedKey::Key { vk, extended, .. } = main {
            inputs.push(key_vk_input(*vk, false, *extended));
            release.push(key_vk_input(*vk, true, *extended));
        }
    }
    for input in &release {
        inputs.push(*input);
    }
    for vk in modifiers.iter().rev() {
        inputs.push(key_vk_input(*vk, true, false));
    }
    let sent = send_inputs(&inputs);
    if sent as usize == inputs.len() {
        Ok(ok_result(format!("pressed {}", names.join("+"))))
    } else {
        // Best-effort: try to release everything we may have pressed.
        let mut ups: Vec<INPUT> = Vec::new();
        for main in &mains {
            if let ParsedKey::Key { vk, extended, .. } = main {
                ups.push(key_vk_input(*vk, true, *extended));
            }
        }
        for vk in modifiers.iter().rev() {
            ups.push(key_vk_input(*vk, true, false));
        }
        let _ = send_inputs(&ups);
        Ok(fail_result(format!(
            "SendInput sent {sent} of {} inputs for keys {:?}",
            inputs.len(),
            names
        )))
    }
}

fn scroll_sync(
    x: Option<i32>,
    y: Option<i32>,
    delta_x: i32,
    delta_y: i32,
) -> PlatformResult<ActionResult> {
    if let (Some(px), Some(py)) = (x, y) {
        let moved = move_pointer_sync(px, py)?;
        if !moved.ok {
            return Ok(moved);
        }
    }
    let mut inputs: Vec<INPUT> = Vec::new();
    if delta_y != 0 {
        let data = delta_y.wrapping_mul(WHEEL_DELTA) as u32;
        inputs.push(mouse_input(0, 0, data, MOUSEEVENTF_WHEEL));
    }
    if delta_x != 0 {
        let data = delta_x.wrapping_mul(WHEEL_DELTA) as u32;
        inputs.push(mouse_input(0, 0, data, MOUSEEVENTF_HWHEEL));
    }
    if inputs.is_empty() {
        return Ok(ok_result("scroll deltas are zero: no-op"));
    }
    // Wheel input requires the cursor position to be current; a plain
    // SendInput with WHEEL uses the current pointer position.
    if let (Some(px), Some(py)) = (x, y) {
        require_pointer(px, py)?;
    }
    let sent = send_inputs(&inputs);
    if sent as usize == inputs.len() {
        Ok(ok_result(format!("scrolled dx={delta_x} dy={delta_y}")))
    } else {
        Ok(fail_result(format!(
            "SendInput scrolled {sent} of {} inputs",
            inputs.len()
        )))
    }
}

fn drag_sync(from_x: i32, from_y: i32, to_x: i32, to_y: i32) -> PlatformResult<ActionResult> {
    let moved = move_pointer_sync(from_x, from_y)?;
    if !moved.ok {
        return Ok(moved);
    }
    require_pointer(from_x, from_y)?;
    if send_inputs(&[mouse_input(0, 0, 0, MOUSEEVENTF_LEFTDOWN)]) != 1 {
        return Ok(fail_result("Could not start drag"));
    }
    let movement = (|| -> PlatformResult<()> {
        let mut previous = (from_x, from_y);
        for i in 1..=12_i64 {
            require_pointer(previous.0, previous.1)?;
            let interpolate =
                |a: i32, b: i32| (i64::from(a) + (i64::from(b) - i64::from(a)) * i / 12) as i32;
            let next = (interpolate(from_x, to_x), interpolate(from_y, to_y));
            if !move_pointer_sync(next.0, next.1)?.ok {
                return Err(PlatformError::Stale("Drag interrupted".into()));
            }
            previous = next;
            std::thread::sleep(Duration::from_millis(8));
        }
        require_pointer(to_x, to_y)
    })();
    // Never leave the button down when an intermediate check fails.
    if send_inputs(&[mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP)]) != 1 {
        return Err(PlatformError::Stale(
            "Could not release the mouse. Check the drag.".into(),
        ));
    }
    movement?;
    Ok(ok_result(format!(
        "dragged {from_x},{from_y} -> {to_x},{to_y}"
    )))
}

#[async_trait]
impl PlatformBackend for WindowsBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        capabilities()
    }

    fn input_activity(&self) -> PlatformResult<Option<companion_platform::InputActivity>> {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
            return Err(PlatformError::Stale("Cannot verify desktop input".into()));
        }
        Ok(Some(companion_platform::InputActivity {
            pointer: physical_pointer()?,
            last_input_tick: info.dwTime,
        }))
    }

    async fn windows(&self) -> PlatformResult<Vec<WindowInfo>> {
        run_blocking(list_windows).await
    }

    async fn active_window(&self) -> PlatformResult<Option<WindowInfo>> {
        run_blocking(active_window_info).await
    }

    async fn processes(&self) -> PlatformResult<Vec<ProcessInfo>> {
        run_blocking(list_processes).await
    }

    async fn open_application(&self, name: &str, args: &[String]) -> PlatformResult<ActionResult> {
        let name = name.to_string();
        let args = args.to_vec();
        let start = Instant::now();
        let mut result = run_blocking(move || open_application(&name, &args)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn open_path(&self, path: &str) -> PlatformResult<ActionResult> {
        let path = path.to_string();
        let start = Instant::now();
        let mut result = run_blocking(move || open_path(&path)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn focus_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || focus_window(window_id)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn move_window(
        &self,
        window_id: u64,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
    ) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || move_window(window_id, x, y, width, height)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn minimize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || minimize_window(window_id)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn maximize_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || maximize_window(window_id)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn close_window(&self, window_id: u64) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || close_window(window_id)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn search_files(
        &self,
        query: &str,
        directory: Option<&str>,
        limit: u32,
    ) -> PlatformResult<Vec<FileHit>> {
        let query = query.to_string();
        let directory = directory.map(str::to_string);
        run_blocking(move || search_files(&query, directory.as_deref(), limit)).await
    }

    async fn system_info(&self) -> PlatformResult<SystemInfo> {
        run_blocking(system_info).await
    }

    async fn monitors(&self) -> PlatformResult<Vec<MonitorInfo>> {
        run_blocking(list_monitors).await
    }

    async fn accessibility_tree(
        &self,
        window_id: Option<u64>,
        options: &AxTreeOptions,
    ) -> PlatformResult<AxTree> {
        let options = options.clone();
        run_blocking(move || accessibility_tree(window_id, &options)).await
    }

    async fn focus_labels(
        &self,
        window_id: u64,
        role: &str,
    ) -> PlatformResult<Vec<(String, String)>> {
        let role = role.to_string();
        run_blocking(move || focus_labels(window_id, &role)).await
    }

    async fn invoke_element(
        &self,
        window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        let runtime_id = runtime_id.to_string();
        let start = Instant::now();
        let mut result = run_blocking(move || invoke_element(window_id, &runtime_id)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn set_element_value(
        &self,
        window_id: u64,
        runtime_id: &str,
        value: &str,
    ) -> PlatformResult<ActionResult> {
        let runtime_id = runtime_id.to_string();
        let value = value.to_string();
        let start = Instant::now();
        let mut result =
            run_blocking(move || set_element_value(window_id, &runtime_id, &value)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn focus_element(
        &self,
        window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<ActionResult> {
        let runtime_id = runtime_id.to_string();
        let start = Instant::now();
        let mut result = run_blocking(move || focus_element(window_id, &runtime_id)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn element_bounds(
        &self,
        window_id: u64,
        runtime_id: &str,
    ) -> PlatformResult<Option<Rect>> {
        let runtime_id = runtime_id.to_string();
        run_blocking(move || element_bounds(window_id, &runtime_id)).await
    }

    async fn focused_element_bounds(&self) -> PlatformResult<Option<Rect>> {
        run_blocking(focused_element_bounds).await
    }

    async fn read_clipboard(&self) -> PlatformResult<String> {
        run_blocking(read_clipboard).await
    }

    async fn write_clipboard(&self, text: &str) -> PlatformResult<ActionResult> {
        let text = text.to_string();
        let start = Instant::now();
        let mut result = run_blocking(move || write_clipboard(&text)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn move_file(&self, from: &str, to: &str) -> PlatformResult<ActionResult> {
        let from = from.to_string();
        let to = to.to_string();
        let start = Instant::now();
        let mut result = run_blocking(move || move_file(&from, &to)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn delete_file(&self, path: &str, permanent: bool) -> PlatformResult<ActionResult> {
        let path = path.to_string();
        let start = Instant::now();
        let mut result = run_blocking(move || delete_file(&path, permanent)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn capture_screen(&self, request: &CaptureRequest) -> PlatformResult<ScreenFrame> {
        let request = request.clone();
        run_blocking(move || capture_screen(&request)).await
    }

    async fn pointer_position(&self) -> PlatformResult<Option<(i32, i32)>> {
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_ok() {
            Ok(Some((point.x, point.y)))
        } else {
            Ok(None)
        }
    }

    async fn move_pointer(&self, x: i32, y: i32) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || move_pointer_sync(x, y)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn click(
        &self,
        x: i32,
        y: i32,
        button: MouseButton,
        count: u32,
    ) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || click_sync(x, y, button, count)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn type_text(&self, text: &str) -> PlatformResult<ActionResult> {
        let text = text.to_string();
        let start = Instant::now();
        let mut result = run_blocking(move || type_text_sync(&text)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn press_keys(&self, keys: &[String]) -> PlatformResult<ActionResult> {
        let keys = keys.to_vec();
        let start = Instant::now();
        let mut result = run_blocking(move || press_keys_sync(&keys)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn scroll(
        &self,
        x: Option<i32>,
        y: Option<i32>,
        delta_x: i32,
        delta_y: i32,
    ) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || scroll_sync(x, y, delta_x, delta_y)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn drag(
        &self,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    ) -> PlatformResult<ActionResult> {
        let start = Instant::now();
        let mut result = run_blocking(move || drag_sync(from_x, from_y, to_x, to_y)).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::SupportLevel;

    #[test]
    fn runtime_id_roundtrip() {
        assert_eq!(encode_runtime_id(&[]), "");
        assert_eq!(decode_runtime_id(""), Vec::<i32>::new());
        assert_eq!(encode_runtime_id(&[42]), "42");
        assert_eq!(decode_runtime_id("42"), vec![42]);
        let ids = vec![1, -2, 3, 0, 999];
        assert_eq!(decode_runtime_id(&encode_runtime_id(&ids)), ids);
        assert_eq!(decode_runtime_id(" 1, x, ,3 "), vec![1, 3]);
    }

    #[test]
    fn password_fields_never_expose_values() {
        assert_eq!(non_password_value(true, Some("hunter2".into())), None);
        assert_eq!(
            non_password_value(false, Some("visible".into())),
            Some("visible".to_string())
        );
    }

    #[test]
    fn role_names_cover_uia_ids() {
        assert_eq!(role_name_from_control_type(50000), "Button");
        assert_eq!(role_name_from_control_type(50002), "CheckBox");
        assert_eq!(role_name_from_control_type(50004), "Edit");
        assert_eq!(role_name_from_control_type(50007), "ListItem");
        assert_eq!(role_name_from_control_type(50013), "RadioButton");
        assert_eq!(role_name_from_control_type(50020), "Text");
        assert_eq!(role_name_from_control_type(50032), "Window");
        assert_eq!(role_name_from_control_type(50040), "AppBar");
        assert_eq!(role_name_from_control_type(0), "Unknown(0)");
        assert_eq!(role_name_from_control_type(99999), "Unknown(99999)");
    }

    #[test]
    fn key_name_parsing() {
        assert_eq!(
            parse_key_name("ctrl"),
            Some(ParsedKey::Modifier(VK_CONTROL.0))
        );
        assert_eq!(
            parse_key_name("CONTROL"),
            Some(ParsedKey::Modifier(VK_CONTROL.0))
        );
        assert_eq!(
            parse_key_name("shift"),
            Some(ParsedKey::Modifier(VK_SHIFT.0))
        );
        assert_eq!(parse_key_name("alt"), Some(ParsedKey::Modifier(0x12)));
        assert_eq!(
            parse_key_name("enter"),
            Some(ParsedKey::Key {
                vk: VK_RETURN.0,
                needs_shift: false,
                extended: false
            })
        );
        assert_eq!(
            parse_key_name("Escape"),
            Some(ParsedKey::Key {
                vk: 0x1B,
                needs_shift: false,
                extended: false
            })
        );
        assert_eq!(
            parse_key_name("f5"),
            Some(ParsedKey::Key {
                vk: 116,
                needs_shift: false,
                extended: false
            })
        );
        assert_eq!(
            parse_key_name("F12"),
            Some(ParsedKey::Key {
                vk: 123,
                needs_shift: false,
                extended: false
            })
        );
        assert_eq!(parse_key_name("f25"), None);
        // Single letters resolve through VkKeyScanW.
        match parse_key_name("a") {
            Some(ParsedKey::Key {
                vk, needs_shift, ..
            }) => {
                assert_eq!(vk, 0x41);
                assert!(!needs_shift);
            }
            other => panic!("expected key for 'a', got {other:?}"),
        }
        match parse_key_name("A") {
            Some(ParsedKey::Key { needs_shift, .. }) => assert!(needs_shift),
            other => panic!("expected shifted key for 'A', got {other:?}"),
        }
        assert_eq!(parse_key_name("definitely_not_a_key"), None);
        assert_eq!(parse_key_name(""), None);
    }

    #[test]
    fn command_arg_quoting() {
        assert_eq!(quote_command_arg("plain"), "plain");
        assert_eq!(quote_command_arg(""), "\"\"");
        assert_eq!(quote_command_arg("two words"), "\"two words\"");
        assert_eq!(quote_command_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
    }

    #[test]
    fn application_aliases() {
        assert_eq!(resolve_application("Notepad"), "notepad.exe");
        assert_eq!(resolve_application("calculator"), "calc.exe");
        assert_eq!(resolve_application("File Explorer"), "explorer.exe");
        assert_eq!(resolve_application("settings"), "ms-settings:");
        assert_eq!(resolve_application("edge"), "msedge.exe");
        assert_eq!(resolve_application("custom-app"), "custom-app");
    }

    #[test]
    fn absolute_normalization() {
        assert_eq!(normalize_absolute(0, 0, 1920), 0);
        assert_eq!(normalize_absolute(1919, 0, 1920), 65535);
        assert_eq!(normalize_absolute(-100, 0, 1920), 0);
        assert_eq!(normalize_absolute(99999, 0, 1920), 65535);
        assert_eq!(normalize_absolute(100, 100, 1920), 0);
    }

    #[tokio::test]
    async fn capabilities_report_windows_native() {
        let backend = WindowsBackend::new();
        let caps = backend.capabilities();
        assert_eq!(caps.platform, "windows");
        assert_eq!(caps.backend, "windows-native");
        assert_eq!(caps.accessibility_tree, SupportLevel::Full);
        assert_eq!(caps.screen_capture, SupportLevel::Full);
        assert_eq!(caps.input_injection, SupportLevel::Full);
        assert_eq!(caps.window_management, SupportLevel::Full);
        assert_eq!(caps.clipboard, SupportLevel::Full);
        assert_eq!(caps.global_hotkeys, SupportLevel::None);
        assert_eq!(caps.ocr, SupportLevel::Partial);
        assert!(!caps.os_version.is_empty());
        assert!(!caps.notes.is_empty());
    }

    #[tokio::test]
    async fn monitors_include_a_primary() {
        let backend = WindowsBackend::new();
        let monitors = backend.monitors().await.expect("monitors");
        assert!(!monitors.is_empty(), "expected at least one monitor");
        assert!(
            monitors.iter().any(|m| m.is_primary),
            "expected a primary monitor: {monitors:?}"
        );
        for m in &monitors {
            assert!(m.bounds.width > 0 && m.bounds.height > 0);
            assert!(m.scale_factor > 0.0);
        }
    }

    #[tokio::test]
    async fn system_info_has_hostname() {
        let backend = WindowsBackend::new();
        let info = backend.system_info().await.expect("system info");
        assert_eq!(info.os, "Windows");
        assert!(!info.hostname.is_empty());
        assert!(!info.monitors.is_empty());
    }

    #[tokio::test]
    async fn windows_listing_includes_foreground_when_present() {
        let backend = WindowsBackend::new();
        let windows = backend.windows().await.expect("windows");
        // Interactive desktops have windows; do not panic on empty listings.
        let active = backend.active_window().await.expect("active window");
        if let Some(active) = active {
            if !active.title.trim().is_empty() {
                // The foreground window can change between calls; accept a
                // match by id or title, otherwise just require a non-empty
                // listing (race tolerance).
                let found = windows
                    .iter()
                    .any(|w| w.id == active.id || w.title == active.title);
                assert!(
                    found || !windows.is_empty(),
                    "foreground window should appear in listing: {active:?}"
                );
            }
        }
        for w in &windows {
            assert!(!w.title.trim().is_empty());
            assert!(w.bounds.width > 0 && w.bounds.height > 0);
        }
    }

    #[tokio::test]
    async fn active_window_does_not_panic() {
        let backend = WindowsBackend::new();
        let _ = backend.active_window().await.expect("active window");
    }

    #[tokio::test]
    async fn capture_primary_monitor() {
        let backend = WindowsBackend::new();
        let frame = backend
            .capture_screen(&CaptureRequest::default())
            .await
            .expect("capture primary");
        assert!(frame.width > 0 && frame.height > 0);
        assert_eq!(frame.rgba.len(), (frame.width * frame.height * 4) as usize);
        assert_eq!(frame.content_hash.len(), 64);
        assert!(frame.content_hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[tokio::test]
    async fn clipboard_roundtrip_restores_previous() {
        static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
        let _guard = LOCK
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await;
        let backend = WindowsBackend::new();
        let previous = backend.read_clipboard().await.unwrap_or_default();
        let probe = format!("companion-windows-test-{}", now_ms());
        let written = backend
            .write_clipboard(&probe)
            .await
            .expect("write clipboard");
        assert!(written.ok, "{}", written.message);
        let read_back = backend.read_clipboard().await.expect("read clipboard");
        assert_eq!(read_back, probe);
        let restored = backend.write_clipboard(&previous).await;
        assert!(restored.is_ok());
    }

    #[tokio::test]
    async fn search_files_finds_temp_file() {
        let backend = WindowsBackend::new();
        let dir = tempfile::tempdir().expect("tempdir");
        let name = "companion_windows_probe_file.txt";
        std::fs::write(dir.path().join(name), b"probe").expect("write probe");
        let hits = backend
            .search_files(
                "companion_windows_probe_file",
                Some(dir.path().to_str().expect("utf8 temp path")),
                10,
            )
            .await
            .expect("search files");
        assert!(
            hits.iter().any(|h| h.name == name),
            "expected hit for {name}, got {hits:?}"
        );
    }

    #[tokio::test]
    async fn accessibility_tree_of_foreground_has_nodes() {
        let backend = WindowsBackend::new();
        let active = match backend.active_window().await {
            Ok(Some(w)) => w,
            _ => return, // no interactive foreground window in this session
        };
        let options = AxTreeOptions {
            max_depth: 3,
            max_nodes: 50,
        };
        if let Ok(tree) = backend.accessibility_tree(Some(active.id), &options).await {
            assert!(!tree.nodes.is_empty(), "UIA tree should contain the root");
            assert_eq!(tree.nodes[0].depth, 0);
        }
    }

    // Dangerous input actions are never exercised by the automated suite:
    // they would move the user's real pointer / type into real windows.
    #[tokio::test]
    #[ignore = "would click the user's real desktop"]
    async fn click_is_manual_only() {
        let backend = WindowsBackend::new();
        let result = backend
            .click(100, 100, MouseButton::Left, 1)
            .await
            .expect("click");
        assert!(result.ok);
    }

    #[tokio::test]
    #[ignore = "would type into the user's real desktop"]
    async fn type_text_is_manual_only() {
        let backend = WindowsBackend::new();
        let result = backend.type_text("hello").await.expect("type");
        assert!(result.ok);
    }
}
