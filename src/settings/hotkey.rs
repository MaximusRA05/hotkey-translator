//! Hotkey string parser: "alt+q", "Ctrl, Alt, T", etc.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Letter(char), // 'A'..='Z'
    Digit(u8),    // 0..=9
    F(u8),        // 1..=12
    Space,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: Modifiers,
    pub key: Key,
}

pub fn parse_hotkey(input: &str) -> Result<Hotkey, String> {
    let mut m = Modifiers {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
    };
    let mut key: Option<Key> = None;
    let tokens: Vec<String> = input
        .split(|c| c == '+' || c == ',')
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("Гаряча клавіша порожня".into());
    }
    for t in tokens {
        match t.as_str() {
            "ctrl" => m.ctrl = true,
            "alt" => m.alt = true,
            "shift" => m.shift = true,
            "win" => m.win = true,
            other => {
                if key.is_some() {
                    return Err("Лише одна основна клавіша дозволена".into());
                }
                key = Some(parse_key(other)?);
            }
        }
    }
    let key = key.ok_or_else(|| "Потрібна основна клавіша, не лише модифікатори".to_string())?;
    Ok(Hotkey { modifiers: m, key })
}

fn parse_key(t: &str) -> Result<Key, String> {
    if t == "space" {
        return Ok(Key::Space);
    }
    if let Some(n) = t.strip_prefix('f') {
        if let Ok(n) = n.parse::<u8>() {
            if (1..=12).contains(&n) {
                return Ok(Key::F(n));
            }
        }
    }
    let mut chars = t.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_lowercase() {
            return Ok(Key::Letter(c.to_ascii_uppercase()));
        }
        if let Some(d) = c.to_digit(10) {
            return Ok(Key::Digit(d as u8));
        }
    }
    Err(format!("Невідома клавіша: {t}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_combo() {
        let h = parse_hotkey("Alt+Q").unwrap();
        assert!(h.modifiers.alt && !h.modifiers.ctrl);
        assert_eq!(h.key, Key::Letter('Q'));
    }

    #[test]
    fn any_order_commas_case() {
        let h = parse_hotkey("T, Alt, CTRL").unwrap();
        assert!(h.modifiers.alt && h.modifiers.ctrl);
        assert_eq!(h.key, Key::Letter('T'));
    }

    #[test]
    fn function_digit_space() {
        assert_eq!(parse_hotkey("ctrl+f12").unwrap().key, Key::F(12));
        assert_eq!(parse_hotkey("win+5").unwrap().key, Key::Digit(5));
        assert_eq!(parse_hotkey("ctrl+space").unwrap().key, Key::Space);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("ctrl+alt").is_err());
        assert!(parse_hotkey("ctrl+f13").is_err());
        assert!(parse_hotkey("ctrl+foo").is_err());
        assert!(parse_hotkey("ctrl+a+b").is_err());
    }
}
