pub mod desktops;
pub mod monitors;
pub mod tray;
pub mod video_wallpaper;
pub mod wallpaper;

use std::ptr::null;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent};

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
