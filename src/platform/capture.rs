//! Selection capture via a synthetic Ctrl+C (design decision 1).
//!
//! The previous clipboard text and the clipboard sequence number are
//! saved, a synthetic Ctrl+C is sent to the foreground app, and success
//! is detected by polling [`GetClipboardSequenceNumber`] for up to
//! ~300 ms. Afterwards the previous clipboard text is restored (or the
//! clipboard is cleared when it held no text). No background loops.

use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_C, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

/// Result of a synthetic-Ctrl+C selection capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureResult {
    /// Text copied from the foreground app.
    Captured(String),
    /// No selection was copied (sequence number never changed, or the
    /// copied content was not readable text).
    NoSelection,
}

/// Handle of the currently foreground window, as an `isize` (0 if none).
pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

/// Returns keyboard focus to a previously remembered window.
pub fn focus_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Captures the current selection from the foreground app.
///
/// Callers that need to return focus afterwards should snapshot
/// [`foreground_window`] before showing their own window, then call
/// [`focus_window`] with it.
pub fn capture_selection() -> CaptureResult {
    // Remember the invoking foreground window per decision 1; the
    // synthetic Ctrl+C below targets whatever is foreground. Callers
    // snapshot the same handle via `foreground_window()` when they
    // need it for focus restoration after showing a popup.
    let _invoking_window = foreground_window();

    let mut clipboard = arboard::Clipboard::new().ok();
    let previous_text = clipboard.as_mut().and_then(|cb| cb.get_text().ok());
    let sequence_before = unsafe { GetClipboardSequenceNumber() };

    release_held_modifiers();
    send_ctrl_c();

    // Poll (bounded, foreground-blocking) for the copy to land.
    let deadline = Instant::now() + Duration::from_millis(300);
    let mut changed = unsafe { GetClipboardSequenceNumber() } != sequence_before;
    while !changed && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        changed = unsafe { GetClipboardSequenceNumber() } != sequence_before;
    }
    if !changed {
        return CaptureResult::NoSelection;
    }

    let captured = clipboard.as_mut().and_then(|cb| cb.get_text().ok());

    // Restore the previous clipboard text, or clear it when the
    // previous content was not text (accepted text-only limitation).
    if let Some(cb) = clipboard.as_mut() {
        match &previous_text {
            Some(text) => {
                let _ = cb.set_text(text.clone());
            }
            None => {
                let _ = cb.clear();
            }
        }
    }

    match captured {
        Some(text) => CaptureResult::Captured(text),
        None => CaptureResult::NoSelection,
    }
}

/// Releases Alt and Shift when physically held (e.g. the invoking
/// Alt+Q hotkey may still be down), so they do not corrupt the
/// synthetic Ctrl+C. Nothing else is restored afterwards.
fn release_held_modifiers() {
    let mut ups: Vec<INPUT> = Vec::new();
    for vk in [VK_MENU, VK_SHIFT] {
        if is_key_down(vk) {
            ups.push(keyboard_input(vk, true));
        }
    }
    send_inputs(&ups);
}

fn is_key_down(vk: VIRTUAL_KEY) -> bool {
    let state = unsafe { GetAsyncKeyState(vk.0 as i32) };
    (state as u16) & 0x8000 != 0
}

fn send_ctrl_c() {
    let inputs = [
        keyboard_input(VK_CONTROL, false),
        keyboard_input(VK_C, false),
        keyboard_input(VK_C, true),
        keyboard_input(VK_CONTROL, true),
    ];
    send_inputs(&inputs);
}

fn keyboard_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_inputs(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT_KEYBOARD, KEYEVENTF_KEYUP, VK_C};

    #[test]
    fn key_down_input_carries_virtual_key_without_keyup_flag() {
        let input = keyboard_input(VK_C, false);
        assert_eq!(input.r#type, INPUT_KEYBOARD);
        let ki = unsafe { input.Anonymous.ki };
        assert_eq!(ki.wVk, VK_C);
        assert_eq!(ki.dwFlags, KEYBD_EVENT_FLAGS(0));
    }

    #[test]
    fn key_up_input_sets_keyup_flag() {
        let input = keyboard_input(VK_C, true);
        let ki = unsafe { input.Anonymous.ki };
        assert_eq!(ki.wVk, VK_C);
        assert_eq!(ki.dwFlags, KEYEVENTF_KEYUP);
    }
}
