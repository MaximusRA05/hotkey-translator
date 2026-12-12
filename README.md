# Hotkey Translator

A small Windows tray app for instant translation: select some text anywhere,
press a global hotkey, and a popup shows the translation right at the cursor.
The popup also offers an optional AI explanation powered by OpenRouter.

## Features

- Global hotkey (default: `Alt+Q`, configurable) captures the current
  selection — or opens an empty popup to type/paste text into.
- Translation via Google Translate, with detected language, transliteration
  and dictionary entries when available.
- Optional AI explanations via any OpenRouter model (default `openrouter/free`).
  The API key is stored only in the Windows Credential Manager — never in the
  settings file and never logged.
- Settings window with target language, model, hotkey, autostart and
  auto-AI-explanation toggle. Settings live in
  `%APPDATA%\HotkeyTranslator\settings.json`.
- Per-user Inno Setup installer (`installer/hotkey-translator.iss`); uninstall
  deliberately keeps your settings and stored API key.

## Requirements

- Windows 10/11 (the app uses Win32 APIs, the tray, Credential Manager, etc.)
- To build: Rust (MSVC toolchain) via [rustup](https://rustup.rs/)

## Build

```powershell
git clone <this-repo>
cd hotkey-translator-native
cargo build --release
```

The binary is produced at `target\release\hotkey-translator.exe`.

To build the installer as well (requires
[Inno Setup 6](https://jrsoftware.org/isinfo.php) — `winget install --id JRSoftware.InnoSetup -e`):

```powershell
.\tools\build-installer.ps1
```

## Usage

1. Run `hotkey-translator.exe` — it lives in the system tray.
2. Select text in any app and press `Alt+Q` (or click the tray icon to open
   the popup manually).
3. Edit the text if needed, press **Ctrl+Enter** to translate, **Esc** to close.
4. Optional: open Settings (gear in the popup), paste a free
   [OpenRouter API key](https://openrouter.ai/keys) and press
   **«Зберегти ключ»** to enable AI explanations.

Running a second copy just signals the resident instance to show itself
(or to quit with `--quit`). No telemetry, no accounts.

## Project layout

- `src/main.rs`, `src/app.rs` — entry point and UI wiring (Slint windows, tray)
- `src/core/` — translation/AI message logic
- `src/net/` — Google Translate and OpenRouter clients
- `src/platform/` — Windows capture, hotkeys, system integration
- `src/settings/` — hotkey parsing, settings + secret stores
- `src/ipc.rs` — single-instance signalling between processes
- `ui/app.slint` — popup and settings window UI

## License

MIT for this codebase — see [LICENSE](LICENSE). Note that the Slint UI
toolkit used here is available under GPL-3.0-only **or** Slint's
royalty-free/commercial licenses; those terms apply to the library itself
(see <https://slint.dev/licensing>).

Status: early development (v0.1.0).
