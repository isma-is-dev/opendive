//! Pure AppleScript builders and text parsers used by the macOS backend.
//!
//! Nothing in this module executes a process: it only assembles script source
//! and parses `osascript` / `system_profiler` output, which keeps it
//! unit-testable on every platform.

use std::path::Path;

use companion_platform::{PlatformError, PlatformResult};
use companion_protocol::{AxNode, MonitorInfo, ProcessInfo, Rect, WindowInfo};

/// Field separator emitted by the AppleScript snippets (ASCII unit separator).
pub const FIELD_SEP: char = '\u{1f}';
/// Record separator emitted by the AppleScript snippets (ASCII record separator).
pub const RECORD_SEP: char = '\u{1e}';

/// Quote a value for use inside an AppleScript string literal.
pub fn applescript_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// AppleScript that lists every visible process and its windows. Each record
/// is: pid, process name, window index (1-based), title, x, y, width, height,
/// minimized flag, frontmost flag.
pub fn windows_script() -> String {
    r#"
set fieldSep to ASCII character 31
set recSep to ASCII character 30
set output to ""
tell application "System Events"
    set processList to (every process whose visible is true)
    repeat with p in processList
        try
            set pname to name of p as text
            set ppid to unix id of p
            set frontFlag to 0
            if frontmost of p is true then set frontFlag to 1
            set windowList to every window of p
            set windowIndex to 0
            repeat with w in windowList
                set windowIndex to windowIndex + 1
                set wtitle to ""
                set wx to 0
                set wy to 0
                set ww to 0
                set wh to 0
                set miniFlag to 0
                try
                    set wtitle to name of w as text
                end try
                try
                    set pos to position of w
                    set sz to size of w
                    set wx to item 1 of pos
                    set wy to item 2 of pos
                    set ww to item 1 of sz
                    set wh to item 2 of sz
                end try
                try
                    if value of attribute "AXMinimized" of w is true then set miniFlag to 1
                end try
                set output to output & ppid & fieldSep & pname & fieldSep & windowIndex & fieldSep & wtitle & fieldSep & wx & fieldSep & wy & fieldSep & ww & fieldSep & wh & fieldSep & miniFlag & fieldSep & frontFlag & recSep
            end repeat
        end try
    end repeat
end tell
return output
"#
    .trim_start()
    .to_string()
}

fn parse_i32(text: &str) -> Option<i32> {
    text.trim().parse().ok()
}

/// Parse the delimited output of [`windows_script`].
pub fn parse_window_records(raw: &str) -> Vec<WindowInfo> {
    raw.split(RECORD_SEP)
        .filter_map(|record| {
            let record = record.trim_matches(|c: char| c == '\n' || c == '\r');
            if record.is_empty() {
                return None;
            }
            let fields: Vec<&str> = record.split(FIELD_SEP).collect();
            if fields.len() < 10 {
                return None;
            }
            let pid: u32 = fields[0].trim().parse().ok()?;
            let process_name = fields[1].trim();
            if process_name.is_empty() {
                return None;
            }
            let index: u32 = fields[2].trim().parse().ok()?;
            if index == 0 {
                return None;
            }
            let title = fields[3].to_string();
            let x = parse_i32(fields[4])?;
            let y = parse_i32(fields[5])?;
            let width = parse_i32(fields[6])?;
            let height = parse_i32(fields[7])?;
            Some(WindowInfo {
                id: encode_window_id(pid, index),
                title,
                class_name: process_name.to_string(),
                process_name: Some(process_name.to_string()),
                pid,
                bounds: Rect::new(x, y, width, height),
                monitor_id: None,
                is_foreground: fields[9].trim() == "1",
                minimized: fields[8].trim() == "1",
                is_cloaked: false,
            })
        })
        .collect()
}

/// AppleScript window ids are pid + 1-based window index encoded into a u64.
pub fn encode_window_id(pid: u32, index: u32) -> u64 {
    ((pid as u64) << 32) | index as u64
}

/// Inverse of [`encode_window_id`]; rejects ids without a window index.
pub fn decode_window_id(id: u64) -> Option<(u32, u32)> {
    let index = id as u32;
    if index == 0 {
        None
    } else {
        Some(((id >> 32) as u32, index))
    }
}

/// Activate an application by name.
pub fn activate_script(app: &str) -> String {
    format!("tell application {} to activate", applescript_quote(app))
}

/// Wrap statements in a `tell application "System Events"` block.
pub fn system_events_script(lines: &[String]) -> String {
    format!(
        "tell application \"System Events\"\n{}\nend tell",
        lines.join("\n")
    )
}

/// Move (and optionally resize) a window through System Events.
pub fn move_resize_script(
    app: &str,
    index: u32,
    x: i32,
    y: i32,
    width: Option<i32>,
    height: Option<i32>,
) -> PlatformResult<String> {
    if index == 0 {
        return Err(PlatformError::InvalidRequest(
            "window index must be >= 1".to_string(),
        ));
    }
    if width.is_some() != height.is_some() {
        return Err(PlatformError::InvalidRequest(
            "width and height must be provided together".to_string(),
        ));
    }
    if let Some(width) = width {
        if width <= 0 {
            return Err(PlatformError::InvalidRequest(
                "width must be greater than zero".to_string(),
            ));
        }
    }
    if let Some(height) = height {
        if height <= 0 {
            return Err(PlatformError::InvalidRequest(
                "height must be greater than zero".to_string(),
            ));
        }
    }
    let mut body = format!("set position to {{{x}, {y}}}");
    if let (Some(width), Some(height)) = (width, height) {
        body.push_str(&format!("\n      set size to {{{width}, {height}}}"));
    }
    let template = r#"tell application "System Events"
  tell process __APP__
    set frontmost to true
    tell window __INDEX__
      __BODY__
    end tell
  end tell
end tell"#;
    Ok(template
        .replace("__APP__", &applescript_quote(app))
        .replace("__INDEX__", &index.to_string())
        .replace("__BODY__", &body))
}

pub fn minimize_window_script(app: &str, index: u32) -> String {
    let template = r#"tell application "System Events"
  tell process __APP__
    set value of attribute "AXMinimized" of window __INDEX__ to true
  end tell
end tell"#;
    template
        .replace("__APP__", &applescript_quote(app))
        .replace("__INDEX__", &index.to_string())
}

pub fn maximize_window_script(app: &str, index: u32) -> String {
    let template = r#"tell application "Finder"
  set desktopBounds to bounds of window of desktop
end tell
set desktopWidth to item 3 of desktopBounds
set desktopHeight to item 4 of desktopBounds
tell application "System Events"
  tell process __APP__
    set frontmost to true
    tell window __INDEX__
      set position to {0, 0}
      set size to {desktopWidth, desktopHeight}
    end tell
  end tell
end tell"#;
    template
        .replace("__APP__", &applescript_quote(app))
        .replace("__INDEX__", &index.to_string())
}

pub fn close_window_script(app: &str, index: u32) -> String {
    let template = r#"tell application "System Events"
  tell process __APP__
    click (first button of window __INDEX__ whose subrole is "AXCloseButton")
  end tell
end tell"#;
    template
        .replace("__APP__", &applescript_quote(app))
        .replace("__INDEX__", &index.to_string())
}

/// Bounded breadth-first walk over System Events UI elements. Each record is:
/// path, role, name, description, position, size, depth.
pub fn ax_tree_script(app: &str, index: u32, max_depth: u32, max_nodes: u32) -> String {
    let template = r#"global nodeCount
set nodeCount to 0

on walkElement(elem, nodePath, depth, maxDepth, maxNodes, fieldSep, recSep)
    global nodeCount
    if nodeCount is greater than or equal to maxNodes then return ""
    if depth is greater than maxDepth then return ""
    set nodeCount to nodeCount + 1
    set roleText to ""
    set nameText to ""
    set descText to ""
    set posText to ""
    set sizeText to ""
    try
        set roleText to role of elem as text
    end try
    try
        set nameText to name of elem as text
    end try
    try
        set descText to description of elem as text
    end try
    try
        set p to position of elem
        set s to size of elem
        set posText to ((item 1 of p) as text) & "," & ((item 2 of p) as text)
        set sizeText to ((item 1 of s) as text) & "," & ((item 2 of s) as text)
    end try
    set output to nodePath & fieldSep & roleText & fieldSep & nameText & fieldSep & descText & fieldSep & posText & fieldSep & sizeText & fieldSep & (depth as text) & recSep
    try
        set kids to UI elements of elem
        set kidCount to count of kids
        repeat with kidIndex from 1 to kidCount
            if nodeCount is greater than or equal to maxNodes then exit repeat
            set output to output & my walkElement(item kidIndex of kids, nodePath & "." & (kidIndex as text), depth + 1, maxDepth, maxNodes, fieldSep, recSep)
        end repeat
    end try
    return output
end walkElement

set fieldSep to ASCII character 31
set recSep to ASCII character 30
tell application "System Events"
    tell process __APP__
        set output to my walkElement(window __INDEX__, "0", 0, __MAX_DEPTH__, __MAX_NODES__, fieldSep, recSep)
    end tell
end tell
return output"#;
    template
        .replace("__APP__", &applescript_quote(app))
        .replace("__INDEX__", &index.to_string())
        .replace("__MAX_DEPTH__", &max_depth.to_string())
        .replace("__MAX_NODES__", &max_nodes.to_string())
}

fn parse_pair(text: &str) -> Option<(i32, i32)> {
    let (a, b) = text.trim().split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// Parse the delimited output of [`ax_tree_script`].
pub fn parse_ax_records(raw: &str) -> Vec<AxNode> {
    raw.split(RECORD_SEP)
        .filter_map(|record| {
            let record = record.trim_matches(|c: char| c == '\n' || c == '\r');
            if record.is_empty() {
                return None;
            }
            let fields: Vec<&str> = record.split(FIELD_SEP).collect();
            if fields.len() < 7 {
                return None;
            }
            let runtime_id = fields[0].trim();
            if runtime_id.is_empty() {
                return None;
            }
            let role = {
                let role = fields[1].trim();
                if role.is_empty() {
                    "unknown".to_string()
                } else {
                    role.to_string()
                }
            };
            let name = fields[2].to_string();
            let description = {
                let description = fields[3].trim();
                if description.is_empty() {
                    None
                } else {
                    Some(description.to_string())
                }
            };
            let bounds = match (parse_pair(fields[4]), parse_pair(fields[5])) {
                (Some((x, y)), Some((width, height))) => Some(Rect::new(x, y, width, height)),
                _ => None,
            };
            let depth = fields[6].trim().parse::<u32>().unwrap_or(0);
            Some(AxNode {
                runtime_id: runtime_id.to_string(),
                role: role.clone(),
                name,
                value: None,
                description,
                automation_id: None,
                class_name: Some(role.clone()),
                bounds,
                enabled: true,
                focused: false,
                offscreen: false,
                depth,
                patterns: patterns_for_role(&role),
            })
        })
        .collect()
}

/// Conservative guesses about which AX actions a role supports.
pub fn patterns_for_role(role: &str) -> Vec<String> {
    // Roles arrive as e.g. "AXTextField" or "AXText Field"; compare without
    // spaces so both spellings match.
    let compact: String = role
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let mut patterns = vec!["focus".to_string()];
    if compact.contains("button")
        || compact.contains("link")
        || compact.contains("menuitem")
        || compact.contains("checkbox")
    {
        patterns.push("invoke".to_string());
    }
    if compact.contains("textfield")
        || compact.contains("textarea")
        || compact.contains("checkbox")
        || compact.contains("combobox")
        || compact.contains("slider")
    {
        patterns.push("value".to_string());
    }
    patterns
}

/// Build AppleScript statements that navigate from a window to the element
/// identified by a runtime id such as `0.2.1`.
pub fn element_navigation_lines(
    runtime_id: &str,
    app: &str,
    window_index: u32,
) -> PlatformResult<Vec<String>> {
    if window_index == 0 {
        return Err(PlatformError::InvalidRequest(
            "window index must be >= 1".to_string(),
        ));
    }
    let segments: Vec<&str> = runtime_id.split('.').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() || segments[0] != "0" {
        return Err(PlatformError::InvalidRequest(format!(
            "invalid runtime id {runtime_id:?}: expected a path starting at the window root (0)"
        )));
    }
    if segments.len() > 65 {
        return Err(PlatformError::InvalidRequest(
            "runtime id is too deep".to_string(),
        ));
    }
    let mut lines = vec![format!(
        "set target to window {window_index} of process {}",
        applescript_quote(app)
    )];
    for segment in &segments[1..] {
        let index: u32 = segment.parse().map_err(|_| {
            PlatformError::InvalidRequest(format!("invalid runtime id segment {segment:?}"))
        })?;
        if index == 0 {
            return Err(PlatformError::InvalidRequest(
                "UI element indices are 1-based".to_string(),
            ));
        }
        lines.push(format!("set target to UI element {index} of target"));
    }
    Ok(lines)
}

/// Parse a resolution such as `1440 x 900 @ 60.00Hz` or `2880x1800`.
pub fn parse_resolution(text: &str) -> Option<(i32, i32)> {
    let text = text.trim();
    if !text.chars().next()?.is_ascii_digit() {
        return None;
    }
    let x_pos = text.to_lowercase().find('x')?;
    let left = text[..x_pos].trim();
    let right: String = text[x_pos + 1..]
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let width: i32 = left.trim_end().parse().ok()?;
    let height: i32 = right.parse().ok()?;
    if width > 0 && height > 0 {
        Some((width, height))
    } else {
        None
    }
}

/// Parse `system_profiler SPDisplaysDataType -json` into monitor descriptors.
/// Returns an empty vector when nothing usable is present; the caller decides
/// whether to fall back to a synthetic monitor.
pub fn parse_displays_json(text: &str) -> Vec<MonitorInfo> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(displays) = value
        .get("SPDisplaysDataType")
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };
    let mut monitors = Vec::new();
    let mut x_cursor = 0i32;
    for display in displays {
        let gpu_name = display
            .get("_name")
            .and_then(|value| value.as_str())
            .unwrap_or("display");
        let mut entries: Vec<&serde_json::Value> = Vec::new();
        if let Some(ndrvs) = display
            .get("spdisplays_ndrvs")
            .and_then(|value| value.as_array())
        {
            entries.extend(ndrvs.iter());
        }
        if entries.is_empty() {
            entries.push(display);
        }
        for entry in entries {
            let name = entry
                .get("_name")
                .and_then(|value| value.as_str())
                .unwrap_or(gpu_name);
            let Some((width, height)) = entry
                .get("spdisplays_resolution")
                .and_then(|value| value.as_str())
                .and_then(parse_resolution)
            else {
                continue;
            };
            let scale = entry
                .get("spdisplays_pixels")
                .and_then(|value| value.as_str())
                .and_then(parse_resolution)
                .map(|(pixel_width, _)| {
                    if width > 0 {
                        (pixel_width as f64 / width as f64).max(1.0)
                    } else {
                        1.0
                    }
                })
                .unwrap_or(1.0);
            let primary = entry
                .get("spdisplays_main")
                .and_then(|value| value.as_str())
                .map(|value| value.eq_ignore_ascii_case("spdisplays_yes"))
                .unwrap_or(false);
            let bounds = Rect::new(x_cursor, 0, width, height);
            x_cursor += width;
            let id = monitors.len() as u32;
            monitors.push(MonitorInfo {
                id,
                name: name.to_string(),
                bounds,
                work_area: bounds,
                scale_factor: scale,
                is_primary: primary,
            });
        }
    }
    if !monitors.is_empty() {
        let primary_index = monitors.iter().position(|m| m.is_primary).unwrap_or(0);
        for (index, monitor) in monitors.iter_mut().enumerate() {
            monitor.is_primary = index == primary_index;
        }
    }
    monitors
}

/// Parse `ps -axo pid=,comm=` output.
pub fn parse_ps_output(raw: &str) -> Vec<ProcessInfo> {
    raw.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let (pid, comm) = line.split_once(char::is_whitespace)?;
            let pid: u32 = pid.trim().parse().ok()?;
            let comm = comm.trim();
            if comm.is_empty() {
                return None;
            }
            let name = Path::new(comm)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| comm.to_string());
            Some(ProcessInfo {
                pid,
                name,
                exe: Some(comm.to_string()),
            })
        })
        .collect()
}

/// Map an osascript failure to a permission error when it looks like a
/// macOS privacy denial, otherwise to a generic backend error.
pub fn map_osascript_error(stderr: &str) -> PlatformError {
    let lower = stderr.to_lowercase();
    const PERMISSION_MARKERS: &[&str] = &[
        "assistive",
        "accessibility",
        "not allowed",
        "not authorized",
        "permission",
        "automation",
        "-1719",
        "-25211",
        "1743",
    ];
    if PERMISSION_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        PlatformError::OsPermission(
            "macOS denied Automation/Accessibility access to System Events; grant it in System Settings > Privacy & Security > Automation and Accessibility"
                .to_string(),
        )
    } else {
        PlatformError::Backend(format!("osascript failed: {}", stderr.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::SupportLevel;

    #[test]
    fn applescript_quoting_escapes_specials() {
        assert_eq!(applescript_quote("Safari"), "\"Safari\"");
        assert_eq!(applescript_quote("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(applescript_quote("line\nbreak"), "\"line\\nbreak\"");
        assert!(!applescript_quote("nul\0byte").contains('\0'));
    }

    #[test]
    fn window_ids_round_trip() {
        let id = encode_window_id(4321, 3);
        assert_eq!(decode_window_id(id), Some((4321, 3)));
        assert_eq!(decode_window_id(0), None);
        assert_ne!(encode_window_id(1, 1), encode_window_id(2, 1));
    }

    #[test]
    fn window_records_are_parsed() {
        let raw = "123\u{1f}Safari\u{1f}1\u{1f}Start Page\u{1f}10\u{1f}20\u{1f}800\u{1f}600\u{1f}0\u{1f}1\u{1e}\
             123\u{1f}Safari\u{1f}2\u{1f}Docs\u{1f}0\u{1f}0\u{1f}1024\u{1f}768\u{1f}1\u{1f}1\u{1e}\
             bad-record\u{1e}";
        let windows = parse_window_records(raw);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].title, "Start Page");
        assert_eq!(windows[0].pid, 123);
        assert_eq!(windows[0].bounds, Rect::new(10, 20, 800, 600));
        assert!(windows[0].is_foreground);
        assert!(!windows[0].minimized);
        assert!(windows[1].minimized);
        assert_eq!(windows[1].process_name.as_deref(), Some("Safari"));
        assert_ne!(windows[0].id, windows[1].id);
    }

    #[test]
    fn move_resize_validates_dimensions() {
        assert!(move_resize_script("Safari", 1, 10, 20, None, None).is_ok());
        assert!(move_resize_script("Safari", 1, 10, 20, Some(800), Some(600)).is_ok());
        assert!(move_resize_script("Safari", 0, 10, 20, None, None).is_err());
        assert!(move_resize_script("Safari", 1, 10, 20, Some(800), None).is_err());
        assert!(move_resize_script("Safari", 1, 10, 20, Some(0), Some(600)).is_err());
        let script = move_resize_script("Safari", 2, 5, 6, Some(640), Some(480)).unwrap();
        assert!(script.contains("window 2"));
        assert!(script.contains("set position to {5, 6}"));
        assert!(script.contains("set size to {640, 480}"));
    }

    #[test]
    fn ax_records_are_parsed() {
        let raw = "0\u{1f}AXWindow\u{1f}Main\u{1f}\u{1f}0,0\u{1f}1440,900\u{1f}0\u{1e}\
             0.1\u{1f}AXButton\u{1f}OK\u{1f}default\u{1f}10,20\u{1f}80,30\u{1f}1\u{1e}";
        let nodes = parse_ax_records(raw);
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].runtime_id, "0");
        assert_eq!(nodes[0].bounds, Some(Rect::new(0, 0, 1440, 900)));
        assert_eq!(nodes[1].runtime_id, "0.1");
        assert_eq!(nodes[1].description.as_deref(), Some("default"));
        assert!(nodes[1].patterns.contains(&"invoke".to_string()));
    }

    #[test]
    fn role_patterns_are_conservative() {
        assert_eq!(patterns_for_role("AXButton"), vec!["focus", "invoke"]);
        assert!(patterns_for_role("AXTextField").contains(&"value".to_string()));
        assert_eq!(patterns_for_role("AXStaticText"), vec!["focus"]);
    }

    #[test]
    fn element_paths_are_validated() {
        let lines = element_navigation_lines("0.2.1", "Safari", 1).unwrap();
        assert_eq!(lines[0], "set target to window 1 of process \"Safari\"");
        assert_eq!(lines[1], "set target to UI element 2 of target");
        assert_eq!(lines[2], "set target to UI element 1 of target");
        assert!(element_navigation_lines("1.2", "Safari", 1).is_err());
        assert!(element_navigation_lines("0.0", "Safari", 1).is_err());
        assert!(element_navigation_lines("0.a", "Safari", 1).is_err());
        assert!(element_navigation_lines("", "Safari", 1).is_err());
    }

    #[test]
    fn resolutions_are_parsed() {
        assert_eq!(parse_resolution("1440 x 900 @ 60.00Hz"), Some((1440, 900)));
        assert_eq!(parse_resolution("2880x1800"), Some((2880, 1800)));
        assert_eq!(parse_resolution("not a resolution"), None);
        assert_eq!(parse_resolution("0 x 0"), None);
    }

    #[test]
    fn displays_json_is_parsed() {
        let json = r#"{
          "SPDisplaysDataType": [{
            "_name": "Apple M2",
            "spdisplays_ndrvs": [
              {"_name": "Color LCD", "spdisplays_main": "spdisplays_yes", "spdisplays_resolution": "1440 x 900 @ 60.00Hz", "spdisplays_pixels": "2880 x 1800"},
              {"_name": "DELL U2720Q", "spdisplays_resolution": "3840 x 2160 @ 60.00Hz"}
            ]
          }]
        }"#;
        let monitors = parse_displays_json(json);
        assert_eq!(monitors.len(), 2);
        assert!(monitors[0].is_primary);
        assert_eq!(monitors[0].scale_factor, 2.0);
        assert_eq!(monitors[1].bounds, Rect::new(1440, 0, 3840, 2160));
        assert!(!monitors[1].is_primary);

        let empty = parse_displays_json("{}");
        assert!(empty.is_empty());
        let garbage = parse_displays_json("not json");
        assert!(garbage.is_empty());
    }

    #[test]
    fn ps_output_is_parsed() {
        let raw = "  123 /usr/bin/foo\n  456 /Applications/My App.app/Contents/MacOS/My App\n";
        let processes = parse_ps_output(raw);
        assert_eq!(processes.len(), 2);
        assert_eq!(processes[0].pid, 123);
        assert_eq!(processes[0].name, "foo");
        assert_eq!(processes[1].name, "My App");
    }

    #[test]
    fn osascript_errors_are_classified() {
        match map_osascript_error("execution error: Not allowed assistive access. (-1719)") {
            PlatformError::OsPermission(message) => assert!(message.contains("Accessibility")),
            other => panic!("expected OsPermission, got {other:?}"),
        }
        match map_osascript_error("execution error: some other failure (-1728)") {
            PlatformError::Backend(_) => {}
            other => panic!("expected Backend, got {other:?}"),
        }
    }

    #[test]
    fn support_levels_are_comparable() {
        // Sanity check that the protocol enum used by the backend is usable
        // from this crate without a platform dependency.
        assert_ne!(SupportLevel::Full, SupportLevel::None);
    }
}
