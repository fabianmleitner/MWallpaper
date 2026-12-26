#![windows_subsystem = "windows"]

use flate2::read::DeflateDecoder;
use std::ffi::c_void;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, InvalidateRect, RoundRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, FF_DONTCARE, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, LoadCursorW, MessageBoxW, PostQuitMessage, RegisterClassExW,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, CW_USEDEFAULT, GWLP_USERDATA, IDC_ARROW,
    MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SW_SHOW, WM_DESTROY, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW,
    WS_CAPTION, WS_MINIMIZEBOX, WS_SYSMENU,
};

const APP_NAME: &str = "MWallpaper";
const APP_VERSION: &str = "2.0.0";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MWallpaper";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PAYLOAD_DEFLATE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mwallpaper.deflate"));

const WIN_W: i32 = 400;
const WIN_H: i32 = 296;

fn encode_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn msg_box(title: &str, body: &str, flags: u32) -> i32 {
    let t = encode_wide(title);
    let b = encode_wide(body);
    unsafe { MessageBoxW(null_mut(), b.as_ptr(), t.as_ptr(), flags) }
}

fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Programs").join(APP_NAME)
}

fn start_menu_link() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join(format!("{APP_NAME}.lnk"))
}

fn desktop_link() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Desktop").join(format!("{APP_NAME}.lnk"))
}

fn stop_running_app() {
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "MWallpaper.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    std::thread::sleep(std::time::Duration::from_millis(250));
}

// ---------------------------------------------------------------------------
// Native COM IShellLinkW + IPersistFile shortcut creator
// ---------------------------------------------------------------------------

const CLSID_SHELL_LINK: GUID = GUID {
    data1: 0x00021401,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

const IID_ISHELL_LINK_W: GUID = GUID {
    data1: 0x000214F9,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

const IID_IPERSIST_FILE: GUID = GUID {
    data1: 0x0000010B,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

#[repr(C)]
struct IShellLinkWVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _get_path: *const c_void,
    _get_id_list: *const c_void,
    _set_id_list: *const c_void,
    _get_description: *const c_void,
    set_description: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    _get_working_directory: *const c_void,
    set_working_directory: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    _get_arguments: *const c_void,
    _set_arguments: *const c_void,
    _get_hotkey: *const c_void,
    _set_hotkey: *const c_void,
    _get_show_cmd: *const c_void,
    _set_show_cmd: *const c_void,
    _get_icon_location: *const c_void,
    set_icon_location: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    _set_relative_path: *const c_void,
    _resolve: *const c_void,
    set_path: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
}

#[repr(C)]
struct IShellLinkWRaw {
    vtbl: *const IShellLinkWVtbl,
}

#[repr(C)]
struct IPersistFileVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _get_class_id: *const c_void,
    _is_dirty: *const c_void,
    _load: *const c_void,
    save: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

#[repr(C)]
struct IPersistFileRaw {
    vtbl: *const IPersistFileVtbl,
}

fn create_shortcut(link_path: &Path, target_path: &Path, description: &str) {
    unsafe {
        let mut link_ptr: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &CLSID_SHELL_LINK,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut link_ptr,
        );
        if hr < 0 || link_ptr.is_null() {
            return;
        }
        let link = link_ptr as *mut IShellLinkWRaw;
        let vtbl = &*(*link).vtbl;

        let target_w = encode_wide(&target_path.to_string_lossy());
        let dir_w = encode_wide(
            &target_path
                .parent()
                .unwrap_or(Path::new("."))
                .to_string_lossy(),
        );
        let desc_w = encode_wide(description);
        let link_w = encode_wide(&link_path.to_string_lossy());

        (vtbl.set_path)(link_ptr, target_w.as_ptr());
        (vtbl.set_working_directory)(link_ptr, dir_w.as_ptr());
        (vtbl.set_description)(link_ptr, desc_w.as_ptr());
        (vtbl.set_icon_location)(link_ptr, target_w.as_ptr(), 0);

        let mut pf_ptr: *mut c_void = null_mut();
        if (vtbl.query_interface)(link_ptr, &IID_IPERSIST_FILE, &mut pf_ptr) >= 0 && !pf_ptr.is_null()
        {
            let pf = pf_ptr as *mut IPersistFileRaw;
            let pf_vtbl = &*(*pf).vtbl;
            (pf_vtbl.save)(pf_ptr, link_w.as_ptr(), 1);
            (pf_vtbl.release)(pf_ptr);
        }
        (vtbl.release)(link_ptr);
    }
}

// ---------------------------------------------------------------------------
// Registry helpers
// ---------------------------------------------------------------------------

fn reg_set_sz(hkey: HKEY, name: &str, value: &str) {
    let n = encode_wide(name);
    let v = encode_wide(value);
    unsafe {
        RegSetValueExW(
            hkey,
            n.as_ptr(),
            0,
            REG_SZ,
            v.as_ptr().cast(),
            (v.len() * 2) as u32,
        );
    }
}

fn reg_set_dword(hkey: HKEY, name: &str, value: u32) {
    let n = encode_wide(name);
    unsafe {
        RegSetValueExW(
            hkey,
            n.as_ptr(),
            0,
            REG_DWORD,
            (&value as *const u32).cast(),
            4,
        );
    }
}

fn set_autostart(exe_path: &Path, enabled: bool) {
    let subkey = encode_wide(RUN_KEY);
    let name = encode_wide(APP_NAME);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey) == 0 {
            if enabled {
                let cmd = format!("\"{}\" --tray", exe_path.display());
                reg_set_sz(hkey, APP_NAME, &cmd);
            } else {
                RegDeleteValueW(hkey, name.as_ptr());
            }
            RegCloseKey(hkey);
        }
    }
}

fn register_uninstaller(dir: &Path, exe_path: &Path, uninstaller_path: &Path, size_kb: u32) {
    let subkey = encode_wide(UNINSTALL_KEY);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey) == 0 {
            reg_set_sz(hkey, "DisplayName", APP_NAME);
            reg_set_sz(hkey, "DisplayVersion", APP_VERSION);
            reg_set_sz(hkey, "Publisher", "MWallpaper");
            reg_set_sz(hkey, "InstallLocation", &dir.to_string_lossy());
            reg_set_sz(hkey, "DisplayIcon", &format!("{},0", exe_path.display()));
            reg_set_sz(
                hkey,
                "UninstallString",
                &format!("\"{}\" --uninstall", uninstaller_path.display()),
            );
            reg_set_dword(hkey, "EstimatedSize", size_kb);
            reg_set_dword(hkey, "NoModify", 1);
            reg_set_dword(hkey, "NoRepair", 1);
            RegCloseKey(hkey);
        }
    }
}

fn unregister_uninstaller() {
    let subkey = encode_wide(UNINSTALL_KEY);
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, subkey.as_ptr());
        let run_sub = encode_wide(RUN_KEY);
        let name = encode_wide(APP_NAME);
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, run_sub.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) == 0 {
            RegDeleteValueW(hkey, name.as_ptr());
            RegCloseKey(hkey);
        }
    }
}

// ---------------------------------------------------------------------------
// Core Install & Uninstall actions
// ---------------------------------------------------------------------------

fn perform_install(start_menu: bool, desktop: bool, autostart: bool) -> Result<PathBuf, String> {
    stop_running_app();

    let dir = install_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create install folder: {e}"))?;

    let exe_path = dir.join(format!("{APP_NAME}.exe"));
    let uninstaller_path = dir.join("Uninstall.exe");

    let mut decoder = DeflateDecoder::new(PAYLOAD_DEFLATE);
    let mut raw_exe = Vec::with_capacity(7 * 1024 * 1024);
    decoder
        .read_to_end(&mut raw_exe)
        .map_err(|e| format!("Failed to decompress payload: {e}"))?;

    fs::write(&exe_path, &raw_exe).map_err(|e| format!("Failed to write MWallpaper.exe: {e}"))?;

    if let Ok(self_exe) = std::env::current_exe() {
        if self_exe != uninstaller_path {
            let _ = fs::copy(&self_exe, &uninstaller_path);
        }
    }

    if start_menu {
        create_shortcut(
            &start_menu_link(),
            &exe_path,
            "Minimalist per-desktop & per-monitor wallpaper manager",
        );
    }
    if desktop {
        create_shortcut(
            &desktop_link(),
            &exe_path,
            "Minimalist per-desktop & per-monitor wallpaper manager",
        );
    }

    set_autostart(&exe_path, autostart);
    let size_kb = (raw_exe.len() / 1024) as u32;
    register_uninstaller(&dir, &exe_path, &uninstaller_path, size_kb);

    let _ = Command::new(&exe_path).spawn();
    Ok(exe_path)
}

fn perform_uninstall(silent: bool) {
    if !silent {
        let res = msg_box(
            "Uninstall MWallpaper",
            "Remove MWallpaper and its shortcuts from this PC?",
            MB_YESNO | MB_ICONQUESTION,
        );
        if res != 6 {
            // IDYES == 6
            return;
        }
    }

    stop_running_app();
    unregister_uninstaller();
    let _ = fs::remove_file(start_menu_link());
    let _ = fs::remove_file(desktop_link());

    let dir = install_dir();
    let _ = fs::remove_file(dir.join(format!("{APP_NAME}.exe")));

    // Schedule self-deletion of Uninstall.exe and install folder after process exits
    let cmd = format!(
        "ping 127.0.0.1 -n 2 > nul & rd /s /q \"{}\"",
        dir.display()
    );
    let _ = Command::new("cmd")
        .args(["/C", &cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    if !silent {
        msg_box(
            "MWallpaper",
            "MWallpaper has been uninstalled.",
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

// ---------------------------------------------------------------------------
// Minimalist Dark Native Win32 Setup Window
// ---------------------------------------------------------------------------

struct SetupUi {
    start_menu: bool,
    desktop: bool,
    autostart: bool,
    hover_btn: bool,
    installing: bool,
    font_title: HFONT,
    font_body: HFONT,
    font_btn: HFONT,
}

fn rgb_ref(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn make_font(height: i32, weight: i32) -> HFONT {
    let face = encode_wide("Segoe UI");
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    }
}

fn pt_in_rect(x: i32, y: i32, r: RECT) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

const ROW_RECTS: [RECT; 3] = [
    RECT { left: 28, top: 96, right: 356, bottom: 126 },
    RECT { left: 28, top: 132, right: 356, bottom: 162 },
    RECT { left: 28, top: 168, right: 356, bottom: 198 },
];

const BTN_RECT: RECT = RECT {
    left: 28,
    top: 214,
    right: 356,
    bottom: 250,
};

fn draw_checkbox_row(hdc: HDC, font: HFONT, r: RECT, checked: bool, label: &str) {
    unsafe {
        let bx = r.left;
        let by = r.top + 6;
        let bs = 16;

        let pen = CreatePen(
            PS_SOLID,
            1,
            if checked {
                rgb_ref(244, 244, 245)
            } else {
                rgb_ref(68, 68, 76)
            },
        );
        let brush = CreateSolidBrush(if checked {
            rgb_ref(244, 244, 245)
        } else {
            rgb_ref(24, 24, 28)
        });
        let old_p = SelectObject(hdc, pen);
        let old_b = SelectObject(hdc, brush);
        RoundRect(hdc, bx, by, bx + bs, by + bs, 4, 4);
        SelectObject(hdc, old_p);
        SelectObject(hdc, old_b);
        DeleteObject(pen);
        DeleteObject(brush);

        if checked {
            let mut cr = RECT {
                left: bx,
                top: by - 1,
                right: bx + bs,
                bottom: by + bs,
            };
            SetTextColor(hdc, rgb_ref(12, 12, 14));
            let old_f = SelectObject(hdc, font);
            let check = encode_wide("✓");
            DrawTextW(hdc, check.as_ptr(), -1, &mut cr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, old_f);
        }

        let mut tr = RECT {
            left: bx + bs + 10,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        SetTextColor(hdc, rgb_ref(228, 228, 232));
        let old_f = SelectObject(hdc, font);
        let text = encode_wide(label);
        DrawTextW(hdc, text.as_ptr(), -1, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        SelectObject(hdc, old_f);
    }
}

unsafe extern "system" fn setup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupUi };
    match msg {
        WM_PAINT => {
            if !ptr.is_null() {
                let ui = unsafe { &*ptr };
                let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };

                unsafe {
                    let bg = CreateSolidBrush(rgb_ref(12, 12, 14));
                    FillRect(hdc, &ps.rcPaint, bg);
                    DeleteObject(bg);
                    SetBkMode(hdc, TRANSPARENT as i32);

                    // Title
                    let mut tr = RECT { left: 28, top: 22, right: 360, bottom: 52 };
                    SetTextColor(hdc, rgb_ref(244, 244, 245));
                    let old_f = SelectObject(hdc, ui.font_title);
                    let title = encode_wide(&format!("{APP_NAME} {APP_VERSION}"));
                    DrawTextW(hdc, title.as_ptr(), -1, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                    SelectObject(hdc, old_f);

                    // Subtitle
                    let mut sr = RECT { left: 28, top: 52, right: 360, bottom: 76 };
                    SetTextColor(hdc, rgb_ref(136, 136, 148));
                    let old_f = SelectObject(hdc, ui.font_body);
                    let sub = encode_wide("Per-desktop & per-monitor wallpaper manager");
                    DrawTextW(hdc, sub.as_ptr(), -1, &mut sr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                    SelectObject(hdc, old_f);

                    // Checkboxes
                    draw_checkbox_row(hdc, ui.font_body, ROW_RECTS[0], ui.start_menu, "Create Start Menu shortcut");
                    draw_checkbox_row(hdc, ui.font_body, ROW_RECTS[1], ui.desktop, "Create Desktop shortcut");
                    draw_checkbox_row(hdc, ui.font_body, ROW_RECTS[2], ui.autostart, "Launch on Windows startup");

                    // Install button
                    let btn_bg = if ui.installing {
                        rgb_ref(160, 160, 168)
                    } else if ui.hover_btn {
                        rgb_ref(255, 255, 255)
                    } else {
                        rgb_ref(240, 240, 244)
                    };
                    let pen = CreatePen(PS_SOLID, 1, btn_bg);
                    let brush = CreateSolidBrush(btn_bg);
                    let old_p = SelectObject(hdc, pen);
                    let old_b = SelectObject(hdc, brush);
                    RoundRect(hdc, BTN_RECT.left, BTN_RECT.top, BTN_RECT.right, BTN_RECT.bottom, 10, 10);
                    SelectObject(hdc, old_p);
                    SelectObject(hdc, old_b);
                    DeleteObject(pen);
                    DeleteObject(brush);

                    let mut br = BTN_RECT;
                    SetTextColor(hdc, rgb_ref(12, 12, 14));
                    let old_f = SelectObject(hdc, ui.font_btn);
                    let label = encode_wide(if ui.installing { "Installing..." } else { "Install" });
                    DrawTextW(hdc, label.as_ptr(), -1, &mut br, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    SelectObject(hdc, old_f);

                    EndPaint(hwnd, &ps);
                }
                return 0;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            if !ptr.is_null() {
                let ui = unsafe { &mut *ptr };
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let over = pt_in_rect(x, y, BTN_RECT);
                if ui.hover_btn != over {
                    ui.hover_btn = over;
                    unsafe {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if !ptr.is_null() {
                let ui = unsafe { &mut *ptr };
                if ui.installing {
                    return 0;
                }
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let pt = POINT { x, y };
                if pt_in_rect(pt.x, pt.y, ROW_RECTS[0]) {
                    ui.start_menu = !ui.start_menu;
                    unsafe { InvalidateRect(hwnd, null(), 0); }
                } else if pt_in_rect(pt.x, pt.y, ROW_RECTS[1]) {
                    ui.desktop = !ui.desktop;
                    unsafe { InvalidateRect(hwnd, null(), 0); }
                } else if pt_in_rect(pt.x, pt.y, ROW_RECTS[2]) {
                    ui.autostart = !ui.autostart;
                    unsafe { InvalidateRect(hwnd, null(), 0); }
                } else if pt_in_rect(pt.x, pt.y, BTN_RECT) {
                    ui.installing = true;
                    unsafe { InvalidateRect(hwnd, null(), 0); }
                    match perform_install(ui.start_menu, ui.desktop, ui.autostart) {
                        Ok(_) => unsafe {
                            DestroyWindow(hwnd);
                        },
                        Err(err) => {
                            ui.installing = false;
                            unsafe { InvalidateRect(hwnd, null(), 0); }
                            msg_box("Install Error", &err, MB_OK | MB_ICONERROR);
                        }
                    }
                }
            }
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0); }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let uninstall = args.iter().any(|a| a.eq_ignore_ascii_case("--uninstall") || a.eq_ignore_ascii_case("/uninstall"));
    let silent = args.iter().any(|a| a.eq_ignore_ascii_case("--silent") || a.eq_ignore_ascii_case("/S"));

    unsafe {
        let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
    }

    if uninstall {
        perform_uninstall(silent);
        unsafe { CoUninitialize(); }
        return;
    }

    if silent {
        if let Err(err) = perform_install(true, false, true) {
            msg_box("Install Error", &err, MB_OK | MB_ICONERROR);
        }
        unsafe { CoUninitialize(); }
        return;
    }

    unsafe {
        let hinst = GetModuleHandleW(null());
        let cls = encode_wide("MWallpaperSetupWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(setup_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);

        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let x = (sx - WIN_W) / 2;
        let y = (sy - WIN_H) / 2;
        let title = encode_wide("MWallpaper Setup");

        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            if x > 0 { x } else { CW_USEDEFAULT },
            if y > 0 { y } else { CW_USEDEFAULT },
            WIN_W,
            WIN_H,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );

        if !hwnd.is_null() {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast(),
                4,
            );
            let caption = rgb_ref(12, 12, 14);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR as u32,
                (&caption as *const COLORREF).cast(),
                4,
            );
            let border = rgb_ref(36, 36, 41);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&border as *const COLORREF).cast(),
                4,
            );

            let ui = Box::into_raw(Box::new(SetupUi {
                start_menu: true,
                desktop: false,
                autostart: true,
                hover_btn: false,
                installing: false,
                font_title: make_font(20, FW_SEMIBOLD as i32),
                font_body: make_font(13, FW_NORMAL as i32),
                font_btn: make_font(13, FW_MEDIUM as i32),
            }));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ui as isize);
            ShowWindow(hwnd, SW_SHOW);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let ui_box = Box::from_raw(ui);
            DeleteObject(ui_box.font_title);
            DeleteObject(ui_box.font_body);
            DeleteObject(ui_box.font_btn);
        }

        CoUninitialize();
    }
}
