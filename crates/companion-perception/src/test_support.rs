//! Small synthetic frames shared by unit tests. Test-only.

use companion_protocol::ScreenFrame;

/// Base channel value. With the default 24-step quantisation it sits in the
/// middle of its bucket (`(100 + 12) / 24 == 4` → 96), leaving ±11 of noise
/// tolerance.
pub const BASE: u8 = 100;

/// Solid grey frame with an opaque alpha channel.
pub fn solid(width: u32, height: u32, value: u8) -> ScreenFrame {
    ScreenFrame {
        width,
        height,
        scale_factor: 1.0,
        monitor_id: Some(1),
        window_id: None,
        captured_at_unix_ms: 1_000,
        origin_x: 0,
        origin_y: 0,
        content_hash: String::new(),
        rgba: vec![value, value, value, 255].repeat((width as usize) * (height as usize)),
    }
}

pub fn frame(width: u32, height: u32) -> ScreenFrame {
    solid(width, height, BASE)
}

pub fn with_origin(mut frame: ScreenFrame, x: i32, y: i32) -> ScreenFrame {
    frame.origin_x = x;
    frame.origin_y = y;
    frame
}

pub fn with_captured_at(mut frame: ScreenFrame, captured_at_unix_ms: u64) -> ScreenFrame {
    frame.captured_at_unix_ms = captured_at_unix_ms;
    frame
}

/// Paint an opaque block; out-of-bounds pixels are ignored.
pub fn draw_block(frame: &mut ScreenFrame, x: u32, y: u32, width: u32, height: u32, value: u8) {
    for py in y..y.saturating_add(height).min(frame.height) {
        for px in x..x.saturating_add(width).min(frame.width) {
            let index = ((py * frame.width + px) * 4) as usize;
            frame.rgba[index] = value;
            frame.rgba[index + 1] = value;
            frame.rgba[index + 2] = value;
            frame.rgba[index + 3] = 255;
        }
    }
}

/// Alternate ±`delta` on every RGB channel while staying inside the same
/// quantisation bucket for the default config.
pub fn apply_noise(frame: &mut ScreenFrame, delta: u8) {
    for (index, channel) in frame.rgba.iter_mut().enumerate() {
        if index % 4 == 3 {
            continue;
        }
        *channel = if (index / 4) % 2 == 0 {
            BASE.saturating_sub(delta)
        } else {
            BASE.saturating_add(delta)
        };
    }
}
