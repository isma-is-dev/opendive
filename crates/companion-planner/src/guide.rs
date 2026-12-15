//! Guide Mode geometry: turns semantic targets into screen annotations and
//! keeps them attached to elements when windows move, DPI or monitor layout
//! changes, or the UI updates.

use companion_protocol::{AxTree, GuideSession, GuideShape, GuideStep, MonitorInfo, Rect};

/// What a guide step points at.
#[derive(Debug, Clone, PartialEq)]
pub enum GuideTarget {
    /// Accessibility element identified by runtime id; its rectangle is taken
    /// from the tree and re-resolved on every UI change.
    Element { runtime_id: String },
    /// Explicit screen rectangle (physical pixels).
    Rect(Rect),
}

/// Declarative guide step before resolution against a live accessibility tree.
#[derive(Debug, Clone, PartialEq)]
pub struct GuideStepSpec {
    pub text: String,
    pub shape: GuideShape,
    pub target: GuideTarget,
}

/// Resolves annotations to monitor/rect coordinates and keeps them fresh.
pub struct GuideEngine {
    monitors: Vec<MonitorInfo>,
}

impl GuideEngine {
    pub fn new(monitors: Vec<MonitorInfo>) -> Self {
        Self { monitors }
    }

    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }

    /// Recompute monitor list (e.g. when displays change).
    pub fn set_monitors(&mut self, monitors: Vec<MonitorInfo>) {
        self.monitors = monitors;
    }

    /// Find the monitor containing the centre of `rect`, falling back to the
    /// monitor with the largest overlap, then to the primary monitor.
    pub fn monitor_for_rect(&self, rect: Rect) -> Option<u32> {
        if self.monitors.is_empty() {
            return None;
        }
        let (cx, cy) = rect.center();
        if let Some(m) = self.monitors.iter().find(|m| m.bounds.contains(cx, cy)) {
            return Some(m.id);
        }
        let mut best: Option<(u32, i64)> = None;
        for m in &self.monitors {
            let overlap = intersection_area(rect, m.bounds);
            if overlap > 0 && best.map(|(_, area)| overlap > area).unwrap_or(true) {
                best = Some((m.id, overlap));
            }
        }
        if let Some((id, _)) = best {
            return Some(id);
        }
        self.monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| self.monitors.first())
            .map(|m| m.id)
    }

    /// Clamp a rectangle to the bounds of its monitor so annotations never
    /// spill onto another display or off-screen.
    pub fn clamp_to_monitor(&self, rect: Rect, monitor_id: Option<u32>) -> Rect {
        let monitor = monitor_id
            .and_then(|id| self.monitors.iter().find(|m| m.id == id))
            .or_else(|| {
                self.monitor_for_rect(rect)
                    .and_then(|id| self.monitors.iter().find(|m| m.id == id))
            });
        let Some(m) = monitor else {
            return rect;
        };
        let bounds = m.bounds;
        let x1 = rect.x.max(bounds.x);
        let y1 = rect.y.max(bounds.y);
        let x2 = (rect.x + rect.width).min(bounds.x + bounds.width);
        let y2 = (rect.y + rect.height).min(bounds.y + bounds.height);
        if x2 <= x1 || y2 <= y1 {
            return rect;
        }
        Rect::new(x1, y1, x2 - x1, y2 - y1)
    }

    /// Resolve declarative specs against an accessibility tree (when targets
    /// are elements). Unresolved elements produce a stale step with an empty
    /// rectangle instead of guessing a position.
    pub fn resolve_steps(
        &self,
        specs: &[GuideStepSpec],
        tree: Option<&AxTree>,
        window_id: Option<u64>,
    ) -> Vec<GuideStep> {
        let mut steps = Vec::new();
        for (index, spec) in specs.iter().enumerate() {
            match &spec.target {
                GuideTarget::Rect(rect) => {
                    let monitor_id = self.monitor_for_rect(*rect);
                    let clamped = self.clamp_to_monitor(*rect, monitor_id);
                    steps.push(GuideStep {
                        index: index as u32,
                        text: spec.text.clone(),
                        shape: spec.shape,
                        rect: clamped,
                        monitor_id,
                        window_id,
                        runtime_id: None,
                        completed: false,
                        stale: false,
                    });
                }
                GuideTarget::Element { runtime_id } => {
                    let node =
                        tree.and_then(|t| t.nodes.iter().find(|n| &n.runtime_id == runtime_id));
                    match node.and_then(|n| n.bounds.map(|b| (b, n.offscreen))) {
                        Some((rect, false)) => {
                            let monitor_id = self.monitor_for_rect(rect);
                            let clamped = self.clamp_to_monitor(rect, monitor_id);
                            steps.push(GuideStep {
                                index: index as u32,
                                text: spec.text.clone(),
                                shape: spec.shape,
                                rect: clamped,
                                monitor_id,
                                window_id: tree.and_then(|t| t.window_id).or(window_id),
                                runtime_id: Some(runtime_id.clone()),
                                completed: false,
                                stale: false,
                            });
                        }
                        _ => steps.push(GuideStep {
                            index: index as u32,
                            text: spec.text.clone(),
                            shape: spec.shape,
                            rect: Rect::default(),
                            monitor_id: None,
                            window_id,
                            runtime_id: Some(runtime_id.clone()),
                            completed: false,
                            stale: true,
                        }),
                    }
                }
            }
        }
        steps
    }

    /// Create a guide session from specs and a tree.
    pub fn create_session(
        &self,
        id: impl Into<String>,
        instruction: impl Into<String>,
        specs: &[GuideStepSpec],
        tree: Option<&AxTree>,
        window_id: Option<u64>,
        now_unix_ms: u64,
    ) -> GuideSession {
        let steps = self.resolve_steps(specs, tree, window_id);
        let active = !steps.is_empty();
        GuideSession {
            id: id.into(),
            instruction: instruction.into(),
            steps,
            current_step: 0,
            active,
            updated_at_unix_ms: now_unix_ms,
        }
    }

    /// Rebind an existing guide to a fresh accessibility tree after the UI,
    /// window or monitor layout changed. Element-anchored steps follow their
    /// element; missing/offscreen elements are marked stale; rects are clamped
    /// to the current monitor geometry.
    pub fn rebind(
        &self,
        guide: &GuideSession,
        tree: Option<&AxTree>,
        monitors: Option<&[MonitorInfo]>,
        now_unix_ms: u64,
    ) -> GuideSession {
        let engine = match monitors {
            Some(m) => GuideEngine {
                monitors: m.to_vec(),
            },
            None => GuideEngine {
                monitors: self.monitors.clone(),
            },
        };
        let mut updated = guide.clone();
        updated.updated_at_unix_ms = now_unix_ms;
        for step in &mut updated.steps {
            let Some(runtime_id) = &step.runtime_id else {
                // Static rectangle: keep it clamped to its (possibly new) monitor.
                let monitor_id = engine.monitor_for_rect(step.rect);
                step.monitor_id = monitor_id;
                step.rect = engine.clamp_to_monitor(step.rect, monitor_id);
                continue;
            };
            let node = tree.and_then(|t| t.nodes.iter().find(|n| &n.runtime_id == runtime_id));
            match node.and_then(|n| n.bounds.map(|b| (b, n.offscreen))) {
                Some((rect, false)) => {
                    let monitor_id = engine.monitor_for_rect(rect);
                    step.rect = engine.clamp_to_monitor(rect, monitor_id);
                    step.monitor_id = monitor_id;
                    step.window_id = tree.and_then(|t| t.window_id).or(step.window_id);
                    step.stale = false;
                }
                _ => {
                    // Keep the last known rectangle but mark the annotation stale
                    // so the UI can hide or dim it and ask for a refresh.
                    step.stale = true;
                }
            }
        }
        updated
    }

    /// Mark the current step as completed and advance. Returns true while the
    /// guide remains active.
    pub fn advance(&self, guide: &mut GuideSession) -> bool {
        if let Some(step) = guide.steps.get_mut(guide.current_step as usize) {
            step.completed = true;
        }
        let next = guide.steps.iter().position(|s| !s.completed);
        match next {
            Some(index) => {
                guide.current_step = index as u32;
                guide.active = true;
            }
            None => {
                guide.current_step = guide.steps.len().saturating_sub(1) as u32;
                guide.active = false;
            }
        }
        guide.active
    }
}

fn intersection_area(a: Rect, b: Rect) -> i64 {
    let x1 = a.x.max(b.x) as i64;
    let y1 = a.y.max(b.y) as i64;
    let x2 = (a.x as i64 + a.width as i64).min(b.x as i64 + b.width as i64);
    let y2 = (a.y as i64 + a.height as i64).min(b.y as i64 + b.height as i64);
    if x2 <= x1 || y2 <= y1 {
        0
    } else {
        (x2 - x1) * (y2 - y1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::AxNode;

    fn monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                id: 1,
                name: "Left".into(),
                bounds: Rect::new(0, 0, 1920, 1080),
                work_area: Rect::new(0, 0, 1920, 1040),
                scale_factor: 1.0,
                is_primary: true,
            },
            MonitorInfo {
                id: 2,
                name: "Right 4K".into(),
                bounds: Rect::new(1920, 0, 3840, 2160),
                work_area: Rect::new(1920, 0, 3840, 2120),
                scale_factor: 2.0,
                is_primary: false,
            },
        ]
    }

    fn tree(button_at: Rect, button_offscreen: bool) -> AxTree {
        AxTree {
            window_id: Some(77),
            title: "Settings".into(),
            nodes: vec![
                AxNode {
                    runtime_id: "1,1".into(),
                    role: "Window".into(),
                    name: "Settings".into(),
                    value: None,
                    description: None,
                    automation_id: None,
                    class_name: None,
                    bounds: Some(Rect::new(100, 100, 1200, 800)),
                    enabled: true,
                    focused: true,
                    offscreen: false,
                    depth: 0,
                    patterns: vec![],
                },
                AxNode {
                    runtime_id: "1,2".into(),
                    role: "Button".into(),
                    name: "Save".into(),
                    value: None,
                    description: None,
                    automation_id: Some("save".into()),
                    class_name: None,
                    bounds: Some(button_at),
                    enabled: true,
                    focused: false,
                    offscreen: button_offscreen,
                    depth: 1,
                    patterns: vec!["invoke".into()],
                },
            ],
            truncated: false,
            captured_at_unix_ms: 1,
        }
    }

    #[test]
    fn resolves_element_targets_and_uses_window_from_tree() {
        let engine = GuideEngine::new(monitors());
        let specs = vec![
            GuideStepSpec {
                text: "Click Save".into(),
                shape: GuideShape::Highlight,
                target: GuideTarget::Element {
                    runtime_id: "1,2".into(),
                },
            },
            GuideStepSpec {
                text: "Or use the menu".into(),
                shape: GuideShape::Arrow,
                target: GuideTarget::Element {
                    runtime_id: "9,9".into(),
                },
            },
        ];
        let session = engine.create_session(
            "g1",
            "How do I save?",
            &specs,
            Some(&tree(Rect::new(200, 300, 80, 30), false)),
            None,
            1000,
        );
        assert_eq!(session.steps.len(), 2);
        assert_eq!(session.steps[0].rect, Rect::new(200, 300, 80, 30));
        assert_eq!(session.steps[0].window_id, Some(77));
        assert_eq!(session.steps[0].monitor_id, Some(1));
        assert!(!session.steps[0].stale);
        assert!(session.steps[1].stale);
        assert_eq!(session.steps[1].rect, Rect::default());
        assert_eq!(session.current_step, 0);
        assert!(session.active);
    }

    #[test]
    fn rebind_follows_moved_window_and_element_changes() {
        let engine = GuideEngine::new(monitors());
        let specs = vec![
            GuideStepSpec {
                text: "Click Save".into(),
                shape: GuideShape::Highlight,
                target: GuideTarget::Element {
                    runtime_id: "1,2".into(),
                },
            },
            GuideStepSpec {
                text: "Second monitor".into(),
                shape: GuideShape::Circle,
                target: GuideTarget::Rect(Rect::new(2000, 100, 200, 100)),
            },
        ];
        let mut session = engine.create_session(
            "g1",
            "Save",
            &specs,
            Some(&tree(Rect::new(200, 300, 80, 30), false)),
            Some(77),
            1000,
        );
        assert_eq!(session.steps[1].monitor_id, Some(2));
        // Window moved to the second monitor and button moved with it.
        let moved = tree(Rect::new(2400, 500, 80, 30), false);
        session = engine.rebind(&session, Some(&moved), None, 2000);
        assert_eq!(session.steps[0].rect, Rect::new(2400, 500, 80, 30));
        assert_eq!(session.steps[0].monitor_id, Some(2));
        assert_eq!(session.updated_at_unix_ms, 2000);
        // Button disappears: annotation becomes stale but keeps last position.
        let gone = tree(Rect::new(0, 0, 0, 0), true);
        session = engine.rebind(&session, Some(&gone), None, 3000);
        assert!(session.steps[0].stale);
        assert_eq!(session.steps[0].rect, Rect::new(2400, 500, 80, 30));
    }

    #[test]
    fn rebind_handles_resolution_and_monitor_layout_changes() {
        let engine = GuideEngine::new(monitors());
        let specs = vec![GuideStepSpec {
            text: "Area".into(),
            shape: GuideShape::DimOutside,
            target: GuideTarget::Rect(Rect::new(2500, 1500, 300, 300)),
        }];
        let mut session = engine.create_session("g1", "Look here", &specs, None, None, 1);
        assert_eq!(session.steps[0].monitor_id, Some(2));
        // Monitor 2 removed and layout shrinks to a single 1366x768 screen.
        let new_monitors = vec![MonitorInfo {
            id: 1,
            name: "Laptop".into(),
            bounds: Rect::new(0, 0, 1366, 768),
            work_area: Rect::new(0, 0, 1366, 728),
            scale_factor: 1.25,
            is_primary: true,
        }];
        session = engine.rebind(&session, None, Some(&new_monitors), 5000);
        let step = &session.steps[0];
        assert_eq!(step.monitor_id, Some(1));
        // Clamped to the only remaining monitor: fully off-screen rect keeps
        // its last position rather than being stretched to the whole monitor.
        assert_eq!(step.rect, Rect::new(2500, 1500, 300, 300));
    }

    #[test]
    fn clamp_keeps_partially_visible_annotations_inside_monitor() {
        let engine = GuideEngine::new(monitors());
        let clamped = engine.clamp_to_monitor(Rect::new(1800, 1000, 400, 200), Some(1));
        assert_eq!(clamped, Rect::new(1800, 1000, 120, 80));
    }

    #[test]
    fn advance_marks_steps_completed_and_deactivates_at_end() {
        let engine = GuideEngine::new(monitors());
        let specs = vec![
            GuideStepSpec {
                text: "One".into(),
                shape: GuideShape::Highlight,
                target: GuideTarget::Rect(Rect::new(0, 0, 10, 10)),
            },
            GuideStepSpec {
                text: "Two".into(),
                shape: GuideShape::Highlight,
                target: GuideTarget::Rect(Rect::new(0, 0, 10, 10)),
            },
        ];
        let mut session = engine.create_session("g", "x", &specs, None, None, 1);
        assert!(engine.advance(&mut session));
        assert!(session.steps[0].completed);
        assert_eq!(session.current_step, 1);
        assert!(!engine.advance(&mut session));
        assert!(!session.active);
        assert!(session.steps.iter().all(|s| s.completed));
    }
}
