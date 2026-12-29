import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ActionLogPage, AppSnapshot, ChatSendResult, CommandPreview, CompanionEventEnvelope, DoctorReport,
  GuideActivation, GuideSession, GuideStartResult, LiveStartResult, ModelInfo, OpenCodeAccounts,
  OpenCodeAgent, OpenCodeConnectRequest, OpenCodeMessage, OpenCodeModel, OpenCodeOAuthAttempt,
  OpenCodeOAuthStatus, OpenCodeProviders, OpenCodePromptRequest, OpenCodeSession, OpenCodeStatus,
  PermissionGrant, PlatformCapabilities, PreviewResult,
  ProviderConfig, ProviderStatus, SessionDetail, SessionSummary, SettingsPatch,
  SettingsSnapshot, SettingsUpdateResult, VoiceDevices, VoicePushRequest, VoiceStartRequest,
  WindowMode, ConfirmationRequest, ModelRef, ChatMessage, HexStatus,
} from "./types";

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) {
    throw new Error("backend-unavailable");
  }
  return invoke<T>(cmd, args ?? {});
}

// The Rust protocol serializes ModelRef as the string "provider/model".
// Normalize references to objects for the UI while keeping the wire format.
function parseRef(value: unknown): ModelRef | null {
  if (!value) return null;
  if (typeof value === "string") {
    const idx = value.indexOf("/");
    return idx > 0 ? { provider: value.slice(0, idx), model: value.slice(idx + 1) } : null;
  }
  if (typeof value === "object") {
    const v = value as { provider?: string; model?: string; providerId?: string; modelId?: string };
    const provider = v.provider ?? v.providerId;
    const model = v.model ?? v.modelId;
    return provider && model ? { provider, model } : null;
  }
  return null;
}
function normalizeModel(model: ModelInfo): ModelInfo {
  return { ...model, reference: parseRef((model as unknown as { reference: unknown }).reference) ?? { provider: "", model: "" } };
}
function normalizeMessage(message: ChatMessage): ChatMessage {
  return { ...message, model: parseRef(message.model) };
}
function normalizeSummary(summary: SessionSummary): SessionSummary {
  return { ...summary, model: parseRef(summary.model) };
}
function normalizeDetail(detail: SessionDetail): SessionDetail {
  return { ...detail, model: parseRef(detail.model), messages: (detail.messages ?? []).map(normalizeMessage) };
}
function normalizeSnapshot(snapshot: AppSnapshot): AppSnapshot {
  return {
    ...snapshot,
    models: (snapshot.models ?? []).map(normalizeModel),
    sessions: (snapshot.sessions ?? []).map(normalizeSummary),
    session: snapshot.session ? normalizeDetail(snapshot.session) : snapshot.session,
  };
}

export const api = {
  snapshot: async () => normalizeSnapshot(await call<AppSnapshot>("get_snapshot")),
  // Sessions & chat
  listSessions: async (query?: string, limit?: number) => (await call<SessionSummary[]>("list_sessions", { query: query ?? null, limit: limit ?? 100 })).map(normalizeSummary),
  createSession: (title?: string, ephemeral?: boolean) => call<SessionSummary>("create_session", { title: title ?? null, ephemeral: ephemeral ?? false }),
  getSession: async (id: string) => normalizeDetail(await call<SessionDetail>("get_session", { id })),
  renameSession: (id: string, title: string) => call<void>("rename_session", { id, title }),
  deleteSession: (id: string) => call<void>("delete_session", { id }),
  pinSession: (id: string, pinned: boolean) => call<void>("pin_session", { id, pinned }),
  sendChat: (payload: { sessionId?: string | null; content: string; model?: string | null; ephemeral?: boolean; attachments?: { name: string; path?: string | null; mime: string; sizeBytes: number; dataBase64?: string | null }[] }) =>
    call<ChatSendResult>("send_chat", { request: payload }),
  cancelGeneration: (sessionId: string) => call<void>("cancel_generation", { sessionId }),
  // Models & providers
  listModels: async (refresh?: boolean) => (await call<ModelInfo[]>("list_models", { refresh: refresh ?? false })).map(normalizeModel),
  listProviders: () => call<ProviderStatus[]>("list_providers"),
  saveProvider: (config: ProviderConfig) => call<ProviderStatus>("save_provider", { config }),
  removeProvider: (id: string) => call<void>("remove_provider", { id }),
  testProvider: (id: string) => call<ProviderStatus>("test_provider", { id }),
  // Settings & permissions
  getSettings: () => call<SettingsSnapshot>("get_settings"),
  updateSettings: (patch: SettingsPatch) => call<SettingsUpdateResult>("update_settings", { patch }),
  listGrants: () => call<PermissionGrant[]>("list_grants"),
  revokeGrant: (id: string) => call<void>("revoke_grant", { id }),
  revokeAllGrants: () => call<void>("revoke_all_grants"),
  pendingConfirmations: () => call<ConfirmationRequest[]>("pending_confirmations"),
  respondConfirmation: (id: string, approved: boolean, scope?: "once" | "session" | "always") =>
    call<void>("respond_confirmation", { id, approved, scope: scope ?? null }),
  // Live / guide
  allowsChatFallback: (objective: string) => call<boolean>("allows_chat_fallback", { objective }),
  previewCommand: (objective: string) => call<CommandPreview | null>("preview_command", { objective }),
  needsDesktopFocus: (objective: string) => call<boolean>("needs_desktop_focus", { objective }),
  startLive: (objective: string, sessionId?: string | null, directOnly = false) => call<LiveStartResult>("start_live", { objective, sessionId: sessionId ?? null, directOnly }),
  cancelLive: (taskId?: string) => call<void>("cancel_live", { taskId: taskId ?? null }),
  startGuide: (instruction: string) => call<GuideStartResult>("start_guide", { instruction }),
  locateLocalVision: (png: number[], port: number, model: string, instruction: string) =>
    call<{ label: string; rect: { x: number; y: number; width: number; height: number } }[]>("locate_local_vision", { png, port, model, instruction }),
  configureLocalVisualLocator: (port: number | null, model: string) => call<boolean>("configure_local_visual_locator", { port, model }),
  localVisualLocatorEnabled: () => call<boolean>("local_visual_locator_enabled"),
  stopGuide: () => call<void>("stop_guide"),
  advanceGuide: () => call<boolean>("advance_guide"),
  // Voice
  voiceStart: (request: VoiceStartRequest) => call<void>("voice_start", { request }),
  voiceStop: () => call<void>("voice_stop"),
  setVoiceOutputMuted: (muted: boolean) => call<void>("set_voice_output_muted", { muted }),
  voicePush: (pressed: boolean) => call<void>("voice_push", { pressed }),
  speak: (text: string) => call<void>("speak", { text }),
  voiceDevices: () => call<VoiceDevices>("voice_devices"),
  // Hex dictation (local API)
  hexStatus: () => call<HexStatus>("hex_status"),
  dictationStart: () => call<void>("dictation_start"),
  dictationStop: () => call<string>("dictation_stop"),
  dictationCancel: () => call<void>("dictation_cancel"),
  getLastAgentCursor: () => call<Record<string, unknown> | null>("get_last_agent_cursor"),
  getLastAgentQuestion: () => call<Record<string, unknown> | null>("get_last_agent_question"),
  answerLiveQuestion: (questionId: string, text: string) => call<void>("answer_live_question", { questionId, text }),
  startQuestionMicrophone: (questionId: string) => call<void>("start_question_microphone", { questionId }),
  // OpenCode
  opencodeStatus: () => call<OpenCodeStatus>("opencode_status"),
  opencodeConnect: (request: OpenCodeConnectRequest) => call<OpenCodeStatus>("opencode_connect", { request }),
  opencodeAccounts: () => call<OpenCodeAccounts>("opencode_accounts"),
  opencodeConnectKey: (integrationId: string, key: string, label?: string | null) =>
    call<OpenCodeAccounts>("opencode_connect_key", { integrationId, key, label: label ?? null }),
  opencodeActivateCredential: (credentialId: string) =>
    call<OpenCodeAccounts>("opencode_activate_credential", { credentialId }),
  opencodeRemoveCredential: (credentialId: string) =>
    call<OpenCodeAccounts>("opencode_remove_credential", { credentialId }),
  opencodeStartOAuth: (integrationId: string, methodId: string, label?: string | null) =>
    call<OpenCodeOAuthAttempt>("opencode_start_oauth", { integrationId, methodId, label: label ?? null }),
  opencodeOAuthStatus: (integrationId: string, attemptId: string) =>
    call<OpenCodeOAuthStatus>("opencode_oauth_status", { integrationId, attemptId }),
  opencodeCancelOAuth: (integrationId: string, attemptId: string) =>
    call<void>("opencode_cancel_oauth", { integrationId, attemptId }),
  opencodeSessions: () => call<OpenCodeSession[]>("opencode_sessions"),
  opencodeCreateSession: (title?: string | null) => call<OpenCodeSession>("opencode_create_session", { title: title ?? null }),
  opencodeMessages: (sessionId: string) => call<OpenCodeMessage[]>("opencode_messages", { sessionId }),
  opencodePrompt: (request: OpenCodePromptRequest) => call<void>("opencode_prompt", { request }),
  opencodeInterrupt: (sessionId: string) => call<void>("opencode_interrupt", { sessionId }),
  opencodeAgents: () => call<OpenCodeAgent[]>("opencode_agents"),
  opencodeModels: () => call<OpenCodeModel[]>("opencode_models"),
  opencodeProviders: () => call<OpenCodeProviders>("opencode_providers"),
  // Top-center minimal status pill
  statusBarVisible: (visible: boolean) => call<void>("status_bar_visible", { visible }),
  statusStop: () => call<void>("status_stop"),
  // Minimal companion mode (orb)
  companionEnter: () => call<void>("companion_enter"),
  companionResume: () => call<void>("companion_resume"),
  companionPause: () => call<void>("companion_pause"),
  companionExit: () => call<void>("companion_exit"),
  companionSettings: () => call<void>("companion_settings"),
  onOpenSettings: (handler: () => void) => listen("opendive://open-settings", handler),
  // Windows / system
  toggleOverlay: () => call<WindowMode>("toggle_overlay"),
  setOverlayPinned: (pinned: boolean) => call<WindowMode>("set_overlay_pinned", { pinned }),
  expandOverlay: () => call<void>("expand_overlay"),
  hideOverlay: () => call<void>("hide_overlay"),
  preview: () => call<PreviewResult>("capture_preview"),
  emergencyStop: () => call<void>("emergency_stop"),
  clearEmergency: () => call<void>("clear_emergency"),
  exportData: () => call<string>("export_data"),
  deleteAllData: () => call<void>("delete_all_data"),
  actionLog: (sessionId?: string | null, limit?: number) => call<ActionLogPage>("action_log", { sessionId: sessionId ?? null, limit: limit ?? 50 }),
  doctor: () => call<DoctorReport>("run_doctor"),
  openPath: (path: string) => call<void>("open_config_path", { path }),
};

export async function onEvent(handler: (envelope: CompanionEventEnvelope) => void): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<CompanionEventEnvelope>("opendive://event", (event) => handler(event.payload));
}