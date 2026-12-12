//! Cursor/monitor geometry, autostart Run-key entries, Windows
//! Credential Manager storage, and the single-instance guard.

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, HANDLE,
    POINT, SetLastError, WIN32_ERROR,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegCreateKeyW, RegDeleteValueW,
    RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows::core::HSTRING;

/// Current cursor position in screen coordinates `(x, y)`.
pub fn cursor_position() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

/// Work area of the monitor nearest `(x, y)` as
/// `(left, top, right, bottom)` — the same field order as `RECT`.
/// Falls back to a nominal 1920x1080 primary area if the monitor
/// query fails.
pub fn work_area_at(x: i32, y: i32) -> (i32, i32, i32, i32) {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let hmonitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let ok = unsafe { GetMonitorInfoW(hmonitor, &mut info) }.0 != 0;
    if ok {
        (
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
        )
    } else {
        (0, 0, 1920, 1080)
    }
}

/// Pure popup placement: put the popup's top-left at `cursor`,
/// clamped so it lies inside `work` (`left, top, right, bottom`).
/// A popup larger than the work area is pinned to its origin.
pub fn clamp_popup(cursor: (i32, i32), size: (i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let w = size.0.max(0);
    let h = size.1.max(0);
    let max_x = right.saturating_sub(w).max(left);
    let max_y = bottom.saturating_sub(h).max(top);
    (cursor.0.clamp(left, max_x), cursor.1.clamp(top, max_y))
}

const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "HotkeyTranslator";

/// Run-key command string for `exe_path`: the quoted exe path.
fn run_command(exe_path: &str) -> String {
    format!("\"{exe_path}\"")
}

fn win32_error(context: &str, err: WIN32_ERROR) -> String {
    format!("{context} (код Win32: {})", err.0)
}

/// Enables (`true`) or disables (`false`) autostart by writing or
/// removing the `HotkeyTranslator` value under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` with the
/// quoted exe path. Disabling when the entry is absent succeeds.
pub fn set_autostart(enabled: bool, exe_path: &str) -> Result<(), String> {
    if enabled {
        set_run_value(exe_path)
    } else {
        delete_run_value()
    }
}

fn set_run_value(exe_path: &str) -> Result<(), String> {
    let subkey = HSTRING::from(RUN_KEY_PATH);
    let mut hkey = windows::Win32::System::Registry::HKEY::default();
    let err = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, &subkey, &mut hkey) };
    if err != ERROR_SUCCESS {
        return Err(win32_error("Не вдалося відкрити ключ автозапуску", err));
    }

    let result = (|hkey| -> Result<(), String> {
        let value_name = HSTRING::from(RUN_VALUE_NAME);
        let command = run_command(exe_path);
        let mut data_wide: Vec<u16> = command.encode_utf16().collect();
        data_wide.push(0);
        let data: &[u8] = unsafe {
            std::slice::from_raw_parts(
                data_wide.as_ptr().cast::<u8>(),
                data_wide.len() * std::mem::size_of::<u16>(),
            )
        };
        let err = unsafe { RegSetValueExW(hkey, &value_name, None, REG_SZ, Some(data)) };
        if err != ERROR_SUCCESS {
            return Err(win32_error("Не вдалося записати ключ автозапуску", err));
        }
        Ok(())
    })(hkey);

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

fn delete_run_value() -> Result<(), String> {
    let subkey = HSTRING::from(RUN_KEY_PATH);
    let mut hkey = windows::Win32::System::Registry::HKEY::default();
    let err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, None, KEY_SET_VALUE, &mut hkey) };
    if err != ERROR_SUCCESS {
        if err == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        return Err(win32_error("Не вдалося відкрити ключ автозапуску", err));
    }

    let value_name = HSTRING::from(RUN_VALUE_NAME);
    let err = unsafe { RegDeleteValueW(hkey, &value_name) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    match err {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        _ => Err(win32_error("Не вдалося видалити ключ автозапуску", err)),
    }
}

/// On launch, refreshes the Run entry to the current exe path when
/// autostart is enabled in the persisted settings (decision 6; the
/// toggle defaults to on). Best-effort: failures are ignored here;
/// [`set_autostart`] surfaces errors when the user toggles it.
pub fn refresh_autostart_if_enabled(exe_path: &str) {
    let enabled = crate::settings::store::settings_path()
        .map(|path| crate::settings::store::Settings::load_from(&path).autostart)
        .unwrap_or(true);
    if enabled {
        let _ = set_autostart(true, exe_path);
    }
}

const CREDENTIAL_SERVICE: &str = "HotkeyTranslator";

/// [`crate::settings::store::SecretStore`] backed by the Windows
/// Credential Manager (via the `keyring` crate, service
/// `HotkeyTranslator`). The secret-store `key` is the credential
/// user name.
#[derive(Debug, Default)]
pub struct CredentialStore;

impl CredentialStore {
    pub fn new() -> Self {
        Self
    }
}

impl crate::settings::store::SecretStore for CredentialStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(CREDENTIAL_SERVICE, key).map_err(|e| e.to_string())?;
        match entry.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(CREDENTIAL_SERVICE, key).map_err(|e| e.to_string())?;
        entry.set_password(value).map_err(|e| e.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(CREDENTIAL_SERVICE, key).map_err(|e| e.to_string())?;
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// RAII handle for the single-instance named mutex. Dropping it
/// releases and closes the mutex.
pub struct Guard {
    handle: HANDLE,
}

// The handle is owned solely by the Guard and only touched on drop.
unsafe impl Send for Guard {}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.handle.0.is_null() {
            return;
        }
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Acquires the single-instance guard. Returns `None` when another
/// instance already holds the named mutex (or the mutex cannot be
/// created).
pub fn single_instance_guard() -> Option<Guard> {
    let name = HSTRING::from("Local\\HotkeyTranslatorSingleInstanceMutex");
    unsafe {
        SetLastError(ERROR_SUCCESS);
    }
    let handle = unsafe { CreateMutexW(None, false, &name) }.ok()?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
        }
        return None;
    }
    Some(Guard { handle })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_keeps_popup_at_cursor_when_space_allows() {
        assert_eq!(
            clamp_popup((100, 100), (400, 300), (0, 0, 1920, 1080)),
            (100, 100)
        );
    }

    #[test]
    fn clamp_pulls_popup_inside_right_and_bottom_edges() {
        assert_eq!(
            clamp_popup((1800, 1000), (400, 300), (0, 0, 1920, 1080)),
            (1520, 780)
        );
    }

    #[test]
    fn clamp_pulls_popup_inside_left_and_top_edges() {
        assert_eq!(
            clamp_popup((-1950, -10), (400, 300), (-1920, 0, 0, 1080)),
            (-1920, 0)
        );
    }

    #[test]
    fn clamp_on_negative_coordinate_monitor() {
        assert_eq!(
            clamp_popup((-100, 100), (400, 300), (-1920, 0, 0, 1080)),
            (-400, 100)
        );
    }

    #[test]
    fn clamp_oversized_popup_pins_to_work_origin() {
        assert_eq!(
            clamp_popup((100, 100), (3000, 2000), (0, 0, 1920, 1080)),
            (0, 0)
        );
    }

    #[test]
    fn run_command_quotes_exe_path_with_spaces() {
        assert_eq!(
            run_command(r"C:\Program Files\HotkeyTranslator\hotkey-translator.exe"),
            r#""C:\Program Files\HotkeyTranslator\hotkey-translator.exe""#
        );
    }

    #[test]
    fn run_command_quotes_simple_exe_path() {
        assert_eq!(
            run_command(r"C:\Apps\hotkey-translator.exe"),
            r#""C:\Apps\hotkey-translator.exe""#
        );
    }
}
