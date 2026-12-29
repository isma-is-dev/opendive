#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use companion_protocol::{
    Attachment, CompanionEvent, ConfirmationRequest, GuideSession, ModelInfo, ModelRef,
    MonitorInfo, PermissionGrant, PlatformCapabilities, ProviderConfig, ProviderStatus,
    SessionDetail, SessionSummary, TaskInfo, TaskState, VoiceMode,
};
use companion_runtime::{
    ActionLogEntry, ChatSendRequest, Companion, DoctorReport, GuideReadiness, HexStatus, LiveStartInfo,
    OpenCodeAccounts, OpenCodeConnectRequest, OpenCodeOAuthAttempt, OpenCodeOAuthStatus,
    OpenCodePromptInput, OpenCodeStatus, PreviewResult, SettingsPatch,
    SettingsSnapshot,
};
use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl,
    WebviewWindowBuilder,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_notification::NotificationExt;

#[derive(Clone)]
struct HotkeyState {
    current: String,
    registered: bool,
    error: Option<String>,
}

struct AppState {
    companion: Arc<Companion>,
    hotkey_supported: bool,
    hotkey: Mutex<HotkeyState>,
    stop_hotkey: Mutex<Option<Shortcut>>,
    overlay_pinned: AtomicBool,
    guide_windows: Mutex<Vec<String>>,
    hud_windows: Mutex<Vec<String>>,
    last_cursor: Mutex<Option<serde_json::Value>>,
    last_question: Mutex<Option<serde_json::Value>>,
    minimal_mode: AtomicBool,
    stop_hotkey_registered: AtomicBool,
    companion_transition: tokio::sync::Mutex<()>,
    shutting_down: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VoiceSnapshot {
    state: String,
    listening: bool,
    partial: String,
    last_transcript: String,
    speaking: bool,
    muted: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppSnapshot {
    settings: SettingsSnapshot,
    session: Option<SessionDetail>,
    sessions: Vec<SessionSummary>,
    models: Vec<ModelInfo>,
    providers: Vec<ProviderStatus>,
    platform: PlatformCapabilities,
    permissions: Vec<PermissionGrant>,
    pending_confirmations: Vec<ConfirmationRequest>,
    active_task: Option<TaskInfo>,
    guide: Option<GuideSession>,
    guide_readiness: GuideReadiness,
    opencode: Option<OpenCodeStatus>,
    hex: Option<HexStatus>,
    emergency_active: bool,
    voice: VoiceSnapshot,
    version: String,
    active_hotkey: Option<String>,
    global_stop_key: Option<String>,
    hotkey_supported: bool,
    hotkey_registered: bool,
    hotkey_error: Option<String>,
    stop_hotkey_registered: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsUpdateResult {
    settings: SettingsSnapshot,
    hotkey_registered: bool,
    hotkey_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowMode {
    overlay_visible: bool,
    pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ActionLogPage {
    actions: Vec<ActionLogEntry>,
}

#[derive(Debug, Clone, Serialize)]
struct GuideStartResult {
    guide: GuideSession,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatAttachmentInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    mime: String,
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    data_base64: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatSendInput {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    content: String,
    #[serde(default)]
    attachments: Vec<ChatAttachmentInput>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    ephemeral: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceStartInput {
    #[serde(default = "default_voice_mode")]
    mode: String,
    #[serde(default)]
    language: Option<String>,
}

fn default_voice_mode() -> String {
    "push_to_talk".into()
}

fn err_str(err: impl std::fmt::Display) -> String {
    // Never surface echoed API keys/tokens in UI error toasts.
    companion_security::redact_secrets_and_env(&err.to_string())
}

fn parse_mode(raw: &str) -> VoiceMode {
    match raw.replace('-', "_").to_ascii_lowercase().as_str() {
        "hands_free" | "handsfree" => VoiceMode::HandsFree,
        _ => VoiceMode::PushToTalk,
    }
}

fn overlay_mode(app: &AppHandle) -> WindowMode {
    let overlay_visible = app
        .get_webview_window("overlay")
        .map(|w| w.is_visible().unwrap_or(false))
        .unwrap_or(false);
    let pinned = app
        .try_state::<AppState>()
        .map(|s| s.overlay_pinned.load(Ordering::SeqCst))
        .unwrap_or(false);
    WindowMode {
        overlay_visible,
        pinned,
    }
}

fn toggle_overlay_window(app: &AppHandle) -> WindowMode {
    if let Some(win) = app.get_webview_window("overlay") {
        let visible = win.is_visible().unwrap_or(false);
        if visible {
            let _ = win.hide();
        } else {
            if let Ok(Some(monitor)) = win.current_monitor() {
                let scale = monitor.scale_factor();
                let msize = monitor.size();
                let mpos = monitor.position();
                let wsize = win.outer_size().unwrap_or(PhysicalSize::new(580, 420));
                let x = mpos.x + (msize.width as i32 - wsize.width as i32).max(0) / 2;
                let y = mpos.y + (56.0 * scale) as i32;
                let _ = win.set_position(PhysicalPosition::new(x, y));
            }
            let _ = win.show();
            let _ = win.set_focus();
        }
    }
    overlay_mode(app)
}

const GLOBAL_STOP_HOTKEY: &str = "Ctrl+Alt+Escape";

fn switch_hotkey(
    state: &mut HotkeyState,
    hotkey: &str,
    register: impl Fn(Shortcut) -> Result<(), String>,
    unregister: impl Fn(Shortcut) -> Result<(), String>,
) -> Result<(), String> {
    let candidate = hotkey
        .parse::<Shortcut>()
        .map_err(|err| format!("invalid shortcut '{hotkey}': {err}"))?;
    if GLOBAL_STOP_HOTKEY
        .parse::<Shortcut>()
        .is_ok_and(|stop| stop.id() == candidate.id())
    {
        return Err(format!("{GLOBAL_STOP_HOTKEY} is reserved for emergency stop"));
    }
    let previous = state
        .registered
        .then(|| state.current.parse::<Shortcut>())
        .transpose()
        .map_err(|err| format!("the active shortcut is invalid: {err}"))?;
    if previous != Some(candidate) {
        // Acquire the replacement first. An invalid/reserved shortcut must
        // not remove the user's existing way to open the overlay.
        register(candidate).map_err(|err| {
            format!("shortcut '{hotkey}' could not be registered (it may be reserved): {err}")
        })?;
        if let Some(old) = previous {
            if let Err(err) = unregister(old) {
                let rollback = unregister(candidate).err();
                return Err(match rollback {
                    Some(rollback) => format!(
                        "could not replace the shortcut: {err}; could not remove the new shortcut: {rollback}"
                    ),
                    None => format!("could not unregister the previous shortcut: {err}"),
                });
            }
        }
    }
    state.current = hotkey.to_string();
    state.registered = true;
    state.error = None;
    Ok(())
}

// The current Linux plugin uses X11 grabs, not the Wayland shortcuts
// portal. An XWayland DISPLAY is not proof of a desktop-wide binding.
fn can_use_x11_shortcuts(env: impl Fn(&str) -> Option<String>) -> bool {
    let present = |name| env(name).is_some_and(|s| !s.trim().is_empty());
    present("DISPLAY")
        && !present("WAYLAND_DISPLAY")
        && !present("WAYLAND_SOCKET")
        && !env("XDG_SESSION_TYPE").is_some_and(|s| s.trim().eq_ignore_ascii_case("wayland"))
}

fn register_hotkey(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    if !state.hotkey_supported {
        return Err("Global shortcuts are unavailable in this session. Use the Overlay button.".into());
    }
    let mut hotkey_state = state.hotkey.lock().unwrap_or_else(|e| e.into_inner());
    let shortcuts = app.global_shortcut();
    switch_hotkey(
        &mut hotkey_state,
        hotkey,
        |candidate| shortcuts.register(candidate).map_err(err_str),
        |previous| shortcuts.unregister(previous).map_err(err_str),
    )
}

fn restore_hotkey(app: &AppHandle, previous: HotkeyState) -> Result<(), String> {
    if previous.registered {
        return register_hotkey(app, &previous.current);
    }
    let state = app.state::<AppState>();
    let mut hotkey_state = state.hotkey.lock().unwrap_or_else(|e| e.into_inner());
    if hotkey_state.registered {
        let shortcut = hotkey_state.current.parse::<Shortcut>().map_err(err_str)?;
        app.global_shortcut().unregister(shortcut).map_err(err_str)?;
    }
    *hotkey_state = previous;
    Ok(())
}

fn apply_autostart(enabled: bool) {
    #[cfg(target_os = "windows")]
    {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        if enabled {
            let value = format!("\"{}\"", exe.display());
            let _ = std::process::Command::new("reg")
                .args([
                    "add", key, "/v", "OpenDive", "/t", "REG_SZ", "/d", &value, "/f",
                ])
                .status();
        } else {
            let _ = std::process::Command::new("reg")
                .args(["delete", key, "/v", "OpenDive", "/f"])
                .status();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
    }
}

/// Keep OpenDive's own floating overlays out of OS screen captures. The
/// planner and OCR must see the desktop underneath the orb, status pill, HUD
/// cursor/caption and guide annotations; otherwise their moving pixels make
/// every freshness check fail and pollute vision/OCR evidence.
#[cfg(target_os = "windows")]
fn exclude_from_capture(window: &tauri::WebviewWindow) {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn SetWindowDisplayAffinity(hwnd: *mut c_void, affinity: u32) -> i32;
    }
    const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;
    match window.hwnd() {
        Ok(hwnd)
            if unsafe { SetWindowDisplayAffinity(hwnd.0, WDA_EXCLUDEFROMCAPTURE) } != 0 => {}
        Ok(_) => tracing::warn!("could not exclude overlay window from screen capture"),
        Err(err) => tracing::warn!(error = %err, "could not read overlay window handle"),
    }
}

#[cfg(not(target_os = "windows"))]
fn exclude_from_capture(_window: &tauri::WebviewWindow) {}

async fn sync_guide_windows(app: &AppHandle, guide: GuideSession) {
    let state = app.state::<AppState>();
    let companion = state.companion.clone();
    let monitors = if guide.active {
        companion.backend().monitors().await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut labels = state
        .guide_windows
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !guide.active {
        for label in labels.drain(..) {
            if let Some(w) = app.get_webview_window(&label) {
                let _ = w.hide();
            }
        }
        return;
    }
    let mut new_labels = Vec::new();
    for monitor in &monitors {
        let label = format!("guide-{}", monitor.id);
        new_labels.push(label.clone());
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.set_position(PhysicalPosition::new(monitor.bounds.x, monitor.bounds.y));
            let _ = w.show();
        } else {
            let url = format!(
                "index.html?view=guide&monitor={}&mx={}&my={}&mw={}&mh={}&scale={}",
                monitor.id,
                monitor.bounds.x,
                monitor.bounds.y,
                monitor.bounds.width,
                monitor.bounds.height,
                monitor.scale_factor
            );
            let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                .title("OpenDive Guide")
                .decorations(false)
                .transparent(true)
                .always_on_top(true)
                .skip_taskbar(true)
                .shadow(false)
                .resizable(false)
                .focused(false)
                .visible(false);
            match builder.build() {
                Ok(w) => {
                    exclude_from_capture(&w);
                    let _ =
                        w.set_position(PhysicalPosition::new(monitor.bounds.x, monitor.bounds.y));
                    let _ = w.set_size(PhysicalSize::new(
                        monitor.bounds.width.max(1) as u32,
                        monitor.bounds.height.max(1) as u32,
                    ));
                    let _ = w.set_ignore_cursor_events(true);
                    let _ = w.show();
                }
                Err(err) => tracing::warn!(error = %err, "could not create guide overlay window"),
            }
        }
    }
    let stale: Vec<String> = labels
        .iter()
        .filter(|l| !new_labels.contains(l))
        .cloned()
        .collect();
    for label in stale {
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.hide();
        }
    }
    *labels = new_labels;
}

async fn snapshot_integrations(
    offline: bool,
    opencode: impl Future<Output = OpenCodeStatus>,
    hex: impl Future<Output = HexStatus>,
) -> (Option<OpenCodeStatus>, Option<HexStatus>) {
    if offline {
        // Do not poll integration futures while building an Offline snapshot.
        // Explicit checks still have their own commands.
        return (None, None);
    }
    let opencode = tokio::time::timeout(Duration::from_millis(450), opencode)
        .await
        .unwrap_or_else(|_| OpenCodeStatus {
            available: false,
            blocked_by_offline: false,
            base_url: None,
            detail: "checking OpenCode server…".into(),
            cli_version: None,
        });
    (Some(opencode), Some(hex.await))
}

async fn build_snapshot(companion: &Arc<Companion>, app: &AppHandle, main: bool) -> AppSnapshot {
    let settings = companion.settings_snapshot();
    let models = companion.list_models_cached();
    let providers = companion.providers_status();
    let platform = companion.capabilities();
    let permissions = companion.list_grants();
    let pending_confirmations = companion.pending_confirmations().await;
    let tasks = companion.tasks().list().await;
    let active_task = tasks
        .iter()
        .rev()
        .find(|t| {
            !matches!(
                t.state,
                TaskState::Completed | TaskState::Failed | TaskState::Cancelled
            )
        })
        .cloned()
        .or_else(|| tasks.last().cloned());
    let guide = companion.current_guide().await;
    // HUDs and the launcher must not wait on code/voice HTTP probes.
    let (opencode, hex) = if main {
        snapshot_integrations(
            settings.execution.profile.forbids_remote_inference(),
            companion.opencode_status(),
            companion.hex_status(),
        )
        .await
    } else {
        (None, None)
    };
    let (vstate, listening, partial, last_transcript, speaking) = companion.voice_snapshot().await;
    let voice = VoiceSnapshot {
        state: serde_json::to_value(vstate)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "idle".into()),
        listening: listening
            || matches!(
                vstate,
                companion_protocol::VoiceState::Listening
                    | companion_protocol::VoiceState::Capturing
            ),
        partial,
        last_transcript,
        speaking,
        muted: companion.voice_output_muted().await,
    };
    let (active_hotkey, hotkey_supported, hotkey_registered, hotkey_error) = {
        let state = app.state::<AppState>();
        let hk = state.hotkey.lock().unwrap_or_else(|e| e.into_inner());
        (
            hk.registered.then(|| hk.current.clone()),
            state.hotkey_supported,
            hk.registered,
            hk.error.clone(),
        )
    };
    AppSnapshot {
        settings,
        session: None,
        sessions: if main { companion.list_sessions(None, 120).unwrap_or_default() } else { Vec::new() },
        models,
        providers,
        guide_readiness: GuideReadiness::from(&platform),
        platform,
        permissions,
        pending_confirmations,
        active_task,
        guide,
        opencode,
        hex,
        emergency_active: companion.emergency().is_triggered(),
        voice,
        version: companion_runtime::VERSION.to_string(),
        active_hotkey,
        global_stop_key: app.state::<AppState>().stop_hotkey
            .lock().unwrap_or_else(|e| e.into_inner())
            .as_ref().map(|_| GLOBAL_STOP_HOTKEY.to_string()),
        hotkey_supported,
        hotkey_registered,
        hotkey_error,
        stop_hotkey_registered: app.state::<AppState>().stop_hotkey_registered.load(Ordering::SeqCst),
    }
}

// ---------------------------------------------------------------------------
// Commands — read/snapshot
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_snapshot(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshot, String> {
    Ok(build_snapshot(&state.companion, &app, window.label() == "main").await)
}

#[tauri::command]
async fn list_sessions(
    state: State<'_, AppState>,
    query: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<SessionSummary>, String> {
    state
        .companion
        .list_sessions(query.as_deref(), limit.unwrap_or(100))
        .map_err(err_str)
}

#[tauri::command]
async fn create_session(
    state: State<'_, AppState>,
    title: Option<String>,
    ephemeral: Option<bool>,
) -> Result<SessionSummary, String> {
    state
        .companion
        .create_session(title.as_deref(), ephemeral.unwrap_or(false), None)
        .map_err(err_str)
}

#[tauri::command]
async fn get_session(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<SessionDetail>, String> {
    state.companion.get_session(&id).map_err(err_str)
}

#[tauri::command]
async fn rename_session(
    state: State<'_, AppState>,
    id: String,
    title: String,
) -> Result<(), String> {
    state
        .companion
        .rename_session(&id, &title)
        .map_err(err_str)
        .map(|_| ())
}

#[tauri::command]
async fn delete_session(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state
        .companion
        .delete_session(&id)
        .map_err(err_str)
        .map(|_| ())
}

#[tauri::command]
async fn pin_session(state: State<'_, AppState>, id: String, pinned: bool) -> Result<(), String> {
    state
        .companion
        .pin_session(&id, pinned)
        .map_err(err_str)
        .map(|_| ())
}

#[tauri::command]
async fn send_chat(
    state: State<'_, AppState>,
    request: ChatSendInput,
) -> Result<companion_runtime::ChatSendResponse, String> {
    let model = match request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(ModelRef::parse(raw).map_err(err_str)?),
        None => None,
    };
    let attachments = request
        .attachments
        .into_iter()
        .map(|a| Attachment {
            id: companion_protocol::new_id("att"),
            name: a.name,
            mime: if a.mime.is_empty() {
                "application/octet-stream".into()
            } else {
                a.mime
            },
            size_bytes: a.size_bytes,
            path: a.path,
            data_base64: a.data_base64,
        })
        .collect();
    state
        .companion
        .send_chat(ChatSendRequest {
            session_id: request.session_id,
            content: request.content,
            attachments,
            model,
            ephemeral: request.ephemeral,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn cancel_generation(state: State<'_, AppState>, session_id: String) -> Result<(), String> {
    state.companion.cancel_generation(&session_id).await;
    Ok(())
}

#[tauri::command]
async fn list_models(
    state: State<'_, AppState>,
    refresh: Option<bool>,
) -> Result<Vec<ModelInfo>, String> {
    Ok(state.companion.list_models(refresh.unwrap_or(false)).await)
}

#[tauri::command]
async fn list_providers(state: State<'_, AppState>) -> Result<Vec<ProviderStatus>, String> {
    Ok(state.companion.providers_status())
}

#[tauri::command]
async fn save_provider(
    state: State<'_, AppState>,
    config: ProviderConfig,
) -> Result<ProviderStatus, String> {
    state.companion.save_provider(config).map_err(err_str)
}

#[tauri::command]
async fn remove_provider(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.companion.remove_provider(&id).map_err(err_str)
}

#[tauri::command]
async fn test_provider(state: State<'_, AppState>, id: String) -> Result<ProviderStatus, String> {
    state.companion.test_provider(&id).await.map_err(err_str)
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> Result<SettingsSnapshot, String> {
    Ok(state.companion.settings_snapshot())
}

#[tauri::command]
async fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<SettingsUpdateResult, String> {
    let old = state.companion.config();
    let hotkey = patch
        .execution
        .as_ref()
        .and_then(|execution| execution.hotkey.as_deref())
        .map(str::trim)
        .filter(|hotkey| *hotkey != old.execution.hotkey);
    let previous = if let Some(hotkey) = hotkey {
        let previous = state.hotkey.lock().unwrap_or_else(|e| e.into_inner()).clone();
        register_hotkey(&app, hotkey)?;
        Some(previous)
    } else {
        None
    };
    let settings = match state.companion.update_settings(patch) {
        Ok(settings) => settings,
        Err(err) => {
            if let Some(previous) = previous {
                if let Err(rollback) = restore_hotkey(&app, previous) {
                    return Err(format!("could not save settings: {err}; could not restore the shortcut: {rollback}"));
                }
            }
            return Err(err_str(err));
        }
    };
    if !old.execution.profile.forbids_remote_inference()
        && settings.execution.profile.forbids_remote_inference()
    {
        // Drop in-flight recognition and synthesis under the previous policy.
        let _ = state.companion.voice_stop().await;
    }
    if previous.is_some() {
        let _ = app
            .notification()
            .builder()
            .title("OpenDive")
            .body(format!("Overlay shortcut set to {}", settings.execution.hotkey))
            .show();
    }
    if old.execution.autostart != settings.execution.autostart {
        apply_autostart(settings.execution.autostart);
    }
    let (registered, error) = {
        let st = app.state::<AppState>();
        let hk = st.hotkey.lock().unwrap_or_else(|e| e.into_inner());
        (hk.registered, hk.error.clone())
    };
    Ok(SettingsUpdateResult {
        settings,
        hotkey_registered: registered,
        hotkey_error: error,
    })
}

#[tauri::command]
async fn list_grants(state: State<'_, AppState>) -> Result<Vec<PermissionGrant>, String> {
    Ok(state.companion.list_grants())
}

#[tauri::command]
async fn revoke_grant(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.companion.revoke_grant(&id);
    Ok(())
}

#[tauri::command]
async fn revoke_all_grants(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.revoke_all_grants();
    Ok(())
}

#[tauri::command]
async fn pending_confirmations(
    state: State<'_, AppState>,
) -> Result<Vec<ConfirmationRequest>, String> {
    Ok(state.companion.pending_confirmations().await)
}

#[tauri::command]
async fn respond_confirmation(
    state: State<'_, AppState>,
    id: String,
    approved: bool,
    scope: Option<String>,
) -> Result<(), String> {
    state
        .companion
        .respond_confirmation(&id, approved, scope.as_deref())
        .await
        .map_err(err_str)
}

#[tauri::command]
fn allows_chat_fallback(objective: String) -> bool {
    Companion::allows_chat_fallback(&objective)
}

#[tauri::command]
fn preview_command(objective: String) -> Option<companion_runtime::CommandPreview> {
    Companion::preview_command(&objective)
}

#[tauri::command]
fn needs_desktop_focus(objective: String) -> bool {
    Companion::needs_desktop_focus(&objective)
}

#[tauri::command]
async fn start_live(
    state: State<'_, AppState>,
    objective: String,
    session_id: Option<String>,
    direct_only: Option<bool>,
) -> Result<LiveStartInfo, String> {
    state
        .companion
        .start_live_with_policy(session_id, objective, direct_only.unwrap_or(false))
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn cancel_live(state: State<'_, AppState>, task_id: Option<String>) -> Result<(), String> {
    match task_id {
        Some(id) => state.companion.cancel_live_task(&id).await.map_err(err_str),
        None => state.companion.cancel_live().await.map_err(err_str),
    }
}

#[tauri::command]
async fn start_guide(
    state: State<'_, AppState>,
    instruction: String,
) -> Result<GuideStartResult, String> {
    let guide = state
        .companion
        .start_guide(instruction)
        .await
        .map_err(err_str)?;
    Ok(GuideStartResult { guide })
}

/// Explicit user-selected PNG only. No desktop capture, model installation or input.
#[tauri::command]
async fn locate_local_vision(
    png: Vec<u8>,
    port: u16,
    model: String,
    instruction: String,
) -> Result<serde_json::Value, String> {
    let boxes = companion_runtime::locate_echo_vision_png_bytes(&png, port, model, &instruction)
        .await
        .map_err(err_str)?;
    serde_json::to_value(boxes).map_err(err_str)
}

#[tauri::command]
fn configure_local_visual_locator(
    state: State<'_, AppState>,
    port: Option<u16>,
    model: String,
) -> Result<bool, String> {
    state
        .companion
        .configure_local_visual_locator(port, model)
        .map_err(err_str)
}

#[tauri::command]
fn local_visual_locator_enabled(state: State<'_, AppState>) -> bool {
    state.companion.local_visual_locator_enabled()
}

#[tauri::command]
async fn stop_guide(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.stop_guide().await.map_err(err_str)
}

#[tauri::command]
async fn advance_guide(state: State<'_, AppState>) -> Result<bool, String> {
    state.companion.advance_guide().await.map_err(err_str)
}

#[tauri::command]
async fn voice_start(state: State<'_, AppState>, request: VoiceStartInput) -> Result<(), String> {
    state
        .companion
        .voice_start(parse_mode(&request.mode), request.language)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn voice_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.voice_stop().await.map_err(err_str)
}

#[tauri::command]
async fn set_voice_output_muted(state: State<'_, AppState>, muted: bool) -> Result<(), String> {
    state.companion.set_voice_output_muted(muted).await;
    Ok(())
}

#[tauri::command]
async fn voice_push(state: State<'_, AppState>, pressed: bool) -> Result<(), String> {
    state.companion.voice_push(pressed).await.map_err(err_str)
}

#[tauri::command]
async fn speak(state: State<'_, AppState>, text: String) -> Result<(), String> {
    let companion = state.companion.clone();
    tokio::spawn(async move {
        let _ = companion.speak_text(text).await;
    });
    Ok(())
}

#[tauri::command]
async fn voice_devices(
    state: State<'_, AppState>,
) -> Result<companion_runtime::VoiceDevices, String> {
    Ok(state.companion.voice_devices().await)
}

#[tauri::command]
async fn opencode_status(state: State<'_, AppState>) -> Result<OpenCodeStatus, String> {
    Ok(state.companion.opencode_status().await)
}

#[tauri::command]
async fn opencode_connect(
    state: State<'_, AppState>,
    request: OpenCodeConnectRequest,
) -> Result<OpenCodeStatus, String> {
    state
        .companion
        .opencode_connect(request)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_accounts(state: State<'_, AppState>) -> Result<OpenCodeAccounts, String> {
    state.companion.opencode_accounts().await.map_err(err_str)
}

#[tauri::command]
async fn opencode_connect_key(
    state: State<'_, AppState>,
    integration_id: String,
    key: String,
    label: Option<String>,
) -> Result<OpenCodeAccounts, String> {
    state
        .companion
        .opencode_connect_key(&integration_id, &key, label)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_activate_credential(
    state: State<'_, AppState>,
    credential_id: String,
) -> Result<OpenCodeAccounts, String> {
    state
        .companion
        .opencode_activate_credential(&credential_id)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_remove_credential(
    state: State<'_, AppState>,
    credential_id: String,
) -> Result<OpenCodeAccounts, String> {
    state
        .companion
        .opencode_remove_credential(&credential_id)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_start_oauth(
    state: State<'_, AppState>,
    integration_id: String,
    method_id: String,
    label: Option<String>,
) -> Result<OpenCodeOAuthAttempt, String> {
    state
        .companion
        .opencode_start_oauth(&integration_id, &method_id, label)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_oauth_status(
    state: State<'_, AppState>,
    integration_id: String,
    attempt_id: String,
) -> Result<OpenCodeOAuthStatus, String> {
    state
        .companion
        .opencode_oauth_status(&integration_id, &attempt_id)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_cancel_oauth(
    state: State<'_, AppState>,
    integration_id: String,
    attempt_id: String,
) -> Result<(), String> {
    state
        .companion
        .opencode_cancel_oauth(&integration_id, &attempt_id)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_sessions(
    state: State<'_, AppState>,
) -> Result<Vec<companion_opencode::OpenCodeSession>, String> {
    state.companion.opencode_sessions().await.map_err(err_str)
}

#[tauri::command]
async fn opencode_create_session(
    state: State<'_, AppState>,
    title: Option<String>,
) -> Result<companion_opencode::OpenCodeSession, String> {
    state
        .companion
        .opencode_create_session(title)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_messages(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Vec<companion_opencode::OpenCodeMessage>, String> {
    state
        .companion
        .opencode_messages(&session_id)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_prompt(
    state: State<'_, AppState>,
    request: OpenCodePromptInput,
) -> Result<(), String> {
    state
        .companion
        .opencode_prompt(request)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_interrupt(state: State<'_, AppState>, session_id: String) -> Result<(), String> {
    state
        .companion
        .opencode_interrupt(&session_id)
        .await
        .map_err(err_str)
}

#[tauri::command]
async fn opencode_agents(
    state: State<'_, AppState>,
) -> Result<Vec<companion_opencode::OpenCodeAgent>, String> {
    state.companion.opencode_agents().await.map_err(err_str)
}

#[tauri::command]
async fn opencode_models(
    state: State<'_, AppState>,
) -> Result<Vec<companion_opencode::OpenCodeModel>, String> {
    state.companion.opencode_models().await.map_err(err_str)
}

#[tauri::command]
async fn opencode_providers(
    state: State<'_, AppState>,
) -> Result<companion_opencode::OpenCodeProviders, String> {
    state.companion.opencode_providers().await.map_err(err_str)
}

// ---------------------------------------------------------------------------
// Commands — windows / system
// ---------------------------------------------------------------------------

#[tauri::command]
async fn toggle_overlay(app: AppHandle) -> Result<WindowMode, String> {
    Ok(toggle_overlay_window(&app))
}

#[tauri::command]
async fn set_overlay_pinned(
    app: AppHandle,
    state: State<'_, AppState>,
    pinned: bool,
) -> Result<WindowMode, String> {
    state.overlay_pinned.store(pinned, Ordering::SeqCst);
    if let Some(win) = app.get_webview_window("overlay") {
        win.set_always_on_top(pinned).map_err(err_str)?;
    }
    Ok(overlay_mode(&app))
}

#[tauri::command]
async fn expand_overlay(app: AppHandle) -> Result<(), String> {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.show();
        let _ = main.set_focus();
    }
    Ok(())
}

#[tauri::command]
async fn hide_overlay(app: AppHandle) -> Result<(), String> {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
    }
    Ok(())
}

#[tauri::command]
async fn capture_preview(state: State<'_, AppState>) -> Result<PreviewResult, String> {
    Ok(state.companion.capture_preview().await)
}

#[tauri::command]
async fn emergency_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.emergency_stop();
    Ok(())
}

#[tauri::command]
async fn clear_emergency(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.clear_emergency();
    Ok(())
}

#[tauri::command]
async fn export_data(state: State<'_, AppState>) -> Result<String, String> {
    state.companion.export_data().map_err(err_str)
}

#[tauri::command]
async fn delete_all_data(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.delete_all_data().map_err(err_str)
}

#[tauri::command]
async fn action_log(
    state: State<'_, AppState>,
    session_id: Option<String>,
    limit: Option<u32>,
) -> Result<ActionLogPage, String> {
    let actions = state
        .companion
        .action_log(session_id.as_deref(), limit.unwrap_or(50))
        .map_err(err_str)?;
    Ok(ActionLogPage { actions })
}

#[tauri::command]
async fn run_doctor(state: State<'_, AppState>) -> Result<DoctorReport, String> {
    Ok(state.companion.doctor().await)
}

#[tauri::command]
async fn open_config_path(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&path)
            .spawn()
            .map_err(err_str)?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&path)
            .spawn()
            .map_err(err_str)?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .map_err(err_str)?;
    }
    Ok(())
}

/// Create/show or hide the transparent click-through Live HUD overlays (one
/// per monitor). The HUD renders the visible agent cursor and action caption
/// like a live operator pointer (Skydive-style feedback).
/// Which HUD state transitions a runtime event triggers. Extracted so the
/// forwarder's window/state logic can be unit-tested without Tauri.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct HudEventFlags {
    cursor_event: bool,
    hide_cursor: bool,
    question_event: bool,
    question_resolved: bool,
}

fn hud_event_flags(event: &CompanionEvent) -> HudEventFlags {
    HudEventFlags {
        cursor_event: matches!(event, CompanionEvent::AgentCursor { active: true, .. }),
        hide_cursor: matches!(
            event,
            CompanionEvent::AgentCursor { active: false, .. }
                | CompanionEvent::TaskFinished { .. }
                | CompanionEvent::EmergencyStop { active: true, .. }
        ) || matches!(
            event,
            CompanionEvent::TaskStateChanged { state, .. }
                if matches!(
                    state,
                    TaskState::Completed | TaskState::Failed | TaskState::Cancelled
                )
        ),
        question_event: matches!(event, CompanionEvent::AgentQuestion { active: true, .. }),
        question_resolved: matches!(event, CompanionEvent::AgentQuestion { active: false, .. }),
    }
}

/// A display-only anchor shared by all HUD windows. An event without a
/// target keeps the last real point, rather than inventing a second pointer
/// on the primary monitor. Never alters the runtime's actual action or target.
fn retain_hud_anchor(event: &mut CompanionEvent, anchor: &mut Option<(i32, i32)>) {
    if hud_event_flags(event).hide_cursor {
        *anchor = None;
        return;
    }
    match event {
        CompanionEvent::AgentCursor {
            active: true, x, y, ..
        }
        | CompanionEvent::AgentQuestion {
            active: true, x, y, ..
        } => {
            if let (Some(px), Some(py)) = (*x, *y) {
                *anchor = Some((px, py));
            } else if let Some((px, py)) = *anchor {
                *x = Some(px);
                *y = Some(py);
            } else {
                *x = None;
                *y = None;
            }
        }
        _ => {}
    }
}

/// URL of the transparent Live HUD overlay for a monitor. The HUD uses the
/// same mapping as the guide overlay plus whether this monitor is primary
/// (coordinate-less actions fall back to the primary monitor).
fn live_hud_window_url(monitor: &MonitorInfo) -> String {
    format!(
        "index.html?view=livehud&monitor={}&mx={}&my={}&mw={}&mh={}&scale={}&primary={}",
        monitor.id,
        monitor.bounds.x,
        monitor.bounds.y,
        monitor.bounds.width,
        monitor.bounds.height,
        monitor.scale_factor,
        if monitor.is_primary { 1 } else { 0 }
    )
}

async fn ensure_hud_windows(app: &AppHandle) -> Vec<String> {
    let state = app.state::<AppState>();
    let companion = state.companion.clone();
    let Ok(monitors) = companion.backend().monitors().await else {
        return state.hud_windows.lock().unwrap_or_else(|e| e.into_inner()).clone();
    };
    let mut labels = state.hud_windows.lock().unwrap_or_else(|e| e.into_inner());
    for monitor in &monitors {
        let label = format!("live-{}", monitor.id);
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.set_position(PhysicalPosition::new(monitor.bounds.x, monitor.bounds.y));
            let _ = w.set_size(PhysicalSize::new(
                monitor.bounds.width.max(1) as u32,
                monitor.bounds.height.max(1) as u32,
            ));
            let _ = app.emit_to(label.as_str(), "opendive://hud-monitor", monitor);
            if !labels.contains(&label) {
                let _ = w.set_ignore_cursor_events(true);
                let _ = w.show();
                labels.push(label);
            }
        } else {
            labels.retain(|l| l != &label);
            let url = live_hud_window_url(monitor);
            let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                .title("OpenDive Live")
                .decorations(false)
                .transparent(true)
                .always_on_top(true)
                .skip_taskbar(true)
                .shadow(false)
                .resizable(false)
                .focused(false)
                .visible(false);
            match builder.build() {
                Ok(w) => {
                    exclude_from_capture(&w);
                    let _ = w.set_position(PhysicalPosition::new(monitor.bounds.x, monitor.bounds.y));
                    let _ = w.set_size(PhysicalSize::new(
                        monitor.bounds.width.max(1) as u32,
                        monitor.bounds.height.max(1) as u32,
                    ));
                    let _ = w.set_ignore_cursor_events(true);
                    // Keep the transparent, click-through HUD loaded for the
                    // lifetime of the app so the agent cursor appears at once
                    // on the first action; its content is hidden by empty DOM.
                    let _ = w.show();
                    labels.push(label);
                }
                Err(err) => tracing::warn!(error = %err, "could not create Live HUD window"),
            }
        }
    }
    let stale: Vec<String> = labels
        .iter()
        .filter(|l| !monitors.iter().any(|m| format!("live-{}", m.id) == **l))
        .cloned()
        .collect();
    labels.retain(|l| !stale.contains(l));
    for label in &stale {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.hide();
        }
    }
    labels.clone()
}

const ORB_LABEL: &str = "orb";
const ORB_WINDOW_WIDTH: f64 = 72.0;
const ORB_WINDOW_HEIGHT: f64 = 72.0;
const ORB_TOP_MARGIN: f64 = 6.0;

fn orb_position(mx: i32, my: i32, monitor_width: i32, scale: f64) -> (i32, i32) {
    let width = (ORB_WINDOW_WIDTH * scale).round() as i32;
    (
        mx + ((monitor_width - width) / 2).max(0),
        my + (ORB_TOP_MARGIN * scale).round() as i32,
    )
}

/// Create the minimal companion orb window on the primary monitor, top
/// center. The orb is the only idle UI in minimal mode: a pointer-cursor ball with
/// one pause/resume button (no chat).
async fn ensure_orb_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window(ORB_LABEL) {
        return Some(w);
    }
    let state = app.state::<AppState>();
    let companion = state.companion.clone();
    let monitors = companion.backend().monitors().await.unwrap_or_default();
    let monitor = monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first());
    let (mx, my, mw, scale) = monitor
        .map(|m| (m.bounds.x, m.bounds.y, m.bounds.width, m.scale_factor.max(0.1)))
        .unwrap_or((0, 0, 1920, 1.0));
    let builder = WebviewWindowBuilder::new(
        app,
        ORB_LABEL,
        WebviewUrl::App("index.html?view=orb".into()),
    )
    .title("OpenDive Companion")
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(false)
    .resizable(false)
    .focused(false)
    .visible(false);
    match builder.build() {
        Ok(w) => {
            exclude_from_capture(&w);
            let phys_w = (ORB_WINDOW_WIDTH * scale).round() as i32;
            let phys_h = (ORB_WINDOW_HEIGHT * scale).round() as i32;
            let (x, y) = orb_position(mx, my, mw, scale);
            let _ = w.set_size(PhysicalSize::new(phys_w.max(1) as u32, phys_h.max(1) as u32));
            let _ = w.set_position(PhysicalPosition::new(x, y));
            Some(w)
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not create companion orb window");
            None
        }
    }
}

async fn pause_companion(companion: &Arc<Companion>) -> Result<(), String> {
    companion.voice_set_live_commands(false).await;
    let (voice, live, guide, dictation, ()) = tokio::join!(
        companion.voice_stop(),
        companion.cancel_live(),
        companion.stop_guide(),
        companion.dictation_cancel(),
        companion.cancel_all_chat_generations()
    );
    let errors: Vec<_> = [voice, live, guide, dictation]
        .into_iter()
        .filter_map(|result| result.err().map(err_str))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

async fn enter_companion_mode(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let _transition = state.companion_transition.lock().await;
    if state.minimal_mode.load(Ordering::SeqCst) {
        return Ok(());
    }
    let orb = ensure_orb_window(app)
        .await
        .ok_or_else(|| "could not create companion orb window".to_string())?;
    // Keep an accessible window open if this platform can't show the orb.
    if let Err(err) = orb.show() {
        let _ = orb.close();
        return Err(err_str(err));
    }
    state.minimal_mode.store(true, Ordering::SeqCst);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.hide();
    }
    if let Some(sb) = app.get_webview_window(STATUS_BAR_LABEL) {
        let _ = sb.set_ignore_cursor_events(true);
        let _ = sb.hide();
    }
    let _ = orb.set_focus();
    Ok(())
}

async fn exit_companion_mode(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let _transition = state.companion_transition.lock().await;
    let leaving_orb = state.minimal_mode.load(Ordering::SeqCst);
    if leaving_orb {
        pause_companion(&state.companion).await?;
    }
    let main = app.get_webview_window("main").ok_or("main window is unavailable")?;
    main.show().map_err(err_str)?;
    let _ = main.set_focus();
    if leaving_orb {
        state.minimal_mode.store(false, Ordering::SeqCst);
        if let Some(orb) = app.get_webview_window(ORB_LABEL) {
            let _ = orb.hide();
            let _ = orb.close();
        }
        if let Some(sb) = app.get_webview_window(STATUS_BAR_LABEL) {
            let _ = sb.show();
            let _ = sb.set_ignore_cursor_events(true);
        }
    }
    Ok(())
}

#[tauri::command]
async fn companion_enter(app: AppHandle) -> Result<(), String> {
    enter_companion_mode(&app).await
}

#[tauri::command]
async fn companion_resume(state: State<'_, AppState>) -> Result<(), String> {
    let _transition = state.companion_transition.lock().await;
    if !state.minimal_mode.load(Ordering::SeqCst) {
        return Err("minimal Companion mode is no longer active".into());
    }
    let language = state.companion.config().voice.language;
    // The user explicitly clicked Start; a stopped session never resumes itself.
    state.companion.clear_emergency();
    state
        .companion
        .voice_start_companion(Some(language))
        .await
        .map_err(err_str)?;
    if state.companion.emergency().is_triggered() {
        let _ = state.companion.voice_stop().await;
        return Err("emergency stop is active".into());
    }
    state.companion.voice_set_live_commands(true).await;
    Ok(())
}

#[tauri::command]
async fn companion_pause(state: State<'_, AppState>) -> Result<(), String> {
    let _transition = state.companion_transition.lock().await;
    pause_companion(&state.companion).await
}

#[tauri::command]
async fn companion_exit(app: AppHandle) -> Result<(), String> {
    exit_companion_mode(&app).await
}

#[tauri::command]
async fn companion_settings(app: AppHandle) -> Result<(), String> {
    exit_companion_mode(&app).await?;
    app.emit_to("main", "opendive://open-settings", ())
        .map_err(err_str)?;
    Ok(())
}

const CONSENT_LABEL: &str = "consent";

/// Show a separate decision-only window when an orb task asks permission.
/// Pending requests live in the runtime and are read by the new webview;
/// no approval is inferred from opening or dismissing the window.
fn show_consent_window(app: &AppHandle) -> Result<(), String> {
    let win = match app.get_webview_window(CONSENT_LABEL) {
        Some(win) => win,
        None => WebviewWindowBuilder::new(
            app,
            CONSENT_LABEL,
            WebviewUrl::App("index.html?view=consent".into()),
        )
        .title("OpenDive — Permission")
        .inner_size(510.0, 390.0)
        .min_inner_size(360.0, 300.0)
        .always_on_top(true)
        .skip_taskbar(true)
        .center()
        .visible(false)
        .build()
        .map_err(err_str)?,
    };
    exclude_from_capture(&win);
    win.show().map_err(err_str)?;
    win.set_focus().map_err(err_str)
}

const STATUS_BAR_LABEL: &str = "statusbar";
const STATUS_BAR_WIDTH: f64 = 460.0;
const STATUS_BAR_HEIGHT: f64 = 52.0;
const STATUS_BAR_TOP_MARGIN: f64 = 8.0;

/// Create (once) the minimal top-center working pill window on the primary
/// monitor. It stays transparent and click-through while idle and becomes
/// interactive (stop button) only while a task/response is active.
async fn ensure_status_bar_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window(STATUS_BAR_LABEL) {
        return Some(w);
    }
    let state = app.state::<AppState>();
    let companion = state.companion.clone();
    let monitors = companion.backend().monitors().await.unwrap_or_default();
    let monitor = monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first());
    let (mx, my, mw, scale) = monitor
        .map(|m| {
            (
                m.bounds.x,
                m.bounds.y,
                m.bounds.width,
                m.scale_factor.max(0.1),
            )
        })
        .unwrap_or((0, 0, 1920, 1.0));
    let builder = WebviewWindowBuilder::new(
        app,
        STATUS_BAR_LABEL,
        WebviewUrl::App("index.html?view=statusbar".into()),
    )
    .title("OpenDive Status")
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(false)
    .resizable(false)
    .focused(false)
    .visible(false);
    match builder.build() {
        Ok(w) => {
            exclude_from_capture(&w);
            let phys_w = (STATUS_BAR_WIDTH * scale).round() as i32;
            let phys_h = (STATUS_BAR_HEIGHT * scale).round() as i32;
            let x = mx + ((mw - phys_w) / 2).max(0);
            let y = my + (STATUS_BAR_TOP_MARGIN * scale).round() as i32;
            let _ = w.set_size(PhysicalSize::new(phys_w.max(1) as u32, phys_h.max(1) as u32));
            let _ = w.set_position(PhysicalPosition::new(x, y));
            let _ = w.set_ignore_cursor_events(true);
            let _ = w.show();
            Some(w)
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not create status bar window");
            None
        }
    }
}

#[tauri::command]
async fn status_bar_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    let minimal = app.state::<AppState>().minimal_mode.load(Ordering::SeqCst);
    if minimal {
        if let Some(w) = app.get_webview_window(STATUS_BAR_LABEL) {
            // Minimal companion mode shows only the orb (and the HUD cursor).
            let _ = w.set_ignore_cursor_events(true);
            let _ = w.hide();
        }
        return Ok(());
    }
    if let Some(w) = ensure_status_bar_window(&app).await {
        if !w.is_visible().unwrap_or(false) {
            let _ = w.show();
        }
        // Interactive only while the pill is visible; click-through when idle.
        w.set_ignore_cursor_events(!visible)
            .map_err(err_str)?;
    }
    Ok(())
}

/// Red stop button in the status pill: cancel whatever is running without
/// latching the global emergency stop (chat stream, Live task, Guide, voice
/// and dictation are stopped through the same runtime cancellation paths).
#[tauri::command]
async fn status_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.cancel_all_chat_generations().await;
    let _ = state.companion.cancel_live().await;
    let _ = state.companion.stop_guide().await;
    let _ = state.companion.voice_stop().await;
    let _ = state.companion.dictation_cancel().await;
    Ok(())
}

#[tauri::command]
async fn hex_status(state: State<'_, AppState>) -> Result<HexStatus, String> {
    Ok(state.companion.hex_status().await)
}

#[tauri::command]
async fn dictation_start(window: tauri::WebviewWindow, state: State<'_, AppState>) -> Result<(), String> {
    let scope = if window.label() == "overlay" { "overlay" } else { "composer" };
    state.companion.dictation_start_scoped(scope).await.map_err(err_str)
}

#[tauri::command]
async fn dictation_stop(state: State<'_, AppState>) -> Result<String, String> {
    state.companion.dictation_stop().await.map_err(err_str)
}

#[tauri::command]
async fn dictation_cancel(state: State<'_, AppState>) -> Result<(), String> {
    state.companion.dictation_cancel().await.map_err(err_str)
}

#[tauri::command]
async fn get_last_agent_cursor(state: State<'_, AppState>) -> Result<Option<serde_json::Value>, String> {
    Ok(state.last_cursor.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

#[tauri::command]
async fn get_last_agent_question(
    state: State<'_, AppState>,
) -> Result<Option<serde_json::Value>, String> {
    Ok(state
        .last_question
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone())
}

#[tauri::command]
async fn answer_live_question(
    state: State<'_, AppState>,
    question_id: String,
    text: String,
) -> Result<(), String> {
    state
        .companion
        .answer_live_question_for(&question_id, text)
        .map_err(err_str)
}

#[tauri::command]
async fn start_question_microphone(
    state: State<'_, AppState>,
    question_id: String,
) -> Result<(), String> {
    state.companion.start_question_microphone(&question_id).map_err(err_str)
}

const TRAY_ID: &str = "opendive";

#[derive(Debug, PartialEq, Eq)]
enum CloseAction {
    Allow,
    Hide,
    Quit,
    Restore,
}

fn close_action(label: &str, minimal: bool, linux: bool, has_tray: bool) -> CloseAction {
    match label {
        // AppIndicator creation succeeds even on Linux panels that hide it.
        // Never leave a running app reachable only through an invisible tray.
        "main" if has_tray && !linux => CloseAction::Hide,
        "main" => CloseAction::Quit,
        // A window manager can also close the orb. Its programmatic close
        // after restoring the main window must be allowed through.
        ORB_LABEL if minimal => CloseAction::Restore,
        _ => CloseAction::Allow,
    }
}

fn restore_main(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = exit_companion_mode(&app).await {
            tracing::warn!(error = %err, "could not restore the main window");
        }
    });
}

fn request_quit(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.shutting_down.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let companion = state.companion.clone();
    tauri::async_runtime::spawn(async move {
        // Give local capture and any Hex dictation a chance to shut down.
        // A stalled service must not prevent quitting via the window manager.
        match tokio::time::timeout(Duration::from_secs(3), pause_companion(&companion)).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::warn!(error = %err, "incomplete cleanup on quit"),
            Err(_) => tracing::warn!("cleanup timed out on quit"),
        }
        app.exit(0);
    });
}

fn install_tray(app: &tauri::App) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "Show OpenDive", true, None::<&str>)?;
    let companion_item =
        MenuItem::with_id(app, "companion", "Companion mode (minimal)", true, None::<&str>)?;
    let overlay_item =
        MenuItem::with_id(app, "overlay", "Toggle Overlay", true, None::<&str>)?;
    let mute_item =
        MenuItem::with_id(app, "mute-output", "Toggle voice output", true, None::<&str>)?;
    let emergency_item =
        MenuItem::with_id(app, "emergency", "Stop", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &show_item,
            &companion_item,
            &overlay_item,
            &mute_item,
            &PredefinedMenuItem::separator(app)?,
            &emergency_item,
            &PredefinedMenuItem::separator(app)?,
            &quit_item,
        ],
    )?;
    let mut tray_builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("OpenDive")
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => restore_main(app),
            "companion" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let minimal = app
                        .state::<AppState>()
                        .minimal_mode
                        .load(Ordering::SeqCst);
                    if minimal {
                        let _ = exit_companion_mode(&app).await;
                    } else {
                        let _ = enter_companion_mode(&app).await;
                    }
                });
            }
            "overlay" => {
                let _ = toggle_overlay_window(app);
            }
            "mute-output" => {
                let companion = app.state::<AppState>().companion.clone();
                tauri::async_runtime::spawn(async move {
                    let muted = companion.voice_output_muted().await;
                    companion.set_voice_output_muted(!muted).await;
                });
            }
            "emergency" => {
                app.state::<AppState>().companion.emergency_stop();
            }
            "quit" => request_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if app
                    .state::<AppState>()
                    .minimal_mode
                    .load(Ordering::SeqCst)
                {
                    restore_main(app);
                } else if let Some(w) = app.get_webview_window("main") {
                    if w.is_visible().unwrap_or(false) {
                        let _ = w.hide();
                    } else {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray_builder = tray_builder.icon(icon.clone());
    }
    tray_builder.build(app)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn run() {
    // Log to both the console and `<data dir>/opendive.log` (capped at ~2 MB)
    // so provider/voice/OpenCode failures can be inspected after the fact.
    let base_dir = companion_runtime::resolve_base_dir(None);
    let _ = std::fs::create_dir_all(&base_dir);
    let log_path = base_dir.join("opendive.log");
    if let Ok(meta) = std::fs::metadata(&log_path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = std::fs::write(&log_path, b"");
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        Ok(file) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .try_init();
        }
        Err(_) => {
            let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
        }
    }
    tracing::info!(log = %log_path.display(), "OpenDive desktop starting");

    let hotkey_supported = !cfg!(target_os = "linux")
        || can_use_x11_shortcuts(|name| std::env::var(name).ok());
    let mut builder = tauri::Builder::default();
    if hotkey_supported {
        builder = builder.plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let Some(state) = app.try_state::<AppState>() else { return };
                    let is_stop = state.stop_hotkey.lock().unwrap_or_else(|e| e.into_inner())
                        .as_ref() == Some(shortcut);
                    if is_stop {
                        if event.state() == ShortcutState::Pressed && !state.companion.emergency().is_triggered() {
                            state.companion.emergency_stop();
                        }
                        return;
                    }
                    static DOWN: AtomicBool = AtomicBool::new(false);
                    if event.state() == ShortcutState::Pressed {
                        if !DOWN.swap(true, Ordering::SeqCst) {
                            let _ = toggle_overlay_window(app);
                        }
                    } else {
                        DOWN.store(false, Ordering::SeqCst);
                    }
                })
                .build(),
        );
    }
    builder
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            let companion = Companion::open(None)
                .map_err(|e| std::io::Error::other(format!("failed to start runtime: {e}")))?;
            let initial_hotkey = companion.config().execution.hotkey.clone();
            let state = AppState {
                companion: companion.clone(),
                stop_hotkey: Mutex::new(None),
                hotkey_supported,
                hotkey: Mutex::new(HotkeyState {
                    current: initial_hotkey.clone(),
                    registered: false,
                    error: None,
                }),
                overlay_pinned: AtomicBool::new(false),
                guide_windows: Mutex::new(Vec::new()),
                hud_windows: Mutex::new(Vec::new()),
                last_cursor: Mutex::new(None),
                last_question: Mutex::new(None),
                minimal_mode: AtomicBool::new(false),
                stop_hotkey_registered: AtomicBool::new(false),
                companion_transition: tokio::sync::Mutex::new(()),
                shutting_down: AtomicBool::new(false),
            };
            app.manage(state);
            if let Some(overlay) = app.get_webview_window("overlay") {
                exclude_from_capture(&overlay);
            }
            let handle = app.handle().clone();
            if let Err(error) = register_hotkey(&handle, &initial_hotkey) {
                // A fallback is valid for this run only. Keep the saved preference.
                if hotkey_supported {
                    for fallback in ["Ctrl+Alt+Space", "Ctrl+Shift+Space"] {
                        if register_hotkey(&handle, fallback).is_ok() {
                            break;
                        }
                    }
                }
                let st = handle.state::<AppState>();
                let mut hk = st.hotkey.lock().unwrap_or_else(|e| e.into_inner());
                hk.error = Some(error);
            }
            // The user's existing overlay shortcut takes priority. Never
            // advertise a global stop binding Windows did not grant us.
            if hotkey_supported {
                if let Ok(key) = GLOBAL_STOP_HOTKEY.parse::<Shortcut>() {
                    let st = handle.state::<AppState>();
                    let conflict = {
                        let hk = st.hotkey.lock().unwrap_or_else(|e| e.into_inner());
                        hk.registered && hk.current.parse::<Shortcut>().ok() == Some(key)
                    };
                    let registered = !conflict && handle.global_shortcut().register(key).is_ok();
                    if registered {
                        *st.stop_hotkey.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
                    }
                    st.stop_hotkey_registered.store(registered, Ordering::SeqCst);
                    if !registered {
                        tracing::warn!(
                            "global emergency shortcut unavailable; tray and orb Stop remain available"
                        );
                    }
                }
            }
            if companion.config().execution.autostart {
                apply_autostart(true);
            }
            // The main and overlay windows remain hidden until the orb or overlay is requested.
            // The desktop must work even when the panel has no tray host.
            if std::env::var("OPENDIVE_NO_TRAY").as_deref() != Ok("1") {
                if let Err(err) = install_tray(app) {
                    tracing::warn!(error = %err_str(err), "tray unavailable; keeping the orb and main window reachable");
                }
            }

            // Pre-create the hidden Live HUD overlays so the visible agent
            // cursor appears instantly on the first action of a task.
            {
                let preload_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = enter_companion_mode(&preload_handle).await {
                        // Fallback only if the orb cannot be created. Preserve
                        // a way to configure the app or inspect the startup error.
                        tracing::warn!(error = %err, "could not enter default companion mode");
                        let _ = exit_companion_mode(&preload_handle).await;
                    }
                    ensure_hud_windows(&preload_handle).await;
                    ensure_status_bar_window(&preload_handle).await;
                });
            }

            // Forward runtime events to all webviews.
            let bus = companion.events().clone();
            let mut rx = bus.subscribe();
            let forward_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut hud_anchor = None;
                loop {
                    match rx.recv().await {
                        Ok(mut envelope) => {
                            retain_hud_anchor(&mut envelope.event, &mut hud_anchor);
                            let guide = match &envelope.event {
                                CompanionEvent::GuideUpdated { guide } => Some(guide.clone()),
                                _ => None,
                            };
                            if let CompanionEvent::EmergencyStop {
                                active: true,
                                reason,
                            } = &envelope.event
                            {
                                let _ = forward_handle
                                    .notification()
                                    .builder()
                                    .title("OpenDive — Stop")
                                    .body(reason.clone())
                                    .show();
                            }
                            let HudEventFlags {
                                cursor_event,
                                hide_cursor,
                                question_event,
                                question_resolved,
                            } = hud_event_flags(&envelope.event);
                            {
                                let st = forward_handle.state::<AppState>();
                                let mut last = st.last_cursor.lock().unwrap_or_else(|e| e.into_inner());
                                if cursor_event {
                                    *last = serde_json::to_value(&envelope.event).ok();
                                } else if hide_cursor {
                                    *last = None;
                                }
                                let mut last_q = st.last_question.lock().unwrap_or_else(|e| e.into_inner());
                                if question_event {
                                    *last_q = serde_json::to_value(&envelope.event).ok();
                                } else if question_resolved || hide_cursor {
                                    *last_q = None;
                                }
                            }
                            // Refresh layout once per task. Never block cursor updates
                            // or emergency-stop delivery on monitor enumeration.
                            if matches!(&envelope.event, CompanionEvent::TaskCreated { .. }) {
                                ensure_hud_windows(&forward_handle).await;
                            }
                            let st = forward_handle.state::<AppState>();
                            if st.minimal_mode.load(Ordering::SeqCst) {
                                if matches!(&envelope.event, CompanionEvent::ConfirmationRequested { .. }) {
                                    if let Err(err) = show_consent_window(&forward_handle) {
                                        tracing::warn!(error = %err, "could not open consent window");
                                        // Fallback to the existing main-window confirmation UI.
                                        if let Some(main) = forward_handle.get_webview_window("main") {
                                            let _ = main.show();
                                            let _ = main.set_focus();
                                        }
                                    }
                                } else if matches!(&envelope.event, CompanionEvent::ConfirmationResolved { .. }) {
                                    if st.companion.pending_confirmations().await.is_empty() {
                                        if let Some(win) = forward_handle.get_webview_window(CONSENT_LABEL) {
                                            let _ = win.hide();
                                        }
                                    } else {
                                        let _ = show_consent_window(&forward_handle);
                                    }
                                }
                            }
                            let _ = forward_handle.emit("opendive://event", &envelope);
                            if let Some(guide) = guide {
                                sync_guide_windows(&forward_handle, guide).await;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            let tauri::WindowEvent::CloseRequested { api, .. } = event else { return };
            let app = window.app_handle();
            let Some(state) = app.try_state::<AppState>() else { return };
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            if window.label() == CONSENT_LABEL {
                // A closed decision window denies the current request,
                // never approves or silently continues it.
                api.prevent_close();
                let _ = window.hide();
                let companion = state.companion.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(request) = companion.pending_confirmations().await.first() {
                        let _ = companion.respond_confirmation(&request.id, false, None).await;
                    }
                });
                return;
            }
            match close_action(
                window.label(),
                state.minimal_mode.load(Ordering::SeqCst),
                cfg!(target_os = "linux"),
                app.tray_by_id(TRAY_ID).is_some(),
            ) {
                CloseAction::Allow => {}
                CloseAction::Hide => {
                    api.prevent_close();
                    if let Err(error) = window.hide() {
                        tracing::warn!(error = %err_str(error), "could not hide the main window");
                    }
                }
                CloseAction::Quit => {
                    api.prevent_close();
                    request_quit(app);
                }
                CloseAction::Restore => {
                    api.prevent_close();
                    restore_main(app);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            list_sessions,
            create_session,
            get_session,
            rename_session,
            delete_session,
            pin_session,
            send_chat,
            cancel_generation,
            list_models,
            list_providers,
            save_provider,
            remove_provider,
            test_provider,
            get_settings,
            update_settings,
            list_grants,
            revoke_grant,
            revoke_all_grants,
            pending_confirmations,
            respond_confirmation,
            allows_chat_fallback,
            preview_command,
            needs_desktop_focus,
            start_live,
            cancel_live,
            start_guide,
            locate_local_vision,
            configure_local_visual_locator,
            local_visual_locator_enabled,
            stop_guide,
            advance_guide,
            hex_status,
            dictation_start,
            dictation_stop,
            dictation_cancel,
            get_last_agent_cursor,
            get_last_agent_question,
            answer_live_question,
            start_question_microphone,
            voice_start,
            voice_stop,
            set_voice_output_muted,
            voice_push,
            speak,
            voice_devices,
            opencode_status,
            opencode_connect,
            opencode_accounts,
            opencode_connect_key,
            opencode_activate_credential,
            opencode_remove_credential,
            opencode_start_oauth,
            opencode_oauth_status,
            opencode_cancel_oauth,
            status_bar_visible,
            status_stop,
            companion_enter,
            companion_resume,
            companion_pause,
            companion_exit,
            companion_settings,
            opencode_sessions,
            opencode_create_session,
            opencode_messages,
            opencode_prompt,
            opencode_interrupt,
            opencode_agents,
            opencode_models,
            opencode_providers,
            toggle_overlay,
            set_overlay_pinned,
            expand_overlay,
            hide_overlay,
            capture_preview,
            emergency_stop,
            clear_emergency,
            export_data,
            delete_all_data,
            action_log,
            run_doctor,
            open_config_path,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenDive");
}

#[cfg(test)]
mod tests {
    #[test]
    fn global_stop_shortcut_is_distinct_from_the_overlay_default() {
        let stop = super::GLOBAL_STOP_HOTKEY.parse::<tauri_plugin_global_shortcut::Shortcut>().unwrap();
        let overlay = companion_runtime::DEFAULT_HOTKEY.parse::<tauri_plugin_global_shortcut::Shortcut>().unwrap();
        assert_ne!(stop.id(), overlay.id());
    }

    #[test]
    fn orb_is_centered_above_desktop_with_scaled_negative_monitor_origin() {
        assert_eq!(super::orb_position(0, 0, 1920, 1.0), (924, 6));
        assert_eq!(super::orb_position(-2560, -100, 2560, 1.5), (-1334, -91));
    }

    use super::*;
    use companion_protocol::Rect;

    #[tokio::test]
    async fn offline_snapshot_never_polls_integration_probes() {
        let (opencode, hex) = snapshot_integrations(
            true,
            async { panic!("Offline snapshot must never poll OpenCode") },
            async { panic!("Offline snapshot must never poll Hex") },
        )
        .await;
        assert!(opencode.is_none() && hex.is_none());
    }

    #[tokio::test]
    async fn ordinary_snapshot_still_reports_integration_results() {
        let (opencode, hex) = snapshot_integrations(
            false,
            async {
                OpenCodeStatus {
                    available: true,
                    blocked_by_offline: false,
                    base_url: None,
                    detail: "test service".into(),
                    cli_version: None,
                }
            },
            async {
                HexStatus {
                    installed: true,
                    ..HexStatus::default()
                }
            },
        )
        .await;
        assert!(opencode.unwrap().available);
        assert!(hex.unwrap().installed);
    }

    #[test]
    fn tray_is_not_created_by_tauri_before_the_optional_setup() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert!(config["app"].get("trayIcon").is_none());
    }

    #[test]
    fn close_cannot_strand_a_session_without_a_visible_tray() {
        for linux in [false, true] {
            assert_eq!(close_action("main", false, linux, false), CloseAction::Quit);
            assert_eq!(close_action(ORB_LABEL, true, linux, false), CloseAction::Restore);
            assert_eq!(close_action(ORB_LABEL, false, linux, false), CloseAction::Allow);
            assert_eq!(close_action("overlay", false, linux, false), CloseAction::Allow);
        }
        assert_eq!(close_action("main", false, true, true), CloseAction::Quit);
        assert_eq!(close_action("main", false, false, true), CloseAction::Hide);
    }

    #[test]
    fn only_a_native_x11_session_can_request_linux_global_shortcuts() {
        let session = |pairs: &[(&str, &str)]| {
            can_use_x11_shortcuts(|name| {
                pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string())
            })
        };
        assert!(session(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "x11")]));
        assert!(session(&[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "")]));
        assert!(!session(&[]));
        assert!(!session(&[("DISPLAY", " ")]));
        assert!(!session(&[("WAYLAND_DISPLAY", "wayland-0")]));
        for marker in [
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("WAYLAND_SOCKET", "6"),
            ("XDG_SESSION_TYPE", "Wayland"),
        ] {
            assert!(!session(&[("DISPLAY", ":0"), marker]));
        }
    }

    #[test]
    fn denied_shortcut_keeps_the_previous_binding() {
        let mut state = HotkeyState {
            current: "Alt+Space".into(),
            registered: true,
            error: None,
        };
        let invalid = switch_hotkey(&mut state, "Ctrl+UnknownKey", |_| panic!("invalid shortcut"), |_| {
            panic!("must keep the previous binding")
        });
        assert!(invalid.is_err());
        let reserved = switch_hotkey(&mut state, "Ctrl+Shift+Space", |_| Err("reserved".into()), |_| {
            panic!("must not unregister the previous binding when registration fails")
        });
        assert!(reserved.unwrap_err().contains("reserved"));
        assert_eq!(state.current, "Alt+Space");
        assert!(state.registered);
    }

    #[test]
    fn replacement_registers_first_and_undoes_it_on_removal_failure() {
        use std::cell::RefCell;
        let mut state = HotkeyState {
            current: "Alt+Space".into(),
            registered: true,
            error: None,
        };
        let previous = "Alt+Space".parse::<Shortcut>().unwrap();
        let replacement = "Ctrl+Shift+Space".parse::<Shortcut>().unwrap();
        let calls = RefCell::new(Vec::new());
        let result = switch_hotkey(
            &mut state,
            "Ctrl+Shift+Space",
            |key| { calls.borrow_mut().push((true, key)); Ok(()) },
            |key| {
                calls.borrow_mut().push((false, key));
                if key == previous { Err("old binding could not be removed".into()) } else { Ok(()) }
            },
        );
        assert!(result.is_err());
        assert_eq!(*calls.borrow(), [(true, replacement), (false, previous), (false, replacement)]);
        assert_eq!(state.current, "Alt+Space");
        switch_hotkey(&mut state, "Ctrl+Shift+Space", |_| Ok(()), |_| Ok(())).unwrap();
        assert_eq!(state.current, "Ctrl+Shift+Space");
    }

    fn cursor(active: bool) -> CompanionEvent {
        CompanionEvent::AgentCursor {
            active,
            task_id: None,
            pacing_ms: 0,
            kind: "click".into(),
            label: "Click".into(),
            x: Some(10),
            y: Some(20),
            to_x: None,
            to_y: None,
            action_id: Some("act_1".into()),
        }
    }

    fn question(active: bool) -> CompanionEvent {
        CompanionEvent::AgentQuestion {
            active,
            question_id: "q_1".into(),
            question: "¿Color?".into(),
            x: None,
            y: None,
            answer: if active { None } else { Some("azul".into()) },
            error: None,
        }
    }

    #[test]
    fn hud_flags_follow_cursor_question_and_terminal_events() {
        let show = hud_event_flags(&cursor(true));
        assert!(show.cursor_event && !show.hide_cursor && !show.question_event);

        let hide = hud_event_flags(&cursor(false));
        assert!(hide.hide_cursor && !hide.cursor_event);

        let open_q = hud_event_flags(&question(true));
        assert!(open_q.question_event && !open_q.question_resolved && !open_q.hide_cursor);
        let close_q = hud_event_flags(&question(false));
        assert!(close_q.question_resolved && !close_q.question_event && !close_q.hide_cursor);

        let finished = hud_event_flags(&CompanionEvent::TaskFinished {
            task_id: "task_1".into(),
            state: TaskState::Completed,
            summary: "done".into(),
        });
        assert!(finished.hide_cursor);

        let state_done = hud_event_flags(&CompanionEvent::TaskStateChanged {
            task_id: "task_1".into(),
            state: TaskState::Failed,
            detail: "failed".into(),
        });
        assert!(state_done.hide_cursor);
        let state_running = hud_event_flags(&CompanionEvent::TaskStateChanged {
            task_id: "task_1".into(),
            state: TaskState::Executing,
            detail: "running".into(),
        });
        assert!(!state_running.hide_cursor && !state_running.cursor_event);

        let emergency = hud_event_flags(&CompanionEvent::EmergencyStop {
            active: true,
            reason: "stop".into(),
        });
        assert!(emergency.hide_cursor);
        let emergency_cleared = hud_event_flags(&CompanionEvent::EmergencyStop {
            active: false,
            reason: String::new(),
        });
        assert!(!emergency_cleared.hide_cursor);
    }

    #[test]
    fn hud_anchor_routes_coordinate_less_events_to_last_real_point_and_resets() {
        let mut anchor = None;
        let mut first = cursor(true);
        retain_hud_anchor(&mut first, &mut anchor);
        assert_eq!(anchor, Some((10, 20)));

        let mut next = CompanionEvent::AgentCursor {
            active: true,
            task_id: None,
            pacing_ms: 0,
            kind: "type_text".into(),
            label: "Typing".into(),
            x: None,
            y: None,
            to_x: None,
            to_y: None,
            action_id: Some("act_2".into()),
        };
        retain_hud_anchor(&mut next, &mut anchor);
        assert!(matches!(
            next,
            CompanionEvent::AgentCursor {
                x: Some(10),
                y: Some(20),
                ..
            }
        ));

        let mut q = question(true);
        retain_hud_anchor(&mut q, &mut anchor);
        assert!(matches!(
            q,
            CompanionEvent::AgentQuestion {
                x: Some(10),
                y: Some(20),
                ..
            }
        ));

        retain_hud_anchor(&mut cursor(false), &mut anchor);
        assert_eq!(anchor, None);
        let mut q = question(true);
        retain_hud_anchor(&mut q, &mut anchor);
        assert!(matches!(
            q,
            CompanionEvent::AgentQuestion {
                x: None, y: None, ..
            }
        ));
    }

    #[test]
    fn live_hud_url_maps_monitor_geometry_and_primary_flag() {
        let primary = MonitorInfo {
            id: 7,
            name: "\\.\\DISPLAY1".into(),
            bounds: Rect::new(0, 0, 1920, 1080),
            work_area: Rect::new(0, 0, 1920, 1040),
            scale_factor: 1.0,
            is_primary: true,
        };
        assert_eq!(
            live_hud_window_url(&primary),
            "index.html?view=livehud&monitor=7&mx=0&my=0&mw=1920&mh=1080&scale=1&primary=1"
        );
        let secondary = MonitorInfo {
            id: 9,
            name: "\\.\\DISPLAY2".into(),
            bounds: Rect::new(1920, -200, 2560, 1440),
            work_area: Rect::new(1920, -200, 2560, 1400),
            scale_factor: 1.5,
            is_primary: false,
        };
        assert_eq!(
            live_hud_window_url(&secondary),
            "index.html?view=livehud&monitor=9&mx=1920&my=-200&mw=2560&mh=1440&scale=1.5&primary=0"
        );
    }

    #[test]
    fn default_capability_grants_live_hud_windows() {
        let capability = include_str!("../capabilities/default.json");
        assert!(capability.contains("\"live-*\""), "capability: {capability}");
        assert!(capability.contains("\"main\""));
        assert!(capability.contains("\"overlay\""));
        assert!(capability.contains("\"statusbar\""));
        assert!(capability.contains("\"orb\""));
    }
}
