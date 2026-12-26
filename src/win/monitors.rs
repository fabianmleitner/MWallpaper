//! Multi-monitor enumeration and minimalist dark "Identify Displays" overlays.

use crate::win::wallpaper::DesktopWallpaperSession;
use crate::win::{decode_wide_slice, encode_wide};
use std::ptr::{null, null_mut};
use std::sync::Once;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    EnumDisplayMonitors, FillRect, GetMonitorInfoW, RoundRect, SelectObject, SetBkMode,
    SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DT_CENTER, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_MEDIUM, FW_SEMIBOLD, HDC, HMONITOR,
    MONITORINFOEXW, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetWindowLongPtrW,
    PeekMessageW, RegisterClassExW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, GWLP_USERDATA, HWND_TOPMOST, LWA_ALPHA, MONITORINFOF_PRIMARY,
    MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_PAINT, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl MonitorRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenInfo {
    pub device_name: String,
    pub rect: MonitorRect,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    pub id: String,
    pub device_name: String,
    pub number: String,
    pub name: String,
    pub rect: MonitorRect,
    pub primary: bool,
    pub original_wallpaper: String,
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam as *mut Vec<ScreenInfo>) };
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmonitor, (&mut info as *mut MONITORINFOEXW).cast()) } != 0 {
        let rc = info.monitorInfo.rcMonitor;
        let device_name = decode_wide_slice(&info.szDevice);
        let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
        list.push(ScreenInfo {
            device_name,
            rect: MonitorRect {
                left: rc.left,
                top: rc.top,
                right: rc.right,
                bottom: rc.bottom,
            },
            primary,
        });
    }
    TRUE
}

pub fn enumerate_screens() -> Vec<ScreenInfo> {
    let mut screens: Vec<ScreenInfo> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enum_monitor_proc),
            (&mut screens as *mut Vec<ScreenInfo>) as LPARAM,
        );
    }
    screens
}

pub fn layout_signature() -> String {
    let mut screens = enumerate_screens();
    screens.sort_by(|a, b| a.device_name.cmp(&b.device_name));
    screens
        .into_iter()
        .map(|s| {
            format!(
                "{}:{},{},{},{}:{}",
                s.device_name, s.rect.left, s.rect.top, s.rect.right, s.rect.bottom, s.primary
            )
        })
        .collect::<Vec<_>>()
        .join("|")
}

pub fn detect_displays(session: &DesktopWallpaperSession) -> Result<Vec<DisplayInfo>, String> {
    let screens = enumerate_screens();
    let count = session.monitor_count()?;
    let mut found: Vec<DisplayInfo> = Vec::new();

    for i in 0..count {
        let Ok(id) = session.monitor_device_path_at(i) else {
            continue;
        };
        let Ok(rc) = session.monitor_rect(&id) else {
            continue;
        };
        let rect = MonitorRect {
            left: rc.left,
            top: rc.top,
            right: rc.right,
            bottom: rc.bottom,
        };
        let Some(screen) = screens.iter().find(|s| s.rect == rect) else {
            continue;
        };
        if found.iter().any(|d| d.device_name == screen.device_name) {
            continue;
        }

        let mut original = session.get_wallpaper(&id).unwrap_or_default();
        if original.is_empty() {
            let color = session.get_background_color().unwrap_or(0);
            original = format!(
                "#{:02X}{:02X}{:02X}",
                color & 0xFF,
                (color >> 8) & 0xFF,
                (color >> 16) & 0xFF
            );
        }

        let number = screen
            .device_name
            .trim_start_matches("\\\\.\\DISPLAY")
            .to_string();
        let name = format!("Display {number}");
        found.push(DisplayInfo {
            id,
            device_name: screen.device_name.clone(),
            number,
            name,
            rect,
            primary: screen.primary,
            original_wallpaper: original,
        });
    }

    if found.is_empty() {
        return Err("Windows reported no active displays.".to_string());
    }

    found.sort_by(|a, b| {
        let an = a.number.parse::<u32>().unwrap_or(u32::MAX);
        let bn = b.number.parse::<u32>().unwrap_or(u32::MAX);
        an.cmp(&bn).then_with(|| a.name.cmp(&b.name))
    });

    Ok(found)
}

// ---------------------------------------------------------------------------
// Minimalist dark "Identify Displays" Win32 overlay badges
// ---------------------------------------------------------------------------

const OVERLAY_CLASS_NAME: &str = "MWallpaperIdentifyOverlay";
static REGISTER_OVERLAY_ONCE: Once = Once::new();

struct OverlayData {
    number: String,
    name: String,
    resolution: String,
}

fn rgb_colorref(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
        let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
        let data_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const OverlayData };
        if !hdc.is_null() && !data_ptr.is_null() {
            let data = unsafe { &*data_ptr };
            let rc = ps.rcPaint;

            unsafe {
                // Pitch-black card background (#08080A) with crisp subtle border (#2B2B2E)
                let bg = CreateSolidBrush(rgb_colorref(8, 8, 10));
                FillRect(hdc, &rc, bg);
                DeleteObject(bg.cast());

                let pen = CreatePen(PS_SOLID, 1, rgb_colorref(46, 46, 50));
                let card_brush = CreateSolidBrush(rgb_colorref(8, 8, 10));
                let old_pen = SelectObject(hdc, pen.cast());
                let old_brush = SelectObject(hdc, card_brush.cast());
                RoundRect(hdc, 1, 1, rc.right - 1, rc.bottom - 1, 18, 18);
                SelectObject(hdc, old_pen);
                SelectObject(hdc, old_brush);
                DeleteObject(pen.cast());
                DeleteObject(card_brush.cast());

                // White circular/rounded badge on the left
                let badge_brush = CreateSolidBrush(rgb_colorref(245, 245, 247));
                let badge_pen = CreatePen(PS_SOLID, 1, rgb_colorref(245, 245, 247));
                let old_pen = SelectObject(hdc, badge_pen.cast());
                let old_brush = SelectObject(hdc, badge_brush.cast());
                RoundRect(hdc, 22, 22, 74, 74, 14, 14);
                SelectObject(hdc, old_pen);
                SelectObject(hdc, old_brush);
                DeleteObject(badge_pen.cast());
                DeleteObject(badge_brush.cast());

                SetBkMode(hdc, TRANSPARENT as i32);

                let font_name = encode_wide("Segoe UI");
                let num_font = CreateFontW(
                    -28,
                    0,
                    0,
                    0,
                    FW_SEMIBOLD as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_DEFAULT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    (DEFAULT_PITCH | FF_DONTCARE) as u32,
                    font_name.as_ptr(),
                );
                let old_font = SelectObject(hdc, num_font.cast());
                SetTextColor(hdc, rgb_colorref(0, 0, 0));
                let mut num_rc = RECT {
                    left: 22,
                    top: 22,
                    right: 74,
                    bottom: 74,
                };
                let mut num_w = encode_wide(&data.number);
                DrawTextW(
                    hdc,
                    num_w.as_mut_ptr(),
                    (num_w.len() - 1) as i32,
                    &mut num_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(hdc, old_font);
                DeleteObject(num_font.cast());

                // Display title
                let title_font = CreateFontW(
                    -20,
                    0,
                    0,
                    0,
                    FW_MEDIUM as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_DEFAULT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    (DEFAULT_PITCH | FF_DONTCARE) as u32,
                    font_name.as_ptr(),
                );
                let old_font = SelectObject(hdc, title_font.cast());
                SetTextColor(hdc, rgb_colorref(245, 245, 247));
                let mut title_rc = RECT {
                    left: 90,
                    top: 24,
                    right: rc.right - 18,
                    bottom: 52,
                };
                let mut title_w = encode_wide(&data.name);
                DrawTextW(
                    hdc,
                    title_w.as_mut_ptr(),
                    (title_w.len() - 1) as i32,
                    &mut title_rc,
                    DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(hdc, old_font);
                DeleteObject(title_font.cast());

                // Resolution subtitle
                let sub_font = CreateFontW(
                    -13,
                    0,
                    0,
                    0,
                    FW_MEDIUM as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_DEFAULT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    (DEFAULT_PITCH | FF_DONTCARE) as u32,
                    font_name.as_ptr(),
                );
                let old_font = SelectObject(hdc, sub_font.cast());
                SetTextColor(hdc, rgb_colorref(148, 148, 154));
                let mut sub_rc = RECT {
                    left: 90,
                    top: 52,
                    right: rc.right - 18,
                    bottom: 74,
                };
                let mut sub_w = encode_wide(&data.resolution);
                DrawTextW(
                    hdc,
                    sub_w.as_mut_ptr(),
                    (sub_w.len() - 1) as i32,
                    &mut sub_rc,
                    DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(hdc, old_font);
                DeleteObject(sub_font.cast());
            }
        }
        unsafe {
            EndPaint(hwnd, &ps);
        }
        return 0;
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

pub fn show_identify_overlays(displays: Vec<DisplayInfo>) {
    if displays.is_empty() {
        return;
    }
    thread::Builder::new()
        .name("identify-overlays".to_string())
        .spawn(move || unsafe {
            let class_w = encode_wide(OVERLAY_CLASS_NAME);
            let hinstance = GetModuleHandleW(null());

            REGISTER_OVERLAY_ONCE.call_once(|| {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(overlay_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: class_w.as_ptr(),
                    hIconSm: null_mut(),
                };
                RegisterClassExW(&wc);
            });

            const W: i32 = 280;
            const H: i32 = 96;

            let mut windows: Vec<(HWND, *mut OverlayData)> = Vec::new();
            for d in &displays {
                let x = d.rect.left + (d.rect.width() - W) / 2;
                let y = d.rect.top + (d.rect.height() - H) / 2;
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                    class_w.as_ptr(),
                    null(),
                    WS_POPUP,
                    x,
                    y,
                    W,
                    H,
                    null_mut(),
                    null_mut(),
                    hinstance,
                    null(),
                );
                if hwnd.is_null() {
                    continue;
                }
                let data = Box::into_raw(Box::new(OverlayData {
                    number: d.number.clone(),
                    name: d.name.clone(),
                    resolution: format!(
                        "{} × {}{}",
                        d.rect.width(),
                        d.rect.height(),
                        if d.primary { " · Primary" } else { "" }
                    ),
                }));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, data as isize);

                let rounded: i32 = 2; // DWMWCP_ROUND
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                    (&rounded as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                SetLayeredWindowAttributes(hwnd, 0, 242, LWA_ALPHA);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    W,
                    H,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                windows.push((hwnd, data));
            }

            let start = std::time::Instant::now();
            let mut msg: MSG = std::mem::zeroed();
            while start.elapsed() < Duration::from_millis(2400) {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                thread::sleep(Duration::from_millis(20));
            }

            for (hwnd, data) in windows {
                DestroyWindow(hwnd);
                drop(Box::from_raw(data));
            }
        })
        .ok();
}
