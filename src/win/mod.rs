pub mod desktops;
pub mod monitors;
pub mod tray;
pub mod video_wallpaper;
pub mod wallpaper;

use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};

pub const APP_NAME: &str = "MWallpaper";
const MUTEX_NAME: &str = "Local\\MWallpaper_App";
const ACTIVATE_EVENT_NAME: &str = "Local\\MWallpaper_Show";

pub fn encode_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn decode_wide_slice(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Native Win32 file picker using `GetOpenFileNameW` (replaces `rfd` with zero extra crates).
pub fn pick_file_dialog(title: &str, filter_label: &str, patterns: &str) -> Option<String> {
    let title_w = encode_wide(title);
    let mut filter_w: Vec<u16> = Vec::new();
    filter_w.extend(filter_label.encode_utf16());
    filter_w.push(0);
    filter_w.extend(patterns.encode_utf16());
    filter_w.push(0);
    filter_w.push(0);

    let mut file_buf = vec![0u16; 4096];
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = null_mut();
    ofn.lpstrFilter = filter_w.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title_w.as_ptr();
    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok != 0 {
        let path = decode_wide_slice(&file_buf);
        if !path.is_empty() {
            return Some(path);
        }
    }
    None
}

/// Keeps the single-instance mutex and activation event alive for the process lifetime.
pub struct SingleInstance {
    mutex: HANDLE,
    activate_event: HANDLE,
}

unsafe impl Send for SingleInstance {}
unsafe impl Sync for SingleInstance {}

impl SingleInstance {
    /// Returns `Ok(Some(guard))` if this is the primary instance.
    /// Returns `Ok(None)` if another instance is already running (and signals it to show).
    pub fn acquire() -> Result<Option<Self>, String> {
        let mutex_w = encode_wide(MUTEX_NAME);
        let event_w = encode_wide(ACTIVATE_EVENT_NAME);

        unsafe {
            let mutex = CreateMutexW(null(), 1, mutex_w.as_ptr());
            if mutex.is_null() {
                return Err("Failed to create single-instance mutex.".to_string());
            }
            let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;

            let activate_event = CreateEventW(null(), 0, 0, event_w.as_ptr());
            if activate_event.is_null() {
                CloseHandle(mutex);
                return Err("Failed to create activation event.".to_string());
            }

            if already_exists {
                SetEvent(activate_event);
                CloseHandle(activate_event);
                CloseHandle(mutex);
                return Ok(None);
            }

            Ok(Some(Self {
                mutex,
                activate_event,
            }))
        }
    }

    pub fn activate_event_raw(&self) -> isize {
        self.activate_event as isize
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            if !self.activate_event.is_null() {
                CloseHandle(self.activate_event);
            }
            if !self.mutex.is_null() {
                CloseHandle(self.mutex);
            }
        }
    }
}
