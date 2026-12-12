//! Cross-process signalling between app instances through named events.
//! The resident instance sleeps in WaitForMultipleObjects (event-driven, 0% CPU).

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForMultipleObjects,
};
use windows::core::PCWSTR;

const SHOW_EVENT: &str = "Local\\HotkeyTranslatorShowEvent";
const QUIT_EVENT: &str = "Local\\HotkeyTranslatorQuitEvent";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcMessage {
    Show,
    Quit,
}

impl IpcMessage {
    fn event_name(self) -> &'static str {
        match self {
            Self::Show => SHOW_EVENT,
            Self::Quit => QUIT_EVENT,
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn create_event(name: &str) -> Result<HANDLE, String> {
    let name = wide(name);
    unsafe { CreateEventW(None, false, false, PCWSTR(name.as_ptr())).map_err(|e| e.to_string()) }
}

/// Ask the running instance to show its popup or quit. Returns false if none is listening.
pub fn signal(msg: IpcMessage) -> bool {
    let name = wide(msg.event_name());
    let handle = match unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) } {
        Ok(handle) => handle,
        Err(_) => return false,
    };
    let signalled = unsafe { SetEvent(handle) }.is_ok();
    let _ = unsafe { CloseHandle(handle) };
    signalled
}

/// Start a thread that blocks on the events and calls `on_message` for each signal.
pub fn listen(on_message: impl Fn(IpcMessage) + Send + 'static) -> Result<(), String> {
    // HANDLE is not Send, so move the raw pointers as isize and rebuild
    // the handles inside the listening thread.
    let handles = [create_event(SHOW_EVENT)?, create_event(QUIT_EVENT)?];
    let raw_handles = [handles[0].0 as isize, handles[1].0 as isize];
    std::thread::spawn(move || {
        let handles = [
            HANDLE(raw_handles[0] as *mut _),
            HANDLE(raw_handles[1] as *mut _),
        ];
        loop {
            let result = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            match result.0.wrapping_sub(WAIT_OBJECT_0.0) {
                0 => on_message(IpcMessage::Show),
                1 => {
                    on_message(IpcMessage::Quit);
                    break;
                }
                _ => break,
            }
        }
    });
    Ok(())
}
