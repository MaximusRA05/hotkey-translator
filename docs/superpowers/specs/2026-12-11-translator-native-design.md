# Hotkey Translator Native — Design

Date: 2026-12-11
Status: awaiting owner approval after builder check
Origin: native Windows version of `C:\projects\chrome-hotkey-translator`

## Intent and why

The Chrome extension translates selected text in the browser with Alt+T
(Google Translate + optional OpenRouter AI explanation), including a PDF
sidepanel flow. The owner wants the same tool as a standalone Windows app
that works in **any** program (PDF readers, Word, messengers), resident in
the system tray, invoked by a global hotkey.

## Goals

- Tray-resident Windows app; global hotkey shows a translator popup near the
  cursor, prefilled with the current selection from any application.
- Translation behavior matches the extension: Google Translate via the
  unofficial `translate.googleapis.com` endpoint, dictionary variants,
  auto-detect source language, auto-reverse to English when the text is
  already in the target language (and target is not English).
- Optional AI explanation via OpenRouter with streaming, using the same
  prompts and free-model fallback list as the extension.
- Settings window: target language, OpenRouter API key, model, auto-AI
  toggle, hotkey combination, autostart toggle.
- Per-user installer in v1.

## Non-goals (v1)

- Opening/parsing files (.txt/.pdf picker). Source text comes from other
  apps via hotkey capture or manual paste. PDF reading works through the
  user's PDF app (select text there) plus `cleanPdfText` cleanup ported
  from the extension.
- OCR of scanned PDFs.
- Microsoft Store / MSIX publishing, auto-update mechanism.
- History/saved translations.
- Per-machine (all-users) installation.

## Anti-goals

- No background polling loops (no clipboard watchers, no timers). The app
  must sleep in the tray at ~0% CPU; all activity is event-driven and
  on-demand (performance requirement from the owner).
- No fake "works everywhere" claims for capture: where synthetic copy is
  impossible, the app must degrade to manual paste, not fail silently.

## Constraints

- Language: Rust (owner requirement). UI: Slint (chosen over egui/Iced;
  see Approaches). Windows only for v1.
- Rust toolchain is NOT installed yet (Node 22 is). Prerequisites to
  install at build time: rustup (MSVC target) + Microsoft C++ Build Tools;
  Inno Setup for building the installer.
- API key must not be stored in plaintext on disk.
- Free OpenRouter quota is limited (~50 requests/day): do not spend it on
  invisible/background generations.

## Approaches considered

1. **Tauri v2 (Rust backend + existing HTML/JS frontend)** — rejected by
   owner in favor of pure Rust UI. Fastest reuse of `translate.js`, but the
   frontend would remain web tech in a WebView2.
2. **egui/eframe (pure Rust immediate-mode UI)** — rejected by owner in
   favor of Slint. Simpler for this form factor, but developer-tool look
   requires manual polish; Slint gives declarative control of a
   Fluent-like appearance.
3. **Iced (Elm architecture)** — considered with Slint; more ceremony per
   interaction and a faster-moving API. Dropped.
4. **Slint (declarative .slint UI + Rust logic)** — **chosen**. Two text
   panes, buttons, settings form fit the declarative model; styling can
   approximate Fluent (Segoe UI, rounded corners, palette) without
   depending on WebView2/.NET runtimes. Single native .exe before
   packaging.
5. **WinUI 3 (C#/C++ XAML)** — rejected: the WinUI XAML compiler supports
   only C#, C++/CX, C++/WinRT, Visual Basic. Rust has no XAML compiler
   support; hand-building the visual tree via `windows` crate COM calls is
   impractical. A C# frontend + Rust backend hybrid was also rejected as
   needless two-toolchain complexity for a simple form app.
6. **Pure Win32 via `windows` crate** — dropped without prototyping; far
   more code than Slint for the same widgets.

## Locked decisions (from owner grilling, 2026-12-11)

1. **Selection capture:** synthetic Ctrl+C to the foreground app on
   hotkey, read clipboard, restore previous clipboard text afterwards.
   Success is detected via the Windows clipboard sequence number (if the
   sequence did not change, there was no selection/copy). If capture
   fails, the popup opens with an empty input focused for manual paste.
   Known limits, accepted: previous clipboard content restoration is
   text-only (images/rich formats may be lost); capture cannot work into
   higher-integrity (elevated) windows; apps that copy a whole line on
   Ctrl+C with no selection will translate that line.
2. **Hotkey:** default `Alt+Q`, configurable as text in settings
   (e.g. `ctrl+alt+t`), re-registered live; registration failure (combo
   taken by another app) must surface a visible error, not fail silently.
3. **Windows:** translator popup appears near the mouse cursor on the
   current monitor (clamped to the work area), resizable/draggable.
   `Esc` or click-outside hides it. Settings live in a **separate window**
   opened from the tray menu / popup button.
4. **API key storage:** Windows Credential Manager (via `keyring` crate).
   Non-secret settings (target language, model, hotkey string, autostart,
   auto-AI) in JSON under `%APPDATA%\HotkeyTranslator\`.
5. **Request cancellation:** any new hotkey invocation or translate action
   cancels in-flight work (translation and/or AI stream). Hiding the
   popup with `Esc` additionally cancels an active AI stream to protect
   the free quota. Completed Google translations are cheap and may stand.
6. **Autostart:** toggle in settings, **ON by default** (first launch
   writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`). On each
   launch with the toggle on, the Run value is refreshed to the current
   exe path (self-heals after the file is moved).
7. **Distribution:** per-user Inno Setup installer in v1
   (`%LOCALAPPDATA%\Programs\HotkeyTranslator`, no UAC). Portable-only and
   per-machine variants are out of v1 scope. (Per-user was the builder's
   call after the owner delegated the choice.)
8. **Files/PDF:** no file opening in v1; text arrives via capture or
   manual paste only.

### Builder-check resolutions (2026-12-11)

Resolved from the extension's existing behavior or settled by the
builder; the owner may veto any of these while reviewing:

- **Settings saving:** autosave on change/blur with a "Saved" indicator,
  mirroring `popup.js`. Exception to the extension: the API-key field is
  never preloaded with the stored secret; an untouched/blank field keeps
  the existing credential, typing a new value replaces it.
- **Popup language selector:** changing it in the translator popup
  persists the same target-language setting (autosave) and immediately
  retranslates the current input if non-empty.
- **Input preparation:** `cleanPdfText` is applied at capture intake
  (hotkey path only), so the user sees and edits the cleaned text;
  manually typed/edited text is translated as-is. Separately, the
  extension's 4,000-character cap carries over: text sent for translation
  (Google and AI alike) is truncated to 4,000 characters with a visible
  note, display text included/untouched otherwise.
- **AI pane rendering:** formatted safe subset (bold `**…**`, inline
  code, bullet lists), re-parsed from the accumulated stream text on
  every chunk, as in the extension's `renderSafeMarkdown`. An unclosed
  `**` mid-stream renders literally until closed.
- **Popup lifecycle state machine:** Alt+Q while the popup is open or
  focused starts a fresh capture cycle — focus returns to the remembered
  invoking-app window, synthetic Ctrl+C targets that window (never the
  popup itself), contents are replaced, in-flight work is cancelled, and
  the popup is repositioned at the cursor. Alt+Q never toggle-hides.
  Hiding (Esc, click-outside, opening Settings, tray welcome) returns
  keyboard focus to the invoking app where one is remembered. Opening
  Settings from the popup hides the popup first (and therefore cancels
  an active AI stream per decision 5).
- **Hotkey grammar:** comma/plus-separated tokens, case-insensitive, any
  modifier order; modifiers `ctrl`, `alt`, `shift`, `win`; main key is a
  letter, digit, F1–F12, or Space. Modifier-only combos and unknown keys
  are rejected with a visible message. If the configured/default combo
  cannot be registered at startup, the app still runs in the tray, opens
  the settings window with the error shown, and the combo can be fixed
  there (live re-registration applies it without restart).
- **Installer lifecycle:** Inno Setup gracefully asks the running
  instance to exit (via the single-instance mechanism) before
  install/upgrade, force-terminating only after a timeout if it does not
  exit; a plain WM_CLOSE is not sufficient because closing the popup
  normally only hides to tray. Uninstall always removes the autostart
  Run entry, but **preserves** the `%APPDATA%` settings JSON and the
  Credential Manager secret (owner decision, 2026-12-11), so a reinstall
  needs no key re-entry.

## Architecture sketch

Single Cargo binary crate. Modules (names are builder's choice):

- `main` — Slint event loop wiring, tray icon lifecycle, single-instance
  guard (second launch focuses/shows the existing instance's popup and
  exits), window show/hide/positioning.
- `platform` — Windows-specifics: global hotkey registration
  (`global-hotkey` crate), synthetic Ctrl+C (`enigo` or Win32
  `SendInput`), clipboard read/restore + sequence number (`arboard` +
  Win32 where needed), cursor/monitor geometry for popup placement,
  autostart Run-key write, Credential Manager access.
- `core/translate` — port of the extension's `translate.js` logic:
  `normalize_lang_code`, `parse_google_translate_response`,
  `translate_with_google` incl. reverse-to-English rule, `clean_pdf_text`,
  language name table (same 11 languages as extension), Ukrainian error
  messages for 429/HTTP errors.
- `core/ai` — port of OpenRouter streaming: `build_ai_messages` (short vs
  long prompts identical to extension), SSE line parsing, reasoning-off
  request with 400-fallbacks (minimal reasoning, then default),
  `AUTO_FREE_MODELS` fallback list (`openrouter/free` router semantics),
  model-name/status reporting. TTFT/tokens-per-second metrics from the
  extension are optional polish, not required in v1.
- `settings` — JSON load/save under `%APPDATA%`, Credential Manager
  get/set for the key, hotkey-string parser (`alt+q` →
  modifiers+key) with unit tests.
- Async model: a tokio runtime on a background thread performs HTTP
  (reqwest); results/chunks are marshalled to the Slint UI thread
  (Slint's event-loop invocation / weak-handle upgrade pattern).
  Cancellation via task abort / cancellation token checked by the
  streaming reader.
- UI (Slint): popup window (source text, target-language selector,
  translation output incl. dictionary section, AI explanation output,
  Translate / AI buttons, status line, settings button) and settings
  window (language, model text field defaulting to `openrouter/free`,
  API key password field, auto-AI checkbox, hotkey text field, autostart
  checkbox). Fluent-like styling: Segoe UI, rounded corners, system
  palette colors.

Tray behavior: left-click toggles popup; context menu offers
Show translator, Settings, Quit. Closing the popup hides it; only Quit
exits the process.

## Data flow (Alt+Q)

1. Global hotkey event → cancel in-flight work.
2. Save current clipboard text + sequence number; send Ctrl+C; wait
   briefly; if sequence changed, read text, restore previous clipboard
   text; else treat as no capture.
3. Position popup near cursor (current monitor work area), show, focus
   source input; if captured text present, prefill (after
   `clean_pdf_text`) and auto-translate; else leave empty for paste.
4. Translation result renders translation + dictionary + detected
   language. AI explanation runs only on button click or immediately if
   auto-AI is on; streamed chunks append to the AI pane; `Esc`/hide
   aborts the stream.

## Error handling

- Same user-facing Ukrainian messages as the extension where applicable
  (Google 429, OpenRouter 401/429/404, missing API key → hint to open
  settings and paste a key).
- Network timeouts: builder-set reasonable defaults (seconds, not
  minutes); errors shown in the popup status line, never panics.
- Hotkey re-registration failure keeps the previous combination active
  and reports the error in settings.

## Testing / verification

- Unit tests ported from `chrome-hotkey-translator/tests/core.test.mjs`
  fixtures: Google response parsing (translation, dictionary,
  transliteration, detected language), reverse-to-English decision,
  `clean_pdf_text`, SSE line parsing, AI prompt building (short/long),
  hotkey-string parsing, settings JSON round-trip.
- `cargo test` green; `cargo build --release` produces the exe; Inno
  Setup script compiles and installs per-user without UAC.
- Manual smoke on Windows: launch → tray icon → Alt+Q in Chrome/Word/
  Notepad/PDF viewer captures selection → translation appears → AI
  stream with a real key → Esc cancels stream → settings persist across
  restart (key via Credential Manager, rest via JSON) → custom hotkey
  re-registers → autostart entry present and self-heals after moving exe.

## Success criteria

- One installer; installed app sits in tray at ~0% idle CPU, invoked by
  Alt+Q from any app, translates captured/pasted text, streams AI
  explanation on demand, respects cancellation and quota rules above.
- Behavior parity with the extension for translation/AI logic, verified
  by the ported test fixtures.

## Left to the builder

- Exact crate versions and names where several equivalent crates exist.
- Slint file structure, component breakdown, exact styling values.
- Tray/menu implementation details against Slint's event loop.
- Whether to include extension-style stream metrics (TTFT/tps) in v1.
- Inno Setup script details (same per-user semantics as decided).
