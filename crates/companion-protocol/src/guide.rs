use serde::{Deserialize, Serialize};

use crate::platform::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuideShape {
    Highlight,
    Arrow,
    Circle,
    DimOutside,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideStep {
    pub index: u32,
    pub text: String,
    #[serde(default)]
    pub shape: GuideShape,
    /// Target rectangle in virtual-screen logical coordinates.
    pub rect: Rect,
    #[serde(default)]
    pub monitor_id: Option<u32>,
    #[serde(default)]
    pub window_id: Option<u64>,
    /// Runtime id of the accessibility element this annotation follows, if any.
    #[serde(default)]
    pub runtime_id: Option<String>,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideSession {
    pub id: String,
    pub instruction: String,
    pub steps: Vec<GuideStep>,
    pub current_step: u32,
    pub active: bool,
    pub updated_at_unix_ms: u64,
}

impl Default for GuideShape {
    fn default() -> Self {
        Self::Highlight
    }
}
