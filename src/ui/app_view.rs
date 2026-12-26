use crate::core::profile::{
    is_supported_media_path, is_supported_video_path, normalize_hex_color, parse_hex_color,
};
use crate::state::{AppSnapshot, SharedAppState};
use crate::ui::icons::{
    ICON_CHECK, ICON_IMAGE, ICON_MINUS, ICON_PALETTE, ICON_POWER, ICON_ROTATE_CCW, ICON_SPARKLES,
    ICON_VIDEO, ICON_VOLUME, ICON_VOLUME_X, ICON_X,
};
use crate::ui::{
    bg_canvas, bg_card, bg_control, bg_control_hover, bg_segment_active, bg_segment_track,
    border_medium, border_selected, border_subtle, color_from_rgb, cta_bg, cta_text,
    status_active, status_error, surface_hover, text_muted, text_primary, text_secondary,
    TITLEBAR_HEIGHT,
};
use crate::win::tray::{
    hide_app_window, minimize_app_window, show_app_window, start_window_drag, trim_working_set,
    TrayCommand, TrayController,
};
use gpui::{
    div, img, prelude::*, px, rgb, rgba, svg, Context, ExternalPaths, FocusHandle, Hsla,
    KeyDownEvent, MouseButton, MouseMoveEvent, ObjectFit, RenderImage, Window, WindowControlArea,
};
use smallvec::smallvec;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const PICKER_W: f32 = 220.0;
const PICKER_H: f32 = 178.0;
const PICKER_PAD: f32 = 10.0;
const SV_W: f32 = PICKER_W - PICKER_PAD * 2.0; // 200.0
const SV_H: f32 = 114.0;
const HUE_H: f32 = 8.0;
const PICKER_GAP: f32 = 9.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerDrag {
    None,
    Sv,
    Hue,
}

pub struct AppView {
    pub state: Arc<SharedAppState>,
    pub focus_handle: FocusHandle,
    _tray: Arc<TrayController>,
    hovered_display: Option<String>,
    color_picker_display: Option<String>,
    picker_h: f32,
    picker_s: f32,
    picker_v: f32,
    picker_drag: PickerDrag,
    hex_input: String,
    discard_anim: f32,
    discard_target: f32,
    discard_anim_from: f32,
    discard_anim_start: Option<Instant>,
    visible: bool,
    sv_cache: Option<(i32, Arc<RenderImage>)>,
    hue_image: Arc<RenderImage>,
    thumb_cache: HashMap<(String, u32, u32), Option<Arc<RenderImage>>>,
    thumb_loading: HashSet<(String, u32, u32)>,
    last_click: Option<(String, Instant)>,
}

impl AppView {
    pub fn new(
        state: Arc<SharedAppState>,
        tray: TrayController,
        tray_rx: mpsc::Receiver<TrayCommand>,
        show_rx: mpsc::Receiver<()>,
        initially_visible: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let tray = Arc::new(tray);
        tray.set_video_state(state.has_any_video(), state.is_video_muted());
        let tray_for_loop = tray.clone();

        cx.spawn(async move |this, cx| {
            let mut last_rev = 0u64;
            let mut animating = false;
            let mut visible = initially_visible;
            loop {
                let tick_ms = if animating {
                    8
                } else if visible {
                    60
                } else {
                    250
                };
                cx.background_executor()
                    .timer(Duration::from_millis(tick_ms))
                    .await;

                let mut tray_cmds = Vec::new();
                while let Ok(c) = tray_rx.try_recv() {
                    tray_cmds.push(c);
                }
                let mut show_signal = false;
                while show_rx.try_recv().is_ok() {
                    show_signal = true;
                }

                let mut should_show = show_signal;
                let mut next_animating = false;
                let mut next_visible = visible;
                let keep_going = this.update(cx, |view, cx| {
                    view.state.poll_engine_events();

                    if show_signal {
                        view.visible = true;
                    }

                    for cmd in tray_cmds.drain(..) {
                        match cmd {
                            TrayCommand::Show => {
                                should_show = true;
                                view.visible = true;
                            }
                            TrayCommand::Identify => view.state.identify_displays(),
                            TrayCommand::ToggleVideoMute => view.state.toggle_video_mute(),
                            TrayCommand::Quit => {
                                view.state.shutdown();
                                cx.quit();
                                return;
                            }
                        }
                    }

                    next_visible = view.visible;

                    // Lock-free atomic check (0 mutex locks, 0 heap allocations when idle)
                    let target = if view.state.is_dirty() { 1.0 } else { 0.0 };
                    let mut anim_changed = false;
                    if (target - view.discard_target).abs() > f32::EPSILON {
                        view.discard_target = target;
                        view.discard_anim_from = view.discard_anim;
                        view.discard_anim_start = Some(Instant::now());
                        anim_changed = true;
                    }
                    if let Some(start) = view.discard_anim_start {
                        let raw = (start.elapsed().as_secs_f32() / 0.125).clamp(0.0, 1.0);
                        let eased = if raw >= 1.0 {
                            1.0
                        } else {
                            1.0 - 2.0_f32.powf(-10.0 * raw)
                        };
                        view.discard_anim = view.discard_anim_from
                            + (view.discard_target - view.discard_anim_from) * eased;
                        anim_changed = true;
                        if raw >= 1.0 {
                            view.discard_anim = view.discard_target;
                            view.discard_anim_start = None;
                        } else {
                            next_animating = true;
                        }
                    }

                    let rev = view.state.revision();
                    if rev != last_rev || anim_changed {
                        if rev != last_rev {
                            tray_for_loop.set_video_state(
                                view.state.has_any_video(),
                                view.state.is_video_muted(),
                            );
                        }
                        last_rev = rev;
                        cx.notify();
                    }
                });

                if keep_going.is_err() {
                    break;
                }
                animating = next_animating;
                visible = next_visible;

                if should_show {
                    show_app_window();
                }
            }
        })
        .detach();

        Self {
            state,
            focus_handle,
            _tray: tray,
            hovered_display: None,
            color_picker_display: None,
            picker_h: 215.0,
            picker_s: 0.72,
            picker_v: 0.85,
            picker_drag: PickerDrag::None,
            hex_input: String::new(),
            discard_anim: 0.0,
            discard_target: 0.0,
            discard_anim_from: 0.0,
            discard_anim_start: None,
            visible: initially_visible,
            sv_cache: None,
            hue_image: generate_hue_strip_image(),
            thumb_cache: HashMap::new(),
            thumb_loading: HashSet::new(),
            last_click: None,
        }
    }

    fn hide_to_tray(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.thumb_cache.clear();
        self.thumb_loading.clear();
        self.sv_cache = None;
        self.color_picker_display = None;
        self.hovered_display = None;
        self.picker_drag = PickerDrag::None;
        hide_app_window();
        trim_working_set();
        cx.notify();
    }

    fn ensure_sv_image(&mut self) -> Arc<RenderImage> {
        let h_bucket = self.picker_h.round() as i32;
        if let Some((cached_h, img)) = &self.sv_cache {
            if *cached_h == h_bucket {
                return img.clone();
            }
        }
        let img = generate_sv_gradient_image(h_bucket as f32);
        self.sv_cache = Some((h_bucket, img.clone()));
        img
    }

    fn ensure_thumbnail(
        &mut self,
        path: &str,
        aspect_w: u32,
        aspect_h: u32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let g = gcd(aspect_w.max(1), aspect_h.max(1));
        let key = (path.to_string(), aspect_w.max(1) / g, aspect_h.max(1) / g);

        if let Some(cached) = self.thumb_cache.get(&key) {
            return cached.clone();
        }
        if self.thumb_loading.contains(&key) {
            return None;
        }
        if self.thumb_cache.len() > 24 {
            self.thumb_cache.clear();
        }

        self.thumb_loading.insert(key.clone());

        cx.spawn(async move |this, cx| {
            let (p, aw, ah) = key.clone();
            let decoded: Option<Arc<RenderImage>> = cx
                .background_executor()
                .spawn(async move { load_aspect_cropped_thumbnail(&p, aw, ah) })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.thumb_loading.remove(&key);
                view.thumb_cache.insert(key, decoded);
                cx.notify();
            });
        })
        .detach();

        None
    }

    fn invalidate_path(&mut self, path: &str) {
        self.thumb_cache.retain(|(p, _, _), _| p != path);
    }

    fn pick_image_for(&mut self, display_id: String, cx: &mut Context<Self>) {
        let state = self.state.clone();
        self.color_picker_display = None;
        cx.notify();

        std::thread::spawn(move || {
            if let Some(path_str) = crate::win::pick_file_dialog(
                "Choose Wallpaper Image",
                "Images (*.jpg;*.jpeg;*.png;*.bmp;*.webp)",
                "*.jpg;*.jpeg;*.png;*.bmp;*.webp",
            ) {
                state.set_wallpaper_for(&display_id, path_str);
            }
        });
    }

    fn pick_video_for(&mut self, display_id: String, cx: &mut Context<Self>) {
        let state = self.state.clone();
        self.color_picker_display = None;
        cx.notify();

        std::thread::spawn(move || {
            if let Some(path_str) = crate::win::pick_file_dialog(
                "Choose Wallpaper Video",
                "Videos (*.mp4;*.webm;*.mkv;*.mov;*.wmv;*.avi;*.m4v)",
                "*.mp4;*.webm;*.mkv;*.mov;*.wmv;*.avi;*.m4v",
            ) {
                state.set_wallpaper_for(&display_id, path_str);
            }
        });
    }

    fn open_color_picker(&mut self, display_id: String, current_val: &str, cx: &mut Context<Self>) {
        self.state.select_display(&display_id);
        if parse_hex_color(current_val).is_some() {
            self.sync_picker_from_hex(current_val);
        } else {
            self.sync_picker_from_hex("#3B82F6");
        }
        self.color_picker_display = Some(display_id);
        self.picker_drag = PickerDrag::None;
        cx.notify();
    }

    fn handle_drop_files(
        &mut self,
        display_id: String,
        paths: &ExternalPaths,
        cx: &mut Context<Self>,
    ) {
        let files = paths.paths();
        if files.len() != 1 {
            self.state
                .set_status_error("Please drop a single image or video file.".to_string());
            cx.notify();
            return;
        }
        let path = &files[0];
        if !is_supported_media_path(path) {
            self.state.set_status_error(
                "Please drop a JPG, PNG, WebP, MP4, WebM, MKV, or MOV file.".to_string(),
            );
            cx.notify();
            return;
        }
        let path_str = path.to_string_lossy().into_owned();
        self.invalidate_path(&path_str);
        self.state.set_wallpaper_for(&display_id, path_str);
        cx.notify();
    }

    fn sync_picker_from_hex(&mut self, hex: &str) {
        if let Some((r, g, b)) = parse_hex_color(hex) {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            if s > 0.01 {
                self.picker_h = h;
            }
            self.picker_s = s;
            self.picker_v = v;
            self.hex_input = format!("#{r:02X}{g:02X}{b:02X}");
        }
    }

    fn apply_hsv_color(&mut self, h: f32, s: f32, v: f32, cx: &mut Context<Self>) {
        let Some(display_id) = self.color_picker_display.clone() else {
            return;
        };
        self.picker_h = ((h % 360.0) + 360.0) % 360.0;
        self.picker_s = s.clamp(0.0, 1.0);
        self.picker_v = v.clamp(0.0, 1.0);
        let (r, g, b) = hsv_to_rgb(self.picker_h, self.picker_s, self.picker_v);
        let hex = format!("#{r:02X}{g:02X}{b:02X}");
        self.hex_input = hex.clone();
        self.state.set_wallpaper_for(&display_id, hex);
        cx.notify();
    }

    fn apply_hex_input(&mut self, cx: &mut Context<Self>) {
        let Some(display_id) = self.color_picker_display.clone() else {
            return;
        };
        let raw = if self.hex_input.starts_with('#') {
            self.hex_input.clone()
        } else {
            format!("#{}", self.hex_input)
        };
        if let Some(norm) = normalize_hex_color(&raw) {
            self.sync_picker_from_hex(&norm);
            self.state.set_wallpaper_for(&display_id, norm);
            cx.notify();
        } else {
            self.state
                .set_status_error("Enter a 6-digit hex color like #3B82F6.".to_string());
            cx.notify();
        }
    }

    fn picker_origin(&self, window: &Window) -> (f32, f32) {
        let vp = window.viewport_size();
        let left = ((f32::from(vp.width) - PICKER_W) * 0.5).floor();
        let top = ((f32::from(vp.height) - PICKER_H) * 0.5).floor();
        (left, top)
    }

    fn update_picker_from_pos(&mut self, x: f32, y: f32, window: &Window, cx: &mut Context<Self>) {
        let (ml, mt) = self.picker_origin(window);
        let sv_left = ml + PICKER_PAD;
        let sv_top = mt + PICKER_PAD;

        match self.picker_drag {
            PickerDrag::Sv => {
                let s = ((x - sv_left) / SV_W).clamp(0.0, 1.0);
                let v = (1.0 - (y - sv_top) / SV_H).clamp(0.0, 1.0);
                self.apply_hsv_color(self.picker_h, s, v, cx);
            }
            PickerDrag::Hue => {
                let h = (((x - sv_left) / SV_W).clamp(0.0, 0.999)) * 360.0;
                let s = if self.picker_s < 0.04 { 0.8 } else { self.picker_s };
                let v = if self.picker_v < 0.04 { 0.85 } else { self.picker_v };
                self.apply_hsv_color(h, s, v, cx);
            }
            PickerDrag::None => {}
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();

        if self.color_picker_display.is_some() && !mods.control && !mods.alt {
            match key {
                "escape" => {
                    self.color_picker_display = None;
                    self.picker_drag = PickerDrag::None;
                    cx.notify();
                    return;
                }
                "backspace" => {
                    self.hex_input.pop();
                    cx.notify();
                    return;
                }
                "enter" => {
                    self.apply_hex_input(cx);
                    return;
                }
                _ => {
                    if let Some(ch) = &event.keystroke.key_char {
                        for c in ch.chars() {
                            if (c == '#' && self.hex_input.is_empty())
                                || (c.is_ascii_hexdigit() && self.hex_input.len() < 7)
                            {
                                self.hex_input.push(c.to_ascii_uppercase());
                                cx.notify();
                            }
                        }
                        return;
                    }
                }
            }
        }

        if mods.control && !mods.shift && !mods.alt {
            if key.eq_ignore_ascii_case("s") {
                if self.state.snapshot().can_save {
                    self.state.save_and_apply();
                    cx.notify();
                }
                return;
            }
            if let Some(digit) = key.chars().next().filter(|c| ('1'..='9').contains(c)) {
                let idx = (digit as usize) - ('1' as usize);
                self.state.select_desktop_index(idx);
                cx.notify();
                return;
            }
        }
    }

    fn render_titlebar(&self, snap: &AppSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let mut desktop_tabs = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(bg_segment_track())
            .border_1()
            .border_color(border_subtle());

        for (idx, desk) in snap.desktops.iter().enumerate() {
            let selected = desk.id.eq_ignore_ascii_case(&snap.selected_desktop);
            let desk_id = desk.id.clone();

            desktop_tabs = desktop_tabs.child(
                div()
                    .id(("desk-tab", idx))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(24.0))
                    .px(px(11.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .bg(if selected {
                        bg_segment_active()
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| {
                        if selected {
                            s
                        } else {
                            s.bg(surface_hover())
                        }
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.state.select_desktop(&desk_id);
                            this.color_picker_display = None;
                            cx.notify();
                        }),
                    )
                    .when(desk.is_active, |el| {
                        el.child(
                            div()
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded_full()
                                .bg(status_active()),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(if selected {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if selected {
                                text_primary()
                            } else {
                                text_secondary()
                            })
                            .child(desk.name.clone()),
                    ),
            );
        }

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .bg(bg_canvas())
            .child(
                div()
                    .id("titlebar-drag-left")
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_1()
                    .h_full()
                    .pl(px(16.0))
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, _, _| {
                        start_window_drag();
                    })
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_muted())
                            .child("MWallpaper"),
                    ),
            )
            .child(desktop_tabs)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .flex_1()
                    .h_full()
                    .child(
                        div()
                            .id("titlebar-drag-right")
                            .flex_1()
                            .h_full()
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(MouseButton::Left, |_, _, _| {
                                start_window_drag();
                            }),
                    )
                    .child(
                        div()
                            .id("win-min")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(44.0))
                            .h_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(surface_hover()))
                            .on_mouse_down(MouseButton::Left, |_, _, _| {
                                minimize_app_window();
                            })
                            .child(icon(ICON_MINUS, 11.5, text_secondary())),
                    )
                    .child(
                        div()
                            .id("win-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(44.0))
                            .h_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(0xdc2626)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.hide_to_tray(cx);
                                }),
                            )
                            .child(icon(ICON_X, 12.0, text_secondary())),
                    ),
            )
    }

    fn render_utility_row(&self, snap: &AppSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_desk = snap
            .desktops
            .iter()
            .find(|d| d.id.eq_ignore_ascii_case(&snap.selected_desktop));
        let is_active_desk = selected_desk.map(|d| d.is_active).unwrap_or(false);
        let autostart = snap.autostart;

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .w_full()
            .px(px(24.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .when(!snap.status.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(if snap.status_is_error {
                                    status_error()
                                } else {
                                    text_secondary()
                                })
                                .child(snap.status.clone()),
                        )
                    })
                    .when(snap.status.is_empty(), |el| {
                        el.child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(if is_active_desk {
                                    status_active()
                                } else {
                                    text_muted()
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(text_secondary())
                                .child(if is_active_desk {
                                    "Active in Windows"
                                } else {
                                    "Inactive desktop"
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .when(snap.has_video, |el| {
                        el.child(
                            div()
                                .id("util-mute")
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.toggle_video_mute();
                                        cx.notify();
                                    }),
                                )
                                .child(icon(
                                    if snap.video_muted {
                                        ICON_VOLUME_X
                                    } else {
                                        ICON_VOLUME
                                    },
                                    12.5,
                                    if snap.video_muted {
                                        text_muted()
                                    } else {
                                        status_active()
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(if snap.video_muted {
                                            text_secondary()
                                        } else {
                                            text_primary()
                                        })
                                        .child(if snap.video_muted { "Muted" } else { "Sound On" }),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("util-reset")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.color_picker_display = None;
                                    this.state.reset_selected_desktop();
                                    cx.notify();
                                }),
                            )
                            .child(icon(ICON_ROTATE_CCW, 12.0, text_secondary()))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text_secondary())
                                    .child("Reset"),
                            ),
                    )
                    .child(
                        div()
                            .id("util-identify")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| {
                                    this.state.identify_displays();
                                }),
                            )
                            .child(icon(ICON_SPARKLES, 12.5, text_secondary()))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text_secondary())
                                    .child("Identify"),
                            ),
                    )
                    .child(
                        div()
                            .id("util-autostart")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.state.toggle_autostart();
                                    cx.notify();
                                }),
                            )
                            .child(icon(
                                ICON_POWER,
                                12.5,
                                if autostart {
                                    status_active()
                                } else {
                                    text_muted()
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if autostart {
                                        text_primary()
                                    } else {
                                        text_secondary()
                                    })
                                    .child(if autostart {
                                        "Autostart On"
                                    } else {
                                        "Autostart"
                                    }),
                            ),
                    ),
            )
    }

    /// Centered bottom Apply / Discard bar with snappy exponential ease-out glide
    fn render_bottom_actions(&self, snap: &AppSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let ease = self.discard_anim.clamp(0.0, 1.0);
        let discard_w = 72.0 * ease;
        let discard_mr = 8.0 * ease;

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .w_full()
            .h(px(48.0))
            .pb(px(14.0))
            .when(snap.can_save || ease > 0.01, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .when(ease > 0.01, |row| {
                            row.child(
                                div()
                                    .id("bottom-discard")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(discard_w))
                                    .mr(px(discard_mr))
                                    .h(px(30.0))
                                    .rounded(px(8.0))
                                    .overflow_hidden()
                                    .opacity(ease)
                                    .bg(bg_control())
                                    .border_1()
                                    .border_color(border_subtle())
                                    .hover(|s| s.bg(bg_control_hover()))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.state.discard_changes();
                                            cx.notify();
                                        }),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_size(px(12.0))
                                            .text_color(text_secondary())
                                            .child("Discard"),
                                    ),
                            )
                        })
                        .when(snap.can_save, |row| {
                            row.child(
                                div()
                                    .id("bottom-apply")
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(5.0))
                                    .h(px(30.0))
                                    .px(px(16.0))
                                    .rounded(px(8.0))
                                    .bg(cta_bg())
                                    .hover(|s| s.bg(rgb(0xffffff)))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.state.save_and_apply();
                                            cx.notify();
                                        }),
                                    )
                                    .child(icon(ICON_CHECK, 12.0, cta_text()))
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_size(px(12.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(cta_text())
                                            .child("Apply"),
                                    ),
                            )
                        }),
                )
            })
    }

    /// Full-canvas spatial multi-monitor preview with translucent glass hover controls
    fn render_monitor_stage(
        &mut self,
        snap: &AppSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let vp = window.viewport_size();
        let stage_w = (f32::from(vp.width) - 48.0).max(200.0);
        let stage_h = (f32::from(vp.height) - TITLEBAR_HEIGHT - 44.0 - 48.0 - 16.0).max(140.0);

        let min_x = snap.displays.iter().map(|d| d.rect.left).min().unwrap_or(0);
        let min_y = snap.displays.iter().map(|d| d.rect.top).min().unwrap_or(0);
        let max_x = snap
            .displays
            .iter()
            .map(|d| d.rect.right)
            .max()
            .unwrap_or(1920);
        let max_y = snap
            .displays
            .iter()
            .map(|d| d.rect.bottom)
            .max()
            .unwrap_or(1080);

        let total_w = ((max_x - min_x).max(1)) as f32;
        let total_h = ((max_y - min_y).max(1)) as f32;
        let scale = (stage_w / total_w).min(stage_h / total_h);
        let offset_x = (stage_w - total_w * scale) * 0.5;
        let offset_y = (stage_h - total_h * scale) * 0.5;

        let mut canvas = div()
            .relative()
            .w(px(stage_w))
            .h(px(stage_h))
            .flex_shrink_0();

        for (idx, display) in snap.displays.iter().enumerate() {
            let selected = display.id == snap.selected_display;
            let hovered = self.hovered_display.as_deref() == Some(display.id.as_str())
                && self.color_picker_display.is_none();

            let choice_val = snap
                .draft
                .iter()
                .find(|c| {
                    c.desktop.eq_ignore_ascii_case(&snap.selected_desktop)
                        && c.monitor == display.id
                })
                .map(|c| c.value.clone())
                .unwrap_or_else(|| display.original_wallpaper.clone());

            let w = (display.rect.width() as f32 * scale - 12.0).max(48.0).round();
            let h = (display.rect.height() as f32 * scale - 12.0).max(34.0).round();
            let left = (offset_x + (display.rect.left - min_x) as f32 * scale + 6.0).round();
            let top = (offset_y + (display.rect.top - min_y) as f32 * scale + 6.0).round();

            let solid_color = parse_hex_color(&choice_val);
            let is_video = is_supported_video_path(Path::new(&choice_val));
            let thumb = if solid_color.is_none() && !is_video {
                self.ensure_thumbnail(
                    &choice_val,
                    display.rect.width().max(1) as u32,
                    display.rect.height().max(1) as u32,
                    cx,
                )
            } else {
                None
            };

            let display_id_click = display.id.clone();
            let display_id_hover = display.id.clone();
            let display_id_drop = display.id.clone();
            let display_id_img = display.id.clone();
            let display_id_vid = display.id.clone();
            let display_id_col = display.id.clone();
            let display_id_rst = display.id.clone();
            let choice_for_col = choice_val.clone();

            let card_border_color = if hovered || selected {
                border_selected()
            } else {
                border_subtle()
            };

            let mut card = div()
                .id(("monitor-card", idx))
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h))
                .rounded(px(14.0))
                .overflow_hidden()
                .cursor_pointer()
                .bg(if let Some((r, g, b)) = solid_color {
                    color_from_rgb(r, g, b)
                } else {
                    bg_card()
                })
                .on_hover(cx.listener(move |this, is_hovered: &bool, _, cx| {
                    if *is_hovered {
                        this.hovered_display = Some(display_id_hover.clone());
                    } else if this.hovered_display.as_deref() == Some(display_id_hover.as_str()) {
                        this.hovered_display = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        let now = Instant::now();
                        let is_double = this
                            .last_click
                            .as_ref()
                            .map(|(id, t)| {
                                id == &display_id_click
                                    && now.duration_since(*t) < Duration::from_millis(380)
                            })
                            .unwrap_or(false);
                        this.last_click = Some((display_id_click.clone(), now));
                        this.state.select_display(&display_id_click);
                        if is_double {
                            this.pick_image_for(display_id_click.clone(), cx);
                        }
                        cx.notify();
                    }),
                )
                .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                    this.handle_drop_files(display_id_drop.clone(), paths, cx);
                }));

            if let Some(image_arc) = thumb {
                card = card.child(
                    div()
                        .size_full()
                        .p(px(1.0))
                        .child(
                            img(image_arc)
                                .size_full()
                                .rounded(px(13.0))
                                .object_fit(ObjectFit::Fill),
                        ),
                );
            } else if is_video {
                card = card.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .size_full()
                        .px(px(12.0))
                        .child(icon(ICON_VIDEO, 24.0, text_secondary()))
                        .child(
                            div()
                                .max_w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.0))
                                .text_color(text_secondary())
                                .child(
                                    Path::new(&choice_val)
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("Video")
                                        .to_string(),
                                ),
                        ),
                );
            } else if solid_color.is_none() {
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size_full()
                        .text_size(px(11.0))
                        .text_color(text_muted())
                        .child(
                            Path::new(&choice_val)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("No preview")
                                .to_string(),
                        ),
                );
            }

            // Crisp integer-aligned 1px border frame drawn above the image so rounded corners stay clean
            card = card.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(card_border_color),
            );

            // Frosted translucent glass hover overlay (background stays clearly visible through it!)
            if hovered {
                let compact = w < 250.0;
                let file_meta = if solid_color.is_some() {
                    choice_val.to_uppercase()
                } else {
                    Path::new(&choice_val)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&choice_val)
                        .to_string()
                };

                card = card.child(
                    div()
                        .absolute()
                        .inset(px(1.0))
                        .rounded(px(13.0))
                        .bg(rgba(0x09090b66))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .child(
                            // Floating glass action pill
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .p(px(4.0))
                                .rounded_full()
                                .bg(rgba(0x141418b8))
                                .border_1()
                                .border_color(rgba(0xffffff2e))
                                .child(
                                    div()
                                        .id(("hov-img", idx))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .h(px(28.0))
                                        .px(px(if compact { 8.0 } else { 11.0 }))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff22)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.pick_image_for(display_id_img.clone(), cx);
                                            }),
                                        )
                                        .child(icon(ICON_IMAGE, 13.0, text_primary()))
                                        .when(!compact, |el| {
                                            el.child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(text_primary())
                                                    .child("Image"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id(("hov-vid", idx))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .h(px(28.0))
                                        .px(px(if compact { 8.0 } else { 11.0 }))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff22)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.pick_video_for(display_id_vid.clone(), cx);
                                            }),
                                        )
                                        .child(icon(ICON_VIDEO, 13.0, text_primary()))
                                        .when(!compact, |el| {
                                            el.child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(text_primary())
                                                    .child("Video"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id(("hov-col", idx))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .h(px(28.0))
                                        .px(px(if compact { 8.0 } else { 11.0 }))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff22)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.open_color_picker(
                                                    display_id_col.clone(),
                                                    &choice_for_col,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(icon(ICON_PALETTE, 13.0, text_primary()))
                                        .when(!compact, |el| {
                                            el.child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(text_primary())
                                                    .child("Color"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id(("hov-reset", idx))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff22)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.state.reset_display(&display_id_rst);
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon(ICON_ROTATE_CCW, 12.5, text_secondary())),
                                )
                                .when(is_video, |pill| {
                                    pill.child(
                                        div()
                                            .id(("hov-mute", idx))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .w(px(28.0))
                                            .h(px(28.0))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgba(0xffffff22)))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.state.toggle_video_mute();
                                                    cx.notify();
                                                }),
                                            )
                                            .child(icon(
                                                if snap.video_muted {
                                                    ICON_VOLUME_X
                                                } else {
                                                    ICON_VOLUME
                                                },
                                                13.0,
                                                if snap.video_muted {
                                                    text_secondary()
                                                } else {
                                                    status_active()
                                                },
                                            )),
                                    )
                                }),
                        )
                        // Subtle bottom glass caption
                        .child(
                            div()
                                .absolute()
                                .left(px(10.0))
                                .right(px(10.0))
                                .bottom(px(9.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(rgba(0x0c0c0ea8))
                                        .text_size(px(10.5))
                                        .text_color(text_primary())
                                        .child(format!(
                                            "{} · {}×{}",
                                            display.name,
                                            display.rect.width(),
                                            display.rect.height()
                                        )),
                                )
                                .child(
                                    div()
                                        .max_w(px((w * 0.45).max(60.0)))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(rgba(0x0c0c0ea8))
                                        .text_size(px(10.5))
                                        .text_color(text_secondary())
                                        .child(file_meta),
                                ),
                        ),
                );
            }

            // Minimal monitor number badge in top-left corner
            card = card.child(
                div()
                    .absolute()
                    .left(px(10.0))
                    .top(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(24.0))
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(7.0))
                    .bg(if selected {
                        rgb(0xf4f4f5)
                    } else {
                        rgba(0x141417cc)
                    })
                    .border_1()
                    .border_color(if selected {
                        rgb(0xf4f4f5).into()
                    } else {
                        border_subtle()
                    })
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if selected {
                        cta_text()
                    } else {
                        text_primary()
                    })
                    .child(display.number.clone()),
            );

            canvas = canvas.child(card);
        }

        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .w_full()
            .pb(px(16.0))
            .overflow_hidden()
            .child(canvas)
    }

    /// Ultra-clean minimalist continuous HSV Color Picker popover
    fn render_color_picker_modal(
        &mut self,
        _snap: &AppSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let _display_id = self.color_picker_display.clone()?;

        let (ml, mt) = self.picker_origin(window);
        let sv_img = self.ensure_sv_image();
        let hue_img = self.hue_image.clone();

        let (pr, pg, pb) = hsv_to_rgb(self.picker_h, self.picker_s, self.picker_v);
        // Keep the circular thumb cleanly inside bounds so it never clips at the edges
        let thumb_x = (self.picker_s * (SV_W - 12.0)).clamp(0.0, SV_W - 12.0);
        let thumb_y = ((1.0 - self.picker_v) * (SV_H - 12.0)).clamp(0.0, SV_H - 12.0);
        let hue_thumb_x = ((self.picker_h / 360.0) * (SV_W - 10.0)).clamp(0.0, SV_W - 10.0);

        let hex_display = if self.hex_input.is_empty() {
            "#RRGGBB".to_string()
        } else {
            self.hex_input.clone()
        };

        Some(
            div()
                .id("picker-backdrop")
                .absolute()
                .inset_0()
                .bg(rgba(0x00000040))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.color_picker_display = None;
                        this.picker_drag = PickerDrag::None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("picker-card")
                        .absolute()
                        .left(px(ml))
                        .top(px(mt))
                        .w(px(PICKER_W))
                        .h(px(PICKER_H))
                        .p(px(PICKER_PAD))
                        .rounded(px(12.0))
                        .bg(rgba(0x0e0e11f5))
                        .border_1()
                        .border_color(rgba(0xffffff16))
                        .flex()
                        .flex_col()
                        .gap(px(PICKER_GAP))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        // Continuous 2D SV Gradient Canvas
                        .child(
                            div()
                                .id("picker-sv")
                                .relative()
                                .w(px(SV_W))
                                .h(px(SV_H))
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.picker_drag = PickerDrag::Sv;
                                        this.update_picker_from_pos(
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .child(
                                    img(sv_img)
                                        .size_full()
                                        .rounded(px(8.0))
                                        .object_fit(ObjectFit::Fill),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(thumb_x))
                                        .top(px(thumb_y))
                                        .w(px(12.0))
                                        .h(px(12.0))
                                        .rounded_full()
                                        .border_2()
                                        .border_color(rgb(0xffffff))
                                        .bg(color_from_rgb(pr, pg, pb)),
                                ),
                        )
                        // Ultra-slim Rainbow Hue Slider
                        .child(
                            div()
                                .id("picker-hue")
                                .relative()
                                .w(px(SV_W))
                                .h(px(HUE_H))
                                .rounded_full()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.picker_drag = PickerDrag::Hue;
                                        this.update_picker_from_pos(
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .child(
                                    img(hue_img)
                                        .size_full()
                                        .rounded_full()
                                        .object_fit(ObjectFit::Fill),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(hue_thumb_x))
                                        .top(px(-1.0))
                                        .w(px(10.0))
                                        .h(px(10.0))
                                        .rounded_full()
                                        .border_2()
                                        .border_color(rgb(0xffffff))
                                        .bg(color_from_rgb(pr, pg, pb)),
                                ),
                        )
                        // Tight minimalist bottom row: dot + hex + subtle check
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .h(px(22.0))
                                .px(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(
                                            div()
                                                .w(px(11.0))
                                                .h(px(11.0))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(border_medium())
                                                .bg(color_from_rgb(pr, pg, pb))
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(if self.hex_input.is_empty() {
                                                    text_muted()
                                                } else {
                                                    text_secondary()
                                                })
                                                .child(hex_display),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("picker-done")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(surface_hover()))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.apply_hex_input(cx);
                                                this.color_picker_display = None;
                                                this.picker_drag = PickerDrag::None;
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon(ICON_CHECK, 12.0, text_primary())),
                                ),
                        ),
                ),
        )
    }
}

fn icon(path: &'static str, size_px: f32, color: Hsla) -> impl IntoElement {
    svg()
        .path(path)
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.max(1)
}

fn bgra_to_render_image(buf: image::RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(smallvec![image::Frame::new(buf)]))
}

fn generate_sv_gradient_image(hue: f32) -> Arc<RenderImage> {
    const W: u32 = 160;
    const H: u32 = 96;
    let mut buf = image::RgbaImage::new(W, H);
    let raw: &mut [u8] = buf.as_mut();
    for y in 0..H {
        let v = 1.0 - (y as f32) / ((H - 1) as f32);
        let row_off = (y * W * 4) as usize;
        for x in 0..W {
            let s = (x as f32) / ((W - 1) as f32);
            let (r, g, b) = hsv_to_rgb(hue, s, v);
            let i = row_off + (x as usize) * 4;
            // GPUI RenderImage expects premultiplied BGRA pixels directly (zero PNG encode/decode)
            raw[i] = b;
            raw[i + 1] = g;
            raw[i + 2] = r;
            raw[i + 3] = 255;
        }
    }
    bgra_to_render_image(buf)
}

fn generate_hue_strip_image() -> Arc<RenderImage> {
    const W: u32 = 200;
    const H: u32 = 8;
    let mut buf = image::RgbaImage::new(W, H);
    let raw: &mut [u8] = buf.as_mut();
    for x in 0..W {
        let h = (x as f32 / (W - 1) as f32) * 360.0;
        let (r, g, b) = hsv_to_rgb(h, 1.0, 1.0);
        for y in 0..H {
            let i = ((y * W + x) * 4) as usize;
            raw[i] = b;
            raw[i + 1] = g;
            raw[i + 2] = r;
            raw[i + 3] = 255;
        }
    }
    bgra_to_render_image(buf)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let h = if d < 1e-5 {
        0.0
    } else if (max - rf).abs() < 1e-5 {
        60.0 * (((gf - bf) / d) % 6.0)
    } else if (max - gf).abs() < 1e-5 {
        60.0 * (((bf - rf) / d) + 2.0)
    } else {
        60.0 * (((rf - gf) / d) + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max < 1e-5 { 0.0 } else { d / max };
    (h, s, max)
}

fn load_aspect_cropped_thumbnail(
    path: &str,
    aspect_w: u32,
    aspect_h: u32,
) -> Option<Arc<RenderImage>> {
    let decoded = image::open(path).ok()?;
    let (src_w, src_h) = (decoded.width(), decoded.height());
    if src_w == 0 || src_h == 0 {
        return None;
    }

    let target_ratio = aspect_w as f64 / aspect_h as f64;
    let src_ratio = src_w as f64 / src_h as f64;

    let cropped = if (src_ratio - target_ratio).abs() > 0.01 {
        if src_ratio > target_ratio {
            let new_w = ((src_h as f64 * target_ratio).round() as u32).clamp(1, src_w);
            let x = (src_w - new_w) / 2;
            decoded.crop_imm(x, 0, new_w, src_h)
        } else {
            let new_h = ((src_w as f64 / target_ratio).round() as u32).clamp(1, src_h);
            let y = (src_h - new_h) / 2;
            decoded.crop_imm(0, y, src_w, new_h)
        }
    } else {
        decoded
    };

    // Window is fixed at 717x500; 640x360 is sharper than 1:1 display pixels and uses 55% less RAM
    let mut rgba = if cropped.width() > 640 || cropped.height() > 360 {
        let scale = (640.0 / cropped.width() as f64).min(360.0 / cropped.height() as f64);
        let nw = ((cropped.width() as f64 * scale).round() as u32).max(1);
        let nh = ((cropped.height() as f64 * scale).round() as u32).max(1);
        cropped
            .resize_exact(nw, nh, image::imageops::FilterType::Triangle)
            .to_rgba8()
    } else {
        cropped.to_rgba8()
    };

    // Swizzle RGBA -> BGRA in-place for direct GPU upload (zero PNG encode/decode roundtrip)
    let raw: &mut [u8] = rgba.as_mut();
    for px in raw.chunks_exact_mut(4) {
        px.swap(0, 2);
    }

    Some(bgra_to_render_image(rgba))
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.snapshot();
        let picker_modal = self.render_color_picker_modal(&snap, window, cx);

        div()
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.picker_drag != PickerDrag::None {
                    if event.dragging() {
                        this.update_picker_from_pos(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            window,
                            cx,
                        );
                    } else {
                        this.picker_drag = PickerDrag::None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.picker_drag = PickerDrag::None;
                }),
            )
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_canvas())
            .text_color(text_primary())
            .overflow_hidden()
            .child(self.render_titlebar(&snap, cx))
            .child(self.render_utility_row(&snap, cx))
            .child(self.render_monitor_stage(&snap, window, cx))
            .child(self.render_bottom_actions(&snap, cx))
            .when_some(picker_modal, |el, modal| el.child(modal))
    }
}
