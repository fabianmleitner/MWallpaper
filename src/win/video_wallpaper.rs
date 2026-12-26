//! Hardware-accelerated looping video wallpaper playback via Windows `mfplay.dll`
//! hosted inside the Windows desktop `WorkerW` layer behind desktop icons.

use crate::win::encode_wide;
use crate::win::monitors::MonitorRect;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Once};
use std::thread::{self, JoinHandle};
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetMessageW, GetSystemMetrics, GetWindowRect, IsWindowVisible, PostMessageW,
    PostQuitMessage, RegisterClassExW, SendMessageTimeoutW, SetParent, SetWindowPos, ShowWindow,
    TranslateMessage, HWND_BOTTOM, HWND_MESSAGE, MSG, SMTO_NORMAL, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY,
    WM_PAINT, WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_VISIBLE,
};

const MFP_EVENT_TYPE_MEDIAITEM_SET: u32 = 7;
const MFP_EVENT_TYPE_PLAYBACK_ENDED: u32 = 12;
const MF_VIDEO_AR_MODE_NONE: u32 = 0;

const WM_VIDEO_SYNC: u32 = WM_APP + 10;
const WM_VIDEO_SHUTDOWN: u32 = WM_APP + 11;
const WM_VIDEO_LOOP: u32 = WM_APP + 12;

const VIDEO_HOST_CLASS: &str = "MWallpaperVideoHost";
const VIDEO_CTRL_CLASS: &str = "MWallpaperVideoCtrl";
static REGISTER_VIDEO_CLASSES: Once = Once::new();

#[repr(C)]
struct PropVariantI8 {
    vt: u16,
    reserved1: u16,
    reserved2: u16,
    reserved3: u16,
    val: i64,
    pad: u64,
}

#[repr(C)]
struct MfpEventHeader {
    event_type: u32,
    hr_event: HRESULT,
    media_player: *mut IMFPMediaPlayerRaw,
    state: u32,
}

#[repr(C)]
struct IMFPMediaPlayerVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    play: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    pause: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    stop: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    frame_step: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    set_position: unsafe extern "system" fn(*mut c_void, *const GUID, *const PropVariantI8) -> HRESULT,
    get_position: *const c_void,
    get_duration: *const c_void,
    set_rate: unsafe extern "system" fn(*mut c_void, f32) -> HRESULT,
    get_rate: *const c_void,
    get_supported_rates: *const c_void,
    get_state: *const c_void,
    create_media_item_from_url: *const c_void,
    create_media_item_from_object: *const c_void,
    set_media_item: *const c_void,
    clear_media_item: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    get_media_item: *const c_void,
    get_volume: *const c_void,
    set_volume: unsafe extern "system" fn(*mut c_void, f32) -> HRESULT,
    get_mute: *const c_void,
    set_mute: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
    get_native_video_size: *const c_void,
    get_ideal_video_size: *const c_void,
    set_video_source_rect: *const c_void,
    get_video_source_rect: *const c_void,
    set_aspect_ratio_mode: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    get_aspect_ratio_mode: *const c_void,
    get_video_window: *const c_void,
    update_video: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    set_border_color: *const c_void,
    get_border_color: *const c_void,
    insert_effect: *const c_void,
    remove_effect: *const c_void,
    remove_all_effects: *const c_void,
    shutdown: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}

#[repr(C)]
struct IMFPMediaPlayerRaw {
    vtbl: *const IMFPMediaPlayerVtbl,
}

#[repr(C)]
struct IMFPMediaPlayerCallbackVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    on_media_player_event: unsafe extern "system" fn(*mut c_void, *const MfpEventHeader),
}

const IID_IUNKNOWN: GUID = GUID {
    data1: 0x00000000,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

const IID_IMFP_CALLBACK: GUID = GUID {
    data1: 0x766C8FFB,
    data2: 0x5FDB,
    data3: 0x4FEA,
    data4: [0xA2, 0x8D, 0xB9, 0x12, 0x99, 0x6F, 0x51, 0xBD],
};

const GUID_NULL: GUID = GUID {
    data1: 0,
    data2: 0,
    data3: 0,
    data4: [0; 8],
};

#[repr(C)]
struct LoopCallback {
    vtbl: *const IMFPMediaPlayerCallbackVtbl,
    refs: AtomicU32,
    ctrl_hwnd: HWND,
    slot_id: usize,
}

static LOOP_CALLBACK_VTBL: IMFPMediaPlayerCallbackVtbl = IMFPMediaPlayerCallbackVtbl {
    query_interface: cb_query_interface,
    add_ref: cb_add_ref,
    release: cb_release,
    on_media_player_event: cb_on_event,
};

unsafe extern "system" fn cb_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || riid.is_null() {
        return -2147467261; // E_POINTER
    }
    let iid = unsafe { &*riid };
    if (iid.data1 == IID_IUNKNOWN.data1 && iid.data4 == IID_IUNKNOWN.data4)
        || (iid.data1 == IID_IMFP_CALLBACK.data1
            && iid.data2 == IID_IMFP_CALLBACK.data2
            && iid.data3 == IID_IMFP_CALLBACK.data3
            && iid.data4 == IID_IMFP_CALLBACK.data4)
    {
        unsafe {
            *ppv = this;
            cb_add_ref(this);
        }
        0
    } else {
        unsafe {
            *ppv = null_mut();
        }
        -2147467262 // E_NOINTERFACE
    }
}

unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
    let cb = unsafe { &*(this as *const LoopCallback) };
    cb.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
    let cb = unsafe { &*(this as *const LoopCallback) };
    let prev = cb.refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        unsafe {
            drop(Box::from_raw(this as *mut LoopCallback));
        }
    }
    prev - 1
}

unsafe extern "system" fn cb_on_event(this: *mut c_void, header: *const MfpEventHeader) {
    if header.is_null() {
        return;
    }
    let cb = unsafe { &*(this as *const LoopCallback) };
    let ev = unsafe { &*header };
    if ev.event_type == MFP_EVENT_TYPE_PLAYBACK_ENDED || ev.event_type == MFP_EVENT_TYPE_MEDIAITEM_SET
    {
        unsafe {
            PostMessageW(cb.ctrl_hwnd, WM_VIDEO_LOOP, cb.slot_id, ev.event_type as isize);
        }
    }
}

type MfpCreateMediaPlayerFn = unsafe extern "system" fn(
    url: PCWSTR,
    start_playback: BOOL,
    creation_options: u32,
    callback: *mut c_void,
    hwnd: HWND,
    player: *mut *mut IMFPMediaPlayerRaw,
) -> HRESULT;

fn load_mfp_create() -> Option<MfpCreateMediaPlayerFn> {
    unsafe {
        let dll = encode_wide("mfplay.dll");
        let module = LoadLibraryW(dll.as_ptr());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, b"MFPCreateMediaPlayer\0".as_ptr())?;
        Some(std::mem::transmute(proc))
    }
}

fn is_usable_workerw(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        if IsWindowVisible(hwnd) == 0 {
            return false;
        }
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut r) == 0 {
            return false;
        }
        (r.right - r.left) >= 200 && (r.bottom - r.top) >= 200
    }
}

/// Finds the Windows desktop `WorkerW` layer behind desktop icons (supports both Win10/11 23H2
/// and Win11 24H2 RaisedDesktop).
fn find_wallpaper_workerw() -> Option<HWND> {
    unsafe {
        let progman_cls = encode_wide("Progman");
        let progman = FindWindowW(progman_cls.as_ptr(), null());
        if !progman.is_null() {
            let mut result: usize = 0;
            SendMessageTimeoutW(progman, 0x052C, 0xD, 0x1, SMTO_NORMAL, 1000, &mut result);
            SendMessageTimeoutW(progman, 0x052C, 0, 0, SMTO_NORMAL, 1000, &mut result);
        }

        // Win11 24H2 RaisedDesktop: WorkerW is a child of Progman directly behind SHELLDLL_DefView
        if !progman.is_null() {
            let worker_cls = encode_wide("WorkerW");
            let child = FindWindowExW(progman, null_mut(), worker_cls.as_ptr(), null());
            if is_usable_workerw(child) {
                return Some(child);
            }
        }

        struct Search {
            workerw: HWND,
        }
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let s = unsafe { &mut *(lparam as *mut Search) };
            let defview_cls = encode_wide("SHELLDLL_DefView");
            let defview = unsafe { FindWindowExW(hwnd, null_mut(), defview_cls.as_ptr(), null()) };
            if !defview.is_null() {
                let worker_cls = encode_wide("WorkerW");
                // Classic Win10/11 23H2: visible top-level WorkerW sibling after DefView's parent
                let sibling = unsafe { FindWindowExW(null_mut(), hwnd, worker_cls.as_ptr(), null()) };
                if is_usable_workerw(sibling) {
                    s.workerw = sibling;
                    return 0;
                }
                let child = unsafe { FindWindowExW(hwnd, null_mut(), worker_cls.as_ptr(), null()) };
                if is_usable_workerw(child) {
                    s.workerw = child;
                    return 0;
                }
            }
            TRUE
        }

        let mut search = Search {
            workerw: null_mut(),
        };
        EnumWindows(Some(enum_proc), (&mut search as *mut Search) as LPARAM);
        if !search.workerw.is_null() {
            return Some(search.workerw);
        }
        if !progman.is_null() {
            return Some(progman);
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoAssignment {
    pub monitor_id: String,
    pub rect: MonitorRect,
    pub path: String,
}

struct ActiveVideoSlot {
    slot_id: usize,
    path: String,
    rect: MonitorRect,
    hwnd: HWND,
    player: *mut IMFPMediaPlayerRaw,
}

impl ActiveVideoSlot {
    fn destroy(self) {
        unsafe {
            if !self.player.is_null() {
                let vtbl = &*(*self.player).vtbl;
                (vtbl.shutdown)(self.player.cast());
                (vtbl.release)(self.player.cast());
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
        }
    }

    fn restart_loop(&self) {
        unsafe {
            if self.player.is_null() {
                return;
            }
            let vtbl = &*(*self.player).vtbl;
            let zero = PropVariantI8 {
                vt: 20, // VT_I8
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
                val: 0,
                pad: 0,
            };
            (vtbl.set_mute)(self.player.cast(), TRUE);
            (vtbl.set_aspect_ratio_mode)(self.player.cast(), MF_VIDEO_AR_MODE_NONE);
            (vtbl.set_position)(self.player.cast(), &GUID_NULL, &zero);
            (vtbl.play)(self.player.cast());
            (vtbl.update_video)(self.player.cast());
        }
    }

    fn configure_playback(&self) {
        unsafe {
            if self.player.is_null() {
                return;
            }
            let vtbl = &*(*self.player).vtbl;
            (vtbl.set_mute)(self.player.cast(), TRUE);
            (vtbl.set_aspect_ratio_mode)(self.player.cast(), MF_VIDEO_AR_MODE_NONE);
            (vtbl.play)(self.player.cast());
            (vtbl.update_video)(self.player.cast());
        }
    }
}

struct VideoWorkerState {
    mfp_create: Option<MfpCreateMediaPlayerFn>,
    slots: HashMap<String, ActiveVideoSlot>,
    next_slot_id: usize,
    rx: mpsc::Receiver<Vec<VideoAssignment>>,
}

impl VideoWorkerState {
    fn sync(&mut self, ctrl_hwnd: HWND, assignments: Vec<VideoAssignment>) {
        // Remove monitors that no longer have a video assignment or changed video/rect
        let mut desired: HashMap<String, VideoAssignment> = HashMap::new();
        for a in assignments {
            desired.insert(a.monitor_id.clone(), a);
        }

        let to_remove: Vec<String> = self
            .slots
            .iter()
            .filter_map(|(mon_id, slot)| match desired.get(mon_id) {
                Some(d) if d.path.eq_ignore_ascii_case(&slot.path) && d.rect == slot.rect => None,
                _ => Some(mon_id.clone()),
            })
            .collect();

        for mon_id in to_remove {
            if let Some(slot) = self.slots.remove(&mon_id) {
                slot.destroy();
            }
        }

        if desired.is_empty() {
            return;
        }

        let Some(mfp_create) = self.mfp_create else {
            return;
        };
        let Some(workerw) = find_wallpaper_workerw() else {
            return;
        };

        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let host_cls = encode_wide(VIDEO_HOST_CLASS);
        let hinst = unsafe { GetModuleHandleW(null()) };

        for (mon_id, assign) in desired {
            if self.slots.contains_key(&mon_id) {
                continue;
            }

            let x = assign.rect.left - vx;
            let y = assign.rect.top - vy;
            let w = assign.rect.width().max(1);
            let h = assign.rect.height().max(1);

            let hwnd = unsafe {
                let h_win = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    host_cls.as_ptr(),
                    null(),
                    WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                    x,
                    y,
                    w,
                    h,
                    workerw,
                    null_mut(),
                    hinst,
                    null(),
                );
                if h_win.is_null() {
                    continue;
                }
                SetParent(h_win, workerw);
                SetWindowPos(
                    h_win,
                    HWND_BOTTOM,
                    x,
                    y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                ShowWindow(h_win, SW_SHOWNOACTIVATE);
                h_win
            };

            self.next_slot_id += 1;
            let slot_id = self.next_slot_id;
            let cb = Box::into_raw(Box::new(LoopCallback {
                vtbl: &LOOP_CALLBACK_VTBL,
                refs: AtomicU32::new(1),
                ctrl_hwnd,
                slot_id,
            }));

            let url_w = encode_wide(&assign.path);
            let mut player: *mut IMFPMediaPlayerRaw = null_mut();
            let hr = unsafe {
                mfp_create(
                    url_w.as_ptr(),
                    TRUE,
                    0,
                    cb.cast(),
                    hwnd,
                    &mut player,
                )
            };
            // Release our initial ref (MFPlay holds its own ref if it succeeded)
            unsafe {
                cb_release(cb.cast());
            }

            if hr < 0 || player.is_null() {
                unsafe {
                    DestroyWindow(hwnd);
                }
                continue;
            }

            let slot = ActiveVideoSlot {
                slot_id,
                path: assign.path,
                rect: assign.rect,
                hwnd,
                player,
            };
            slot.configure_playback();
            self.slots.insert(mon_id, slot);
        }
    }

    fn handle_loop_event(&self, slot_id: usize, event_type: u32) {
        if let Some(slot) = self.slots.values().find(|s| s.slot_id == slot_id) {
            if event_type == MFP_EVENT_TYPE_PLAYBACK_ENDED {
                slot.restart_loop();
            } else if event_type == MFP_EVENT_TYPE_MEDIAITEM_SET {
                slot.configure_playback();
            }
        }
    }

    fn clear_all(&mut self) {
        for (_, slot) in self.slots.drain() {
            slot.destroy();
        }
    }
}

unsafe extern "system" fn video_host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT | WM_SIZE => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn video_ctrl_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
            hwnd,
            windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
        ) as *mut VideoWorkerState
    };
    match msg {
        WM_VIDEO_SYNC => {
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                let mut latest = None;
                while let Ok(batch) = state.rx.try_recv() {
                    latest = Some(batch);
                }
                if let Some(batch) = latest {
                    state.sync(hwnd, batch);
                }
            }
            0
        }
        WM_VIDEO_LOOP => {
            if !ptr.is_null() {
                let state = unsafe { &*ptr };
                state.handle_loop_event(wparam, lparam as u32);
            }
            0
        }
        WM_VIDEO_SHUTDOWN => {
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                state.clear_all();
            }
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub struct VideoWallpaperManager {
    tx: mpsc::Sender<Vec<VideoAssignment>>,
    ctrl_hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl VideoWallpaperManager {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();

        let thread = thread::Builder::new()
            .name("video-wallpaper".to_string())
            .spawn(move || unsafe {
                let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
                let hinst = GetModuleHandleW(null());
                let host_cls = encode_wide(VIDEO_HOST_CLASS);
                let ctrl_cls = encode_wide(VIDEO_CTRL_CLASS);

                REGISTER_VIDEO_CLASSES.call_once(|| {
                    let wc_host = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        style: 0,
                        lpfnWndProc: Some(video_host_wnd_proc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinst,
                        hIcon: null_mut(),
                        hCursor: null_mut(),
                        hbrBackground: null_mut(),
                        lpszMenuName: null(),
                        lpszClassName: host_cls.as_ptr(),
                        hIconSm: null_mut(),
                    };
                    RegisterClassExW(&wc_host);

                    let wc_ctrl = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        style: 0,
                        lpfnWndProc: Some(video_ctrl_wnd_proc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinst,
                        hIcon: null_mut(),
                        hCursor: null_mut(),
                        hbrBackground: null_mut(),
                        lpszMenuName: null(),
                        lpszClassName: ctrl_cls.as_ptr(),
                        hIconSm: null_mut(),
                    };
                    RegisterClassExW(&wc_ctrl);
                });

                let ctrl_hwnd = CreateWindowExW(
                    0,
                    ctrl_cls.as_ptr(),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    hinst,
                    null(),
                );

                let state = Box::into_raw(Box::new(VideoWorkerState {
                    mfp_create: load_mfp_create(),
                    slots: HashMap::new(),
                    next_slot_id: 0,
                    rx,
                }));
                windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                    ctrl_hwnd,
                    windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                    state as isize,
                );

                let _ = ready_tx.send(ctrl_hwnd as isize);

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let mut boxed = Box::from_raw(state);
                boxed.clear_all();
                if hr >= 0 {
                    CoUninitialize();
                }
            })
            .expect("failed to spawn video wallpaper thread");

        let ctrl_hwnd = ready_rx.recv().unwrap_or(0);
        Self {
            tx,
            ctrl_hwnd,
            thread: Some(thread),
        }
    }

    pub fn sync(&self, assignments: Vec<VideoAssignment>) {
        if self.ctrl_hwnd == 0 {
            return;
        }
        let _ = self.tx.send(assignments);
        unsafe {
            PostMessageW(self.ctrl_hwnd as HWND, WM_VIDEO_SYNC, 0, 0);
        }
    }

    pub fn shutdown(&mut self) {
        if self.ctrl_hwnd != 0 {
            unsafe {
                PostMessageW(self.ctrl_hwnd as HWND, WM_VIDEO_SHUTDOWN, 0, 0);
            }
            self.ctrl_hwnd = 0;
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VideoWallpaperManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
