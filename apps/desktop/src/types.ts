export type RiskLevel = "read_only" | "low" | "modifying" | "sensitive" | "destructive" | "privileged";
export type TaskState =
  | "created" | "observing" | "planning" | "awaiting_permission" | "executing"
  | "verifying" | "paused" | "interrupted" | "completed" | "failed" | "cancelled";

export interface ModelRef { provider: string; model: string; }
export interface ModelCapabilities {
  text: boolean; streaming: boolean; tool_calling: boolean; vision: boolean;
  audio_input: boolean; audio_output: boolean; structured_output: boolean; reasoning: boolean;
}
export interface ModelInfo {
  reference: ModelRef; name: string; contextWindow?: number | null; capabilities: ModelCapabilities;
  local: boolean; free?: boolean | null; quantization?: string | null; memoryGb?: number | null;
  notes?: string | null; source?: string | null;
}
export interface ProviderConfig {
  id: string; kind: string; name: string; baseUrl?: string | null; apiKeyEnv?: string | null;
  apiKey?: string | null; enabled: boolean; defaultModels: string[]; local?: boolean | null;
  defaultModel?: string | null; headers: Record<string, string>; remoteAuthorized?: boolean | null;
}
export interface ProviderStatus {
  id: string; kind: string; name: string; enabled: boolean; local: boolean;
  reachable?: boolean | null; modelsCount: number; error?: string | null;
  baseUrl?: string | null; apiKeyEnv?: string | null; remoteAuthorized?: boolean | null;
  defaultModels?: string[]; defaultModel?: string | null; hasApiKey?: boolean;
}
export interface HexStatus {
  available: boolean; running: boolean; installed: boolean;
  version?: string | null; model?: string | null; partials: boolean; capture: boolean; detail: string;
}
export interface ChatMessage {
  id: string; role: "system" | "user" | "assistant" | "tool"; content: string;
  attachments: Attachment[]; toolCalls: unknown[]; toolCallId?: string | null; toolName?: string | null;
  createdAtUnixMs: number; model?: ModelRef | null; taskId?: string | null; error?: string | null;
}
export interface Attachment {
  id: string; name: string; mime: string; sizeBytes: number; path?: string | null; dataBase64?: string | null;
}
export interface SessionSummary {
  id: string; title: string; createdAtUnixMs: number; updatedAtUnixMs: number; ephemeral: boolean;
  model?: ModelRef | null; messageCount: number; pinned: boolean;
}
export interface SessionDetail extends SessionSummary { messages: ChatMessage[]; }
export interface PermissionGrant {
  id: string; categories: string[]; scope: GrantScope; riskMax: RiskLevel;
  createdAtUnixMs: number; expiresAtUnixMs?: number | null; singleUse: boolean; note?: string | null;
}
export type GrantScope =
  | { type: "once" } | { type: "task"; task_id: string } | { type: "session"; session_id: string }
  | { type: "global" } | { type: "application"; name: string } | { type: "directory"; path: string };
export interface ConfirmationRequest {
  id: string; sessionId: string; taskId?: string | null; action: unknown; category: string;
  risk: RiskLevel; summary: string; consequences: string; createdAtUnixMs: number;
  expiresAtUnixMs: number; actionDigest: string;
}
export interface PlatformCapabilities {
  platform: string; osVersion: string; backend: string;
  accessibilityTree: string; screenCapture: string; inputInjection: string;
  windowManagement: string; clipboard: string; globalHotkeys: string; ocr: string; notes: string[];
}
export interface VoiceSettings {
  mode: "push_to_talk" | "hands_free"; language: string; wakeWordEnabled: boolean;
  asrEngine: string; asrBaseUrl?: string | null; asrModel?: string | null;
  ttsEngine: string; ttsBaseUrl?: string | null; ttsModel?: string | null; ttsVoice?: string | null;
  endSilenceMs: number; speechRate: number; microphone?: string | null; speakResponses: boolean;
}
export interface ExecutionSettings {
  profile: "offline" | "free" | "private_cloud" | "hybrid";
  defaultModel?: string | null;
  hotkey: string; theme: "system" | "light" | "dark" | "contrast";
  language: "en" | "es"; reduceMotion: boolean; cursorSpeed: "fast" | "balanced" | "deliberate"; yieldOnPointerMovement?: boolean; textScale: number;
  ephemeralByDefault: boolean; memoryEnabled: boolean; autostart: boolean;
  onboardingDone: boolean;
}
export interface SettingsSnapshot {
  execution: ExecutionSettings; voice: VoiceSettings;
  policy: Record<string, unknown>; configPath: string; dataDir: string;
  version: string; platform: PlatformCapabilities;
}
export interface SettingsPatch {
  execution?: Partial<ExecutionSettings>;
  voice?: Partial<VoiceSettings>;
}
export interface TaskInfo {
  id: string; sessionId: string; objective: string; state: TaskState; generation: number;
  createdAtUnixMs: number; updatedAtUnixMs: number; steps: number; actionsExecuted: number;
  lastError?: string | null; summary?: string | null;
}
export type GuideReadiness = "capture_available" | "limited_capture" | "accessible_only" | "unavailable";
export interface GuideStep {
  index: number; text: string; shape: "highlight" | "arrow" | "circle" | "dim_outside";
  rect: { x: number; y: number; width: number; height: number }; monitorId?: number | null;
  windowId?: number | null; runtimeId?: string | null; completed: boolean; stale: boolean;
}
export interface GuideSession {
  id: string; instruction: string; steps: GuideStep[]; currentStep: number;
  active: boolean; updatedAtUnixMs: number;
}
export interface ScreenAnnotation {
  id: string; shape: string;
  points?: { x: number; y: number }[] | null;
  radius?: number | null; text?: string | null; label?: string | null;
  color?: string | null; strokeWidth?: number | null; keep?: boolean;
  createdAtUnixMs?: number;
}
export interface ActionLogEntry {
  id: string; sessionId?: string | null; taskId?: string | null; generation?: number | null;
  actionSummary: string; actionJson: string; category: string; risk: string; decision: string;
  resultOk: boolean; resultMessage: string; durationMs: number; createdAtUnixMs: number;
}
export interface DoctorReport {
  ok: boolean; platform: PlatformCapabilities; providers: ProviderStatus[];
  opencodeAvailable: boolean; opencodeDetail: string; storagePath: string;
  dataCounts: { sessions: number; messages: number; actions: number; memories: number };
  voice: { inputs: string[]; inputStatus: VoiceInputStatus; asrEngine: string; ttsEngine: string; notes: string[] };
  profile: string; checks: { name: string; ok: boolean; detail: string }[]; version: string;
}
export interface OpenCodeStatus { available: boolean; blockedByOffline?: boolean; baseUrl?: string | null; detail: string; cliVersion?: string | null; }
export interface OpenCodeSession { id: string; title?: string; parentId?: string | null; updatedAt?: number | null; }
export interface OpenCodeAgent { name: string; id?: string | null; description?: string | null; mode?: string | null; }
export interface OpenCodeModel { providerId: string; modelId: string; name?: string; free: boolean; variants: string[]; }
export interface OpenCodeProviders { providers: { id: string; name: string; models: { id: string; name?: string | null }[] }[]; default?: { providerId: string; modelId: string } | null; }
export interface OpenCodeMessage { id: string; role: string; text: string; parts: unknown[]; }
export interface OpenCodeIntegrationMethod { id?: string | null; type: string; label?: string | null; names: string[]; }
export interface OpenCodeIntegrationConnection { id: string; label: string; method?: string | null; }
export interface OpenCodeIntegration { id: string; name: string; methods: OpenCodeIntegrationMethod[]; connections: OpenCodeIntegrationConnection[]; }
export interface OpenCodeCredential { id: string; integrationId: string; label: string; active: boolean; kind?: string | null; }
export interface OpenCodeAccounts { integrations: OpenCodeIntegration[]; credentials: OpenCodeCredential[]; }
export interface OpenCodeAttemptTime { created?: number | null; expires?: number | null; }
export interface OpenCodeOAuthAttempt { attemptId: string; url: string; instructions?: string | null; mode?: string | null; time?: OpenCodeAttemptTime | null; }
export interface OpenCodeOAuthStatus { status: string; message?: string | null; time?: OpenCodeAttemptTime | null; }
export interface AppSnapshot {
  settings: SettingsSnapshot; session?: SessionDetail | null; sessions: SessionSummary[];
  models: ModelInfo[]; providers: ProviderStatus[]; platform: PlatformCapabilities;
  permissions: PermissionGrant[]; pendingConfirmations: ConfirmationRequest[];
  activeTask?: TaskInfo | null; guide?: GuideSession | null; guideReadiness: GuideReadiness; opencode: OpenCodeStatus | null; hex: HexStatus | null;
  emergencyActive: boolean; voice: { state: string; listening: boolean; partial: string; lastTranscript: string; muted?: boolean; speaking?: boolean };
  version: string; activeHotkey?: string | null; globalStopKey?: string | null; hotkeySupported: boolean; hotkeyRegistered: boolean; hotkeyError?: string | null; stopHotkeyRegistered?: boolean;
}
export interface CompanionEventEnvelope { seq: number; timestampUnixMs: number; event: Record<string, unknown> & { type: string }; }
export type VoiceInputStatus = "detected" | "none_reported" | "unavailable";
export interface VoiceDevices { inputStatus: VoiceInputStatus; inputs: { id: string; name: string; isDefault: boolean }[]; outputs: { id: string; name: string; isDefault: boolean }[]; }
export interface PreviewResult { dataUrl?: string | null; width: number; height: number; error?: string | null; }
export interface ChatSendResult { sessionId: string; messageId: string; }
export interface SessionsPage { sessions: SessionSummary[]; }
export interface ActionLogPage { actions: ActionLogEntry[]; }
export interface OpenCodeConnectRequest { url?: string | null; password?: string | null; directory?: string | null; }
export interface GuideStartResult { guide: GuideSession; }
export type CommandPreview =
  | { kind: "navigation"; browser: boolean; chords: string[][] }
  | { kind: "search"; engine: string };
export interface LiveStartResult { task: TaskInfo; direct: boolean; model?: string | null; }
export interface SettingsUpdateResult { settings: SettingsSnapshot; hotkeyRegistered: boolean; hotkeyError?: string | null; }
export interface GuideActivation { active: boolean; }
export interface WindowMode { overlayVisible: boolean; pinned: boolean; }
export interface VoiceStartRequest { mode: "push_to_talk" | "hands_free" | "dictation"; language?: string | null; }
export interface VoicePushRequest { pressed: boolean; }
export interface OpenCodePromptRequest { sessionId: string; text: string; providerId?: string | null; modelId?: string | null; variant?: string | null; agent?: string | null; }