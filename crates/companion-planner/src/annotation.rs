//! Screen annotation specs and resolution into HUD wire annotations.
//!
//! The planner's `annotate` tool produces an [`AnnotationSpec`]; this module
//! turns it into a [`ScreenAnnotation`] in physical screen pixels (resolving
//! semantic element targets and optional 0..1000 relative coordinates).

use companion_protocol::{AnnotationPoint, Rect, ScreenAnnotation};

use crate::tools::AnnotationSpec;

#[derive(Debug, Clone, PartialEq)]
pub enum AnnotationCommand {
    Draw(ScreenAnnotation),
    Erase(String),
    ClearAll,
}

fn edge_point(rect: Rect, from: (f64, f64)) -> (f64, f64) {
    let cx = rect.x as f64 + rect.width as f64 / 2.0;
    let cy = rect.y as f64 + rect.height as f64 / 2.0;
    let dx = from.0 - cx;
    let dy = from.1 - cy;
    if dx == 0.0 && dy == 0.0 {
        return (cx, cy);
    }
    let hw = (rect.width as f64 / 2.0 + 6.0).max(1.0);
    let hh = (rect.height as f64 / 2.0 + 6.0).max(1.0);
    let tx = if dx == 0.0 {
        f64::INFINITY
    } else {
        hw / dx.abs()
    };
    let ty = if dy == 0.0 {
        f64::INFINITY
    } else {
        hh / dy.abs()
    };
    let t = tx.min(ty).min(1.0);
    (cx + dx * t, cy + dy * t)
}

fn arrow_to_rect(rect: Rect) -> ((f64, f64), (f64, f64)) {
    let rx = rect.x as f64;
    let ry = rect.y as f64;
    let rw = rect.width as f64;
    let rh = rect.height as f64;
    let start = if rx >= 110.0 {
        (rx - 90.0, ry + rh / 2.0 - 24.0)
    } else {
        (rx + rw + 90.0, ry + rh / 2.0 - 24.0)
    };
    (start, edge_point(rect, start))
}

fn map_point(
    spec: &AnnotationSpec,
    bounds: Option<Rect>,
    point: (f64, f64),
) -> Result<(f64, f64), String> {
    if !point.0.is_finite() || !point.1.is_finite() {
        return Err("annotation coordinates must be finite numbers".into());
    }
    if spec.relative {
        let b = bounds
            .ok_or_else(|| "relative=true requires an available primary monitor".to_string())?;
        let nx = (point.0 / 1000.0).clamp(-0.25, 1.25);
        let ny = (point.1 / 1000.0).clamp(-0.25, 1.25);
        Ok((
            b.x as f64 + nx * b.width as f64,
            b.y as f64 + ny * b.height as f64,
        ))
    } else {
        Ok(point)
    }
}

fn map_radius(spec: &AnnotationSpec, bounds: Option<Rect>, radius: f64) -> Result<f64, String> {
    if !radius.is_finite() || radius <= 0.0 {
        return Err("annotation radius must be a positive number".into());
    }
    if spec.relative {
        let b = bounds
            .ok_or_else(|| "relative=true requires an available primary monitor".to_string())?;
        let avg = (b.width as f64 + b.height as f64) / 2.0;
        Ok(radius * avg / 1000.0)
    } else {
        Ok(radius)
    }
}

/// Resolve a parsed annotation tool request. `target_rect` is the physical
/// bounds of the referenced accessibility element, if the model supplied one.
pub fn resolve_annotation(
    spec: &AnnotationSpec,
    id: String,
    created_at_unix_ms: u64,
    target_rect: Option<Rect>,
    relative_bounds: Option<Rect>,
) -> Result<AnnotationCommand, String> {
    let shape = spec.shape.as_str();
    if shape == "clear" {
        return Ok(AnnotationCommand::ClearAll);
    }
    if shape == "erase" {
        let Some(target_id) = spec.erase_id.as_deref().filter(|s| !s.is_empty()) else {
            return Ok(AnnotationCommand::ClearAll);
        };
        return Ok(AnnotationCommand::Erase(target_id.to_string()));
    }

    let has_target = target_rect.is_some();
    let mut points: Vec<(f64, f64)> = Vec::new();
    let mut radius: Option<f64> = None;

    match shape {
        "box" | "highlight" | "ellipse" => {
            if let Some(rect) = target_rect {
                points.push((rect.x as f64, rect.y as f64));
                points.push(((rect.x + rect.width) as f64, (rect.y + rect.height) as f64));
            } else {
                if spec.points.len() != 2 {
                    return Err(format!(
                        "shape '{shape}' requires x, y, width and height (or a target element)"
                    ));
                }
                let a = map_point(spec, relative_bounds, spec.points[0])?;
                let b = map_point(spec, relative_bounds, spec.points[1])?;
                let (x1, x2) = if a.0 <= b.0 { (a.0, b.0) } else { (b.0, a.0) };
                let (y1, y2) = if a.1 <= b.1 { (a.1, b.1) } else { (b.1, a.1) };
                if (x2 - x1).abs() < 2.0 || (y2 - y1).abs() < 2.0 {
                    return Err(format!(
                        "shape '{shape}' needs a non-empty width and height"
                    ));
                }
                points.push((x1, y1));
                points.push((x2, y2));
            }
        }
        "circle" => {
            if let Some(rect) = target_rect {
                let cx = rect.x as f64 + rect.width as f64 / 2.0;
                let cy = rect.y as f64 + rect.height as f64 / 2.0;
                let r = (rect.width as f64).hypot(rect.height as f64) / 2.0 + 4.0;
                points.push((cx, cy));
                radius = Some(r);
            } else {
                if spec.points.len() != 1 {
                    return Err("shape 'circle' requires x, y and radius".into());
                }
                let p = map_point(spec, relative_bounds, spec.points[0])?;
                let r = map_radius(
                    spec,
                    relative_bounds,
                    spec.radius
                        .ok_or_else(|| "shape 'circle' requires radius".to_string())?,
                )?;
                points.push(p);
                radius = Some(r);
            }
        }
        "line" | "arrow" => {
            if let Some(rect) = target_rect {
                if shape == "arrow" {
                    let (a, b) = arrow_to_rect(rect);
                    points.push(a);
                    points.push(b);
                } else {
                    return Err(
                        "shape 'line' needs x1,y1,x2,y2; use 'box' or 'arrow' to target an element"
                            .into(),
                    );
                }
            } else {
                if spec.points.len() != 2 {
                    return Err(format!("shape '{shape}' requires x1, y1, x2 and y2"));
                }
                let a = map_point(spec, relative_bounds, spec.points[0])?;
                let b = map_point(spec, relative_bounds, spec.points[1])?;
                if (a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0 {
                    return Err(format!("shape '{shape}' points are identical"));
                }
                points.push(a);
                points.push(b);
            }
        }
        "stroke" | "pen" | "marker" => {
            if has_target {
                return Err(format!(
                    "shape '{shape}' needs explicit points, not a target element"
                ));
            }
            if spec.points.len() < 2 {
                return Err(format!("shape '{shape}' needs at least two points"));
            }
            for p in &spec.points {
                points.push(map_point(spec, relative_bounds, *p)?);
            }
        }
        "label" | "card" | "text" => {
            if let Some(rect) = target_rect {
                let anchor = match shape {
                    "card" => (rect.x as f64 + rect.width as f64 + 12.0, rect.y as f64),
                    "text" => (
                        rect.x as f64 + rect.width as f64 + 12.0,
                        rect.y as f64 + rect.height as f64 / 2.0,
                    ),
                    _ => (
                        rect.x as f64 + rect.width as f64 / 2.0,
                        rect.y as f64 + rect.height as f64 + 8.0,
                    ),
                };
                points.push(anchor);
            } else if let Some(p) = spec.points.first() {
                points.push(map_point(spec, relative_bounds, *p)?);
            }
            let text = spec
                .text
                .as_deref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("shape '{shape}' requires non-empty text"))?;
            let limit = match shape {
                "card" => 600,
                "text" => 240,
                _ => 160,
            };
            if text.chars().count() > limit {
                return Err(format!(
                    "shape '{shape}' text is longer than {limit} characters"
                ));
            }
        }
        other => return Err(format!("unknown annotation shape '{other}'")),
    }

    if points.is_empty() {
        return Err("annotation has no position".into());
    }
    Ok(AnnotationCommand::Draw(ScreenAnnotation {
        id,
        shape: shape.to_string(),
        points: points
            .into_iter()
            .map(|(x, y)| AnnotationPoint::new(x, y))
            .collect(),
        radius,
        text: spec.text.clone(),
        label: spec.label.clone(),
        color: spec.color.clone(),
        stroke_width: spec.stroke_width,
        keep: spec.keep,
        created_at_unix_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(shape: &str) -> AnnotationSpec {
        AnnotationSpec {
            shape: shape.into(),
            points: vec![],
            radius: None,
            text: None,
            label: None,
            color: None,
            stroke_width: None,
            keep: false,
            relative: false,
            target: None,
            erase_id: None,
        }
    }

    #[test]
    fn box_from_element_target_uses_element_bounds() {
        let mut s = spec("highlight");
        s.target = Some((100, "42,11".into()));
        let cmd = resolve_annotation(&s, "a1".into(), 10, Some(Rect::new(820, 110, 60, 28)), None)
            .unwrap();
        let AnnotationCommand::Draw(a) = cmd else {
            panic!("expected draw")
        };
        assert_eq!(a.shape, "highlight");
        assert_eq!(a.points.len(), 2);
        assert_eq!((a.points[0].x, a.points[0].y), (820.0, 110.0));
        assert_eq!((a.points[1].x, a.points[1].y), (880.0, 138.0));
    }

    #[test]
    fn relative_sketch_maps_to_primary_monitor() {
        let mut s = spec("pen");
        s.relative = true;
        s.points = vec![(500.0, 500.0), (520.0, 480.0), (540.0, 520.0)];
        let cmd = resolve_annotation(&s, "a2".into(), 10, None, Some(Rect::new(0, 0, 2000, 1000)))
            .unwrap();
        let AnnotationCommand::Draw(a) = cmd else {
            panic!("expected draw")
        };
        assert_eq!(a.points[0], AnnotationPoint::new(1000.0, 500.0));
        assert_eq!(a.points[1], AnnotationPoint::new(1040.0, 480.0));
    }

    #[test]
    fn clear_and_erase_commands() {
        let mut s = spec("clear");
        assert_eq!(
            resolve_annotation(&s, "a".into(), 0, None, None).unwrap(),
            AnnotationCommand::ClearAll
        );
        s.shape = "erase".into();
        s.erase_id = Some("ann_1".into());
        assert_eq!(
            resolve_annotation(&s, "a".into(), 0, None, None).unwrap(),
            AnnotationCommand::Erase("ann_1".into())
        );
    }

    #[test]
    fn arrow_to_target_ends_at_element_edge() {
        let mut s = spec("arrow");
        s.target = Some((100, "42,11".into()));
        let cmd = resolve_annotation(&s, "a3".into(), 0, Some(Rect::new(400, 200, 100, 40)), None)
            .unwrap();
        let AnnotationCommand::Draw(a) = cmd else {
            panic!("expected draw")
        };
        assert_eq!(a.points.len(), 2);
        assert!(a.points[0].x < 400.0);
        assert!(a.points[1].x >= 390.0);
    }
}
