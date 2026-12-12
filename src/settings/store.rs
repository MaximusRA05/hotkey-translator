//! Non-secret settings persistence (JSON) and the secret-store trait.
//!
//! Secrets (the OpenRouter API key) are never stored in the JSON file;
//! see [`SecretStore`], implemented by the Windows Credential Manager
//! backend that will be added later.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn default_target_language() -> String {
    "uk".to_string()
}

fn default_model() -> String {
    "openrouter/free".to_string()
}

fn default_hotkey() -> String {
    "alt+q".to_string()
}

fn default_autostart() -> bool {
    true
}

fn default_auto_ai() -> bool {
    false
}

/// Non-secret settings persisted as JSON under `%APPDATA%\HotkeyTranslator\`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_target_language")]
    pub target_language: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    #[serde(default = "default_autostart")]
    pub autostart: bool,
    #[serde(default = "default_auto_ai")]
    pub auto_ai: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            target_language: default_target_language(),
            model: default_model(),
            hotkey: default_hotkey(),
            autostart: default_autostart(),
            auto_ai: default_auto_ai(),
        }
    }
}

impl Settings {
    /// Loads settings from `path`, falling back to defaults for a missing
    /// or corrupt file and for fields absent from the JSON. Unknown fields
    /// are ignored. Never panics.
    pub fn load_from(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(contents) => serde_json::from_str(&contents).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Writes settings to `path` atomically: serializes to a temporary
    /// file in the same directory, then renames it over `path`. Parent
    /// directories are created as needed.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let temp_path = temp_path_for(path);
        let result = std::fs::write(&temp_path, format!("{json}\n"))
            .and_then(|()| std::fs::rename(&temp_path, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&temp_path);
        }
        result
    }

    /// Checks that the hotkey string parses via
    /// [`crate::settings::hotkey::parse_hotkey`].
    pub fn validate(&self) -> Result<(), String> {
        crate::settings::hotkey::parse_hotkey(&self.hotkey).map(|_| ())
    }
}

/// Directory holding the settings file: `%APPDATA%\HotkeyTranslator` on
/// Windows (via `dirs::config_dir`). `None` if no config directory exists.
pub fn settings_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("HotkeyTranslator"))
}

/// Path of the settings JSON file inside [`settings_dir`].
pub fn settings_path() -> Option<PathBuf> {
    settings_dir().map(|dir| dir.join("settings.json"))
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".tmp.{}", std::process::id()));
    PathBuf::from(os)
}

/// Storage for secrets such as the OpenRouter API key.
///
/// The Windows Credential Manager implementation (via the `keyring`
/// crate) will be added later; [`InMemorySecretStore`] serves tests.
/// `get` returns `Ok(None)` when no value is stored for `key`, and
/// `delete` of an absent key succeeds.
pub trait SecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// In-memory [`SecretStore`] for tests and development.
#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    secrets: Mutex<HashMap<String, String>>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for InMemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let secrets = self
            .secrets
            .lock()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        Ok(secrets.get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let mut secrets = self
            .secrets
            .lock()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        secrets.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        let mut secrets = self
            .secrets
            .lock()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        secrets.remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(test_name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "hotkey-translator-store-test-{test_name}-{}-{nanos}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn defaults_match_spec() {
        let s = Settings::default();
        assert_eq!(s.target_language, "uk");
        assert_eq!(s.model, "openrouter/free");
        assert_eq!(s.hotkey, "alt+q");
        assert!(s.autostart);
        assert!(!s.auto_ai);
    }

    #[test]
    fn json_round_trip() {
        let original = Settings {
            target_language: "en".to_string(),
            model: "openai/gpt-4o-mini".to_string(),
            hotkey: "ctrl+alt+t".to_string(),
            autostart: false,
            auto_ai: true,
        };
        let json = serde_json::to_string(&original).unwrap();
        assert!(json.contains("\"target_language\""));
        assert!(json.contains("\"auto_ai\""));
        let parsed: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, original);
    }

    #[test]
    fn missing_file_returns_defaults() {
        let dir = unique_temp_dir("missing");
        let loaded = Settings::load_from(&dir.join("settings.json"));
        assert_eq!(loaded, Settings::default());
        cleanup(&dir);
    }

    #[test]
    fn corrupt_file_returns_defaults() {
        let dir = unique_temp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ this is not json !!").unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded, Settings::default());
        cleanup(&dir);
    }

    #[test]
    fn partial_json_fills_defaults_and_ignores_unknown_fields() {
        let dir = unique_temp_dir("partial");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            r#"{"target_language":"de","auto_ai":true,"unknown_field":123}"#,
        )
        .unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.target_language, "de");
        assert!(loaded.auto_ai);
        assert_eq!(loaded.model, "openrouter/free");
        assert_eq!(loaded.hotkey, "alt+q");
        assert!(loaded.autostart);
        cleanup(&dir);
    }

    #[test]
    fn save_then_load_round_trip_in_temp_dir() {
        let dir = unique_temp_dir("save-load");
        // Nested path also proves save_to creates parent directories.
        let path = dir.join("nested").join("settings.json");
        let original = Settings {
            target_language: "fr".to_string(),
            model: "openrouter/free".to_string(),
            hotkey: "alt+t".to_string(),
            autostart: true,
            auto_ai: false,
        };
        original.save_to(&path).unwrap();
        assert!(path.exists());
        assert_eq!(Settings::load_from(&path), original);

        // Saving again must replace the existing file (atomic rename).
        let updated = Settings {
            target_language: "es".to_string(),
            ..original.clone()
        };
        updated.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), updated);

        cleanup(&dir);
    }

    #[test]
    fn validate_accepts_default_hotkey_and_rejects_invalid() {
        assert!(Settings::default().validate().is_ok());

        let modifier_only = Settings {
            hotkey: "ctrl+alt".to_string(),
            ..Settings::default()
        };
        assert!(modifier_only.validate().is_err());

        let unknown_key = Settings {
            hotkey: "ctrl+foo".to_string(),
            ..Settings::default()
        };
        assert!(unknown_key.validate().is_err());
    }

    #[test]
    fn settings_dir_ends_with_app_folder() {
        if let Some(dir) = settings_dir() {
            assert_eq!(dir.file_name().unwrap(), "HotkeyTranslator");
        }
        if let Some(path) = settings_path() {
            assert_eq!(path.file_name().unwrap(), "settings.json");
            assert_eq!(path.parent(), settings_dir().as_deref());
        }
    }

    #[test]
    fn in_memory_secret_store_round_trip() {
        let store = InMemorySecretStore::new();
        assert_eq!(store.get("openrouter_api_key").unwrap(), None);

        store.set("openrouter_api_key", "sk-test").unwrap();
        assert_eq!(
            store.get("openrouter_api_key").unwrap(),
            Some("sk-test".to_string())
        );

        store.set("openrouter_api_key", "sk-new").unwrap();
        assert_eq!(
            store.get("openrouter_api_key").unwrap(),
            Some("sk-new".to_string())
        );

        store.delete("openrouter_api_key").unwrap();
        assert_eq!(store.get("openrouter_api_key").unwrap(), None);
        // Deleting an absent key is not an error.
        store.delete("openrouter_api_key").unwrap();
    }
}
