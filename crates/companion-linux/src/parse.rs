//! Pure parsers for Linux desktop command output.

use companion_protocol::{MonitorInfo, Rect, WindowInfo};

/// Extract a human readable distribution name from `/etc/os-release`.
pub fn parse_os_release_pretty(text: &str) -> Option<String> {
    let mut name = None;
    let mut version = None;
    let mut pretty = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        match key.trim() {
            "PRETTY_NAME" => pretty = Some(value),
            "NAME" => name = Some(value),
            "VERSION_ID" => version = Some(value),
            _ => {}
        }
    }
    pretty.or_else(|| match (name, version) {
        (Some(name), Some(version)) => Some(format!("{name} {version}")),
        (Some(name), None) => Some(name),
        _ => None,
    })
}

/// Parse one `/proc/meminfo` field in kibibytes.
pub fn parse_meminfo_kb(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let (name, rest) = line.split_once(':')?;
        if name.trim() != key {
            return None;
        }
        rest.split_whitespace().next()?.parse().ok()
    })
}

/// Parse one `/proc/meminfo` field as mebibytes.
pub fn parse_meminfo_mb(text: &str, key: &str) -> Option<u64> {
    parse_meminfo_kb(text, key).map(|kb| kb / 1024)
}

/// Parse an xrandr geometry token such as `1920x1080+0+0`.
pub fn parse_xrandr_geometry(token: &str) -> Option<Rect> {
    let mut parts = token.split('+');
    let size = parts.next()?;
    let (width, height) = size.split_once('x')?;
    let width: i32 = width.parse().ok()?;
    let height: i32 = height.parse().ok()?;
    let x: i32 = parts.next()?.parse().ok()?;
    let y: i32 = parts.next()?.parse().ok()?;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(Rect::new(x, y, width, height))
}

/// Parse `xrandr --query` output into connected monitors.
pub fn parse_xrandr_query(text: &str) -> Vec<MonitorInfo> {
    let mut monitors = Vec::new();
    for line in text.lines() {
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else {
            continue;
        };
        if name == "Screen" {
            continue;
        }
        let rest: Vec<&str> = tokens.collect();
        if !rest.contains(&"connected") {
            continue;
        }
        let primary = rest.contains(&"primary");
        let Some(bounds) = rest.iter().find_map(|token| parse_xrandr_geometry(token)) else {
            continue;
        };
        let id = monitors.len() as u32;
        monitors.push(MonitorInfo {
            id,
            name: name.to_string(),
            bounds,
            work_area: bounds,
            scale_factor: 1.0,
            is_primary: primary,
        });
    }
    if !monitors.is_empty() && !monitors.iter().any(|monitor| monitor.is_primary) {
        monitors[0].is_primary = true;
    }
    monitors
}

/// Parse one `wmctrl -lpG` line:
/// `id desktop pid x y w h host title...`
pub fn parse_wmctrl_lp_line(line: &str) -> Option<WindowInfo> {
    let mut parts = line.split_whitespace();
    let id_text = parts.next()?;
    let id = u64::from_str_radix(id_text.trim_start_matches("0x"), 16).ok()?;
    if id == 0 {
        return None;
    }
    let _desktop = parts.next()?;
    let pid: u32 = parts.next()?.parse().ok()?;
    let x: i32 = parts.next()?.parse().ok()?;
    let y: i32 = parts.next()?.parse().ok()?;
    let width: i32 = parts.next()?.parse().ok()?;
    let height: i32 = parts.next()?.parse().ok()?;
    let _host = parts.next()?;
    let title = parts.collect::<Vec<_>>().join(" ");
    Some(WindowInfo {
        id,
        title,
        class_name: String::new(),
        process_name: None,
        pid,
        bounds: Rect::new(x, y, width, height),
        monitor_id: None,
        is_foreground: false,
        minimized: false,
        is_cloaked: false,
    })
}

/// Parse a hexadecimal X11 window id such as `0x04600007`.
pub fn parse_hex_window_id(text: &str) -> Option<u64> {
    let text = text.trim();
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))?;
    u64::from_str_radix(hex, 16).ok().filter(|id| *id != 0)
}

/// Extract the active window id from `xprop -root _NET_ACTIVE_WINDOW` output.
pub fn parse_xprop_active_window(text: &str) -> Option<u64> {
    text.split_whitespace()
        .find(|token| token.starts_with("0x") || token.starts_with("0X"))
        .and_then(parse_hex_window_id)
}

/// Format a Unix timestamp as UTC `YYYY-MM-DDTHH:MM:SS` (used in
/// `.trashinfo` files). Implements the civil-from-days algorithm so the
/// adapter does not need a date/time crate.
pub fn utc_timestamp(seconds_since_epoch: u64) -> String {
    let days = (seconds_since_epoch / 86_400) as i64;
    let seconds = seconds_since_epoch % 86_400;
    let hour = seconds / 3_600;
    let minute = (seconds % 3_600) / 60;
    let second = seconds % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097; // [0, 146096]
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365; // [0, 399]
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100); // [0, 365]
    let month_prime = (5 * day_of_year + 2) / 153; // [0, 11]
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1; // [1, 31]
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    }; // [1, 12]
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_prefers_pretty_name() {
        let text = "NAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n";
        assert_eq!(
            parse_os_release_pretty(text).as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        let no_pretty = "NAME=\"Fedora Linux\"\nVERSION_ID=\"40\"\n";
        assert_eq!(
            parse_os_release_pretty(no_pretty).as_deref(),
            Some("Fedora Linux 40")
        );
        assert_eq!(parse_os_release_pretty(""), None);
    }

    #[test]
    fn meminfo_is_parsed_in_mebibytes() {
        let text = "MemTotal:       16384000 kB\nMemFree:         1000000 kB\nMemAvailable:    8192000 kB\n";
        assert_eq!(parse_meminfo_kb(text, "MemTotal"), Some(16_384_000));
        assert_eq!(parse_meminfo_mb(text, "MemTotal"), Some(16000));
        assert_eq!(parse_meminfo_mb(text, "MemAvailable"), Some(8000));
        assert_eq!(parse_meminfo_mb(text, "MemFree"), Some(976));
        assert_eq!(parse_meminfo_mb(text, "Missing"), None);
    }

    #[test]
    fn xrandr_geometries_are_parsed() {
        assert_eq!(
            parse_xrandr_geometry("1920x1080+0+0"),
            Some(Rect::new(0, 0, 1920, 1080))
        );
        assert_eq!(
            parse_xrandr_geometry("1280x1024+1920+0"),
            Some(Rect::new(1920, 0, 1280, 1024))
        );
        assert_eq!(parse_xrandr_geometry("1920x1080"), None);
        assert_eq!(parse_xrandr_geometry("0x0+0+0"), None);
        assert_eq!(parse_xrandr_geometry("garbage"), None);
    }

    #[test]
    fn xrandr_query_is_parsed() {
        let sample = r#"Screen 0: minimum 8 x 8, current 3200 x 1080, maximum 32767 x 32767
eDP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 344mm x 194mm
   1920x1080     60.00*+
   1680x1050     59.95
HDMI-1 connected 1280x1024+1920+0 (normal left inverted right x axis y axis) 0mm x 0mm
DP-1 disconnected (normal left inverted right x axis y axis)
"#;
        let monitors = parse_xrandr_query(sample);
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].name, "eDP-1");
        assert!(monitors[0].is_primary);
        assert_eq!(monitors[0].bounds, Rect::new(0, 0, 1920, 1080));
        assert_eq!(monitors[1].name, "HDMI-1");
        assert!(!monitors[1].is_primary);
        assert_eq!(monitors[1].bounds, Rect::new(1920, 0, 1280, 1024));
    }

    #[test]
    fn xrandr_query_marks_first_monitor_primary_when_unspecified() {
        let sample =
            "HDMI-1 connected 1920x1080+0+0 (normal)\nDP-1 connected 1280x1024+1920+0 (normal)\n";
        let monitors = parse_xrandr_query(sample);
        assert_eq!(monitors.len(), 2);
        assert!(monitors[0].is_primary);
        assert!(!monitors[1].is_primary);
    }

    #[test]
    fn wmctrl_lines_are_parsed() {
        let line = "0x04600007  0 12345  100 200 800 600 host Firefox — Mozilla Firefox";
        let window = parse_wmctrl_lp_line(line).unwrap();
        assert_eq!(window.id, 0x0460_0007);
        assert_eq!(window.pid, 12345);
        assert_eq!(window.bounds, Rect::new(100, 200, 800, 600));
        assert_eq!(window.title, "Firefox — Mozilla Firefox");
        assert!(parse_wmctrl_lp_line("garbage").is_none());
        assert!(parse_wmctrl_lp_line("0x00000000 0 1 0 0 10 10 host title").is_none());
    }

    #[test]
    fn utc_timestamps_are_formatted() {
        assert_eq!(utc_timestamp(0), "1970-01-01T00:00:00");
        assert_eq!(utc_timestamp(1_700_000_000), "2023-11-14T22:13:20");
        assert_eq!(utc_timestamp(951_782_400), "2000-02-29T00:00:00");
    }

    #[test]
    fn x11_window_ids_are_parsed() {
        assert_eq!(parse_hex_window_id("0x04600007"), Some(0x0460_0007));
        assert_eq!(parse_hex_window_id("0x0"), None);
        assert_eq!(parse_hex_window_id("nope"), None);
        let xprop = "_NET_ACTIVE_WINDOW(WINDOW): window id # 0x4600007\n";
        assert_eq!(parse_xprop_active_window(xprop), Some(0x0460_0007));
        assert_eq!(
            parse_xprop_active_window("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x0"),
            None
        );
    }
}
