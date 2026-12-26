//! Native Windows system tray icon and DWM window management helpers.

use crate::win::{encode_wide, APP_NAME};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Once, OnceLock};
use std::thread::{self, JoinHandle};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, RGBQUAD,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallWindowProcW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, EnumWindows,
    GetClassNameW, GetCursorPos, GetMessageW, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TrackPopupMenu, TranslateMessage, GWL_STYLE, GWLP_USERDATA, GWLP_WNDPROC, GW_OWNER, HICON,
    HTCAPTION, HWND_MESSAGE, ICONINFO, ICON_BIG, ICON_SMALL, MF_SEPARATOR, MF_STRING, MINMAXINFO,
    MSG, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN, WM_CLOSE, WM_DESTROY,
    WM_GETMINMAXINFO, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCLBUTTONDOWN, WM_NULL, WM_RBUTTONUP,
    WM_SETICON, WM_SETTINGCHANGE, WM_USER, WNDCLASSEXW, WNDPROC, WS_MAXIMIZEBOX,
};

const EMBEDDED_APP_ICON_PNG: &[u8] = include_bytes!("../../assets/AppIcon.png");
const EMBEDDED_TRAY_DARK_PNG: &[u8] = include_bytes!("../../assets/TrayIconDark.png");
const EMBEDDED_TRAY_LIGHT_PNG: &[u8] = include_bytes!("../../assets/TrayIconLight.png");
const TRAY_CLASS_NAME: &str = "MWallpaperTrayMsgWindow";
const TRAY_ICON_UID: u32 = 1;
const WM_TRAY_CALLBACK: u32 = WM_USER + 1;
const WM_TRAY_SHUTDOWN: u32 = WM_USER + 2;

const MENU_ID_OPEN: usize = 1001;
const MENU_ID_IDENTIFY: usize = 1002;
const MENU_ID_TOGGLE_MUTE: usize = 1003;
const MENU_ID_QUIT: usize = 1004;

static REGISTER_CLASS_ONCE: Once = Once::new();
static TRAY_WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static APP_WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static ORIG_APP_WNDPROC: AtomicIsize = AtomicIsize::new(0);
static LOCKED_W: AtomicIsize = AtomicIsize::new(0);
static LOCKED_H: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Show,
    Identify,
    ToggleVideoMute,
    Quit,
}

fn is_windows_taskbar_light_mode() -> bool {
    let subkey_w = encode_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value_w = encode_wide("SystemUsesLightTheme");
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut data_type: u32 = 0;
        let mut val: u32 = 0;
        let mut len: u32 = std::mem::size_of::<u32>() as u32;
        let st = RegQueryValueExW(
            hkey,
            value_w.as_ptr(),
            null_mut(),
            &mut data_type,
            (&mut val as *mut u32).cast(),
            &mut len,
        );
        RegCloseKey(hkey);
        st == 0 && data_type == REG_DWORD && val != 0
    }
}

static APP_ICON_RGBA: OnceLock<Option<image::RgbaImage>> = OnceLock::new();

fn app_icon_source() -> Option<&'static image::RgbaImage> {
    APP_ICON_RGBA
        .get_or_init(|| {
            image::load_from_memory(EMBEDDED_APP_ICON_PNG)
                .ok()
                .map(|img| img.to_rgba8())
        })
        .as_ref()
}

fn rgba_slice_to_hicon(rgba: &[u8], w: u32, h: u32) -> Option<HICON> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }],
    };

    unsafe {
        let mut bits: *mut c_void = null_mut();
        let hbm_color = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbm_color.is_null() || bits.is_null() {
            return None;
        }
        let dst = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (w * h * 4) as usize);
        for i in 0..(w * h) as usize {
            let o = i * 4;
            dst[o] = rgba[o + 2];
            dst[o + 1] = rgba[o + 1];
            dst[o + 2] = rgba[o];
            dst[o + 3] = rgba[o + 3];
        }
        let mask = vec![0u8; ((w * h) / 8) as usize];
        let hbm_mask = CreateBitmap(w as i32, h as i32, 1, 1, mask.as_ptr().cast());
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&icon_info);
        DeleteObject(hbm_color.cast());
        if !hbm_mask.is_null() {
            DeleteObject(hbm_mask.cast());
        }
        if hicon.is_null() {
            None
        } else {
            Some(hicon)
        }
    }
}

fn create_app_hicon(size_px: u32) -> Option<HICON> {
    let src = app_icon_source()?;
    let owned;
    let rgba: &[u8] = if src.width() == size_px && src.height() == size_px {
        src.as_raw()
    } else {
        owned = image::imageops::resize(
            src,
            size_px,
            size_px,
            image::imageops::FilterType::Triangle,
        );
        owned.as_raw()
    };
    rgba_slice_to_hicon(rgba, size_px, size_px)
}

fn create_tray_hicon(light_taskbar: bool) -> Option<HICON> {
    let bytes = if light_taskbar {
        EMBEDDED_TRAY_LIGHT_PNG
    } else {
        EMBEDDED_TRAY_DARK_PNG
    };
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let resized = image::imageops::resize(&img, 32, 32, image::imageops::FilterType::Triangle);
    rgba_slice_to_hicon(resized.as_raw(), 32, 32)
}

struct TrayWindowState {
    tx: mpsc::Sender<TrayCommand>,
    has_video: Arc<AtomicBool>,
    video_muted: Arc<AtomicBool>,
    light_taskbar: bool,
    nid: NOTIFYICONDATAW,
    icon_added: bool,
}

impl TrayWindowState {
    fn refresh_theme_icon(&mut self) {
        let light = is_windows_taskbar_light_mode();
        if light == self.light_taskbar || !self.icon_added {
            return;
        }
        if let Some(new_icon) = create_tray_hicon(light) {
            let old = self.nid.hIcon;
            self.nid.hIcon = new_icon;
            self.nid.uFlags = NIF_ICON;
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &self.nid);
                if !old.is_null() {
                    DestroyIcon(old);
                }
            }
            self.light_taskbar = light;
        }
    }

    fn remove_icon(&mut self) {
        if self.icon_added {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &self.nid);
            }
            self.icon_added = false;
        }
        if !self.nid.hIcon.is_null() {
            unsafe {
                DestroyIcon(self.nid.hIcon);
            }
            self.nid.hIcon = null_mut();
        }
    }
}

fn show_context_menu(
    hwnd: HWND,
    tx: &mpsc::Sender<TrayCommand>,
    has_video: bool,
    video_muted: bool,
) {
    unsafe {
        SetForegroundWindow(hwnd);
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }

        let open_lbl = encode_wide("Open MWallpaper");
        let identify_lbl = encode_wide("Identify Displays");
        let quit_lbl = encode_wide("Quit MWallpaper");

        AppendMenuW(menu, MF_STRING, MENU_ID_OPEN, open_lbl.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_ID_IDENTIFY, identify_lbl.as_ptr());
        if has_video {
            let mute_lbl = encode_wide(if video_muted {
                "Unmute Video"
            } else {
                "Mute Video"
            });
            AppendMenuW(menu, MF_STRING, MENU_ID_TOGGLE_MUTE, mute_lbl.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, MENU_ID_QUIT, quit_lbl.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        ) as usize;
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);

        match cmd {
            MENU_ID_OPEN => {
                let _ = tx.send(TrayCommand::Show);
            }
            MENU_ID_IDENTIFY => {
                let _ = tx.send(TrayCommand::Identify);
            }
            MENU_ID_TOGGLE_MUTE => {
                let _ = tx.send(TrayCommand::ToggleVideoMute);
            }
            MENU_ID_QUIT => {
                let _ = tx.send(TrayCommand::Quit);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayWindowState };
    match msg {
        WM_TRAY_CALLBACK => {
            if !state_ptr.is_null() {
                let state = unsafe { &*state_ptr };
                let event = (lparam as u32) & 0xFFFF;
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        let _ = state.tx.send(TrayCommand::Show);
                    }
                    WM_RBUTTONUP => {
                        show_context_menu(
                            hwnd,
                            &state.tx,
                            state.has_video.load(Ordering::Relaxed),
                            state.video_muted.load(Ordering::Relaxed),
                        );
                    }
                    _ => {}
                }
            }
            0
        }
        WM_SETTINGCHANGE => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).refresh_theme_icon();
                }
            }
            0
        }
        WM_TRAY_SHUTDOWN | WM_CLOSE => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).remove_icon();
                }
            }
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).remove_icon();
                }
            }
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub struct TrayController {
    has_video: Arc<AtomicBool>,
    video_muted: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TrayController {
    pub fn start() -> (Self, mpsc::Receiver<TrayCommand>) {
        let (tx, rx) = mpsc::channel();
        let has_video = Arc::new(AtomicBool::new(false));
        let video_muted = Arc::new(AtomicBool::new(true));
        let hv_thread = has_video.clone();
        let vm_thread = video_muted.clone();

        let handle = thread::Builder::new()
            .name("mwallpaper-tray".to_string())
            .spawn(move || unsafe {
                let class_w = encode_wide(TRAY_CLASS_NAME);
                let hinstance = GetModuleHandleW(null());
                REGISTER_CLASS_ONCE.call_once(|| {
                    let wc = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        style: 0,
                        lpfnWndProc: Some(tray_wnd_proc),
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

                let hwnd = CreateWindowExW(
                    0,
                    class_w.as_ptr(),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    hinstance,
                    null(),
                );
                if hwnd.is_null() {
                    return;
                }
                TRAY_WINDOW_HWND.store(hwnd as isize, Ordering::SeqCst);

                let light_taskbar = is_windows_taskbar_light_mode();
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = TRAY_ICON_UID;
                nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                nid.uCallbackMessage = WM_TRAY_CALLBACK;
                nid.hIcon = create_tray_hicon(light_taskbar).unwrap_or(null_mut());

                let tip_w = encode_wide(APP_NAME);
                let n = tip_w.len().min(nid.szTip.len());
                nid.szTip[..n].copy_from_slice(&tip_w[..n]);

                let icon_added = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
                let state = Box::into_raw(Box::new(TrayWindowState {
                    tx,
                    has_video: hv_thread,
                    video_muted: vm_thread,
                    light_taskbar,
                    nid,
                    icon_added,
                }));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let mut boxed = Box::from_raw(state);
                boxed.remove_icon();
                TRAY_WINDOW_HWND.store(0, Ordering::SeqCst);
            })
            .expect("failed to spawn tray thread");

        (
            Self {
                has_video,
                video_muted,
                thread: Some(handle),
            },
            rx,
        )
    }

    pub fn set_video_state(&self, has_video: bool, muted: bool) {
        self.has_video.store(has_video, Ordering::Relaxed);
        self.video_muted.store(muted, Ordering::Relaxed);
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        let hwnd = TRAY_WINDOW_HWND.load(Ordering::SeqCst) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_TRAY_SHUTDOWN, 0, 0);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// App HWND lookup & dark DWM window controls
// ---------------------------------------------------------------------------

struct FindWindowCtx {
    pid: u32,
    found: HWND,
}

unsafe extern "system" fn enum_app_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam as *mut FindWindowCtx) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid != ctx.pid {
        return TRUE;
    }
    if unsafe { !GetWindow(hwnd, GW_OWNER).is_null() } {
        return TRUE;
    }
    let mut class_buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32) };
    if len <= 0 {
        return TRUE;
    }
    let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
    if class_name == TRAY_CLASS_NAME || class_name == "MWallpaperIdentifyOverlay" {
        return TRUE;
    }
    // GPUI Windows use class names like "Zed::Window" or similar top-level window
    ctx.found = hwnd;
    0
}

pub fn find_app_window() -> Option<HWND> {
    let cached = APP_WINDOW_HWND.load(Ordering::SeqCst) as HWND;
    if !cached.is_null() && unsafe { IsWindow(cached) != 0 } {
        return Some(cached);
    }
    let mut ctx = FindWindowCtx {
        pid: std::process::id(),
        found: null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_app_windows), (&mut ctx as *mut FindWindowCtx) as LPARAM);
    }
    if !ctx.found.is_null() {
        APP_WINDOW_HWND.store(ctx.found as isize, Ordering::SeqCst);
        Some(ctx.found)
    } else {
        None
    }
}

unsafe extern "system" fn locked_size_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let orig = ORIG_APP_WNDPROC.load(Ordering::SeqCst);
    let orig_proc: WNDPROC = if orig != 0 {
        Some(unsafe { std::mem::transmute(orig) })
    } else {
        None
    };

    if msg == WM_GETMINMAXINFO && lparam != 0 {
        let res = unsafe { CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam) };
        let w = LOCKED_W.load(Ordering::SeqCst) as i32;
        let h = LOCKED_H.load(Ordering::SeqCst) as i32;
        if w > 0 && h > 0 {
            let mmi = unsafe { &mut *(lparam as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = w;
            mmi.ptMinTrackSize.y = h;
            mmi.ptMaxTrackSize.x = w;
            mmi.ptMaxTrackSize.y = h;
        }
        return res;
    }

    unsafe { CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam) }
}

pub fn apply_dark_window_frame() {
    let Some(hwnd) = find_app_window() else {
        return;
    };
    unsafe {
        // Lock the window to its exact initial 717x500 DPI-scaled size while keeping WS_THICKFRAME
        // so Windows 11 DWM renders the crisp 1px dark rounded border (zero gray dialog frame).
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) != 0 {
            LOCKED_W.store((rect.right - rect.left) as isize, Ordering::SeqCst);
            LOCKED_H.store((rect.bottom - rect.top) as isize, Ordering::SeqCst);
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_MAXIMIZEBOX as isize));
        if ORIG_APP_WNDPROC.load(Ordering::SeqCst) == 0 {
            let prev =
                SetWindowLongPtrW(hwnd, GWLP_WNDPROC, locked_size_wnd_proc as *const () as isize);
            ORIG_APP_WNDPROC.store(prev, Ordering::SeqCst);
        }
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );

        let dark: i32 = 1;
        let rounded: i32 = 2; // DWMWCP_ROUND
        let caption_bg: u32 = 0x000E_0C0C; // #0C0C0E in BGR
        let border: u32 = 0x0024_2427; // Subtle dark border
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&rounded as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            (&caption_bg as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            (&border as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );

        // Set razor-sharp 256px Taskbar (ICON_BIG) and 32px Window (ICON_SMALL) icons
        if let Some(big) = create_app_hicon(256) {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
        }
        if let Some(small) = create_app_hicon(32) {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        }
    }
}

pub fn show_app_window() {
    let Some(hwnd) = find_app_window() else {
        return;
    };
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        SetForegroundWindow(hwnd);
    }
}

pub fn hide_app_window() {
    let Some(hwnd) = find_app_window() else {
        return;
    };
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
}

pub fn minimize_app_window() {
    let Some(hwnd) = find_app_window() else {
        return;
    };
    unsafe {
        ShowWindow(hwnd, SW_MINIMIZE);
    }
}

pub fn start_window_drag() {
    let Some(hwnd) = find_app_window() else {
        return;
    };
    unsafe {
        ReleaseCapture();
        PostMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
    }
}

pub fn trim_working_set() {
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}
