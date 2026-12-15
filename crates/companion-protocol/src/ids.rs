use serde::{Deserialize, Serialize};

pub type SessionId = String;
pub type TaskId = String;
pub type MessageId = String;
pub type ConfirmationId = String;
pub type Generation = u64;

/// Current wall-clock time in Unix milliseconds.
pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Create a new opaque, prefixed identifier.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}

pub fn new_session_id() -> SessionId {
    new_id("ses")
}

pub fn new_task_id() -> TaskId {
    new_id("task")
}

pub fn new_message_id() -> MessageId {
    new_id("msg")
}

pub fn new_confirmation_id() -> ConfirmationId {
    new_id("cnf")
}

/// Stable reference to a model at a provider. Serializes as "provider/model".
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        let value = value.trim();
        let (provider, model) = value
            .split_once('/')
            .ok_or_else(|| format!("invalid model reference '{value}': expected provider/model"))?;
        if provider.is_empty() || model.is_empty() {
            return Err(format!(
                "invalid model reference '{value}': empty provider or model"
            ));
        }
        Ok(Self::new(provider, model))
    }
}

impl std::fmt::Display for ModelRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.provider, self.model)
    }
}

impl TryFrom<String> for ModelRef {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ModelRef> for String {
    fn from(value: ModelRef) -> Self {
        value.to_string()
    }
}
