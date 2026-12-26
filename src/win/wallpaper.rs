//! Safe Rust wrapper around the Windows `IDesktopWallpaper` COM interface.

use crate::win::encode_wide;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};

const CLSID_DESKTOP_WALLPAPER: GUID = GUID {
    data1: 0xC2CF3110,
    data2: 0x460E,
    data3: 0x4FC1,
    data4: [0xB9, 0xD0, 0x8A, 0x1C, 0x0C, 0x9C, 0xC4, 0xBD],
};

const IID_IDESKTOP_WALLPAPER: GUID = GUID {
    data1: 0xB92B56A9,
    data2: 0x8B55,
    data3: 0x4E14,
    data4: [0x9A, 0x89, 0x01, 0x99, 0xBB, 0xB6, 0xF9, 0x3B],
};

pub const DWPOS_FILL: i32 = 4;

#[repr(C)]
struct IDesktopWallpaperVtbl {
    query_interface: unsafe extern "system" fn(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(this: *mut c_void) -> u32,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
    set_wallpaper: unsafe extern "system" fn(
        this: *mut c_void,
        monitor_id: PCWSTR,
        wallpaper: PCWSTR,
    ) -> HRESULT,
    get_wallpaper: unsafe extern "system" fn(
        this: *mut c_void,
        monitor_id: PCWSTR,
        wallpaper: *mut PWSTR,
    ) -> HRESULT,
    get_monitor_device_path_at: unsafe extern "system" fn(
        this: *mut c_void,
        monitor_index: u32,
        monitor_id: *mut PWSTR,
    ) -> HRESULT,
    get_monitor_device_path_count:
        unsafe extern "system" fn(this: *mut c_void, count: *mut u32) -> HRESULT,
    get_monitor_rect: unsafe extern "system" fn(
        this: *mut c_void,
        monitor_id: PCWSTR,
        display_rect: *mut RECT,
    ) -> HRESULT,
    set_background_color: unsafe extern "system" fn(this: *mut c_void, color: u32) -> HRESULT,
    get_background_color: unsafe extern "system" fn(this: *mut c_void, color: *mut u32) -> HRESULT,
    set_position: unsafe extern "system" fn(this: *mut c_void, position: i32) -> HRESULT,
    get_position: unsafe extern "system" fn(this: *mut c_void, position: *mut i32) -> HRESULT,
}

#[repr(C)]
struct IDesktopWallpaperRaw {
    vtbl: *const IDesktopWallpaperVtbl,
}

/// Initializes COM STA for the lifetime of the current worker thread.
pub struct ComStaGuard {
    initialized: bool,
}

impl ComStaGuard {
    pub fn init() -> Self {
        let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        Self {
            initialized: hr >= 0,
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub struct DesktopWallpaperSession {
    raw: *mut IDesktopWallpaperRaw,
}

fn take_cotask_pwstr(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        CoTaskMemFree(ptr.cast());
        s
    }
}

fn check_hr(hr: HRESULT, op: &str) -> Result<(), String> {
    if hr >= 0 {
        Ok(())
    } else {
        Err(format!("{op} failed (HRESULT 0x{:08X})", hr as u32))
    }
}

impl DesktopWallpaperSession {
    pub fn connect() -> Result<Self, String> {
        let mut out: *mut c_void = null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_DESKTOP_WALLPAPER,
                null_mut(),
                CLSCTX_ALL,
                &IID_IDESKTOP_WALLPAPER,
                &mut out,
            )
        };
        check_hr(hr, "CoCreateInstance(IDesktopWallpaper)")?;
        if out.is_null() {
            return Err("IDesktopWallpaper returned null pointer.".to_string());
        }
        Ok(Self {
            raw: out.cast::<IDesktopWallpaperRaw>(),
        })
    }

    fn vtbl(&self) -> &IDesktopWallpaperVtbl {
        unsafe { &*(*self.raw).vtbl }
    }

    pub fn monitor_count(&self) -> Result<u32, String> {
        let mut count = 0u32;
        let hr = unsafe { (self.vtbl().get_monitor_device_path_count)(self.raw.cast(), &mut count) };
        check_hr(hr, "GetMonitorDevicePathCount")?;
        Ok(count)
    }

    pub fn monitor_device_path_at(&self, index: u32) -> Result<String, String> {
        let mut out: PWSTR = null_mut();
        let hr =
            unsafe { (self.vtbl().get_monitor_device_path_at)(self.raw.cast(), index, &mut out) };
        check_hr(hr, "GetMonitorDevicePathAt")?;
        Ok(take_cotask_pwstr(out))
    }

    pub fn monitor_rect(&self, monitor_id: &str) -> Result<RECT, String> {
        let id_w = encode_wide(monitor_id);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let hr = unsafe { (self.vtbl().get_monitor_rect)(self.raw.cast(), id_w.as_ptr(), &mut rect) };
        check_hr(hr, "GetMonitorRECT")?;
        Ok(rect)
    }

    pub fn get_wallpaper(&self, monitor_id: &str) -> Result<String, String> {
        let id_w = encode_wide(monitor_id);
        let mut out: PWSTR = null_mut();
        let hr = unsafe { (self.vtbl().get_wallpaper)(self.raw.cast(), id_w.as_ptr(), &mut out) };
        check_hr(hr, "GetWallpaper")?;
        Ok(take_cotask_pwstr(out))
    }

    /// Pass `monitor_id = None` to set all monitors in a single Windows shell call.
    pub fn set_wallpaper(&self, monitor_id: Option<&str>, path: &str) -> Result<(), String> {
        let id_w = monitor_id.map(encode_wide);
        let path_w = encode_wide(path);
        let id_ptr = id_w.as_ref().map(|v| v.as_ptr()).unwrap_or(null());
        let hr = unsafe { (self.vtbl().set_wallpaper)(self.raw.cast(), id_ptr, path_w.as_ptr()) };
        check_hr(hr, "SetWallpaper")
    }

    pub fn get_background_color(&self) -> Result<u32, String> {
        let mut color = 0u32;
        let hr = unsafe { (self.vtbl().get_background_color)(self.raw.cast(), &mut color) };
        check_hr(hr, "GetBackgroundColor")?;
        Ok(color)
    }

    pub fn get_position(&self) -> Result<i32, String> {
        let mut pos = 0i32;
        let hr = unsafe { (self.vtbl().get_position)(self.raw.cast(), &mut pos) };
        check_hr(hr, "GetPosition")?;
        Ok(pos)
    }

    pub fn set_position(&self, position: i32) -> Result<(), String> {
        let hr = unsafe { (self.vtbl().set_position)(self.raw.cast(), position) };
        check_hr(hr, "SetPosition")
    }
}

impl Drop for DesktopWallpaperSession {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                (self.vtbl().release)(self.raw.cast());
            }
            self.raw = null_mut();
        }
    }
}
