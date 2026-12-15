//! Session and external-tool detection for the Linux adapter.
//!
//! Detection is isolated here so it can be unit-tested with injected
//! environment values and a fake tool finder instead of a real desktop.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionType {
    Wayland,
    X11,
    Headless,
}

impl SessionType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wayland => "wayland",
            Self::X11 => "x11",
            Self::Headless => "headless",
        }
    }
}

/// `WAYLAND_DISPLAY` wins over `DISPLAY` because XWayland sessions set both.
pub fn detect_session(mut env: impl FnMut(&str) -> Option<String>) -> SessionType {
    let wayland = env("WAYLAND_DISPLAY")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    if wayland {
        return SessionType::Wayland;
    }
    let x11 = env("DISPLAY")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    if x11 {
        SessionType::X11
    } else {
        SessionType::Headless
    }
}

/// Search a `PATH`-style string for an executable. The separator is a
/// parameter so the helper is testable on every platform.
pub fn find_in_path(name: &str, path_var: Option<&str>, separator: char) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let path_var = path_var?;
    path_var
        .split(separator)
        .filter(|directory| !directory.is_empty())
        .map(|directory| Path::new(directory).join(name))
        .find(|candidate| candidate.is_file())
}

pub fn find_tool(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok();
    find_in_path(name, path.as_deref(), if cfg!(windows) { ';' } else { ':' })
}

/// Which optional desktop tools exist on this machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolSet {
    pub wmctrl: bool,
    pub xdotool: bool,
    pub xrandr: bool,
    pub xprop: bool,
    pub grim: bool,
    pub import: bool,
    pub scrot: bool,
    pub gnome_screenshot: bool,
    pub wl_copy: bool,
    pub wl_paste: bool,
    pub xclip: bool,
    pub xsel: bool,
    pub ydotool: bool,
    pub wtype: bool,
    pub gtk_launch: bool,
    pub xdg_open: bool,
}

impl ToolSet {
    pub fn detect() -> Self {
        Self::from_finder(|name| find_tool(name).is_some())
    }

    pub fn from_finder(mut has: impl FnMut(&str) -> bool) -> Self {
        Self {
            wmctrl: has("wmctrl"),
            xdotool: has("xdotool"),
            xrandr: has("xrandr"),
            xprop: has("xprop"),
            grim: has("grim"),
            import: has("import"),
            scrot: has("scrot"),
            gnome_screenshot: has("gnome-screenshot"),
            wl_copy: has("wl-copy"),
            wl_paste: has("wl-paste"),
            xclip: has("xclip"),
            xsel: has("xsel"),
            ydotool: has("ydotool"),
            wtype: has("wtype"),
            gtk_launch: has("gtk-launch"),
            xdg_open: has("xdg-open"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_wins_over_xwayland_display() {
        let session = detect_session(|key| match key {
            "WAYLAND_DISPLAY" => Some("wayland-0".to_string()),
            "DISPLAY" => Some(":0".to_string()),
            _ => None,
        });
        assert_eq!(session, SessionType::Wayland);
    }

    #[test]
    fn session_detection_falls_back_to_x11_then_headless() {
        assert_eq!(
            detect_session(|key| (key == "DISPLAY").then(|| ":0".to_string())),
            SessionType::X11
        );
        assert_eq!(detect_session(|_| None), SessionType::Headless);
        assert_eq!(
            detect_session(|key| (key == "DISPLAY").then(|| "  ".to_string())),
            SessionType::Headless
        );
    }

    #[test]
    fn path_search_is_injectable() {
        assert_eq!(find_in_path("tool", None, ':'), None);
        assert_eq!(
            find_in_path("tool", Some("/nonexistent-one:/nonexistent-two"), ':'),
            None
        );
        assert_eq!(find_in_path("", Some("."), ':'), None);

        let unique = format!(
            "companion-linux-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let directory = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&directory).unwrap();
        let tool = directory.join("demo-tool");
        std::fs::write(&tool, b"#!/bin/sh\n").unwrap();
        // Use an injected separator that cannot collide with the Windows
        // drive-letter colon in the temporary directory path.
        let path_var = format!("{};/nonexistent", directory.display());
        assert_eq!(find_in_path("demo-tool", Some(&path_var), ';'), Some(tool));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn tool_set_uses_the_finder() {
        let tools = ToolSet::from_finder(|name| matches!(name, "wmctrl" | "xdotool" | "grim"));
        assert!(tools.wmctrl);
        assert!(tools.xdotool);
        assert!(tools.grim);
        assert!(!tools.xclip);
        assert!(!tools.gtk_launch);
    }
}
