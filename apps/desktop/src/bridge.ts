import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ActionLogPage, AppSnapshot, ChatSendResult, CompanionEventEnvelope, DoctorReport,
  GuideActivation, GuideSession, GuideStartResult, LiveStartResult, ModelInfo, OpenCodeAgent,
  OpenCodeConnectRequest, OpenCodeMessage, OpenCodeModel, OpenCodeProviders, OpenCodePromptRequest,
  OpenCodeSession, OpenCodeStatus, PermissionGrant, PlatformCapabilities, PreviewResult,
  ProviderConfig, ProviderStatus, SessionDetail, SessionSummary, SettingsPatch,
  SettingsSnapshot, SettingsUpdateResult, VoiceDevices, VoicePushRequest, VoiceStartRequest,
  WindowMode, ConfirmationRequest,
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

export const api = {
  snapshot: () => call<AppSnapshot>("get_snapshot"),
  // Sessions & chat
  listSessions: (query?: string, limit?: number) => call<SessionSummary[]>("list_sessions", { query: query ?? null, limit: limit ?? 100 }),
  createSession: (title?: string, ephemeral?: boolean) => call<SessionSummary>("create_session", { title: title ?? null, ephemeral: ephemeral ?? false }),
  getSession: (id: string) => call<SessionDetail>("get_session", { id }),
  renameSession: (id: string, title: string) => call<void>("rename_session", { id, title }),
  deleteSession: (id: string) => call<void>("delete_session", { id }),
  pinSession: (id: string, pinned: boolean) => call<void>("pin_session", { id, pinned }),
  sendChat: (payload: { sessionId?: string | null; content: string; model?: string | null; ephemeral?: boolean; attachments?: { name: string; path?: string | null; mime: string; sizeBytes: number; dataBase64?: string | null }[] }) =>
    call<ChatSendResult>("send_chat", { request: payload }),
  cancelGeneration: (sessionId: string) => call<void>("cancel_generation", { sessionId }),
  // Models & providers
  listModels: (refresh?: boolean) => call<ModelInfo[]>("list_models", { refresh: refresh ?? false }),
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
  startLive: (objective: string, sessionId?: string | null) => call<LiveStartResult>("start_live", { objective, sessionId: sessionId ?? null }),
  cancelLive: () => call<void>("cancel_live"),
  startGuide: (instruction: string) => call<GuideStartResult>("start_guide", { instruction }),
  stopGuide: () => call<void>("stop_guide"),
  advanceGuide: () => call<boolean>("advance_guide"),
  // Voice
  voiceStart: (request: VoiceStartRequest) => call<PlatformCapabilities>("voice_start", { request }).catch(() => undefined),
  voiceStop: () => call<void>("voice_stop"),
  voicePush: (pressed: boolean) => call<void>("voice_push", { pressed }),
  speak: (text: string) => call<void>("speak", { text }),
  voiceDevices: () => call<VoiceDevices>("voice_devices"),
  // OpenCode
  opencodeStatus: () => call<OpenCodeStatus>("opencode_status"),
  opencodeConnect: (request: OpenCodeConnectRequest) => call<OpenCodeStatus>("opencode_connect", { request }),
  opencodeSessions: () => call<OpenCodeSession[]>("opencode_sessions"),
  opencodeCreateSession: (title?: string | null) => call<OpenCodeSession>("opencode_create_session", { title: title ?? null }),
  opencodeMessages: (sessionId: string) => call<OpenCodeMessage[]>("opencode_messages", { sessionId }),
  opencodePrompt: (request: OpenCodePromptRequest) => call<void>("opencode_prompt", { request }),
  opencodeInterrupt: (sessionId: string) => call<void>("opencode_interrupt", { sessionId }),
  opencodeAgents: () => call<OpenCodeAgent[]>("opencode_agents"),
  opencodeModels: () => call<OpenCodeModel[]>("opencode_models"),
  opencodeProviders: () => call<OpenCodeProviders>("opencode_providers"),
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