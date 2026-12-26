use crate::win::{decode_wide_slice, encode_wide, APP_NAME};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ,
    KEY_SET_VALUE, REG_BINARY, REG_NOTIFY_CHANGE_LAST_SET, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, WaitForMultipleObjects,
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ProcessIdToSessionId(dwprocessid: u32, psessionid: *mut u32) -> i32;
}

const VIRTUAL_DESKTOPS_SUBKEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops";
const DEFAULT_DESKTOP_ID: &str = "{00000000-0000-0000-0000-000000000000}";
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

fn session_virtual_desktops_subkey() -> Option<String> {
    let mut session_id: u32 = 0;
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
    if ok != 0 {
        Some(format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SessionInfo\\{session_id}\\VirtualDesktops"
        ))
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDesktopInfo {
    pub id: String,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatcherEvent {
    DesktopChanged,
    FallbackTick,
}

fn format_guid_bytes(b: &[u8]) -> Option<String> {
    if b.len() != 16 {
        return None;
    }
    let d1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let d2 = u16::from_le_bytes([b[4], b[5]]);
    let d3 = u16::from_le_bytes([b[6], b[7]]);
    Some(format!(
        "{{{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
        d1, d2, d3, b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    ))
}

fn read_reg_binary(subkey: &str, value_name: &str) -> Option<Vec<u8>> {
    let subkey_w = encode_wide(subkey);
    let name_w = encode_wide(value_name);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut data_type: u32 = 0;
        let mut len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut data_type,
            null_mut(),
            &mut len,
        );
        if status != ERROR_SUCCESS || data_type != REG_BINARY || len == 0 {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let status = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut data_type,
            buf.as_mut_ptr(),
            &mut len,
        );
        RegCloseKey(hkey);
        if status != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(len as usize);
        Some(buf)
    }
}

pub fn read_reg_string(subkey: &str, value_name: &str) -> Option<String> {
    let subkey_w = encode_wide(subkey);
    let name_w = encode_wide(value_name);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut data_type: u32 = 0;
        let mut len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut data_type,
            null_mut(),
            &mut len,
        );
        if status != ERROR_SUCCESS || data_type != REG_SZ || len < 2 {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u16; (len as usize + 1) / 2];
        let status = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut data_type,
            buf.as_mut_ptr().cast(),
            &mut len,
        );
        RegCloseKey(hkey);
        if status != ERROR_SUCCESS {
            return None;
        }
        Some(decode_wide_slice(&buf))
    }
}

pub fn active_desktop_id() -> Option<String> {
    if let Some(bytes) = read_reg_binary(VIRTUAL_DESKTOPS_SUBKEY, "CurrentVirtualDesktop") {
        if let Some(guid) = format_guid_bytes(&bytes) {
            return Some(guid);
        }
    }
    if let Some(session_key) = session_virtual_desktops_subkey() {
        if let Some(bytes) = read_reg_binary(&session_key, "CurrentVirtualDesktop") {
            if let Some(guid) = format_guid_bytes(&bytes) {
                return Some(guid);
            }
        }
    }
    None
}

pub fn virtual_desktop_ids() -> Vec<String> {
    let Some(bytes) = read_reg_binary(VIRTUAL_DESKTOPS_SUBKEY, "VirtualDesktopIDs") else {
        return Vec::new();
    };
    bytes
        .chunks_exact(16)
        .filter_map(format_guid_bytes)
        .collect()
}

pub fn desktop_name(id: &str, index: usize) -> String {
    let subkey = format!("{VIRTUAL_DESKTOPS_SUBKEY}\\Desktops\\{id}");
    match read_reg_string(&subkey, "Name") {
        Some(name) if !name.trim().is_empty() => name.trim().to_string(),
        _ => format!("Desktop {}", index + 1),
    }
}

pub fn desktop_registry_wallpaper(id: &str) -> Option<String> {
    let subkey = format!("{VIRTUAL_DESKTOPS_SUBKEY}\\Desktops\\{id}");
    read_reg_string(&subkey, "Wallpaper").filter(|s| !s.trim().is_empty())
}

pub fn list_desktops() -> Result<(Vec<VirtualDesktopInfo>, String), String> {
    let ids = virtual_desktop_ids();
    if ids.is_empty() {
        // Windows 10 (and fresh Windows 11) omit VirtualDesktopIDs until a second desktop is
        // created. Fall back gracefully to a single active "Desktop 1".
        let active = active_desktop_id().unwrap_or_else(|| DEFAULT_DESKTOP_ID.to_string());
        let name = if active == DEFAULT_DESKTOP_ID {
            "Desktop 1".to_string()
        } else {
            desktop_name(&active, 0)
        };
        return Ok((
            vec![VirtualDesktopInfo {
                id: active.clone(),
                name,
                is_active: true,
            }],
            active,
        ));
    }
    let active = active_desktop_id()
        .filter(|id| ids.iter().any(|x| x.eq_ignore_ascii_case(id)))
        .or_else(|| ids.first().cloned())
        .ok_or_else(|| "Could not detect active Windows virtual desktop.".to_string())?;

    let list = ids
        .iter()
        .enumerate()
        .map(|(i, id)| VirtualDesktopInfo {
            id: id.clone(),
            name: desktop_name(id, i),
            is_active: id.eq_ignore_ascii_case(&active),
        })
        .collect();

    Ok((list, active))
}

pub fn autostart_command() -> String {
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{APP_NAME}.exe"));
    format!("\"{exe}\" --tray")
}

pub fn is_autostart_enabled() -> bool {
    let expected = autostart_command();
    read_reg_string(RUN_SUBKEY, APP_NAME)
        .map(|val| val.eq_ignore_ascii_case(&expected))
        .unwrap_or(false)
}

pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let subkey_w = encode_wide(RUN_SUBKEY);
    let name_w = encode_wide(APP_NAME);
    unsafe {
        let mut hkey: HKEY = null_mut();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut hkey,
            null_mut(),
        );
        if status != ERROR_SUCCESS {
            return Err(format!("Failed to open Run registry key (code {status})."));
        }

        let result = if enabled {
            let cmd_w = encode_wide(&autostart_command());
            let byte_len = (cmd_w.len() * 2) as u32;
            let st = RegSetValueExW(
                hkey,
                name_w.as_ptr(),
                0,
                REG_SZ,
                cmd_w.as_ptr().cast(),
                byte_len,
            );
            if st == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("Failed to enable autostart (code {st})."))
            }
        } else {
            let st = RegDeleteValueW(hkey, name_w.as_ptr());
            if st == ERROR_SUCCESS || st == 2 {
                // 2 = ERROR_FILE_NOT_FOUND
                Ok(())
            } else {
                Err(format!("Failed to disable autostart (code {st})."))
            }
        };

        RegCloseKey(hkey);
        result
    }
}

/// Spawns a persistent background thread watching `VirtualDesktops` via `RegNotifyChangeKeyValue`
/// and listening for single-instance activation events.
///
/// `on_event` is invoked immediately on the watcher thread (<0.5 ms after the kernel signal) so
/// wallpaper switches fire without waiting for any UI poll interval.
pub fn spawn_desktop_watcher<F>(
    activate_event_raw: isize,
    stop_flag: Arc<AtomicBool>,
    on_event: F,
) -> mpsc::Receiver<()>
where
    F: Fn(WatcherEvent) + Send + 'static,
{
    let (show_tx, show_rx) = mpsc::channel();
    thread::Builder::new()
        .name("desktop-watcher".to_string())
        .spawn(move || unsafe {
            let reg_signal = CreateEventW(null(), 0, 0, null());
            if reg_signal.is_null() {
                return;
            }
            let activate_handle = activate_event_raw as HANDLE;
            let subkey_w = encode_wide(VIRTUAL_DESKTOPS_SUBKEY);
            let session_subkey_w = session_virtual_desktops_subkey().map(|s| encode_wide(&s));

            while !stop_flag.load(Ordering::Relaxed) {
                let mut hkey: HKEY = null_mut();
                if RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    subkey_w.as_ptr(),
                    0,
                    KEY_NOTIFY | KEY_READ,
                    &mut hkey,
                ) != ERROR_SUCCESS
                {
                    hkey = null_mut();
                }

                let mut session_hkey: HKEY = null_mut();
                if let Some(ref sk) = session_subkey_w {
                    if RegOpenKeyExW(
                        HKEY_CURRENT_USER,
                        sk.as_ptr(),
                        0,
                        KEY_NOTIFY | KEY_READ,
                        &mut session_hkey,
                    ) != ERROR_SUCCESS
                    {
                        session_hkey = null_mut();
                    }
                }

                if hkey.is_null() && session_hkey.is_null() {
                    if !activate_handle.is_null() {
                        let wait = WaitForMultipleObjects(1, &activate_handle, 0, 2_000);
                        if wait == WAIT_OBJECT_0 {
                            let _ = show_tx.send(());
                        }
                    } else {
                        thread::sleep(std::time::Duration::from_millis(1000));
                    }
                    on_event(WatcherEvent::FallbackTick);
                    continue;
                }

                let mut armed = false;
                while !stop_flag.load(Ordering::Relaxed) {
                    if !armed {
                        let mut ok_any = false;
                        if !hkey.is_null()
                            && RegNotifyChangeKeyValue(
                                hkey,
                                0,
                                REG_NOTIFY_CHANGE_LAST_SET,
                                reg_signal,
                                1,
                            ) == ERROR_SUCCESS
                        {
                            ok_any = true;
                        }
                        if !session_hkey.is_null()
                            && RegNotifyChangeKeyValue(
                                session_hkey,
                                0,
                                REG_NOTIFY_CHANGE_LAST_SET,
                                reg_signal,
                                1,
                            ) == ERROR_SUCCESS
                        {
                            ok_any = true;
                        }
                        if !ok_any {
                            break;
                        }
                        armed = true;
                        on_event(WatcherEvent::DesktopChanged);
                    }

                    let handles = if activate_handle.is_null() {
                        vec![reg_signal]
                    } else {
                        vec![reg_signal, activate_handle]
                    };

                    let wait = WaitForMultipleObjects(
                        handles.len() as u32,
                        handles.as_ptr(),
                        0,
                        15_000,
                    );

                    if wait == WAIT_OBJECT_0 {
                        armed = false;
                    } else if wait == WAIT_OBJECT_0 + 1 {
                        let _ = show_tx.send(());
                    } else if wait == WAIT_TIMEOUT {
                        on_event(WatcherEvent::FallbackTick);
                    } else {
                        break;
                    }
                }

                if !hkey.is_null() {
                    RegCloseKey(hkey);
                }
                if !session_hkey.is_null() {
                    RegCloseKey(session_hkey);
                }
                if !stop_flag.load(Ordering::Relaxed) {
                    thread::sleep(std::time::Duration::from_millis(250));
                }
            }

            CloseHandle(reg_signal);
        })
        .expect("failed to spawn desktop watcher thread");

    show_rx
}

#[cfg(test)]
mod tests {
    use super::format_guid_bytes;

    #[test]
    fn formats_windows_guid_bytes_correctly() {
        let bytes: [u8; 16] = [
            0x78, 0x56, 0x34, 0x12, // Data1 LE -> 12345678
            0xbc, 0x9a, // Data2 LE -> 9abc
            0xf0, 0xde, // Data3 LE -> def0
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88,
        ];
        assert_eq!(
            format_guid_bytes(&bytes).as_deref(),
            Some("{12345678-9abc-def0-1122-334455667788}")
        );
    }
}
