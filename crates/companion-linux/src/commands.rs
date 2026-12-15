//! Pure argument builders for the external Linux desktop tools.
//!
//! These functions never execute anything; the backend runs the resulting
//! commands only after checking the platform, session type and tool presence.

use companion_protocol::{MouseButton, Rect};

/// X11 mouse button numbers used by xdotool.
pub fn xdotool_button(button: MouseButton) -> u32 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
    }
}

/// ydotool uses Linux input event button codes.
pub fn ydotool_button(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "0xC0",
        MouseButton::Right => "0xC1",
        MouseButton::Middle => "0xC2",
    }
}

pub fn xdotool_move_args(x: i32, y: i32) -> Vec<String> {
    vec!["mousemove".to_string(), x.to_string(), y.to_string()]
}

pub fn xdotool_click_args(x: i32, y: i32, button: MouseButton, count: u32) -> Vec<String> {
    let count = count.clamp(1, 10);
    vec![
        "mousemove".to_string(),
        x.to_string(),
        y.to_string(),
        "click".to_string(),
        "--repeat".to_string(),
        count.to_string(),
        xdotool_button(button).to_string(),
    ]
}

pub fn xdotool_type_args(text: &str) -> Vec<String> {
    vec!["type".to_string(), "--".to_string(), text.to_string()]
}

/// Normalise a key combination to xdotool keysym syntax.
pub fn normalize_xdotool_combo(combo: &str) -> String {
    combo
        .split('+')
        .map(|part| {
            let lower = part.trim().to_lowercase();
            match lower.as_str() {
                "" => String::new(),
                "cmd" | "command" | "meta" | "win" | "super" => "super".to_string(),
                "control" => "ctrl".to_string(),
                "option" => "alt".to_string(),
                "enter" | "return" => "Return".to_string(),
                "esc" | "escape" => "Escape".to_string(),
                "tab" => "Tab".to_string(),
                "space" => "space".to_string(),
                "backspace" => "BackSpace".to_string(),
                "delete" => "Delete".to_string(),
                "up" => "Up".to_string(),
                "down" => "Down".to_string(),
                "left" => "Left".to_string(),
                "right" => "Right".to_string(),
                "pageup" => "Prior".to_string(),
                "pagedown" => "Next".to_string(),
                other => other.to_string(),
            }
        })
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("+")
}

pub fn xdotool_key_args(keys: &[String]) -> Vec<String> {
    let mut args = vec!["key".to_string(), "--".to_string()];
    args.extend(keys.iter().map(|key| normalize_xdotool_combo(key)));
    args
}

pub fn xdotool_drag_args(from_x: i32, from_y: i32, to_x: i32, to_y: i32) -> Vec<String> {
    vec![
        "mousemove".to_string(),
        from_x.to_string(),
        from_y.to_string(),
        "mousedown".to_string(),
        "1".to_string(),
        "mousemove".to_string(),
        to_x.to_string(),
        to_y.to_string(),
        "mouseup".to_string(),
        "1".to_string(),
    ]
}

fn scroll_steps(delta: i32) -> usize {
    if delta == 0 {
        0
    } else {
        ((delta.unsigned_abs() / 120).clamp(1, 20)) as usize
    }
}

/// X11 wheel buttons: 4/5 vertical, 6/7 horizontal. Positive deltas scroll
/// down/right, matching the usual screen coordinate convention.
pub fn scroll_button_sequence(delta_x: i32, delta_y: i32) -> Vec<u32> {
    let mut buttons = Vec::new();
    let vertical_button = if delta_y >= 0 { 5 } else { 4 };
    let horizontal_button = if delta_x >= 0 { 7 } else { 6 };
    buttons.extend(std::iter::repeat_n(vertical_button, scroll_steps(delta_y)));
    buttons.extend(std::iter::repeat_n(
        horizontal_button,
        scroll_steps(delta_x),
    ));
    buttons
}

pub fn xdotool_scroll_args(delta_x: i32, delta_y: i32) -> Vec<String> {
    let mut args = Vec::new();
    for button in scroll_button_sequence(delta_x, delta_y) {
        args.push("click".to_string());
        args.push(button.to_string());
    }
    args
}

pub fn ydotool_move_args(x: i32, y: i32) -> Vec<String> {
    vec![
        "mousemove".to_string(),
        "--absolute".to_string(),
        "-x".to_string(),
        x.to_string(),
        "-y".to_string(),
        y.to_string(),
    ]
}

pub fn ydotool_click_args(button: MouseButton) -> Vec<String> {
    vec!["click".to_string(), ydotool_button(button).to_string()]
}

pub fn wtype_text_args(text: &str) -> Vec<String> {
    vec!["--".to_string(), text.to_string()]
}

fn normalize_wtype_modifier(modifier: &str) -> Result<String, String> {
    match modifier.trim().to_lowercase().as_str() {
        "ctrl" | "control" => Ok("ctrl".to_string()),
        "alt" | "option" => Ok("alt".to_string()),
        "shift" => Ok("shift".to_string()),
        "cmd" | "command" | "meta" | "win" | "super" => Ok("logo".to_string()),
        other => Err(format!("wtype does not support modifier {other:?}")),
    }
}

fn normalize_wtype_key(key: &str) -> String {
    let lower = key.trim().to_lowercase();
    match lower.as_str() {
        "enter" | "return" => "Return".to_string(),
        "tab" => "Tab".to_string(),
        "esc" | "escape" => "Escape".to_string(),
        "space" => "space".to_string(),
        "backspace" => "BackSpace".to_string(),
        "delete" => "Delete".to_string(),
        "up" => "Up".to_string(),
        "down" => "Down".to_string(),
        "left" => "Left".to_string(),
        "right" => "Right".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" => "Prior".to_string(),
        "pagedown" => "Next".to_string(),
        other => {
            if other.len() >= 2
                && other.starts_with('f')
                && other[1..].chars().all(|c| c.is_ascii_digit())
            {
                other.to_uppercase()
            } else {
                other.to_string()
            }
        }
    }
}

/// Build `wtype` arguments for press-combinations such as `ctrl+shift+t`.
pub fn wtype_key_args(keys: &[String]) -> Result<Vec<String>, String> {
    if keys.is_empty() {
        return Err("keys must not be empty".to_string());
    }
    let mut args = Vec::new();
    for combo in keys {
        let parts: Vec<&str> = combo
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        let Some((key, modifiers)) = parts.split_last() else {
            return Err(format!("invalid key combination {combo:?}"));
        };
        let mut normalised = Vec::new();
        for modifier in modifiers {
            normalised.push(normalize_wtype_modifier(modifier)?);
        }
        for modifier in &normalised {
            args.push("-M".to_string());
            args.push(modifier.clone());
        }
        args.push("-k".to_string());
        args.push(normalize_wtype_key(key));
        for modifier in normalised.iter().rev() {
            args.push("-m".to_string());
            args.push(modifier.clone());
        }
    }
    Ok(args)
}

/// `grim -g "x,y WxH" -` (or full screen when no region is given).
pub fn grim_args(region: Option<Rect>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(region) = region {
        args.push("-g".to_string());
        args.push(format!(
            "{},{} {}x{}",
            region.x, region.y, region.width, region.height
        ));
    }
    args.push("-".to_string());
    args
}

pub fn import_args(window_id: Option<u64>, region: Option<Rect>, path: &str) -> Vec<String> {
    let mut args = Vec::new();
    match window_id {
        Some(window_id) => {
            args.push("-window".to_string());
            args.push(format!("0x{window_id:x}"));
        }
        None => {
            args.push("-window".to_string());
            args.push("root".to_string());
            if let Some(region) = region {
                args.push("-crop".to_string());
                args.push(format!(
                    "{}x{}+{}+{}",
                    region.width, region.height, region.x, region.y
                ));
            }
        }
    }
    args.push(path.to_string());
    args
}

pub fn scrot_args(region: Option<Rect>, path: &str) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(region) = region {
        args.push("-a".to_string());
        args.push(format!(
            "{},{},{},{}",
            region.x, region.y, region.width, region.height
        ));
    }
    args.push(path.to_string());
    args
}

pub fn gnome_screenshot_args(path: &str) -> Vec<String> {
    vec!["-f".to_string(), path.to_string()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_codes_are_mapped() {
        assert_eq!(xdotool_button(MouseButton::Left), 1);
        assert_eq!(xdotool_button(MouseButton::Middle), 2);
        assert_eq!(xdotool_button(MouseButton::Right), 3);
        assert_eq!(ydotool_button(MouseButton::Left), "0xC0");
        assert_eq!(ydotool_button(MouseButton::Right), "0xC1");
        assert_eq!(ydotool_button(MouseButton::Middle), "0xC2");
    }

    #[test]
    fn xdotool_arguments_are_built() {
        assert_eq!(xdotool_move_args(5, 6), vec!["mousemove", "5", "6"]);
        assert_eq!(
            xdotool_click_args(5, 6, MouseButton::Left, 2),
            vec!["mousemove", "5", "6", "click", "--repeat", "2", "1"]
        );
        assert_eq!(
            xdotool_click_args(5, 6, MouseButton::Right, 0),
            vec!["mousemove", "5", "6", "click", "--repeat", "1", "3"]
        );
        assert_eq!(xdotool_type_args("hello"), vec!["type", "--", "hello"]);
        assert_eq!(
            xdotool_drag_args(1, 2, 3, 4),
            vec![
                "mousemove",
                "1",
                "2",
                "mousedown",
                "1",
                "mousemove",
                "3",
                "4",
                "mouseup",
                "1"
            ]
        );
    }

    #[test]
    fn key_names_are_normalised() {
        assert_eq!(normalize_xdotool_combo("Cmd+Shift+T"), "super+shift+t");
        assert_eq!(normalize_xdotool_combo("ctrl+enter"), "ctrl+Return");
        assert_eq!(normalize_xdotool_combo("Alt+F4"), "alt+f4");
        assert_eq!(
            xdotool_key_args(&["ctrl+c".to_string(), "Escape".to_string()]),
            vec!["key", "--", "ctrl+c", "Escape"]
        );

        assert_eq!(
            wtype_key_args(&["ctrl+shift+t".to_string()]).unwrap(),
            vec!["-M", "ctrl", "-M", "shift", "-k", "t", "-m", "shift", "-m", "ctrl"]
        );
        assert_eq!(
            wtype_key_args(&["super+Return".to_string()]).unwrap(),
            vec!["-M", "logo", "-k", "Return", "-m", "logo"]
        );
        assert!(wtype_key_args(&[]).is_err());
        assert!(wtype_key_args(&["hyper+t".to_string()]).is_err());
    }

    #[test]
    fn scroll_sequences_are_bounded() {
        assert_eq!(scroll_button_sequence(0, 0), Vec::<u32>::new());
        assert_eq!(scroll_button_sequence(0, 120), vec![5]);
        assert_eq!(scroll_button_sequence(0, 240), vec![5, 5]);
        assert_eq!(scroll_button_sequence(0, -120), vec![4]);
        assert_eq!(scroll_button_sequence(120, 0), vec![7]);
        assert_eq!(scroll_button_sequence(-120, 0), vec![6]);
        assert_eq!(scroll_button_sequence(0, 100_000).len(), 20);
        assert_eq!(
            xdotool_scroll_args(0, 240),
            vec!["click", "5", "click", "5"]
        );
    }

    #[test]
    fn ydotool_and_wtype_arguments_are_built() {
        assert_eq!(
            ydotool_move_args(10, 20),
            vec!["mousemove", "--absolute", "-x", "10", "-y", "20"]
        );
        assert_eq!(ydotool_click_args(MouseButton::Left), vec!["click", "0xC0"]);
        assert_eq!(wtype_text_args("hello"), vec!["--", "hello"]);
    }

    #[test]
    fn capture_arguments_are_built() {
        assert_eq!(grim_args(None), vec!["-"]);
        assert_eq!(
            grim_args(Some(Rect::new(10, 20, 300, 200))),
            vec!["-g", "10,20 300x200", "-"]
        );

        assert_eq!(
            import_args(None, None, "/tmp/a.png"),
            vec!["-window", "root", "/tmp/a.png"]
        );
        assert_eq!(
            import_args(None, Some(Rect::new(10, 20, 300, 200)), "/tmp/a.png"),
            vec!["-window", "root", "-crop", "300x200+10+20", "/tmp/a.png"]
        );
        assert_eq!(
            import_args(Some(0x4600007), Some(Rect::new(1, 2, 3, 4)), "/tmp/a.png"),
            vec!["-window", "0x4600007", "/tmp/a.png"]
        );

        assert_eq!(
            scrot_args(Some(Rect::new(1, 2, 3, 4)), "/tmp/a.png"),
            vec!["-a", "1,2,3,4", "/tmp/a.png"]
        );
        assert_eq!(scrot_args(None, "/tmp/a.png"), vec!["/tmp/a.png"]);
        assert_eq!(
            gnome_screenshot_args("/tmp/a.png"),
            vec!["-f", "/tmp/a.png"]
        );
    }
}
