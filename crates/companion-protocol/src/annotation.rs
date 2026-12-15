use serde::{Deserialize, Serialize};

/// A point in physical virtual-screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnnotationPoint {
    pub x: f64,
    pub y: f64,
}

impl AnnotationPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// One non-destructive drawing on the transparent screen overlay: highlight,
/// arrow, freehand ink, label or speech bubble. Rendered by the Live HUD
/// windows above normal applications; it never modifies the user's apps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenAnnotation {
    pub id: String,
    /// box | highlight | circle | ellipse | line | arrow | stroke | pen |
    /// marker | label | card | text
    pub shape: String,
    /// Physical pixels. box/highlight/ellipse: [top-left, bottom-right];
    /// circle: [center] + radius; line/arrow: [start, end];
    /// stroke/pen/marker: polyline; label/card/text: [anchor] or empty.
    #[serde(default)]
    pub points: Vec<AnnotationPoint>,
    #[serde(default)]
    pub radius: Option<f64>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub stroke_width: Option<f64>,
    /// When true the drawing stays until cleared/erased; otherwise it fades.
    #[serde(default)]
    pub keep: bool,
    #[serde(default)]
    pub created_at_unix_ms: u64,
}
