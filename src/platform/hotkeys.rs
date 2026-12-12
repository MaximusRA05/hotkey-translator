//! Conversion of parsed settings hotkeys to `global-hotkey` and
//! live re-registration (design decision 2).

use crate::settings::hotkey::{Hotkey, Key};
use global_hotkey::GlobalHotKeyManager;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};

/// Converts a parsed [`Hotkey`] into a `global_hotkey` [`HotKey`].
pub fn to_global_hotkey(h: &Hotkey) -> HotKey {
    let mut mods = Modifiers::empty();
    if h.modifiers.ctrl {
        mods |= Modifiers::CONTROL;
    }
    if h.modifiers.alt {
        mods |= Modifiers::ALT;
    }
    if h.modifiers.shift {
        mods |= Modifiers::SHIFT;
    }
    if h.modifiers.win {
        mods |= Modifiers::SUPER;
    }
    HotKey::new(Some(mods), to_global_code(&h.key))
}

fn to_global_code(key: &Key) -> Code {
    match key {
        Key::Letter(c) => match c.to_ascii_uppercase() {
            'A' => Code::KeyA,
            'B' => Code::KeyB,
            'C' => Code::KeyC,
            'D' => Code::KeyD,
            'E' => Code::KeyE,
            'F' => Code::KeyF,
            'G' => Code::KeyG,
            'H' => Code::KeyH,
            'I' => Code::KeyI,
            'J' => Code::KeyJ,
            'K' => Code::KeyK,
            'L' => Code::KeyL,
            'M' => Code::KeyM,
            'N' => Code::KeyN,
            'O' => Code::KeyO,
            'P' => Code::KeyP,
            'Q' => Code::KeyQ,
            'R' => Code::KeyR,
            'S' => Code::KeyS,
            'T' => Code::KeyT,
            'U' => Code::KeyU,
            'V' => Code::KeyV,
            'W' => Code::KeyW,
            'X' => Code::KeyX,
            'Y' => Code::KeyY,
            'Z' => Code::KeyZ,
            // The settings parser only produces 'A'..='Z'.
            _ => Code::KeyA,
        },
        Key::Digit(d) => match d {
            0 => Code::Digit0,
            1 => Code::Digit1,
            2 => Code::Digit2,
            3 => Code::Digit3,
            4 => Code::Digit4,
            5 => Code::Digit5,
            6 => Code::Digit6,
            7 => Code::Digit7,
            8 => Code::Digit8,
            9 => Code::Digit9,
            // The settings parser only produces 0..=9.
            _ => Code::Digit0,
        },
        Key::F(n) => match n {
            1 => Code::F1,
            2 => Code::F2,
            3 => Code::F3,
            4 => Code::F4,
            5 => Code::F5,
            6 => Code::F6,
            7 => Code::F7,
            8 => Code::F8,
            9 => Code::F9,
            10 => Code::F10,
            11 => Code::F11,
            12 => Code::F12,
            // The settings parser only produces 1..=12.
            _ => Code::F1,
        },
        Key::Space => Code::Space,
    }
}

/// Human-readable combo name such as `Alt+Q` or `Ctrl+Alt+T`, for
/// error messages.
fn hotkey_display_name(h: &Hotkey) -> String {
    let mut parts: Vec<String> = Vec::new();
    if h.modifiers.ctrl {
        parts.push("Ctrl".to_string());
    }
    if h.modifiers.alt {
        parts.push("Alt".to_string());
    }
    if h.modifiers.shift {
        parts.push("Shift".to_string());
    }
    if h.modifiers.win {
        parts.push("Win".to_string());
    }
    parts.push(match &h.key {
        Key::Letter(c) => c.to_string(),
        Key::Digit(d) => d.to_string(),
        Key::F(n) => format!("F{n}"),
        Key::Space => "Space".to_string(),
    });
    parts.join("+")
}

/// Owns the [`GlobalHotKeyManager`] and the currently registered
/// hotkey.
pub struct HotkeyManager {
    manager: GlobalHotKeyManager,
    current: Option<HotKey>,
}

impl HotkeyManager {
    pub fn new() -> Result<Self, String> {
        GlobalHotKeyManager::new()
            .map(|manager| Self {
                manager,
                current: None,
            })
            .map_err(|e| format!("Не вдалося ініціалізувати менеджер гарячих клавіш: {e}"))
    }

    /// The currently registered hotkey, if any.
    pub fn current(&self) -> Option<HotKey> {
        self.current
    }

    /// Registers `h`, unregistering the previously registered
    /// hotkey only after the new one registered successfully. On
    /// failure the previous hotkey stays active and a Ukrainian
    /// error is returned. Re-registering the current combination
    /// is a no-op success.
    pub fn register(&mut self, h: &Hotkey) -> Result<(), String> {
        let new_hotkey = to_global_hotkey(h);
        if self.current == Some(new_hotkey) {
            return Ok(());
        }
        self.manager.register(new_hotkey).map_err(|e| {
            format!(
                "Не вдалося зареєструвати {}: комбінація вже зайнята іншою програмою ({e})",
                hotkey_display_name(h)
            )
        })?;
        if let Some(old) = self.current.take() {
            let _ = self.manager.unregister(old);
        }
        self.current = Some(new_hotkey);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::hotkey::parse_hotkey;
    use global_hotkey::hotkey::{Code, HotKey as GlobalHotKey, Modifiers};

    #[test]
    fn alt_q_maps_to_global_hotkey() {
        let h = parse_hotkey("Alt+Q").unwrap();
        assert_eq!(
            to_global_hotkey(&h),
            GlobalHotKey::new(Some(Modifiers::ALT), Code::KeyQ)
        );
    }

    #[test]
    fn ctrl_alt_t_maps_modifiers_and_letter() {
        let h = parse_hotkey("ctrl+alt+t").unwrap();
        assert_eq!(
            to_global_hotkey(&h),
            GlobalHotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyT)
        );
    }

    #[test]
    fn shift_digit_maps_digit_key() {
        let h = parse_hotkey("shift+5").unwrap();
        assert_eq!(
            to_global_hotkey(&h),
            GlobalHotKey::new(Some(Modifiers::SHIFT), Code::Digit5)
        );
    }

    #[test]
    fn win_f12_maps_function_key() {
        let h = parse_hotkey("win+f12").unwrap();
        assert_eq!(
            to_global_hotkey(&h),
            GlobalHotKey::new(Some(Modifiers::SUPER), Code::F12)
        );
    }

    #[test]
    fn ctrl_space_maps_space_key() {
        let h = parse_hotkey("ctrl+space").unwrap();
        assert_eq!(
            to_global_hotkey(&h),
            GlobalHotKey::new(Some(Modifiers::CONTROL), Code::Space)
        );
    }

    #[test]
    fn plain_letter_has_no_modifiers() {
        let h = parse_hotkey("a").unwrap();
        assert_eq!(to_global_hotkey(&h), GlobalHotKey::new(None, Code::KeyA));
    }

    #[test]
    fn display_name_renders_alt_q() {
        let h = parse_hotkey("alt+q").unwrap();
        assert_eq!(hotkey_display_name(&h), "Alt+Q");
    }

    #[test]
    fn display_name_renders_combo_in_fixed_order() {
        let h = parse_hotkey("t, alt, ctrl").unwrap();
        assert_eq!(hotkey_display_name(&h), "Ctrl+Alt+T");
    }
}
