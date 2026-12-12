#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
// Test-only helpers in these modules (usage stats, in-memory secret store,
// an unused accessor in platform::hotkeys) are dead in non-test builds;
// keep the suppression scoped to them instead of allowing it crate-wide.
#[allow(dead_code)]
mod core;
mod ipc;
mod net;
#[allow(dead_code)]
mod platform;
#[allow(dead_code)]
mod settings;

slint::include_modules!();

fn main() {
    let quit = std::env::args().any(|a| a == "--quit");
    let Some(guard) = platform::system::single_instance_guard() else {
        // Another instance is resident: ask it to quit or to show itself.
        ipc::signal(if quit {
            ipc::IpcMessage::Quit
        } else {
            ipc::IpcMessage::Show
        });
        return;
    };
    if quit {
        return; // nothing running, nothing to quit
    }
    app::run(guard);
}
