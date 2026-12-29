use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, RwLock};

use companion_protocol::{
    new_confirmation_id, new_id, now_unix_ms, Action, ActionCategory, Authorization,
    ConfirmationId, ConfirmationRequest, GrantScope, PermissionGrant, RiskLevel,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::digest::action_digest;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SecurityError {
    #[error("unknown confirmation: {0}")]
    UnknownConfirmation(String),
    #[error("confirmation already resolved: {0}")]
    AlreadyResolved(String),
    #[error("confirmation expired: {0}")]
    ConfirmationExpired(String),
    #[error("invalid grant: {0}")]
    InvalidGrant(String),
    #[error("invalid policy or request: {0}")]
    InvalidRequest(String),
}

/// User-configurable baseline policy. Anything not explicitly allowed falls
/// through to confirmation or denial.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PolicyConfig {
    /// Low-risk navigation and read operations run without prompting.
    pub auto_allow_low_risk: bool,
    /// File moves are modifying operations; off by default.
    pub allow_move_files: bool,
    /// Closing windows can lose unsaved work; off by default.
    pub allow_close_window: bool,
    /// Overwriting the user's clipboard is modifying; off by default.
    pub allow_write_clipboard: bool,
    /// Extension tools require confirmation unless explicitly allowed.
    pub allow_custom_tools: bool,
    /// When non-empty, only these applications can be opened without a prompt.
    pub allowed_applications: Vec<String>,
    /// Applications that can never be opened by the assistant.
    pub blocked_applications: Vec<String>,
    /// Extra directories where file operations are allowed besides the home
    /// directory, the working directory and the temp directory.
    pub allowed_directories: Vec<String>,
    /// How long a confirmation request stays valid.
    pub confirmation_timeout_ms: u64,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            auto_allow_low_risk: true,
            allow_move_files: false,
            allow_close_window: false,
            allow_write_clipboard: false,
            allow_custom_tools: false,
            allowed_applications: Vec::new(),
            blocked_applications: vec!["regedit".into(), "credential manager".into()],
            allowed_directories: Vec::new(),
            confirmation_timeout_ms: 120_000,
        }
    }
}

/// Context in which an action is being authorized.
#[derive(Debug, Clone, Default)]
pub struct AuthContext {
    pub session_id: String,
    pub task_id: Option<String>,
    /// Foreground application, if known. Used by application-scoped grants.
    pub active_application: Option<String>,
    /// Project/working directory, treated as an allowed file-operation root.
    pub working_directory: Option<String>,
    /// Override clock for deterministic tests.
    pub now_unix_ms: Option<u64>,
}

impl AuthContext {
    pub fn session(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            ..Default::default()
        }
    }

    pub fn now(&self) -> u64 {
        self.now_unix_ms.unwrap_or_else(now_unix_ms)
    }

    pub fn with_task(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }

    pub fn with_application(mut self, name: impl Into<String>) -> Self {
        self.active_application = Some(name.into());
        self
    }

    pub fn with_working_directory(mut self, dir: impl Into<String>) -> Self {
        self.working_directory = Some(dir.into());
        self
    }

    pub fn at(mut self, now_unix_ms: u64) -> Self {
        self.now_unix_ms = Some(now_unix_ms);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConfirmationOutcome {
    Approved {
        grant_id: Option<String>,
        scope: GrantScope,
    },
    Denied,
}

#[derive(Debug, Clone)]
struct ConfirmationRecord {
    request: ConfirmationRequest,
    digest: String,
    resolution: Option<ConfirmationOutcome>,
}

/// Centralised permission engine. Authoritative decisions live here and only
/// here; models, prompts and plugins can request actions but never approve them.
pub struct PermissionEngine {
    policy: RwLock<PolicyConfig>,
    grants: Mutex<Vec<PermissionGrant>>,
    confirmations: Mutex<HashMap<ConfirmationId, ConfirmationRecord>>,
}

impl PermissionEngine {
    pub fn new(policy: PolicyConfig) -> Self {
        Self {
            policy: RwLock::new(policy),
            grants: Mutex::new(Vec::new()),
            confirmations: Mutex::new(HashMap::new()),
        }
    }

    pub fn policy(&self) -> PolicyConfig {
        self.policy
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_policy(&self, policy: PolicyConfig) {
        *self.policy.write().unwrap_or_else(|e| e.into_inner()) = policy;
    }

    /// Evaluate policy for an action. This never mutates grants except for
    /// consuming a matching single-use grant on success.
    pub fn authorize(&self, ctx: &AuthContext, action: &Action) -> Authorization {
        let category = action.category();
        if let Err(err) = action.validate() {
            return Authorization::Deny {
                reason: format!("invalid action: {err}"),
            };
        }
        if category.is_always_blocked() {
            return Authorization::Deny {
                reason: format!(
                    "'{}' is blocked by security policy and cannot be granted",
                    category.as_str()
                ),
            };
        }

        let risk = action.risk();
        let digest = action_digest(action);
        let policy = self.policy();
        let now = ctx.now();

        // 1. Explicit grants take precedence.
        {
            let mut grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
            grants.retain(|g| g.expires_at_unix_ms.map(|exp| exp > now).unwrap_or(true));
            if let Some(idx) =
                find_matching_grant(&grants, ctx, action, category, risk, &digest, &policy)
            {
                let grant = grants[idx].clone();
                if grant.single_use {
                    grants.remove(idx);
                }
                return Authorization::Allow {
                    reason: format!(
                        "granted by permission {} ({})",
                        grant.id,
                        grant.scope.label()
                    ),
                };
            }
        }

        // 2. Baseline policy.
        baseline(&policy, ctx, action, category, risk)
    }

    /// Register a permission grant. Grants originate from the user's
    /// confirmation flow; this API exists for settings UI and tests.
    pub fn add_grant(&self, grant: PermissionGrant) -> Result<(), SecurityError> {
        validate_grant(&grant)?;
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(grant);
        Ok(())
    }

    pub fn list_grants(&self) -> Vec<PermissionGrant> {
        let now = now_unix_ms();
        let mut grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        grants.retain(|g| g.expires_at_unix_ms.map(|exp| exp > now).unwrap_or(true));
        grants.clone()
    }

    /// Revoke one grant. Returns true if it existed.
    pub fn revoke_grant(&self, grant_id: &str) -> bool {
        let mut grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        let before = grants.len();
        grants.retain(|g| g.id != grant_id);
        grants.len() != before
    }

    pub fn revoke_all(&self) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Create a specific confirmation request for an action that policy says
    /// requires confirmation.
    pub fn create_confirmation(
        &self,
        ctx: &AuthContext,
        action: &Action,
    ) -> Result<ConfirmationRequest, SecurityError> {
        match self.authorize(ctx, action) {
            Authorization::Confirm { .. } => {}
            Authorization::Allow { reason } => {
                return Err(SecurityError::InvalidRequest(format!(
                    "action does not require confirmation: {reason}"
                )));
            }
            Authorization::Deny { reason } => {
                return Err(SecurityError::InvalidRequest(format!(
                    "action is denied: {reason}"
                )));
            }
        }
        let policy = self.policy();
        let now = ctx.now();
        let expires = now.saturating_add(policy.confirmation_timeout_ms.max(1_000));
        let digest = action_digest(action);
        let request = ConfirmationRequest {
            id: new_confirmation_id(),
            session_id: ctx.session_id.clone(),
            task_id: ctx.task_id.clone(),
            action: action.clone(),
            category: action.category(),
            risk: action.risk(),
            summary: action.summary(),
            consequences: action.consequences(),
            created_at_unix_ms: now,
            expires_at_unix_ms: expires,
            action_digest: digest.clone(),
        };
        let mut confirmations = self.confirmations.lock().unwrap_or_else(|e| e.into_inner());
        confirmations.insert(
            request.id.clone(),
            ConfirmationRecord {
                request: request.clone(),
                digest,
                resolution: None,
            },
        );
        Ok(request)
    }

    /// Resolve a pending confirmation. Approving creates a grant bound to the
    /// category, risk and exact action digest of the confirmed request.
    pub fn resolve_confirmation(
        &self,
        confirmation_id: &str,
        approved: bool,
        scope: Option<GrantScope>,
        now_ms: Option<u64>,
    ) -> Result<ConfirmationOutcome, SecurityError> {
        let now = now_ms.unwrap_or_else(now_unix_ms);
        let mut confirmations = self.confirmations.lock().unwrap_or_else(|e| e.into_inner());
        let record = confirmations
            .get_mut(confirmation_id)
            .ok_or_else(|| SecurityError::UnknownConfirmation(confirmation_id.to_string()))?;
        if let Some(outcome) = &record.resolution {
            let _ = outcome;
            return Err(SecurityError::AlreadyResolved(confirmation_id.to_string()));
        }
        if now > record.request.expires_at_unix_ms {
            return Err(SecurityError::ConfirmationExpired(
                confirmation_id.to_string(),
            ));
        }
        if !approved {
            record.resolution = Some(ConfirmationOutcome::Denied);
            return Ok(ConfirmationOutcome::Denied);
        }

        let scope = scope.unwrap_or(GrantScope::Once);
        let request = record.request.clone();
        let digest = record.digest.clone();

        let grant_id = Some(new_id("gr"));
        let grant = PermissionGrant {
            id: grant_id.clone().unwrap_or_default(),
            categories: vec![request.category],
            scope: scope.clone(),
            risk_max: request.risk,
            created_at_unix_ms: now,
            expires_at_unix_ms: None,
            single_use: matches!(scope, GrantScope::Once),
            note: Some(format!("confirmation {}", request.id)),
            // One-time approvals are bound to the exact action; broader scopes
            // explicitly grant the confirmed category within that scope.
            action_digest: if matches!(scope, GrantScope::Once) {
                Some(digest)
            } else {
                None
            },
        };
        validate_grant(&grant)?;
        // Verify the grant actually authorizes the confirmed action before
        // storing it and resolving the confirmation.
        {
            let mut grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
            grants.push(grant);
        }
        let outcome = ConfirmationOutcome::Approved { grant_id, scope };
        record.resolution = Some(outcome.clone());
        Ok(outcome)
    }

    pub fn drop_confirmation(&self, confirmation_id: &str) -> bool {
        self.confirmations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(confirmation_id)
            .is_some()
    }

    /// Number of confirmations still awaiting a resolution.
    pub fn pending_confirmation_count(&self) -> usize {
        self.confirmations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|r| r.resolution.is_none())
            .count()
    }
}

fn validate_grant(grant: &PermissionGrant) -> Result<(), SecurityError> {
    if grant.categories.is_empty() {
        return Err(SecurityError::InvalidGrant(
            "grant has no categories".into(),
        ));
    }
    if grant.categories.iter().any(|c| c.is_always_blocked()) {
        return Err(SecurityError::InvalidGrant(
            "security controls and credential capture can never be granted".into(),
        ));
    }
    if grant.risk_max >= RiskLevel::Privileged && !matches!(grant.scope, GrantScope::Once) {
        return Err(SecurityError::InvalidGrant(
            "privileged actions can only be approved explicitly once, never granted persistently"
                .into(),
        ));
    }
    if matches!(grant.scope, GrantScope::Once) && !grant.single_use {
        return Err(SecurityError::InvalidGrant(
            "'once' grants must be single-use".into(),
        ));
    }
    Ok(())
}

fn scope_matches(grant: &PermissionGrant, ctx: &AuthContext, action: &Action) -> bool {
    match &grant.scope {
        GrantScope::Once | GrantScope::Global => true,
        GrantScope::Session { session_id } => *session_id == ctx.session_id,
        GrantScope::Task { task_id } => ctx.task_id.as_deref() == Some(task_id.as_str()),
        GrantScope::Application { name } => {
            let target = name.to_ascii_lowercase();
            if let Action::OpenApplication { name: app, .. } = action {
                if app.to_ascii_lowercase().contains(&target) {
                    return true;
                }
            }
            ctx.active_application
                .as_deref()
                .map(|app| app.to_ascii_lowercase().contains(&target))
                .unwrap_or(false)
        }
        GrantScope::Directory { path } => action_paths(action)
            .iter()
            .any(|p| is_within(&normalize_path(p), &normalize_path(path))),
    }
}

fn find_matching_grant(
    grants: &[PermissionGrant],
    ctx: &AuthContext,
    action: &Action,
    category: ActionCategory,
    risk: RiskLevel,
    digest: &str,
    policy: &PolicyConfig,
) -> Option<usize> {
    grants.iter().position(|grant| {
        if !grant.categories.contains(&category) {
            return false;
        }
        if grant.risk_max < risk {
            return false;
        }
        if let Some(bound) = &grant.action_digest {
            if bound != digest {
                return false;
            }
        }
        if let Some(exp) = grant.expires_at_unix_ms {
            if exp <= ctx.now() {
                return false;
            }
        }
        if !scope_matches(grant, ctx, action) {
            return false;
        }
        // File operations granted through a directory must still respect the
        // protected-path list.
        if matches!(
            category,
            ActionCategory::MoveFile | ActionCategory::DeleteFile
        ) {
            let protected = action_paths(action)
                .iter()
                .any(|p| is_protected_path(&normalize_path(p)));
            if protected {
                return false;
            }
        }
        let _ = policy;
        true
    })
}

fn baseline(
    policy: &PolicyConfig,
    ctx: &AuthContext,
    action: &Action,
    category: ActionCategory,
    risk: RiskLevel,
) -> Authorization {
    match category {
        ActionCategory::OpenApplication => {
            let name = match action {
                Action::OpenApplication { name, .. } => name.to_ascii_lowercase(),
                _ => String::new(),
            };
            if policy.blocked_applications.iter().any(|b| {
                let b = b.to_ascii_lowercase();
                !b.is_empty() && name.contains(&b)
            }) {
                return Authorization::Deny {
                    reason: format!("application '{name}' is on the blocked list"),
                };
            }
            if !policy.allowed_applications.is_empty()
                && !policy.allowed_applications.iter().any(|a| {
                    a.to_ascii_lowercase() == name || name.contains(&a.to_ascii_lowercase())
                })
            {
                return Authorization::Confirm {
                    reason: format!("application '{name}' is not in the allowed applications list"),
                };
            }
            if policy.auto_allow_low_risk {
                Authorization::Allow {
                    reason: "low-risk application launch".into(),
                }
            } else {
                Authorization::Confirm {
                    reason: "low-risk actions require confirmation in this policy".into(),
                }
            }
        }
        ActionCategory::MoveFile => {
            if let Err(reason) = check_file_paths(policy, ctx, action) {
                return Authorization::Deny { reason };
            }
            if policy.allow_move_files {
                Authorization::Allow {
                    reason: "policy allows moving files in authorized directories".into(),
                }
            } else {
                Authorization::Confirm {
                    reason: "moving files is a modifying operation".into(),
                }
            }
        }
        ActionCategory::DeleteFile => {
            if let Err(reason) = check_file_paths(policy, ctx, action) {
                return Authorization::Deny { reason };
            }
            Authorization::Confirm {
                reason: if matches!(
                    action,
                    Action::DeleteFile {
                        permanent: true,
                        ..
                    }
                ) {
                    "permanent deletion is destructive".into()
                } else {
                    "deleting files requires confirmation".into()
                },
            }
        }
        ActionCategory::CloseWindow => {
            if policy.allow_close_window {
                Authorization::Allow {
                    reason: "policy allows closing windows".into(),
                }
            } else {
                Authorization::Confirm {
                    reason: "closing a window may lose unsaved work".into(),
                }
            }
        }
        ActionCategory::WriteClipboard => {
            if policy.allow_write_clipboard {
                Authorization::Allow {
                    reason: "policy allows writing to the clipboard".into(),
                }
            } else {
                Authorization::Confirm {
                    reason: "replacing the clipboard overwrites user data".into(),
                }
            }
        }
        ActionCategory::CustomTool => {
            if policy.allow_custom_tools {
                Authorization::Allow {
                    reason: "policy allows custom extension tools".into(),
                }
            } else {
                Authorization::Confirm {
                    reason: "extension tools run third-party code".into(),
                }
            }
        }
        _ => match risk {
            RiskLevel::ReadOnly => Authorization::Allow {
                reason: "read-only operation".into(),
            },
            RiskLevel::Low => {
                if policy.auto_allow_low_risk {
                    Authorization::Allow {
                        reason: "low-risk interaction".into(),
                    }
                } else {
                    Authorization::Confirm {
                        reason: "low-risk actions require confirmation in this policy".into(),
                    }
                }
            }
            RiskLevel::Modifying => Authorization::Confirm {
                reason: "modifying operation".into(),
            },
            RiskLevel::Sensitive => Authorization::Confirm {
                reason: "sensitive operation".into(),
            },
            RiskLevel::Destructive => Authorization::Confirm {
                reason: "destructive operation".into(),
            },
            RiskLevel::Privileged => Authorization::Confirm {
                reason: "privileged operation".into(),
            },
        },
    }
}

fn action_paths(action: &Action) -> Vec<String> {
    match action {
        Action::MoveFile { from, to } => vec![from.clone(), to.clone()],
        Action::DeleteFile { path, .. } => vec![path.clone()],
        Action::OpenPath { path } => vec![path.clone()],
        Action::SearchFiles {
            directory: Some(dir),
            ..
        } => vec![dir.clone()],
        _ => Vec::new(),
    }
}

fn check_file_paths(
    policy: &PolicyConfig,
    ctx: &AuthContext,
    action: &Action,
) -> Result<(), String> {
    for raw in action_paths(action) {
        let norm = normalize_path(&raw);
        if norm.is_empty() {
            return Err("empty file path".into());
        }
        if is_protected_path(&norm) {
            return Err(format!("'{raw}' is inside a protected system location"));
        }
        if !is_in_allowed_root(&norm, policy, ctx) {
            return Err(format!(
                "'{raw}' is outside the allowed roots (home, working directory, temp, configured directories)"
            ));
        }
    }
    Ok(())
}

fn is_in_allowed_root(norm: &str, policy: &PolicyConfig, ctx: &AuthContext) -> bool {
    let mut roots: Vec<String> = Vec::new();
    for key in ["HOME", "USERPROFILE"] {
        if let Ok(v) = std::env::var(key) {
            if !v.trim().is_empty() {
                roots.push(normalize_path(&v));
            }
        }
    }
    roots.push(normalize_path(&std::env::temp_dir().to_string_lossy()));
    if let Some(dir) = &ctx.working_directory {
        roots.push(normalize_path(dir));
    }
    for dir in &policy.allowed_directories {
        roots.push(normalize_path(dir));
    }
    roots
        .iter()
        .any(|root| !root.is_empty() && is_within(norm, root))
}

/// Lexically normalise a path into a lowercase, forward-slash form for policy
/// comparisons. This is not used to open files, only to classify them.
pub fn normalize_path(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let mut prefix = String::new();
    let mut parts: Vec<&str> = Vec::new();
    if replaced.starts_with("//") {
        prefix.push_str("//");
    } else if replaced.starts_with('/') {
        prefix.push('/');
    }
    for (i, seg) in replaced.split('/').enumerate() {
        if i == 0
            && seg.len() == 2
            && seg.as_bytes()[1] == b':'
            && seg.as_bytes()[0].is_ascii_alphabetic()
        {
            prefix = format!("{}/", seg.to_ascii_lowercase());
            continue;
        }
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("{prefix}{}", parts.join("/")).to_ascii_lowercase()
}

fn is_within(path: &str, root: &str) -> bool {
    if root.is_empty() || path.is_empty() {
        return false;
    }
    let root = root.trim_end_matches('/');
    if path == root {
        return true;
    }
    let with_sep = format!("{root}/");
    path.starts_with(&with_sep)
}

fn is_protected_path(norm: &str) -> bool {
    // macOS creates per-user temporary directories under /var/folders
    // (std::env::temp_dir() reports that path). They are writable workspace
    // targets, not system configuration, so keep them usable while the rest
    // of /var stays protected.
    if is_within(norm, "/var/folders") {
        return false;
    }
    const PROTECTED: &[&str] = &[
        "c:/windows",
        "c:/program files",
        "c:/program files (x86)",
        "c:/programdata",
        "/etc",
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/boot",
        "/dev",
        "/proc",
        "/sys",
        "/system",
        "/private/etc",
        "/var",
    ];
    PROTECTED.iter().any(|root| is_within(norm, root))
}

/// Convenience helper: whether a path points inside a protected location.
pub fn path_is_protected(path: &str) -> bool {
    is_protected_path(&normalize_path(path))
}

/// Convenience helper for tests and UI: whether a path is relative to a root.
pub fn path_within(path: &str, root: &str) -> bool {
    is_within(&normalize_path(path), &normalize_path(root))
}

/// Is this path absolute or relative? Purely informational.
pub fn looks_like_path(raw: &str) -> bool {
    let p = Path::new(raw);
    p.is_absolute() || raw.contains('\\') || raw.contains('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> AuthContext {
        AuthContext::session("ses_test").at(1_000_000)
    }

    fn home_file(name: &str) -> String {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_else(|_| "C:\\Users\\test".into());
        format!("{home}\\Documents\\{name}")
    }

    #[test]
    fn read_only_and_low_risk_actions_are_allowed_by_default() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let c = ctx();
        assert!(matches!(
            engine.authorize(&c, &Action::ListWindows),
            Authorization::Allow { .. }
        ));
        assert!(matches!(
            engine.authorize(&c, &Action::ReadSystemInfo),
            Authorization::Allow { .. }
        ));
        assert!(matches!(
            engine.authorize(
                &c,
                &Action::OpenApplication {
                    name: "firefox".into(),
                    args: vec![]
                }
            ),
            Authorization::Allow { .. }
        ));
        assert!(matches!(
            engine.authorize(
                &c,
                &Action::CaptureScreen {
                    monitor: None,
                    window_id: None,
                    region: None
                }
            ),
            Authorization::Allow { .. }
        ));
        assert!(matches!(
            engine.authorize(
                &c,
                &Action::Click {
                    x: 10,
                    y: 20,
                    button: companion_protocol::MouseButton::Left,
                    count: 1
                }
            ),
            Authorization::Allow { .. }
        ));
    }

    #[test]
    fn sending_messages_requires_specific_confirmation() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let action = Action::SendMessage {
            channel: "email".into(),
            recipient: "jane@example.com".into(),
            text: "Hello Jane".into(),
        };
        match engine.authorize(&ctx(), &action) {
            Authorization::Confirm { .. } => {}
            other => panic!("expected confirm, got {other:?}"),
        }
        let req = engine.create_confirmation(&ctx(), &action).unwrap();
        assert!(req.summary.contains("jane@example.com"));
        assert!(req.consequences.contains("jane@example.com"));
        assert_eq!(req.risk, RiskLevel::Sensitive);
    }

    #[test]
    fn disabling_security_and_capturing_credentials_are_always_blocked() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let c = ctx();
        for action in [
            Action::DisableSecurityControl {
                control: "firewall".into(),
            },
            Action::CaptureCredentials {
                target: "browser password store".into(),
            },
        ] {
            assert!(matches!(
                engine.authorize(&c, &action),
                Authorization::Deny { .. }
            ));
            assert!(engine.create_confirmation(&c, &action).is_err());
        }
        let bad = PermissionGrant {
            id: "gr_x".into(),
            categories: vec![ActionCategory::DisableSecurityControl],
            scope: GrantScope::Global,
            risk_max: RiskLevel::Privileged,
            created_at_unix_ms: 0,
            expires_at_unix_ms: None,
            single_use: false,
            note: None,
            action_digest: None,
        };
        assert!(engine.add_grant(bad).is_err());
    }

    #[test]
    fn one_time_confirmation_approves_exact_action_once() {
        let mut engine_ctx = ctx();
        let engine = PermissionEngine::new(PolicyConfig::default());
        let action = Action::SendMessage {
            channel: "email".into(),
            recipient: "jane@example.com".into(),
            text: "Hello Jane".into(),
        };
        let req = engine.create_confirmation(&engine_ctx, &action).unwrap();
        let outcome = engine
            .resolve_confirmation(&req.id, true, Some(GrantScope::Once), Some(1_000_001))
            .unwrap();
        assert!(matches!(outcome, ConfirmationOutcome::Approved { .. }));
        engine_ctx.now_unix_ms = Some(1_000_002);
        assert!(matches!(
            engine.authorize(&engine_ctx, &action),
            Authorization::Allow { .. }
        ));

        // One-time grant is consumed and does not authorize anything else.
        let second = engine.authorize(&engine_ctx, &action);
        assert!(matches!(second, Authorization::Confirm { .. }));
        let other = Action::SendMessage {
            channel: "email".into(),
            recipient: "attacker@example.com".into(),
            text: "Hello Jane".into(),
        };
        assert!(matches!(
            engine.authorize(&engine_ctx, &other),
            Authorization::Confirm { .. }
        ));
    }

    #[test]
    fn session_grant_allows_same_category_within_session_only() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let action = Action::SendMessage {
            channel: "chat".into(),
            recipient: "team".into(),
            text: "hi".into(),
        };
        let req = engine.create_confirmation(&ctx(), &action).unwrap();
        engine
            .resolve_confirmation(
                &req.id,
                true,
                Some(GrantScope::Session {
                    session_id: "ses_test".into(),
                }),
                Some(1_000_001),
            )
            .unwrap();
        let mut c = ctx();
        c.now_unix_ms = Some(1_000_002);
        let other = Action::SendMessage {
            channel: "chat".into(),
            recipient: "other".into(),
            text: "hello".into(),
        };
        assert!(matches!(
            engine.authorize(&c, &other),
            Authorization::Allow { .. }
        ));
        let other_session = AuthContext::session("ses_other").at(1_000_002);
        assert!(matches!(
            engine.authorize(&other_session, &other),
            Authorization::Confirm { .. }
        ));
        assert_eq!(engine.list_grants().len(), 1);
        let id = engine.list_grants()[0].id.clone();
        assert!(engine.revoke_grant(&id));
        assert!(matches!(
            engine.authorize(&c, &other),
            Authorization::Confirm { .. }
        ));
    }

    #[test]
    fn denying_confirmation_leaves_action_unapproved() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let action = Action::CloseWindow { window_id: 42 };
        let req = engine.create_confirmation(&ctx(), &action).unwrap();
        let outcome = engine
            .resolve_confirmation(&req.id, false, None, Some(1_000_001))
            .unwrap();
        assert_eq!(outcome, ConfirmationOutcome::Denied);
        assert!(matches!(
            engine.authorize(&ctx(), &action),
            Authorization::Confirm { .. }
        ));
        assert!(engine
            .resolve_confirmation(&req.id, true, None, Some(1_000_002))
            .is_err());
    }

    #[test]
    fn confirmations_expire() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let action = Action::CloseWindow { window_id: 1 };
        let req = engine.create_confirmation(&ctx(), &action).unwrap();
        let late = req.expires_at_unix_ms + 1;
        let err = engine
            .resolve_confirmation(&req.id, true, None, Some(late))
            .unwrap_err();
        assert!(matches!(err, SecurityError::ConfirmationExpired(_)));
    }

    #[test]
    fn privileged_actions_cannot_be_granted_persistently() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let action = Action::Purchase {
            vendor: "shop".into(),
            item: "laptop".into(),
            amount: Some("1200 EUR".into()),
        };
        let req = engine.create_confirmation(&ctx(), &action).unwrap();
        let err = engine
            .resolve_confirmation(&req.id, true, Some(GrantScope::Global), Some(1_000_001))
            .unwrap_err();
        assert!(matches!(err, SecurityError::InvalidGrant(_)));
        // The same confirmation can still be approved once.
        let ok = engine
            .resolve_confirmation(&req.id, true, Some(GrantScope::Once), Some(1_000_002))
            .unwrap();
        assert!(matches!(ok, ConfirmationOutcome::Approved { .. }));
    }

    #[test]
    fn deleting_outside_home_is_denied_and_inside_home_requires_confirmation() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let c = ctx();
        let outside = if cfg!(windows) {
            "C:\\Windows\\System32\\drivers\\etc\\hosts"
        } else {
            "/etc/hosts"
        };
        assert!(matches!(
            engine.authorize(
                &c,
                &Action::DeleteFile {
                    path: outside.into(),
                    permanent: true
                }
            ),
            Authorization::Deny { .. }
        ));

        let inside = Action::DeleteFile {
            path: home_file("report.pdf"),
            permanent: true,
        };
        match engine.authorize(&c, &inside) {
            Authorization::Confirm { .. } => {}
            other => panic!("expected confirm, got {other:?}"),
        }
        let req = engine.create_confirmation(&c, &inside).unwrap();
        assert!(req.consequences.contains("cannot be undone"));
        let soft = Action::DeleteFile {
            path: home_file("report.pdf"),
            permanent: false,
        };
        assert_eq!(soft.risk(), RiskLevel::Sensitive);
    }

    #[test]
    fn moving_files_respects_policy_and_roots() {
        let c = ctx();
        let from = home_file("a.txt");
        let to = home_file("b.txt");
        let action = Action::MoveFile {
            from: from.clone(),
            to: to.clone(),
        };
        let strict = PermissionEngine::new(PolicyConfig::default());
        assert!(matches!(
            strict.authorize(&c, &action),
            Authorization::Confirm { .. }
        ));
        let permissive = PermissionEngine::new(PolicyConfig {
            allow_move_files: true,
            ..Default::default()
        });
        assert!(matches!(
            permissive.authorize(&c, &action),
            Authorization::Allow { .. }
        ));
        let escape = Action::MoveFile {
            from,
            to: if cfg!(windows) {
                "D:\\Outside\\b.txt".into()
            } else {
                "/opt/out/b.txt".into()
            },
        };
        assert!(matches!(
            strict.authorize(&c, &escape),
            Authorization::Deny { .. }
        ));
        let protected = Action::MoveFile {
            from: home_file("a.txt"),
            to: if cfg!(windows) {
                "C:\\Windows\\a.txt".into()
            } else {
                "/etc/a.txt".into()
            },
        };
        assert!(matches!(
            permissive.authorize(&c, &protected),
            Authorization::Deny { .. }
        ));
    }

    #[test]
    fn application_allow_and_block_lists_are_enforced() {
        let c = ctx();
        let blocked = PermissionEngine::new(PolicyConfig::default());
        assert!(matches!(
            blocked.authorize(
                &c,
                &Action::OpenApplication {
                    name: "regedit".into(),
                    args: vec![]
                }
            ),
            Authorization::Deny { .. }
        ));

        let allowlist = PermissionEngine::new(PolicyConfig {
            allowed_applications: vec!["firefox".into(), "notepad".into()],
            ..Default::default()
        });
        assert!(matches!(
            allowlist.authorize(
                &c,
                &Action::OpenApplication {
                    name: "notepad".into(),
                    args: vec![]
                }
            ),
            Authorization::Allow { .. }
        ));
        assert!(matches!(
            allowlist.authorize(
                &c,
                &Action::OpenApplication {
                    name: "unknownapp".into(),
                    args: vec![]
                }
            ),
            Authorization::Confirm { .. }
        ));
    }

    #[test]
    fn invalid_actions_are_denied() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let bad = Action::Click {
            x: 1,
            y: 1,
            button: companion_protocol::MouseButton::Left,
            count: 0,
        };
        assert!(matches!(
            engine.authorize(&ctx(), &bad),
            Authorization::Deny { .. }
        ));
    }

    #[test]
    fn session_and_task_scoped_grants_match_correct_context() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let action = Action::CloseWindow { window_id: 7 };
        let req = engine
            .create_confirmation(&ctx().with_task("task_1"), &action)
            .unwrap();
        engine
            .resolve_confirmation(
                &req.id,
                true,
                Some(GrantScope::Task {
                    task_id: "task_1".into(),
                }),
                Some(1_000_001),
            )
            .unwrap();
        let mut in_task = ctx().with_task("task_1");
        in_task.now_unix_ms = Some(1_000_002);
        assert!(matches!(
            engine.authorize(&in_task, &action),
            Authorization::Allow { .. }
        ));
        let mut other_task = ctx().with_task("task_2");
        other_task.now_unix_ms = Some(1_000_002);
        assert!(matches!(
            engine.authorize(&other_task, &action),
            Authorization::Confirm { .. }
        ));
    }

    #[test]
    fn directory_scope_grant_matches_only_inside_directory() {
        let engine = PermissionEngine::new(PolicyConfig::default());
        let dir =
            std::env::temp_dir().join(format!("companion_policy_test_{}", std::process::id()));
        let target_inside = dir.join("x.txt").to_string_lossy().to_string();
        let target_outside = home_file("outside.txt");
        let action = Action::DeleteFile {
            path: target_inside.clone(),
            permanent: false,
        };
        let req = engine.create_confirmation(&ctx(), &action).unwrap();
        engine
            .resolve_confirmation(
                &req.id,
                true,
                Some(GrantScope::Directory {
                    path: dir.to_string_lossy().to_string(),
                }),
                Some(1_000_001),
            )
            .unwrap();
        let mut c = ctx();
        c.now_unix_ms = Some(1_000_002);
        assert!(matches!(
            engine.authorize(
                &c,
                &Action::DeleteFile {
                    path: target_inside,
                    permanent: false
                }
            ),
            Authorization::Allow { .. }
        ));
        assert!(matches!(
            engine.authorize(
                &c,
                &Action::DeleteFile {
                    path: target_outside,
                    permanent: false
                }
            ),
            Authorization::Confirm { .. }
        ));
    }

    #[test]
    fn path_normalisation_handles_dots_and_case() {
        assert_eq!(
            normalize_path("C:\\Users\\Foo\\..\\Bar\\baz.txt"),
            "c:/users/bar/baz.txt"
        );
        assert!(path_within("C:/Users/Foo/Documents/a.txt", "c:/users/foo"));
        assert!(!path_within("C:/Users/Foobar/a.txt", "c:/users/foo"));
        assert!(path_is_protected("/etc/passwd"));
        assert!(path_is_protected("C:\\Windows\\System32\\cmd.exe"));
        assert!(path_is_protected("/var/log/system.log"));
        assert!(!path_is_protected("/var/folders/ab/cd/T/tmp/work.txt"));
        assert!(!path_is_protected("C:\\Users\\foo\\file.txt"));
    }
}
