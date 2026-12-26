#![cfg_attr(not(test), windows_subsystem = "windows")]

mod core;
mod state;
mod ui;
mod win;

use crate::state::SharedAppState;
use crate::ui::app_view::AppView;
use crate::ui::icons::EmbeddedIcons;
use crate::ui::{WINDOW_HEIGHT, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WINDOW_WIDTH};
use crate::win::desktops::spawn_desktop_watcher;
use crate::win::tray::{apply_dark_window_frame, trim_working_set, TrayController};
use crate::win::SingleInstance;
use gpui::{
    px, size, App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn report_fatal(msg: &str) {
    let dir = crate::core::profile::app_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("startup-error.log"), msg);
    let title = crate::win::encode_wide("MWallpaper");
    let body = crate::win::encode_wide(msg);
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            windows_sys::Win32::UI::WindowsAndMessaging::MB_OK
                | windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
    }
}

fn main() {
    let start_in_tray = std::env::args().any(|arg| {
        arg.eq_ignore_ascii_case("--tray") || arg.eq_ignore_ascii_case("/tray")
    });

    let instance = match SingleInstance::acquire() {
        Ok(Some(guard)) => guard,
        Ok(None) => return, // Existing instance signaled to show
        Err(e) => {
            report_fatal(&e);
            return;
        }
    };

    let state = match SharedAppState::init() {
        Ok(s) => s,
        Err(e) => {
            report_fatal(&e);
            return;
        }
    };

    let stop_watcher = Arc::new(AtomicBool::new(false));
    let state_for_watcher = state.clone();
    let show_rx = spawn_desktop_watcher(
        instance.activate_event_raw(),
        stop_watcher.clone(),
        move |event| {
            state_for_watcher.handle_watcher_event(event);
        },
    );

    let state_for_app = state.clone();
    let stop_for_quit = stop_watcher.clone();

    Application::new()
        .with_assets(EmbeddedIcons)
        .run(move |cx: &mut App| {
            let state_for_quit = state_for_app.clone();
            let stop_flag = stop_for_quit.clone();
            cx.on_app_quit(move |_| {
                stop_flag.store(true, Ordering::Relaxed);
                state_for_quit.shutdown();
                async {}
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("MWallpaper".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                focus: !start_in_tray,
                show: !start_in_tray,
                is_movable: true,
                is_resizable: true,
                is_minimizable: true,
                window_min_size: Some(size(px(WINDOW_MIN_WIDTH), px(WINDOW_MIN_HEIGHT))),
                ..Default::default()
            };

            let (tray, tray_rx) = TrayController::start();
            let state_for_view = state_for_app.clone();

            let _handle = cx
                .open_window(options, move |window, cx| {
                    cx.new(|cx| {
                        let view = AppView::new(
                            state_for_view,
                            tray,
                            tray_rx,
                            show_rx,
                            !start_in_tray,
                            cx,
                        );
                        if !start_in_tray {
                            view.focus_handle.focus(window);
                        }
                        view
                    })
                })
                .expect("failed to open MWallpaper window");

            cx.foreground_executor()
                .spawn(async move {
                    apply_dark_window_frame();
                    if start_in_tray {
                        trim_working_set();
                    }
                })
                .detach();
        });

    stop_watcher.store(true, Ordering::Relaxed);
    state.shutdown();
    drop(instance);
}
