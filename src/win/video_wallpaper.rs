//! Hardware-accelerated zero-fade desktop wallpaper layer hosted in Windows `WorkerW` behind
//! desktop icons.
//!
//! - **Images & Solid Colors**: Direct3D 11 + DXGI SwapChain (`CopyResource` / `ClearRenderTargetView`
//!   + `Present(0, 0)` — zero shaders, <0.2 ms GPU switch, zero Windows 11 24H2 crossfade).
//! - **Videos**: Hardware-accelerated looping via `mfplay.dll` with instant Pause+Hide / Show+Resume.
//! - **App Exit**: Hides, detaches, and destroys all overlay windows in <1 ms — the user's real
//!   Windows wallpaper underneath is never overwritten.

use crate::win::encode_wide;
use crate::win::monitors::MonitorRect;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Once};
use std::thread::{self, JoinHandle};
use windows::core::Interface;
use windows::Win32::Foundation::HWND as WinHwnd;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_IMMUTABLE,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, IsWindow,
    IsWindowVisible, KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageTimeoutW, SetParent, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, GWL_STYLE, GWLP_USERDATA, HWND_BOTTOM, HWND_MESSAGE, MSG, SMTO_NORMAL,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY, WM_PAINT, WM_SIZE, WM_TIMER, WNDCLASSEXW,
    WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

const MFP_EVENT_TYPE_MEDIAITEM_SET: u32 = 7;
const MFP_EVENT_TYPE_PLAYBACK_ENDED: u32 = 12;
const MF_VIDEO_AR_MODE_NONE: u32 = 0;

const WM_LAYER_SYNC: u32 = WM_APP + 10;
const WM_LAYER_SHUTDOWN: u32 = WM_APP + 11;
const WM_VIDEO_LOOP: u32 = WM_APP + 12;
const WM_VIDEO_MUTE: u32 = WM_APP + 13;
const WM_LAYER_REATTACH: u32 = WM_APP + 14;
const REATTACH_TIMER_ID: usize = 1;

const STATIC_HOST_CLASS: &str = "MWallpaperD3DHost";
const VIDEO_HOST_CLASS: &str = "MWallpaperVideoHost";
const LAYER_CTRL_CLASS: &str = "MWallpaperLayerCtrl";
static REGISTER_LAYER_CLASSES: Once = Once::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerContent {
    Image(String),
    Color(u8, u8, u8),
    Video(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerAssignment {
    pub monitor_id: String,
    pub rect: MonitorRect,
    pub content: LayerContent,
}

// ---------------------------------------------------------------------------
// Shared Direct3D 11 Device + Per-Monitor DXGI FLIP_DISCARD SwapChain
// ---------------------------------------------------------------------------

struct D3dShared {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    tex_cache: HashMap<(String, u32, u32), ID3D11Texture2D>,
}

impl D3dShared {
    fn create() -> Option<Self> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let hr = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        let (Ok(()), Some(device), Some(context)) = (hr, device, context) else {
            return None;
        };
        let dxgi_device: IDXGIDevice = device.cast().ok()?;
        let adapter = unsafe { dxgi_device.GetAdapter().ok()? };
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent().ok()? };
        Some(Self {
            device,
            context,
            factory,
            tex_cache: HashMap::new(),
        })
    }

    fn get_or_load_texture(&mut self, path: &str, w: u32, h: u32) -> Option<ID3D11Texture2D> {
        let key = (path.to_ascii_lowercase(), w, h);
        if let Some(tex) = self.tex_cache.get(&key) {
            return Some(tex.clone());
        }
        if self.tex_cache.len() >= 12 {
            self.tex_cache.clear();
        }
        let tex = load_d3d_texture(&self.device, path, w, h)?;
        self.tex_cache.insert(key, tex.clone());
        Some(tex)
    }
}

struct D3dStaticSlot {
    hwnd: HWND,
    rect: MonitorRect,
    swap_chain: IDXGISwapChain1,
    back_buffer: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    visible: bool,
}

impl D3dStaticSlot {
    fn create(
        shared: &D3dShared,
        ctrl_hwnd: HWND,
        workerw: HWND,
        rect: MonitorRect,
        vx: i32,
        vy: i32,
    ) -> Option<Self> {
        let cls = encode_wide(STATIC_HOST_CLASS);
        let hinst = unsafe { GetModuleHandleW(null()) };
        let x = rect.left - vx;
        let y = rect.top - vy;
        let w = rect.width().max(1);
        let h = rect.height().max(1);

        // DXGI FLIP_DISCARD requires a top-level HWND at swapchain creation time; create as
        // WS_POPUP first, attach the FLIP_DISCARD swapchain, then SetParent into WorkerW.
        let hwnd = unsafe {
            let hw = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                null(),
                WS_POPUP | WS_CLIPSIBLINGS,
                0,
                0,
                w,
                h,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hw.is_null() {
                return None;
            }
            hw
        };

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w as u32,
            Height: h as u32,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };

        let Ok(swap_chain) = (unsafe {
            shared.factory.CreateSwapChainForHwnd(
                &shared.device,
                WinHwnd(hwnd),
                &desc,
                None,
                None,
            )
        }) else {
            unsafe {
                DestroyWindow(hwnd);
            }
            return None;
        };

        let Ok(back_buffer) = (unsafe { swap_chain.GetBuffer::<ID3D11Texture2D>(0) }) else {
            unsafe {
                DestroyWindow(hwnd);
            }
            return None;
        };

        let mut rtv: Option<ID3D11RenderTargetView> = None;
        if unsafe {
            shared
                .device
                .CreateRenderTargetView(&back_buffer, None, Some(&mut rtv))
        }
        .is_err()
        {
            unsafe {
                DestroyWindow(hwnd);
            }
            return None;
        }
        let Some(rtv) = rtv else {
            unsafe {
                DestroyWindow(hwnd);
            }
            return None;
        };

        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctrl_hwnd as isize);
            SetParent(hwnd, workerw);
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                (WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS) as isize,
            );
            SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }

        Some(Self {
            hwnd,
            rect,
            swap_chain,
            back_buffer,
            rtv,
            visible: true,
        })
    }

    fn show_color(&mut self, shared: &D3dShared, r: u8, g: u8, b: u8) {
        if !self.visible {
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.visible = true;
        }

        // Always re-present on sync (<0.1ms GPU clear+flip) so DWM virtual-desktop
        // transitions never leave a stale/discarded FLIP_DISCARD surface behind.
        let rgba = [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0];
        unsafe {
            shared.context.ClearRenderTargetView(&self.rtv, &rgba);
            let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
            shared.context.ClearRenderTargetView(&self.rtv, &rgba);
            let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
        }
    }

    fn show_image(&mut self, shared: &mut D3dShared, path: &str) {
        if !self.visible {
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.visible = true;
        }

        let w = self.rect.width().max(1) as u32;
        let h = self.rect.height().max(1) as u32;

        // Always re-present from GPU texture cache (<0.1ms VRAM blit+flip) so switching
        // back to a virtual desktop always refreshes the DXGI FLIP_DISCARD surface.
        if let Some(tex) = shared.get_or_load_texture(path, w, h) {
            unsafe {
                shared.context.CopyResource(&self.back_buffer, &tex);
                let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
                shared.context.CopyResource(&self.back_buffer, &tex);
                let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
            }
        }
    }

    fn hide(&mut self) {
        if self.visible {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }

    fn destroy(self) {
        unsafe {
            if !self.hwnd.is_null() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                ShowWindow(self.hwnd, SW_HIDE);
                SetParent(self.hwnd, null_mut());
            }
        }
        drop(self.rtv);
        drop(self.back_buffer);
        drop(self.swap_chain);
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

fn load_d3d_texture(device: &ID3D11Device, path: &str, tw: u32, th: u32) -> Option<ID3D11Texture2D> {
    let decoded = image::open(path).ok()?;
    let (src_w, src_h) = (decoded.width(), decoded.height());
    if src_w == 0 || src_h == 0 || tw == 0 || th == 0 {
        return None;
    }

    let target_ratio = tw as f64 / th as f64;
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

    let rgba = if cropped.width() != tw || cropped.height() != th {
        cropped
            .resize_exact(tw, th, image::imageops::FilterType::Triangle)
            .to_rgba8()
    } else {
        cropped.to_rgba8()
    };

    let desc = D3D11_TEXTURE2D_DESC {
        Width: tw,
        Height: th,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };

    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: rgba.as_raw().as_ptr().cast(),
        SysMemPitch: tw * 4,
        SysMemSlicePitch: 0,
    };

    let mut tex: Option<ID3D11Texture2D> = None;
    unsafe {
        device
            .CreateTexture2D(&desc, Some(&init), Some(&mut tex))
            .ok()?;
    }
    tex
}

// ---------------------------------------------------------------------------
// MFPlay COM vtable (verified against Windows SDK 0.61 bindings)
// ---------------------------------------------------------------------------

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
    get_balance: *const c_void,
    set_balance: *const c_void,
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
        return -2147467261;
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
        -2147467262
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

fn find_existing_workerw(progman: HWND) -> Option<HWND> {
    unsafe {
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
                let sibling = unsafe { FindWindowExW(null_mut(), hwnd, worker_cls.as_ptr(), null()) };
                if is_usable_workerw(sibling) {
                    s.workerw = sibling;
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
        None
    }
}

fn find_wallpaper_workerw() -> Option<HWND> {
    unsafe {
        let progman_cls = encode_wide("Progman");
        let progman = FindWindowW(progman_cls.as_ptr(), null());

        // IMPORTANT: Check for an existing WorkerW first! On Windows 11 24H2, sending
        // 0x052C unconditionally destroys the current WorkerW and all child windows inside it.
        if let Some(existing) = find_existing_workerw(progman) {
            return Some(existing);
        }

        if !progman.is_null() {
            let mut result: usize = 0;
            SendMessageTimeoutW(progman, 0x052C, 0xD, 0x1, SMTO_NORMAL, 1000, &mut result);
        }

        if let Some(created) = find_existing_workerw(progman) {
            return Some(created);
        }
        if !progman.is_null() {
            return Some(progman);
        }
        None
    }
}

struct ActiveVideoSlot {
    slot_id: usize,
    path: String,
    rect: MonitorRect,
    hwnd: HWND,
    player: *mut IMFPMediaPlayerRaw,
    visible: bool,
}

impl ActiveVideoSlot {
    fn set_visible(&mut self, show: bool, muted: bool) {
        if self.visible == show {
            return;
        }
        self.visible = show;
        unsafe {
            if show {
                if !self.player.is_null() {
                    let vtbl = &*(*self.player).vtbl;
                    (vtbl.set_mute)(self.player.cast(), if muted { TRUE } else { 0 });
                    (vtbl.set_volume)(self.player.cast(), if muted { 0.0 } else { 1.0 });
                    (vtbl.play)(self.player.cast());
                    (vtbl.update_video)(self.player.cast());
                }
                if !self.hwnd.is_null() {
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                }
            } else {
                if !self.hwnd.is_null() {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
                if !self.player.is_null() {
                    let vtbl = &*(*self.player).vtbl;
                    (vtbl.pause)(self.player.cast());
                }
            }
        }
    }

    fn destroy(self) {
        unsafe {
            if !self.hwnd.is_null() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                ShowWindow(self.hwnd, SW_HIDE);
                SetParent(self.hwnd, null_mut());
            }
            if !self.player.is_null() {
                let vtbl = &*(*self.player).vtbl;
                (vtbl.stop)(self.player.cast());
                (vtbl.shutdown)(self.player.cast());
                (vtbl.release)(self.player.cast());
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
        }
    }

    fn restart_loop(&self, muted: bool) {
        unsafe {
            if self.player.is_null() {
                return;
            }
            let vtbl = &*(*self.player).vtbl;
            let zero = PropVariantI8 {
                vt: 20,
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
                val: 0,
                pad: 0,
            };
            (vtbl.set_mute)(self.player.cast(), if muted { TRUE } else { 0 });
            (vtbl.set_volume)(self.player.cast(), if muted { 0.0 } else { 1.0 });
            (vtbl.set_aspect_ratio_mode)(self.player.cast(), MF_VIDEO_AR_MODE_NONE);
            (vtbl.set_position)(self.player.cast(), &GUID_NULL, &zero);
            (vtbl.play)(self.player.cast());
            (vtbl.update_video)(self.player.cast());
        }
    }

    fn configure_playback(&self, muted: bool) {
        unsafe {
            if self.player.is_null() {
                return;
            }
            let vtbl = &*(*self.player).vtbl;
            (vtbl.set_mute)(self.player.cast(), if muted { TRUE } else { 0 });
            (vtbl.set_volume)(self.player.cast(), if muted { 0.0 } else { 1.0 });
            (vtbl.set_aspect_ratio_mode)(self.player.cast(), MF_VIDEO_AR_MODE_NONE);
            (vtbl.play)(self.player.cast());
            (vtbl.update_video)(self.player.cast());
        }
    }

    fn apply_mute(&self, muted: bool) {
        unsafe {
            if self.player.is_null() {
                return;
            }
            let vtbl = &*(*self.player).vtbl;
            (vtbl.set_mute)(self.player.cast(), if muted { TRUE } else { 0 });
            (vtbl.set_volume)(self.player.cast(), if muted { 0.0 } else { 1.0 });
        }
    }
}

struct LayerWorkerState {
    mfp_create: Option<MfpCreateMediaPlayerFn>,
    d3d: Option<D3dShared>,
    static_slots: HashMap<String, D3dStaticSlot>,
    video_slots: HashMap<String, ActiveVideoSlot>,
    last_assignments: Vec<LayerAssignment>,
    shutting_down: bool,
    next_slot_id: usize,
    muted: bool,
    rx: mpsc::Receiver<Vec<LayerAssignment>>,
}

impl LayerWorkerState {
    fn sync(&mut self, ctrl_hwnd: HWND, assignments: Vec<LayerAssignment>) {
        let Some(workerw) = find_wallpaper_workerw() else {
            return;
        };
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };

        let mut desired_videos: HashMap<String, (MonitorRect, String)> = HashMap::new();
        let mut desired_statics: HashMap<String, (MonitorRect, LayerContent)> = HashMap::new();

        for a in assignments {
            match a.content {
                LayerContent::Video(path) => {
                    desired_videos.insert(a.monitor_id, (a.rect, path));
                }
                other => {
                    desired_statics.insert(a.monitor_id, (a.rect, other));
                }
            }
        }

        // 1. D3D11/DXGI static slots (instant GPU CopyResource / ClearRenderTargetView)
        let static_destroy: Vec<String> = self
            .static_slots
            .iter()
            .filter_map(|(mon_id, slot)| {
                if unsafe { IsWindow(slot.hwnd) } == 0 {
                    return Some(mon_id.clone());
                }
                match desired_statics.get(mon_id) {
                    Some((r, _)) if *r != slot.rect => Some(mon_id.clone()),
                    _ => None,
                }
            })
            .collect();
        for mon_id in static_destroy {
            if let Some(slot) = self.static_slots.remove(&mon_id) {
                slot.destroy();
            }
        }

        for (mon_id, slot) in self.static_slots.iter_mut() {
            if !desired_statics.contains_key(mon_id) {
                slot.hide();
            }
        }

        if !desired_statics.is_empty() && self.d3d.is_none() {
            self.d3d = D3dShared::create();
        }

        if let Some(shared) = self.d3d.as_mut() {
            for (mon_id, (rect, content)) in desired_statics {
                if !self.static_slots.contains_key(&mon_id) {
                    if let Some(slot) =
                        D3dStaticSlot::create(shared, ctrl_hwnd, workerw, rect, vx, vy)
                    {
                        self.static_slots.insert(mon_id.clone(), slot);
                    }
                }
                match content {
                    LayerContent::Color(r, g, b) => {
                        if let Some(slot) = self.static_slots.get_mut(&mon_id) {
                            slot.show_color(shared, r, g, b);
                        }
                    }
                    LayerContent::Image(path) => {
                        if let Some(slot) = self.static_slots.get_mut(&mon_id) {
                            slot.show_image(shared, &path);
                        }
                    }
                    LayerContent::Video(_) => {}
                }
            }
        }

        // 2. MFPlay video slots (Pause+Hide when inactive, Show+Resume when active)
        let video_destroy: Vec<String> = self
            .video_slots
            .iter()
            .filter_map(|(mon_id, slot)| {
                if unsafe { IsWindow(slot.hwnd) } == 0 {
                    return Some(mon_id.clone());
                }
                match desired_videos.get(mon_id) {
                    Some((r, p)) if !p.eq_ignore_ascii_case(&slot.path) || *r != slot.rect => {
                        Some(mon_id.clone())
                    }
                    _ => None,
                }
            })
            .collect();
        for mon_id in video_destroy {
            if let Some(slot) = self.video_slots.remove(&mon_id) {
                slot.destroy();
            }
        }

        let muted = self.muted;
        for (mon_id, slot) in self.video_slots.iter_mut() {
            let active = desired_videos.contains_key(mon_id);
            slot.set_visible(active, muted);
        }

        if let Some(mfp_create) = self.mfp_create {
            let host_cls = encode_wide(VIDEO_HOST_CLASS);
            let hinst = unsafe { GetModuleHandleW(null()) };

            for (mon_id, (rect, path)) in desired_videos {
                if self.video_slots.contains_key(&mon_id) {
                    continue;
                }
                let x = rect.left - vx;
                let y = rect.top - vy;
                let w = rect.width().max(1);
                let h = rect.height().max(1);

                let hwnd = unsafe {
                    let hw = CreateWindowExW(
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
                    if hw.is_null() {
                        continue;
                    }
                    SetParent(hw, workerw);
                    SetWindowPos(
                        hw,
                        HWND_BOTTOM,
                        x,
                        y,
                        w,
                        h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    ShowWindow(hw, SW_SHOWNOACTIVATE);
                    hw
                };

                self.next_slot_id += 1;
                let slot_id = self.next_slot_id;
                let cb = Box::into_raw(Box::new(LoopCallback {
                    vtbl: &LOOP_CALLBACK_VTBL,
                    refs: AtomicU32::new(1),
                    ctrl_hwnd,
                    slot_id,
                }));

                let url_w = encode_wide(&path);
                let mut player: *mut IMFPMediaPlayerRaw = null_mut();
                let hr = unsafe {
                    mfp_create(url_w.as_ptr(), TRUE, 0, cb.cast(), hwnd, &mut player)
                };
                unsafe {
                    cb_release(cb.cast());
                }

                if hr < 0 || player.is_null() {
                    unsafe {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        ShowWindow(hwnd, SW_HIDE);
                        SetParent(hwnd, null_mut());
                        DestroyWindow(hwnd);
                    }
                    continue;
                }

                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctrl_hwnd as isize);
                }

                let slot = ActiveVideoSlot {
                    slot_id,
                    path,
                    rect,
                    hwnd,
                    player,
                    visible: true,
                };
                slot.configure_playback(self.muted);
                self.video_slots.insert(mon_id, slot);
            }
        }
    }

    fn handle_loop_event(&self, slot_id: usize, event_type: u32) {
        if let Some(slot) = self.video_slots.values().find(|s| s.slot_id == slot_id) {
            if event_type == MFP_EVENT_TYPE_PLAYBACK_ENDED {
                slot.restart_loop(self.muted);
            } else if event_type == MFP_EVENT_TYPE_MEDIAITEM_SET {
                slot.configure_playback(self.muted);
            }
        }
    }

    fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        for slot in self.video_slots.values() {
            slot.apply_mute(muted);
        }
    }

    fn clear_all(&mut self) {
        for (_, slot) in self.video_slots.drain() {
            slot.destroy();
        }
        for (_, slot) in self.static_slots.drain() {
            slot.destroy();
        }
        self.d3d = None;
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DESTROY => {
            // If Explorer destroys WorkerW during a Windows 11 24H2 virtual-desktop
            // transition, our child host windows receive WM_DESTROY externally. Notify
            // the controller to reattach onto the newly created WorkerW immediately.
            let ctrl = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND };
            if !ctrl.is_null() {
                unsafe {
                    PostMessageW(ctrl, WM_LAYER_REATTACH, 0, 0);
                }
            }
            0
        }
        WM_PAINT | WM_SIZE => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn layer_ctrl_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut LayerWorkerState };
    match msg {
        WM_LAYER_SYNC => {
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                let mut latest = None;
                while let Ok(batch) = state.rx.try_recv() {
                    latest = Some(batch);
                }
                if let Some(batch) = latest {
                    state.last_assignments = batch.clone();
                    state.sync(hwnd, batch);
                }
            }
            0
        }
        WM_LAYER_REATTACH => {
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                if !state.shutting_down && !state.last_assignments.is_empty() {
                    unsafe {
                        SetTimer(hwnd, REATTACH_TIMER_ID, 40, None);
                    }
                }
            }
            0
        }
        WM_TIMER => {
            if wparam == REATTACH_TIMER_ID && !ptr.is_null() {
                unsafe {
                    KillTimer(hwnd, REATTACH_TIMER_ID);
                }
                let state = unsafe { &mut *ptr };
                if !state.shutting_down && !state.last_assignments.is_empty() {
                    let batch = state.last_assignments.clone();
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
        WM_VIDEO_MUTE => {
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                state.set_muted(wparam != 0);
            }
            0
        }
        WM_LAYER_SHUTDOWN => {
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                state.shutting_down = true;
                state.last_assignments.clear();
                unsafe {
                    KillTimer(hwnd, REATTACH_TIMER_ID);
                }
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

pub struct DesktopLayerManager {
    tx: mpsc::Sender<Vec<LayerAssignment>>,
    ctrl_hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl DesktopLayerManager {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();

        let thread = thread::Builder::new()
            .name("desktop-layer".to_string())
            .spawn(move || unsafe {
                let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
                let hinst = GetModuleHandleW(null());
                let static_cls = encode_wide(STATIC_HOST_CLASS);
                let video_cls = encode_wide(VIDEO_HOST_CLASS);
                let ctrl_cls = encode_wide(LAYER_CTRL_CLASS);

                REGISTER_LAYER_CLASSES.call_once(|| {
                    let wc_static = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        style: 0,
                        lpfnWndProc: Some(host_wnd_proc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinst,
                        hIcon: null_mut(),
                        hCursor: null_mut(),
                        hbrBackground: null_mut(),
                        lpszMenuName: null(),
                        lpszClassName: static_cls.as_ptr(),
                        hIconSm: null_mut(),
                    };
                    RegisterClassExW(&wc_static);

                    let wc_video = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        style: 0,
                        lpfnWndProc: Some(host_wnd_proc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinst,
                        hIcon: null_mut(),
                        hCursor: null_mut(),
                        hbrBackground: null_mut(),
                        lpszMenuName: null(),
                        lpszClassName: video_cls.as_ptr(),
                        hIconSm: null_mut(),
                    };
                    RegisterClassExW(&wc_video);

                    let wc_ctrl = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        style: 0,
                        lpfnWndProc: Some(layer_ctrl_wnd_proc),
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

                let state = Box::into_raw(Box::new(LayerWorkerState {
                    mfp_create: load_mfp_create(),
                    d3d: None,
                    static_slots: HashMap::new(),
                    video_slots: HashMap::new(),
                    last_assignments: Vec::new(),
                    shutting_down: false,
                    next_slot_id: 0,
                    muted: true,
                    rx,
                }));
                SetWindowLongPtrW(ctrl_hwnd, GWLP_USERDATA, state as isize);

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
            .expect("failed to spawn desktop layer thread");

        let ctrl_hwnd = ready_rx.recv().unwrap_or(0);
        Self {
            tx,
            ctrl_hwnd,
            thread: Some(thread),
        }
    }

    pub fn sync(&self, assignments: Vec<LayerAssignment>) {
        if self.ctrl_hwnd == 0 {
            return;
        }
        let _ = self.tx.send(assignments);
        unsafe {
            PostMessageW(self.ctrl_hwnd as HWND, WM_LAYER_SYNC, 0, 0);
        }
    }

    pub fn set_muted(&self, muted: bool) {
        if self.ctrl_hwnd == 0 {
            return;
        }
        unsafe {
            PostMessageW(
                self.ctrl_hwnd as HWND,
                WM_VIDEO_MUTE,
                if muted { 1 } else { 0 },
                0,
            );
        }
    }

    pub fn shutdown(&mut self) {
        if self.ctrl_hwnd != 0 {
            unsafe {
                PostMessageW(self.ctrl_hwnd as HWND, WM_LAYER_SHUTDOWN, 0, 0);
            }
            self.ctrl_hwnd = 0;
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DesktopLayerManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
