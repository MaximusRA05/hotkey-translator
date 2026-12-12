//! Application wiring: tray, hotkey, popup/settings windows, async work.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use slint::winit_030::{WinitWindowAccessor, winit};
use slint::{ComponentHandle, ModelRc, PhysicalPosition, SharedString, VecModel};
use tokio_util::sync::CancellationToken;

use crate::core::ai::{BuildAiMessagesParams, NO_API_KEY_MESSAGE, build_ai_messages};
use crate::core::translate::{LANGUAGE_NAMES, clean_pdf_text, language_name};
use crate::ipc::{self, IpcMessage};
use crate::net::google::{TranslateOutcome, translate_with_google};
use crate::net::openrouter::{AiUiEvent, stream_explanation};
use crate::platform::capture::{CaptureResult, capture_selection, focus_window, foreground_window};
use crate::platform::hotkeys::HotkeyManager;
use crate::platform::system::{
    CredentialStore, Guard, clamp_popup, cursor_position, refresh_autostart_if_enabled,
    set_autostart, work_area_at,
};
use crate::settings::hotkey::parse_hotkey;
use crate::settings::store::{SecretStore, Settings, settings_path};
use crate::{DictEntry, PopupWindow, SettingsWindow};

const API_KEY_NAME: &str = "openrouter_api_key";

/// Hint shown while the api-key field holds a not-yet-saved key.
const PENDING_API_KEY_HINT: &str = "Ключ введено, але ще не збережено — натисніть «Зберегти ключ».";

/// The api-key field content awaiting an explicit save: trimmed and
/// non-empty, or `None` when the field holds nothing worth saving.
/// Editing/pasting must not persist the key on its own (variant A):
/// the pasted text stays visible in the field until the user presses
/// «Зберегти ключ».
fn pending_api_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Persist a pending api-key field content. `Ok(true)` = stored,
/// `Ok(false)` = nothing was pending, `Err` = the secret store failed.
fn save_pending_api_key<S: SecretStore>(secrets: &S, raw: &str) -> Result<bool, String> {
    match pending_api_key(raw) {
        Some(key) => {
            secrets.set(API_KEY_NAME, &key)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn has_saved_api_key(shared: &Shared) -> bool {
    shared
        .secrets
        .get(API_KEY_NAME)
        .ok()
        .flatten()
        .is_some_and(|k| !k.is_empty())
}

fn current_exe() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Hint shown when the api-key field is empty (nothing pending).
fn default_api_key_hint(has_saved_key: bool) -> &'static str {
    if has_saved_key {
        "Ключ збережено у Windows Credential Manager. Залиште поле порожнім, щоб не змінювати."
    } else {
        "Вставте безкоштовний ключ OpenRouter (openrouter.ai/keys)."
    }
}

/// State shared between the UI thread and background threads.
struct Shared {
    settings: Mutex<Settings>,
    cancel: Mutex<CancellationToken>,
    last: Mutex<Option<(String, TranslateOutcome)>>,
    invoker: AtomicIsize,
    popup_visible: AtomicBool,
    secrets: CredentialStore,
    client: reqwest::Client,
    rt: tokio::runtime::Runtime,
}

impl Shared {
    /// Cancel in-flight work and return a fresh token for the new cycle.
    fn new_cycle(&self) -> CancellationToken {
        let mut g = self.cancel.lock().unwrap();
        g.cancel();
        *g = CancellationToken::new();
        g.clone()
    }
    fn cancel_all(&self) {
        self.cancel.lock().unwrap().cancel();
    }
    fn save_settings(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        let _ = self.settings.lock().unwrap().save_to(&path);
    }
}

/// Render the safe markdown subset (bold, inline code, bullets) as plain text.
pub fn render_plain(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let stripped = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "));
        let line = match stripped {
            Some(rest) => format!("• {rest}"),
            None => line.to_string(),
        };
        out.push(line.replace("**", "").replace('`', ""));
    }
    out.join("\n")
}

fn language_codes() -> Vec<&'static str> {
    LANGUAGE_NAMES.iter().map(|(c, _)| *c).collect()
}

fn language_model() -> ModelRc<SharedString> {
    let names: Vec<SharedString> = LANGUAGE_NAMES
        .iter()
        .map(|(_, n)| SharedString::from(*n))
        .collect();
    ModelRc::new(VecModel::from(names))
}

fn language_index_of(code: &str) -> i32 {
    LANGUAGE_NAMES
        .iter()
        .position(|(c, _)| *c == code)
        .unwrap_or(0) as i32
}

fn tray_icon_image() -> tray_icon::Icon {
    let size = 32u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (cx, cy) = (x as f32 - 15.5, y as f32 - 15.5);
            let inside = cx.abs() <= 14.0 && cy.abs() <= 14.0;
            let on_bar = (8..=11).contains(&y) && (8..=23).contains(&x)
                || (14..=17).contains(&x) && (8..=24).contains(&y);
            let pixel = if inside && on_bar {
                [255, 255, 255, 255]
            } else if inside {
                [0, 103, 192, 255]
            } else {
                [0, 0, 0, 0]
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    tray_icon::Icon::from_rgba(rgba, size, size).expect("icon")
}

fn show_popup(popup: &PopupWindow, shared: &Arc<Shared>) {
    let (cx, cy) = cursor_position();
    let work = work_area_at(cx, cy);
    let size = popup.window().size();
    let (x, y) = clamp_popup((cx, cy), (size.width as i32, size.height as i32), work);
    popup.window().set_position(PhysicalPosition::new(x, y));
    let _ = popup.show();
    popup.window().with_winit_window(|w| w.focus_window());
    shared.popup_visible.store(true, Ordering::SeqCst);
}

fn hide_popup(popup: &PopupWindow, shared: &Arc<Shared>) {
    if !shared.popup_visible.swap(false, Ordering::SeqCst) {
        return;
    }
    shared.cancel_all();
    let _ = popup.hide();
    let invoker = shared.invoker.load(Ordering::SeqCst);
    if invoker != 0 {
        focus_window(invoker);
    }
}

fn toggle_popup(popup: &PopupWindow, shared: &Arc<Shared>) {
    if shared.popup_visible.load(Ordering::SeqCst) {
        hide_popup(popup, shared);
    } else {
        shared.invoker.store(foreground_window(), Ordering::SeqCst);
        show_popup(popup, shared);
    }
}

fn quit_app() {
    let _ = slint::invoke_from_event_loop(|| {
        let _ = slint::quit_event_loop();
    });
}

fn start_translation(popup: &PopupWindow, shared: &Arc<Shared>, text: String) {
    let token = shared.new_cycle();
    if text.trim().is_empty() {
        popup.set_busy(false);
        popup.set_ai_busy(false);
        return;
    }
    let (target, auto_ai) = {
        let s = shared.settings.lock().unwrap();
        (s.target_language.clone(), s.auto_ai)
    };
    popup.set_busy(true);
    popup.set_status("Перекладаю…".into());
    popup.set_ai_text("".into());
    let weak = popup.as_weak();
    let sh = shared.clone();
    shared.rt.spawn(async move {
        let res = translate_with_google(&sh.client, &text, "auto", &target, &token).await;
        if token.is_cancelled() {
            return;
        }
        let translation_ok = res.is_ok();
        let weak_for_ai = weak.clone();
        let shared_for_result = sh.clone();
        let text_for_result = text.clone();
        let _ = weak.upgrade_in_event_loop(move |p| {
            p.set_busy(false);
            match res {
                Ok(o) => {
                    p.set_translation(o.translation.clone().into());
                    p.set_transliteration(o.transliteration.clone().into());
                    p.set_detected_label(
                        format!("Визначено: {}", language_name(&o.detected_lang)).into(),
                    );
                    let dict: Vec<DictEntry> = o
                        .dictionary
                        .iter()
                        .map(|d| DictEntry {
                            pos: d.part_of_speech.clone().into(),
                            terms: d.terms.join(", ").into(),
                        })
                        .collect();
                    p.set_dictionary(ModelRc::new(VecModel::from(dict)));
                    p.set_status(if o.truncated {
                        "Текст обрізано до 4000 символів".into()
                    } else {
                        "".into()
                    });
                    *shared_for_result.last.lock().unwrap() = Some((text_for_result, o));
                }
                Err(e) => p.set_status(e.into()),
            }
        });
        if translation_ok && auto_ai {
            let _ = weak_for_ai.upgrade_in_event_loop(move |p| start_ai(&p, &sh));
        }
    });
}

fn start_ai(popup: &PopupWindow, shared: &Arc<Shared>) {
    let Some((text, outcome)) = shared.last.lock().unwrap().clone() else {
        popup.set_status("Спочатку перекладіть текст".into());
        return;
    };
    let api_key = shared
        .secrets
        .get(API_KEY_NAME)
        .ok()
        .flatten()
        .unwrap_or_default();
    if api_key.trim().is_empty() {
        popup.set_status(NO_API_KEY_MESSAGE.into());
        return;
    }
    let model = shared.settings.lock().unwrap().model.clone();
    let token = shared.cancel.lock().unwrap().child_token();
    popup.set_ai_busy(true);
    popup.set_ai_text("".into());
    let weak = popup.as_weak();
    let sh = shared.clone();
    shared.rt.spawn(async move {
        let mut params = BuildAiMessagesParams::new(&text);
        params.source_lang = &outcome.detected_lang;
        params.target_lang = &outcome.effective_target;
        params.existing_translation = &outcome.translation;
        let messages = build_ai_messages(params);
        let weak_for_events = weak.clone();
        let res = stream_explanation(&sh.client, &api_key, &model, &messages, &token, move |ev| {
            let weak = weak_for_events.clone();
            match ev {
                AiUiEvent::Status(s) => {
                    let _ = weak.upgrade_in_event_loop(move |p| p.set_status(s.into()));
                }
                AiUiEvent::Model(m) => {
                    let _ = weak.upgrade_in_event_loop(move |p| {
                        p.set_status(format!("Модель: {m}").into())
                    });
                }
                AiUiEvent::Text(t) => {
                    let _ =
                        weak.upgrade_in_event_loop(move |p| p.set_ai_text(render_plain(&t).into()));
                }
                AiUiEvent::Done => {}
            }
        })
        .await;
        if token.is_cancelled() {
            return;
        }
        let _ = weak.upgrade_in_event_loop(move |p| {
            p.set_ai_busy(false);
            if let Err(e) = res {
                p.set_status(e.into());
            }
        });
    });
}

/// Apply a capture result: fill the popup and start translating.
fn apply_capture(popup: &PopupWindow, shared: &Arc<Shared>, cap: CaptureResult) {
    show_popup(popup, shared);
    match cap {
        CaptureResult::Captured(t) => {
            let cleaned = clean_pdf_text(&t);
            popup.set_source_text(cleaned.clone().into());
            start_translation(popup, shared, cleaned);
        }
        CaptureResult::NoSelection => {
            shared.new_cycle();
            popup.set_source_text("".into());
            popup.set_translation("".into());
            popup.set_ai_text("".into());
            popup.set_status("Нічого не виділено — вставте текст (Ctrl+V)".into());
        }
    }
}

/// Called from the hotkey thread: capture the selection, then show the popup on the UI thread.
fn on_hotkey(popup_weak: slint::Weak<PopupWindow>, shared: Arc<Shared>) {
    shared.new_cycle();
    let popup_visible = shared.popup_visible.load(Ordering::SeqCst);
    let invoker = shared.invoker.load(Ordering::SeqCst);
    if popup_visible && invoker != 0 {
        focus_window(invoker);
        std::thread::sleep(std::time::Duration::from_millis(60));
    } else if !popup_visible {
        shared.invoker.store(foreground_window(), Ordering::SeqCst);
    }
    let cap = capture_selection();
    let sh = shared.clone();
    let _ = popup_weak.upgrade_in_event_loop(move |p| apply_capture(&p, &sh, cap));
}

fn populate_settings_window(win: &SettingsWindow, shared: &Arc<Shared>) {
    let s = shared.settings.lock().unwrap().clone();
    win.set_language_names(language_model());
    win.set_language_index(language_index_of(&s.target_language));
    win.set_model(s.model.into());
    win.set_api_key("".into());
    win.set_api_key_hint(default_api_key_hint(has_saved_api_key(shared)).into());
    win.set_auto_ai(s.auto_ai);
    win.set_autostart(s.autostart);
    win.set_hotkey(s.hotkey.into());
}

fn show_settings_window(win: &SettingsWindow, shared: &Arc<Shared>) {
    populate_settings_window(win, shared);
    let _ = win.show();
}

/// Settings autosave: persist every field except the api key, which only
/// marks itself pending (variant A — see `on_save_api_key_requested`).
/// The pasted key stays in the field so the user can verify it before
/// pressing «Зберегти ключ».
fn save_settings_from_ui(
    s: &SettingsWindow,
    shared: &Arc<Shared>,
    hotkeys: &RefCell<HotkeyManager>,
) {
    let codes = language_codes();
    let mut errors: Vec<String> = Vec::new();

    let new_hotkey = s.get_hotkey().to_string();
    let old_hotkey = shared.settings.lock().unwrap().hotkey.clone();
    let mut hotkey_to_store = old_hotkey.clone();
    if new_hotkey != old_hotkey {
        match parse_hotkey(&new_hotkey).and_then(|h| hotkeys.borrow_mut().register(&h)) {
            Ok(()) => hotkey_to_store = new_hotkey,
            Err(e) => errors.push(e),
        }
    }

    let pending = pending_api_key(&s.get_api_key().to_string());
    s.set_api_key_hint(if pending.is_some() {
        PENDING_API_KEY_HINT.into()
    } else {
        default_api_key_hint(has_saved_api_key(shared)).into()
    });

    {
        let mut st = shared.settings.lock().unwrap();
        if let Some(code) = codes.get(s.get_language_index() as usize) {
            st.target_language = code.to_string();
        }
        st.model = s.get_model().to_string();
        st.auto_ai = s.get_auto_ai();
        st.hotkey = hotkey_to_store;
        let want_autostart = s.get_autostart();
        if want_autostart != st.autostart {
            match set_autostart(want_autostart, &current_exe()) {
                Ok(()) => st.autostart = want_autostart,
                Err(e) => errors.push(e),
            }
        }
    }
    shared.save_settings();
    s.set_status(match errors.first() {
        Some(e) => format!("!{e}").into(),
        None if pending.is_some() => "!Ключ не збережено — натисніть «Зберегти ключ»".into(),
        None => "Збережено".into(),
    });
}

pub fn run(_guard: Guard) {
    let path = settings_path();
    let settings = path.as_deref().map(Settings::load_from).unwrap_or_default();
    let exe = current_exe();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let shared = Arc::new(Shared {
        settings: Mutex::new(settings.clone()),
        cancel: Mutex::new(CancellationToken::new()),
        last: Mutex::new(None),
        invoker: AtomicIsize::new(0),
        popup_visible: AtomicBool::new(false),
        secrets: CredentialStore::new(),
        client: crate::net::build_client(),
        rt,
    });
    // First launch creates the file with defaults; also self-heals the autostart path.
    shared.save_settings();
    refresh_autostart_if_enabled(&exe);

    let popup = PopupWindow::new().expect("popup");
    let settings_win = SettingsWindow::new().expect("settings window");
    popup.set_language_names(language_model());
    popup.set_language_index(language_index_of(&settings.target_language));
    populate_settings_window(&settings_win, &shared);

    // --- popup callbacks ---
    popup.on_translate_requested({
        let (w, sh) = (popup.as_weak(), shared.clone());
        move |text| {
            let Some(p) = w.upgrade() else { return };
            start_translation(&p, &sh, text.to_string());
        }
    });
    popup.on_ai_requested({
        let (w, sh) = (popup.as_weak(), shared.clone());
        move || {
            let Some(p) = w.upgrade() else { return };
            start_ai(&p, &sh);
        }
    });
    popup.on_language_changed({
        let (w, sh) = (popup.as_weak(), shared.clone());
        move |idx| {
            let codes = language_codes();
            if let Some(code) = codes.get(idx as usize) {
                sh.settings.lock().unwrap().target_language = code.to_string();
                sh.save_settings();
            }
            let Some(p) = w.upgrade() else { return };
            let text = p.get_source_text().to_string();
            start_translation(&p, &sh, text);
        }
    });
    popup.on_hide_requested({
        let (w, sh) = (popup.as_weak(), shared.clone());
        move || {
            let Some(p) = w.upgrade() else { return };
            hide_popup(&p, &sh);
        }
    });
    popup.on_drag_moved({
        let w = popup.as_weak();
        move |dx, dy| {
            let Some(p) = w.upgrade() else { return };
            let pos = p.window().position();
            let scale = p.window().scale_factor();
            p.window().set_position(PhysicalPosition::new(
                pos.x + (dx * scale) as i32,
                pos.y + (dy * scale) as i32,
            ));
        }
    });
    popup.on_settings_requested({
        let (w, sw, sh) = (popup.as_weak(), settings_win.as_weak(), shared.clone());
        move || {
            if let Some(p) = w.upgrade() {
                hide_popup(&p, &sh);
            }
            let Some(s) = sw.upgrade() else { return };
            show_settings_window(&s, &sh);
        }
    });
    // Click-outside: hide the popup when it loses focus.
    popup.window().on_winit_window_event({
        let (w, sh) = (popup.as_weak(), shared.clone());
        move |_, ev| {
            if matches!(ev, winit::event::WindowEvent::Focused(false)) {
                if let Some(p) = w.upgrade() {
                    hide_popup(&p, &sh);
                }
            }
            slint::winit_030::EventResult::Propagate
        }
    });

    // --- hotkey ---
    let hotkeys = Rc::new(RefCell::new(HotkeyManager::new().expect("hotkey manager")));
    let startup_err = parse_hotkey(&settings.hotkey)
        .and_then(|h| hotkeys.borrow_mut().register(&h))
        .err();
    if let Some(err) = &startup_err {
        settings_win.set_status(format!("!{err}").into());
        let _ = settings_win.show();
    }

    // --- settings window autosave ---
    settings_win.on_changed({
        let (sw, sh, hk) = (settings_win.as_weak(), shared.clone(), hotkeys.clone());
        move || {
            let Some(s) = sw.upgrade() else { return };
            save_settings_from_ui(&s, &sh, &hk);
        }
    });
    // Explicit key save (variant A): only this button writes the pasted
    // key to the Credential Manager and clears the field.
    settings_win.on_save_api_key_requested({
        let (sw, sh) = (settings_win.as_weak(), shared.clone());
        move || {
            let Some(s) = sw.upgrade() else { return };
            let raw = s.get_api_key().to_string();
            match save_pending_api_key(&sh.secrets, &raw) {
                Ok(true) => {
                    s.set_api_key("".into());
                    s.set_api_key_hint("Ключ збережено у Windows Credential Manager.".into());
                    s.set_status("Збережено".into());
                }
                Ok(false) => {
                    s.set_status("!Поле ключа порожнє".into());
                }
                Err(e) => {
                    s.set_api_key_hint(PENDING_API_KEY_HINT.into());
                    s.set_status(format!("!Не вдалося зберегти ключ: {e}").into());
                }
            }
        }
    });
    settings_win.on_close_requested({
        let sw = settings_win.as_weak();
        move || {
            let Some(s) = sw.upgrade() else { return };
            // Don't silently drop a pasted-but-unsaved key: keep the
            // window open and tell the user to save or clear it first.
            if pending_api_key(&s.get_api_key().to_string()).is_some() {
                s.set_status(
                    "!Ключ введено, але не збережено. Натисніть «Зберегти ключ» або очистіть поле."
                        .into(),
                );
                return;
            }
            let _ = s.hide();
        }
    });

    // --- global hotkey events (blocking recv: 0% CPU while idle) ---
    {
        let (w, sh) = (popup.as_weak(), shared.clone());
        std::thread::spawn(move || {
            let rx = global_hotkey::GlobalHotKeyEvent::receiver();
            while let Ok(ev) = rx.recv() {
                if ev.state != global_hotkey::HotKeyState::Pressed {
                    continue;
                }
                on_hotkey(w.clone(), sh.clone());
            }
        });
    }

    // --- tray ---
    let menu = tray_icon::menu::Menu::new();
    let item_show = tray_icon::menu::MenuItem::new("Показати перекладач", true, None);
    let item_settings = tray_icon::menu::MenuItem::new("Налаштування", true, None);
    let item_quit = tray_icon::menu::MenuItem::new("Вийти", true, None);
    let _ = menu.append_items(&[&item_show, &item_settings, &item_quit]);
    let _tray = tray_icon::TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Hotkey Translator")
        .with_icon(tray_icon_image())
        .build()
        .expect("tray icon");

    let show_empty = {
        let (w, sh) = (popup.as_weak(), shared.clone());
        move || {
            let (w, sh) = (w.clone(), sh.clone());
            let _ = slint::invoke_from_event_loop(move || {
                let Some(p) = w.upgrade() else { return };
                toggle_popup(&p, &sh);
            });
        }
    };
    {
        let (id_show, id_settings, id_quit) = (
            item_show.id().clone(),
            item_settings.id().clone(),
            item_quit.id().clone(),
        );
        let sw = settings_win.as_weak();
        let sh = shared.clone();
        let show_empty = show_empty.clone();
        std::thread::spawn(move || {
            let rx = tray_icon::menu::MenuEvent::receiver();
            while let Ok(ev) = rx.recv() {
                if ev.id == id_show {
                    show_empty();
                } else if ev.id == id_settings {
                    let (sw, sh) = (sw.clone(), sh.clone());
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(s) = sw.upgrade() else { return };
                        show_settings_window(&s, &sh);
                    });
                } else if ev.id == id_quit {
                    quit_app();
                    break;
                }
            }
        });
    }
    {
        let show_empty = show_empty.clone();
        std::thread::spawn(move || {
            let rx = tray_icon::TrayIconEvent::receiver();
            while let Ok(ev) = rx.recv() {
                if let tray_icon::TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } = ev
                {
                    show_empty();
                }
            }
        });
    }

    // --- single-instance IPC ---
    {
        let show_empty = show_empty.clone();
        let _ = ipc::listen(move |m| match m {
            IpcMessage::Show => show_empty(),
            IpcMessage::Quit => quit_app(),
        });
    }

    let _ = slint::run_event_loop_until_quit();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_plain_handles_bold_code_bullets() {
        let s = render_plain("**Слово** — `code`\n- один\n* два");
        assert_eq!(s, "Слово — code\n• один\n• два");
    }

    #[test]
    fn language_index_defaults_to_zero() {
        assert_eq!(language_index_of("zz"), 0);
    }

    #[test]
    fn pending_api_key_trims_and_rejects_empty() {
        assert_eq!(pending_api_key(""), None);
        assert_eq!(pending_api_key("   "), None);
        assert_eq!(pending_api_key(" sk-test "), Some("sk-test".to_string()));
    }

    #[test]
    fn save_pending_api_key_stores_trimmed_key() {
        use crate::settings::store::InMemorySecretStore;
        let store = InMemorySecretStore::new();
        // Nothing pending: no write, reports "not saved".
        assert_eq!(save_pending_api_key(&store, "   ").unwrap(), false);
        assert_eq!(store.get(API_KEY_NAME).unwrap(), None);
        // Pending text (as after a paste): stored trimmed, reports saved.
        assert_eq!(save_pending_api_key(&store, " sk-or-1 ").unwrap(), true);
        assert_eq!(
            store.get(API_KEY_NAME).unwrap(),
            Some("sk-or-1".to_string())
        );
    }

    #[test]
    fn default_api_key_hint_depends_on_saved_key() {
        assert!(default_api_key_hint(true).contains("Залиште поле порожнім"));
        assert!(default_api_key_hint(false).contains("openrouter.ai/keys"));
    }
}
