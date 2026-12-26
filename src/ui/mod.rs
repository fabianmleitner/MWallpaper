pub mod app_view;
pub mod icons;

use gpui::{rgb, rgba, Hsla};

/// Refined matte dark minimalist tokens (Grok / Antigravity aesthetic).
pub const WINDOW_WIDTH: f32 = 717.0;
pub const WINDOW_HEIGHT: f32 = 500.0;
pub const WINDOW_MIN_WIDTH: f32 = 717.0;
pub const WINDOW_MIN_HEIGHT: f32 = 500.0;
pub const TITLEBAR_HEIGHT: f32 = 38.0;

pub fn bg_canvas() -> Hsla {
    rgb(0x0c0c0e).into()
}

pub fn bg_card() -> Hsla {
    rgb(0x141417).into()
}

pub fn bg_control() -> Hsla {
    rgb(0x1d1d21).into()
}

pub fn bg_control_hover() -> Hsla {
    rgb(0x27272c).into()
}

pub fn bg_segment_track() -> Hsla {
    rgb(0x151518).into()
}

pub fn bg_segment_active() -> Hsla {
    rgb(0x26262b).into()
}

pub fn surface_hover() -> Hsla {
    rgba(0xffffff0f).into()
}

pub fn border_subtle() -> Hsla {
    rgba(0xffffff12).into()
}

pub fn border_medium() -> Hsla {
    rgba(0xffffff22).into()
}

pub fn border_selected() -> Hsla {
    rgba(0xffffff36).into()
}

pub fn text_primary() -> Hsla {
    rgb(0xf4f4f5).into()
}

pub fn text_secondary() -> Hsla {
    rgb(0xa1a1aa).into()
}

pub fn text_muted() -> Hsla {
    rgb(0x71717a).into()
}

pub fn cta_bg() -> Hsla {
    rgb(0xf4f4f5).into()
}

pub fn cta_text() -> Hsla {
    rgb(0x09090b).into()
}

pub fn status_active() -> Hsla {
    rgb(0x34d399).into()
}

pub fn status_error() -> Hsla {
    rgb(0xf87171).into()
}

pub fn color_from_rgb(r: u8, g: u8, b: u8) -> Hsla {
    let val = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    rgb(val).into()
}
