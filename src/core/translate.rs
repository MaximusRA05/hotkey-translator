//! Pure translation helpers ported from the extension's `background/translate.js`.
//!
//! No network and no UI here: parsing, language-code handling, PDF-text
//! cleanup, the reverse-to-English decision, error messages and the
//! 4,000-character truncation cap.

use serde_json::Value;

/// Maximum number of characters sent for translation (extension cap).
pub const MAX_TEXT_LENGTH: usize = 4000;

/// Language display names, same 11 languages (and order) as the extension.
pub const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("uk", "українська"),
    ("en", "English"),
    ("pl", "польська"),
    ("de", "німецька"),
    ("es", "іспанська"),
    ("fr", "французька"),
    ("it", "італійська"),
    ("pt", "португальська"),
    ("ja", "японська"),
    ("ko", "корейська"),
    ("zh-CN", "китайська"),
];

pub const UNEXPECTED_RESPONSE_ERROR: &str = "Неочікувана відповідь від Google Translate.";
pub const EMPTY_TEXT_ERROR: &str = "Текст для перекладу порожній.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictionaryEntry {
    pub part_of_speech: String,
    pub terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleTranslation {
    pub translation: String,
    pub detected_lang: String,
    pub transliteration: String,
    pub dictionary: Vec<DictionaryEntry>,
}

/// JS: `code.trim().toLowerCase().split('-')[0]`, with empty input (the
/// JS `!code` guard) yielding `"auto"`. Blank input also yields `"auto"`.
pub fn normalize_lang_code(code: &str) -> String {
    let lowered = code.trim().to_lowercase();
    match lowered.split('-').next() {
        Some(first) if !first.is_empty() => first.to_string(),
        _ => "auto".to_string(),
    }
}

/// Display name for an exact language code, falling back to the code
/// itself (JS: `LANGUAGE_NAMES[code] || code`). Matching is exact, so
/// `"zh-CN"` resolves but `"zh-cn"` falls back to `"zh-cn"`.
pub fn language_name(code: &str) -> &str {
    LANGUAGE_NAMES
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, name)| *name)
        .unwrap_or(code)
}

/// Port of `cleanPdfText`: CRLF is normalized first, paragraph breaks
/// (2+ newlines) are preserved, hyphenated line wraps between letters
/// are joined, and remaining soft newlines / space-tab runs collapse.
pub fn clean_pdf_text(text: &str) -> String {
    let raw = text.replace("\r\n", "\n");
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }

    split_paragraphs(raw)
        .iter()
        .map(|paragraph| {
            let unwrapped = unwrap_hyphenated_lines(paragraph);
            let collapsed = collapse_newline_runs(&unwrapped);
            let collapsed = collapse_space_tab_runs(&collapsed);
            collapsed.trim().to_string()
        })
        .filter(|paragraph| !paragraph.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Split on runs of 2+ `\n` (JS `split(/\n{2,})/`); single newlines
/// stay inside their paragraph.
fn split_paragraphs(text: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\n' {
            current.push(c);
            continue;
        }
        let mut run_len = 1usize;
        while chars.peek() == Some(&'\n') {
            chars.next();
            run_len += 1;
        }
        if run_len >= 2 {
            paragraphs.push(std::mem::take(&mut current));
        } else {
            current.push('\n');
        }
    }
    paragraphs.push(current);
    paragraphs
}

/// Letter class from the extension regex: Latin plus Cyrillic
/// (А-Я, а-я and the Ukrainian-specific letters Іі Її Єє Ґґ).
fn is_pdf_letter(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | 'А'..='Я' | 'а'..='я')
        || matches!(c, 'І' | 'і' | 'Ї' | 'ї' | 'Є' | 'є' | 'Ґ' | 'ґ')
}

/// Join `letter-\nletter` hyphen wraps (JS global regex replace), i.e.
/// a match consumes both letters, so overlapping wraps are not rejoined.
fn unwrap_hyphenated_lines(paragraph: &str) -> String {
    let chars: Vec<char> = paragraph.chars().collect();
    let mut out = String::with_capacity(paragraph.len());
    let mut i = 0;
    while i < chars.len() {
        if i + 3 < chars.len()
            && is_pdf_letter(chars[i])
            && chars[i + 1] == '-'
            && chars[i + 2] == '\n'
            && is_pdf_letter(chars[i + 3])
        {
            out.push(chars[i]);
            out.push(chars[i + 3]);
            i += 4;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Replace each run of `\n` with a single space (JS `\n+` → `' '`).
fn collapse_newline_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' {
            while chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// Replace each run of 2+ spaces/tabs with a single space; a lone
/// space or tab is kept as-is (JS `[ \t]{2,}` → `' '`).
fn collapse_space_tab_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' ' || c == '\t' {
            let mut run = vec![c];
            while matches!(chars.peek(), Some(' ' | '\t')) {
                run.push(chars.next().unwrap());
            }
            if run.len() >= 2 {
                out.push(' ');
            } else {
                out.push(run[0]);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Port of `parseGoogleTranslateResponse`. The Google response is
/// `[[[translated, source, ...], ...], dictionaryEntries, detectedLang]`
/// where dictionary entries are `[partOfSpeech, [terms...]]`.
pub fn parse_google_translate_response(data: &Value) -> Result<GoogleTranslation, String> {
    let data = data
        .as_array()
        .ok_or_else(|| UNEXPECTED_RESPONSE_ERROR.to_string())?;
    let segments = data
        .first()
        .and_then(Value::as_array)
        .ok_or_else(|| UNEXPECTED_RESPONSE_ERROR.to_string())?;

    let mut translated_parts = Vec::new();
    let mut transliteration = String::new();
    for segment in segments {
        let Some(segment) = segment.as_array() else {
            continue;
        };
        if let Some(part) = segment.first().and_then(Value::as_str) {
            translated_parts.push(part);
        }
        if let Some(candidate) = segment.get(3).and_then(Value::as_str) {
            if !candidate.trim().is_empty() {
                transliteration = candidate.trim().to_string();
            }
        }
    }

    let translation = translated_parts.join("").trim().to_string();
    let detected_lang = data
        .get(2)
        .and_then(Value::as_str)
        .filter(|lang| !lang.trim().is_empty())
        .map(|lang| lang.trim().to_string())
        .unwrap_or_else(|| "auto".to_string());

    let mut dictionary = Vec::new();
    if let Some(entries) = data.get(1).and_then(Value::as_array) {
        // JS slices the first 3 entries before filtering out bad ones.
        for entry in entries.iter().take(3) {
            let Some(entry) = entry.as_array() else {
                continue;
            };
            let part_of_speech = entry
                .first()
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            // Terms are filtered to non-blank strings, capped at 5, and
            // kept untrimmed, exactly as in the extension.
            let terms: Vec<String> = entry
                .get(1)
                .and_then(Value::as_array)
                .map(|terms| {
                    terms
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|term| !term.trim().is_empty())
                        .take(5)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !part_of_speech.is_empty() && !terms.is_empty() {
                dictionary.push(DictionaryEntry {
                    part_of_speech: part_of_speech.to_string(),
                    terms,
                });
            }
        }
    }

    Ok(GoogleTranslation {
        translation,
        detected_lang,
        transliteration,
        dictionary,
    })
}

/// Reverse-to-English rule from `translateWithGoogle`: the text is
/// already in the target language (and the target is not English).
pub fn should_reverse_to_english(detected_lang: &str, target_lang: &str) -> bool {
    let detected = normalize_lang_code(detected_lang);
    let target = normalize_lang_code(target_lang);
    detected != "auto" && detected == target && target != "en"
}

/// Target language to actually request: `"en"` when reversing, otherwise
/// the requested target unchanged (as in the extension).
pub fn effective_target_lang(detected_lang: &str, target_lang: &str) -> String {
    if should_reverse_to_english(detected_lang, target_lang) {
        "en".to_string()
    } else {
        target_lang.to_string()
    }
}

/// Ukrainian error message for a failed Google Translate HTTP status.
pub fn google_http_error_message(status: u16) -> String {
    if status == 429 {
        "Google Translate тимчасово обмежив запити (429). Спробуй через кілька секунд.".to_string()
    } else {
        format!("Помилка Google Translate (HTTP {status}).")
    }
}

/// Truncate to [`MAX_TEXT_LENGTH`] characters (Unicode chars, not
/// bytes). Returns the text to send and whether truncation happened.
pub fn truncate_for_translation(text: &str) -> (&str, bool) {
    match text.char_indices().nth(MAX_TEXT_LENGTH) {
        Some((byte_index, _)) => (&text[..byte_index], true),
        None => (text, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_joins_segments_and_extracts_dictionary() {
        // Fixture ported from core.test.mjs:
        // 'parseGoogleTranslateResponse joins segments and extracts dictionary'
        let sample = json!([
            [
                ["Привіт, ", "Hello, ", null, null],
                ["світе!", "world!", null, "Pryvit, svite!"],
            ],
            [["noun", ["світ", "земля", "всесвіт"]]],
            "en",
        ]);

        let parsed = parse_google_translate_response(&sample).unwrap();
        assert_eq!(parsed.translation, "Привіт, світе!");
        assert_eq!(parsed.detected_lang, "en");
        assert_eq!(parsed.transliteration, "Pryvit, svite!");
        assert_eq!(
            parsed.dictionary,
            vec![DictionaryEntry {
                part_of_speech: "noun".to_string(),
                terms: vec![
                    "світ".to_string(),
                    "земля".to_string(),
                    "всесвіт".to_string()
                ],
            }]
        );
    }

    #[test]
    fn parse_rejects_unexpected_response_shape() {
        for bad in [
            json!(null),
            json!([]),
            json!([null]),
            json!(["en"]),
            json!({"a": 1}),
        ] {
            let err = parse_google_translate_response(&bad).unwrap_err();
            assert_eq!(err, "Неочікувана відповідь від Google Translate.");
        }
    }

    #[test]
    fn parse_defaults_detected_lang_and_skips_bad_segments() {
        let sample = json!([
            [
                ["Hello", "Привіт", null, null],
                "junk-segment",
                [123, null],
                [null, null, null, "  Pryvit  "],
            ],
            null,
            "  ",
        ]);

        let parsed = parse_google_translate_response(&sample).unwrap();
        assert_eq!(parsed.translation, "Hello");
        assert_eq!(parsed.detected_lang, "auto");
        assert_eq!(parsed.transliteration, "Pryvit");
        assert!(parsed.dictionary.is_empty());
    }

    #[test]
    fn parse_caps_dictionary_entries_and_terms_after_filtering() {
        // JS: data[1].slice(0, 3) happens before filtering entries, and
        // terms are filtered (non-blank strings) before slice(0, 5).
        let sample = json!([
            [["Hello", "Привіт"]],
            [
                ["", ["пропустити"]],
                ["noun", [" a ", "  ", "b", "c", "d", "e", "f"]],
                "not-an-entry",
                ["verb", ["бути"]],
            ],
            "en",
        ]);

        let parsed = parse_google_translate_response(&sample).unwrap();
        assert_eq!(
            parsed.dictionary,
            vec![DictionaryEntry {
                part_of_speech: "noun".to_string(),
                // Terms keep their original (untrimmed) strings, as in JS.
                terms: vec![
                    " a ".to_string(),
                    "b".to_string(),
                    "c".to_string(),
                    "d".to_string(),
                    "e".to_string(),
                ],
            }]
        );
    }

    #[test]
    fn reverse_to_english_decision_matches_extension() {
        // Ported from: 'translateWithGoogle reverses to English when source matches targetLang'
        assert!(should_reverse_to_english("uk", "uk"));
        assert_eq!(effective_target_lang("uk", "uk"), "en");

        // Already English target: never reversed.
        assert!(!should_reverse_to_english("en", "en"));
        assert_eq!(effective_target_lang("en", "en"), "en");

        // Source differs from target: keep the requested target as-is.
        assert!(!should_reverse_to_english("en", "uk"));
        assert_eq!(effective_target_lang("en", "uk"), "uk");

        // Unknown detected language: keep the requested target as-is.
        assert!(!should_reverse_to_english("auto", "uk"));
        assert_eq!(effective_target_lang("auto", "uk"), "uk");

        // Comparison goes through normalize_lang_code on both sides.
        assert!(should_reverse_to_english("UK", "uk"));
        assert!(should_reverse_to_english("zh", "zh-CN"));
        assert_eq!(effective_target_lang("zh", "zh-CN"), "en");
    }

    #[test]
    fn clean_pdf_text_fixes_hyphenated_line_wraps_and_soft_newlines() {
        // Fixture ported from core.test.mjs: 'cleanPdfText fixes hyphenated line wraps...'
        let raw = "In Old and Mid-\ndle English, you did not\nneed the auxiliary.\n\nSecond para-\ngraph here.";
        assert_eq!(
            clean_pdf_text(raw),
            "In Old and Middle English, you did not need the auxiliary.\n\nSecond paragraph here."
        );
    }

    #[test]
    fn clean_pdf_text_handles_crlf_cyrillic_and_space_runs() {
        assert_eq!(clean_pdf_text(""), "");
        assert_eq!(clean_pdf_text("  \n\n  "), "");
        assert_eq!(
            clean_pdf_text("café   word\t\tword\r\n\r\nукраїн-\r\nська мова"),
            "café word word\n\nукраїнська мова"
        );
        // A soft newline next to spaces collapses to a single space.
        assert_eq!(clean_pdf_text("a \n b"), "a b");
    }

    #[test]
    fn normalize_lang_code_matches_extension() {
        assert_eq!(normalize_lang_code("UK"), "uk");
        assert_eq!(normalize_lang_code(" zh-CN "), "zh");
        assert_eq!(normalize_lang_code("en-US"), "en");
        assert_eq!(normalize_lang_code("auto"), "auto");
        assert_eq!(normalize_lang_code(""), "auto");
        assert_eq!(normalize_lang_code("   "), "auto");
    }

    #[test]
    fn language_names_table_has_the_same_11_languages() {
        assert_eq!(LANGUAGE_NAMES.len(), 11);
        assert_eq!(language_name("uk"), "українська");
        assert_eq!(language_name("en"), "English");
        assert_eq!(language_name("pl"), "польська");
        assert_eq!(language_name("de"), "німецька");
        assert_eq!(language_name("es"), "іспанська");
        assert_eq!(language_name("fr"), "французька");
        assert_eq!(language_name("it"), "італійська");
        assert_eq!(language_name("pt"), "португальська");
        assert_eq!(language_name("ja"), "японська");
        assert_eq!(language_name("ko"), "корейська");
        assert_eq!(language_name("zh-CN"), "китайська");
        // Unknown codes fall back to themselves (JS: `|| code`).
        assert_eq!(language_name("xx"), "xx");
        // Lookup is by exact code, as in the extension's LANGUAGE_NAMES table.
        assert_eq!(language_name("zh-cn"), "zh-cn");
    }

    #[test]
    fn google_http_error_messages_are_ukrainian() {
        assert_eq!(
            google_http_error_message(429),
            "Google Translate тимчасово обмежив запити (429). Спробуй через кілька секунд."
        );
        assert_eq!(
            google_http_error_message(500),
            "Помилка Google Translate (HTTP 500)."
        );
        assert_eq!(
            google_http_error_message(403),
            "Помилка Google Translate (HTTP 403)."
        );
    }

    #[test]
    fn truncate_for_translation_caps_at_4000_chars() {
        let (text, truncated) = truncate_for_translation("короткий текст");
        assert_eq!(text, "короткий текст");
        assert!(!truncated);

        let (text, truncated) = truncate_for_translation("");
        assert_eq!(text, "");
        assert!(!truncated);

        let exact: String = "a".repeat(MAX_TEXT_LENGTH);
        let (text, truncated) = truncate_for_translation(&exact);
        assert_eq!(text.chars().count(), MAX_TEXT_LENGTH);
        assert!(!truncated);

        let long = "a".repeat(MAX_TEXT_LENGTH + 1);
        let (text, truncated) = truncate_for_translation(&long);
        assert_eq!(text.chars().count(), MAX_TEXT_LENGTH);
        assert!(truncated);
        assert!(long.starts_with(text));
    }

    #[test]
    fn truncate_for_translation_counts_chars_not_bytes() {
        // 'ї' is two bytes in UTF-8 but one character; slicing must not
        // split it.
        let long = "ї".repeat(MAX_TEXT_LENGTH + 500);
        let (text, truncated) = truncate_for_translation(&long);
        assert!(truncated);
        assert_eq!(text.chars().count(), MAX_TEXT_LENGTH);
        assert_eq!(text.len(), MAX_TEXT_LENGTH * "ї".len())
    }
}
