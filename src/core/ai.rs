//! Pure-logic port of the Chrome extension's OpenRouter AI helpers
//! (`background/translate.js`): prompt building, SSE parsing, request-body
//! construction with the 400 reasoning fallbacks, and Ukrainian error
//! messages. No network, no UI — a future transport layer consumes these.

use serde::Serialize;
use serde_json::{Map, Value, json};

/// OpenRouter chat-completions endpoint used by the extension.
pub const OPENROUTER_CHAT_COMPLETIONS_URL: &str = "https://openrouter.ai/api/v1/chat/completions";

/// Default model setting; also the router alias that enables the
/// [`AUTO_FREE_MODELS`] fallback list.
pub const DEFAULT_MODEL: &str = "openrouter/free";

/// Free-model fallback list sent as `models` when the model is
/// `openrouter/free` (OpenRouter allows at most 3 items; identical to the
/// extension).
pub const AUTO_FREE_MODELS: [&str; 3] = [
    "google/gemma-4-26b-a4b-it:free",
    "nvidia/nemotron-3.5-lightning:free",
    "openrouter/free",
];

/// Shown (once) while a model emits reasoning before any answer text,
/// mirroring the extension's `onStatus('Модель аналізує...')`.
pub const THINKING_STATUS: &str = "Модель аналізує...";

/// Raised when no API key is configured. Wording adapted from the extension
/// (which pointed at the Chrome toolbar) to the native settings window.
pub const NO_API_KEY_MESSAGE: &str =
    "Додай безкоштовний OpenRouter API key у налаштуваннях застосунку.";

/// Raised when a 200 response carries no streaming body.
pub const EMPTY_STREAM_MESSAGE: &str = "OpenRouter повернув порожній потік відповіді.";

/// One chat message (`{role, content}`), serialized into request bodies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AiMessage {
    pub role: String,
    pub content: String,
}

impl AiMessage {
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
        }
    }
}

/// Parameters for [`build_ai_messages`], mirroring the extension's options
/// object. Defaults: `source_lang = "auto"`, `target_lang = "uk"`, the rest
/// empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildAiMessagesParams<'a> {
    pub text: &'a str,
    pub context_sentence: &'a str,
    pub source_lang: &'a str,
    pub target_lang: &'a str,
    pub existing_translation: &'a str,
}

impl<'a> BuildAiMessagesParams<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            context_sentence: "",
            source_lang: "auto",
            target_lang: "uk",
            existing_translation: "",
        }
    }
}

/// Language display name used in the prompts, from the extension's
/// 11-language table. Unknown codes fall back to the code itself
/// (JS: `LANGUAGE_NAMES[targetLang] || targetLang`).
pub fn language_name(code: &str) -> &str {
    match code {
        "uk" => "українська",
        "en" => "English",
        "pl" => "польська",
        "de" => "німецька",
        "es" => "іспанська",
        "fr" => "французька",
        "it" => "італійська",
        "pt" => "португальська",
        "ja" => "японська",
        "ko" => "корейська",
        "zh-CN" => "китайська",
        other => other,
    }
}

/// Extension `isShortSelection`: empty text counts as short; otherwise at
/// most 3 words and at most 40 characters (after trimming).
pub fn is_short_selection(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    trimmed.split_whitespace().count() <= 3 && trimmed.chars().count() <= 40
}

/// Build the `[system, user]` messages for an AI explanation, with prompts
/// identical to the extension's `buildAiMessages` (short-selection prompt
/// for <=3 words / <=40 chars, long prompt otherwise).
pub fn build_ai_messages(params: BuildAiMessagesParams<'_>) -> Vec<AiMessage> {
    let lang_label = language_name(params.target_lang);

    let system_prompt = if is_short_selection(params.text) {
        format!(
            "Ти лаконічний мовний помічник. Відповідай мовою: {lang_label}.\n\
Користувач виділив слово або коротку фразу під час читання. Дай стислий структурований розбір у 4 коротких пунктах (без вступних фраз і зайвої води):\n\
- **Значення в контексті:** точне значення саме тут\n\
- **Частина мови / форма:** коротко\n\
- **Синоніми:** 2–4 близькі варіанти мовою оригіналу\n\
- **Приклад:** 1 коротке речення мовою оригіналу + переклад\n\
Пиши максимально компактно (до 110 слів). Використовуй лише прості маркери списку \"- \" та **жирний** текст."
        )
    } else {
        format!(
            "Ти лаконічний мовний помічник. Відповідай мовою: {lang_label}.\n\
Користувач виділив речення або уривок під час читання. Дай стислий розбір (без вступних фраз):\n\
- **Природніший переклад:** лише якщо базовий переклад можна помітно покращити; якщо базовий точний — пропусти цей пункт\n\
- **Граматика:** 1–3 ключові конструкції або часи в цьому реченні\n\
- **Ідіоми та ключові слова:** важливі вирази, фразові дієслова чи нюанси вживання (якщо є)\n\
Пиши максимально компактно (до 140 слів). Використовуй лише прості маркери списку \"- \" та **жирний** текст."
        )
    };

    let text_trimmed = params.text.trim();
    let mut user_lines = vec![format!(
        "Виділений текст ({} → {}): \"{}\"",
        params.source_lang, params.target_lang, text_trimmed
    )];
    // JS truthiness: any non-empty string (even whitespace) adds the line.
    if !params.existing_translation.is_empty() {
        user_lines.push(format!(
            "Базовий переклад: \"{}\"",
            params.existing_translation.trim()
        ));
    }
    let context_trimmed = params.context_sentence.trim();
    if !context_trimmed.is_empty() && context_trimmed != text_trimmed {
        user_lines.push(format!(
            "Контекстне речення зі сторінки: \"{context_trimmed}\""
        ));
    }

    vec![
        AiMessage::new("system", system_prompt),
        AiMessage::new("user", user_lines.join("\n")),
    ]
}

// ---------------------------------------------------------------------------
// SSE parsing
// ---------------------------------------------------------------------------

/// One parsed SSE event: a JSON data payload, or the `[DONE]` sentinel.
#[derive(Clone, Debug, PartialEq)]
pub enum SseEvent {
    Data(Value),
    Done,
}

/// Result of [`parse_sse_lines`]: completed events plus the unterminated
/// tail (`remainder`) to prepend to the next chunk — the extension's
/// `{events, remainder}` shape.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParseSseResult {
    pub events: Vec<SseEvent>,
    pub remainder: String,
}

/// Parse complete SSE lines from `buffer` (extension `parseSseLines`):
/// CRLF is normalized, `:` comments and non-`data:` lines are skipped,
/// malformed JSON payloads are ignored, `data: [DONE]` yields
/// [`SseEvent::Done`]. The last line (no trailing newline) is returned as
/// `remainder` without being parsed.
pub fn parse_sse_lines(buffer: &str) -> ParseSseResult {
    let normalized = buffer.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    let remainder = lines.pop().unwrap_or("").to_owned();

    let mut events = Vec::new();
    for raw_line in lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let Some(payload) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = payload.trim();
        if payload.is_empty() {
            continue;
        }
        if payload == "[DONE]" {
            events.push(SseEvent::Done);
            continue;
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(payload) {
            events.push(SseEvent::Data(parsed));
        }
        // Malformed / partial keep-alive payloads are ignored, as in the JS.
    }

    ParseSseResult { events, remainder }
}

/// Flush a trailing buffer at end-of-stream: parse it as if newline
/// terminated (the extension appends `"\n"` to the leftover buffer before
/// a final `parseSseLines` pass).
pub fn flush_sse_buffer(buffer: &str) -> Vec<SseEvent> {
    let mut terminated = String::with_capacity(buffer.len() + 1);
    terminated.push_str(buffer);
    terminated.push('\n');
    parse_sse_lines(&terminated).events
}

/// `payload.error.message` when it is a non-empty string. Used both for
/// in-stream error objects and for HTTP error bodies (same JSON shape).
pub fn sse_error_message(payload: &Value) -> Option<&str> {
    payload
        .get("error")?
        .get("message")?
        .as_str()
        .filter(|m| !m.is_empty())
}

/// `payload.model` when it is a non-empty string.
pub fn sse_model(payload: &Value) -> Option<&str> {
    payload.get("model")?.as_str().filter(|m| !m.is_empty())
}

/// `payload.usage.completion_tokens` when it is a positive number.
pub fn sse_completion_tokens(payload: &Value) -> Option<u64> {
    if let Some(n) = payload.get("usage")?.get("completion_tokens")?.as_u64() {
        return (n > 0).then_some(n);
    }
    let f = payload.get("usage")?.get("completion_tokens")?.as_f64()?;
    (f > 0.0).then_some(f as u64)
}

/// `payload.choices[0].delta.content` when it is a string (may be empty;
/// callers decide whether empty deltas count).
pub fn sse_delta_content(payload: &Value) -> Option<&str> {
    payload
        .get("choices")?
        .as_array()?
        .first()?
        .get("delta")?
        .get("content")?
        .as_str()
}

/// First non-empty reasoning delta: `delta.reasoning`, falling back to
/// `delta.reasoning_content` (JS `||` semantics).
pub fn sse_reasoning_delta(payload: &Value) -> Option<&str> {
    let delta = payload.get("choices")?.as_array()?.first()?.get("delta")?;
    delta
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            delta
                .get("reasoning_content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
}

/// What one payload contributed to the stream: the model name first
/// reported, the one-time "thinking" status, and/or a text chunk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsePayloadOutcome {
    /// Set only for the first payload that carries a model name.
    pub model: Option<String>,
    /// True only once: reasoning seen before any answer text. When true,
    /// show [`THINKING_STATUS`].
    pub thinking_status: bool,
    /// Non-empty delta content, already appended to the accumulator.
    pub chunk: Option<String>,
}

/// Stateful accumulator mirroring the extension's streaming loop: collects
/// answer text, reports the model and the thinking status once each,
/// tracks exact completion tokens, and turns in-stream error objects into
/// `Err(message)`.
#[derive(Clone, Debug, Default)]
pub struct SseStreamAccumulator {
    full_text: String,
    reported_model: bool,
    reported_thinking: bool,
    completion_tokens: Option<u64>,
    chunk_count: usize,
}

impl SseStreamAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Process one decoded SSE payload. Returns the payload's outcome, or
    /// `Err(message)` for an in-stream `error` object (JS throws before
    /// reporting model/tokens for that payload).
    pub fn process_payload(&mut self, payload: &Value) -> Result<SsePayloadOutcome, String> {
        if let Some(message) = sse_error_message(payload) {
            return Err(message.to_owned());
        }

        let mut outcome = SsePayloadOutcome::default();

        if !self.reported_model {
            if let Some(model) = sse_model(payload) {
                self.reported_model = true;
                outcome.model = Some(model.to_owned());
            }
        }
        if let Some(tokens) = sse_completion_tokens(payload) {
            self.completion_tokens = Some(tokens);
        }

        if self.full_text.is_empty() && !self.reported_thinking {
            if sse_reasoning_delta(payload).is_some_and(|r| !r.is_empty()) {
                self.reported_thinking = true;
                outcome.thinking_status = true;
            }
        }

        if let Some(delta) = sse_delta_content(payload).filter(|d| !d.is_empty()) {
            self.full_text.push_str(delta);
            self.chunk_count += 1;
            outcome.chunk = Some(delta.to_owned());
        }

        Ok(outcome)
    }

    /// Process one parsed SSE event. `[DONE]` yields `Ok(None)` — the
    /// caller stops and uses [`Self::full_text`], as the JS loop returns
    /// immediately on `done`.
    pub fn process_event(&mut self, event: &SseEvent) -> Result<Option<SsePayloadOutcome>, String> {
        match event {
            SseEvent::Done => Ok(None),
            SseEvent::Data(payload) => self.process_payload(payload).map(Some),
        }
    }

    pub fn full_text(&self) -> &str {
        &self.full_text
    }

    /// Last positive `usage.completion_tokens` seen, if any.
    pub fn completion_tokens(&self) -> Option<u64> {
        self.completion_tokens
    }

    /// Number of non-empty content deltas appended so far.
    pub fn chunk_count(&self) -> usize {
        self.chunk_count
    }
}

// ---------------------------------------------------------------------------
// Request body builder + reasoning fallbacks
// ---------------------------------------------------------------------------

/// Reasoning configuration for one request attempt. The transport tries
/// [`Self::Disabled`] first (instant TTFT); on HTTP 400 it falls back to
/// [`Self::Minimal`], then to [`Self::Default`] (no `reasoning` key) —
/// exactly the extension's sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReasoningVariant {
    /// `{enabled: false}` with `max_tokens: 1500`.
    Disabled,
    /// `{effort: "minimal", exclude: true}` with `max_tokens: 2048`.
    Minimal,
    /// No `reasoning` key (provider default) with `max_tokens: 2048`.
    Default,
}

/// The 400-fallback order: disabled → minimal → default.
pub const REASONING_FALLBACK_SEQUENCE: [ReasoningVariant; 3] = [
    ReasoningVariant::Disabled,
    ReasoningVariant::Minimal,
    ReasoningVariant::Default,
];

impl ReasoningVariant {
    pub fn max_tokens(self) -> u32 {
        match self {
            ReasoningVariant::Disabled => 1500,
            ReasoningVariant::Minimal | ReasoningVariant::Default => 2048,
        }
    }

    /// The `reasoning` JSON value for this variant, or `None` for
    /// [`Self::Default`] (the key is omitted entirely).
    pub fn reasoning_json(self) -> Option<Value> {
        match self {
            ReasoningVariant::Disabled => Some(json!({"enabled": false})),
            ReasoningVariant::Minimal => Some(json!({"effort": "minimal", "exclude": true})),
            ReasoningVariant::Default => None,
        }
    }
}

/// One request attempt: which reasoning variant (and `max_tokens`) to send,
/// plus the fully built JSON body.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenRouterRequestAttempt {
    pub reasoning: ReasoningVariant,
    pub max_tokens: u32,
    pub body: Value,
}

/// Effective model after JS-style normalization: trimmed, with an empty
/// value meaning the default (`openrouter/free`).
fn chosen_model(model: &str) -> &str {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        DEFAULT_MODEL
    } else {
        trimmed
    }
}

/// True when the (normalized) model is the `openrouter/free` router alias,
/// i.e. the [`AUTO_FREE_MODELS`] fallback list applies.
pub fn is_auto_free_model(model: &str) -> bool {
    chosen_model(model) == DEFAULT_MODEL
}

/// Build one OpenRouter chat-completions request body (extension
/// `requestOpenRouter`): the first free-fallback model plus the `models`
/// array in auto mode, latency-sorted provider with fallbacks allowed,
/// streaming at temperature 0.2, and the variant's reasoning config.
pub fn build_openrouter_request_body(
    model: &str,
    messages: &[AiMessage],
    variant: ReasoningVariant,
) -> Value {
    let chosen = chosen_model(model);
    let is_auto = chosen == DEFAULT_MODEL;

    let mut body = Map::new();
    body.insert(
        "model".to_owned(),
        json!(if is_auto { AUTO_FREE_MODELS[0] } else { chosen }),
    );
    if is_auto {
        body.insert("models".to_owned(), json!(AUTO_FREE_MODELS));
    }
    body.insert(
        "provider".to_owned(),
        json!({"sort": "latency", "allow_fallbacks": true}),
    );
    body.insert("stream".to_owned(), json!(true));
    body.insert("temperature".to_owned(), json!(0.2));
    body.insert("max_tokens".to_owned(), json!(variant.max_tokens()));
    body.insert(
        "messages".to_owned(),
        Value::Array(
            messages
                .iter()
                .map(|m| json!({"role": m.role, "content": m.content}))
                .collect(),
        ),
    );
    if let Some(reasoning) = variant.reasoning_json() {
        body.insert("reasoning".to_owned(), reasoning);
    }
    Value::Object(body)
}

/// All request attempts in 400-fallback order (disabled → minimal →
/// default). The transport sends them until one is not rejected with 400.
pub fn openrouter_request_attempts(
    model: &str,
    messages: &[AiMessage],
) -> Vec<OpenRouterRequestAttempt> {
    REASONING_FALLBACK_SEQUENCE
        .into_iter()
        .map(|reasoning| OpenRouterRequestAttempt {
            reasoning,
            max_tokens: reasoning.max_tokens(),
            body: build_openrouter_request_body(model, messages, reasoning),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Error messages
// ---------------------------------------------------------------------------

/// True when the API key is missing/blank after trimming (the extension
/// rejects such requests with [`NO_API_KEY_MESSAGE`]).
pub fn is_api_key_missing(api_key: &str) -> bool {
    api_key.trim().is_empty()
}

/// User-facing Ukrainian message for a failed OpenRouter HTTP request
/// (extension wording; the 401 line's "extension settings" reference is
/// adapted to the native settings window). `api_error` is the server's
/// `error.message` (see [`sse_error_message`]) and is used only for
/// statuses without a dedicated message; an empty one falls back to the
/// generic `Помилка OpenRouter (HTTP <status>).` line.
pub fn openrouter_error_message(status: u16, model: &str, api_error: Option<&str>) -> String {
    match status {
        401 => {
            "Невірний OpenRouter API key (401). Перевір ключ у налаштуваннях застосунку."
                .to_owned()
        }
        429 => "Ліміт запитів OpenRouter (429): на безкоштовному тарифі до 20/хв і 50/день, або модель тимчасово перевантажена.".to_owned(),
        404 => format!(
            "Модель \"{}\" недоступна (404). Спробуй вказати openrouter/free у налаштуваннях.",
            chosen_model(model)
        ),
        _ => match api_error.filter(|m| !m.is_empty()) {
            Some(message) => message.to_owned(),
            None => format!("Помилка OpenRouter (HTTP {status})."),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // ---- is_short_selection / build_ai_messages (core.test.mjs fixtures) ----

    #[test]
    fn is_short_selection_matches_extension_fixtures() {
        assert!(is_short_selection("ubiquitous"));
        assert!(!is_short_selection(
            "In Old and Middle English, you did not need the auxiliary."
        ));
    }

    #[test]
    fn is_short_selection_boundaries() {
        assert!(is_short_selection("")); // empty -> true in the extension
        assert!(is_short_selection("   "));
        assert!(is_short_selection("one two three")); // 3 words
        assert!(!is_short_selection("one two three four")); // 4 words
        assert!(is_short_selection(&"a".repeat(40))); // 1 word, 40 chars
        assert!(!is_short_selection(&"a".repeat(41))); // 1 word, 41 chars
        assert!(!is_short_selection(
            "one two threeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
        )); // 3 words, >40 chars
        assert!(is_short_selection("  padded text  ")); // trimmed first
    }

    #[test]
    fn build_ai_messages_short_prompt_with_context_matches_extension() {
        let msgs = build_ai_messages(BuildAiMessagesParams {
            text: "auxiliary",
            context_sentence: "In Old English you did not need the auxiliary verb.",
            source_lang: "en",
            target_lang: "uk",
            existing_translation: "допоміжний",
        });

        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "system");
        assert_eq!(msgs[1].role, "user");
        assert_eq!(
            msgs[0].content,
            "Ти лаконічний мовний помічник. Відповідай мовою: українська.\n\
Користувач виділив слово або коротку фразу під час читання. Дай стислий структурований розбір у 4 коротких пунктах (без вступних фраз і зайвої води):\n\
- **Значення в контексті:** точне значення саме тут\n\
- **Частина мови / форма:** коротко\n\
- **Синоніми:** 2–4 близькі варіанти мовою оригіналу\n\
- **Приклад:** 1 коротке речення мовою оригіналу + переклад\n\
Пиши максимально компактно (до 110 слів). Використовуй лише прості маркери списку \"- \" та **жирний** текст."
        );
        assert_eq!(
            msgs[1].content,
            "Виділений текст (en → uk): \"auxiliary\"\nБазовий переклад: \"допоміжний\"\nКонтекстне речення зі сторінки: \"In Old English you did not need the auxiliary verb.\""
        );
    }

    #[test]
    fn build_ai_messages_long_prompt_matches_extension() {
        let msgs = build_ai_messages(BuildAiMessagesParams {
            text: "In Old English you did not need the auxiliary verb in questions.",
            context_sentence: "",
            source_lang: "en",
            target_lang: "de",
            existing_translation: "",
        });

        assert_eq!(msgs.len(), 2);
        assert_eq!(
            msgs[0].content,
            "Ти лаконічний мовний помічник. Відповідай мовою: німецька.\n\
Користувач виділив речення або уривок під час читання. Дай стислий розбір (без вступних фраз):\n\
- **Природніший переклад:** лише якщо базовий переклад можна помітно покращити; якщо базовий точний — пропусти цей пункт\n\
- **Граматика:** 1–3 ключові конструкції або часи в цьому реченні\n\
- **Ідіоми та ключові слова:** важливі вирази, фразові дієслова чи нюанси вживання (якщо є)\n\
Пиши максимально компактно (до 140 слів). Використовуй лише прості маркери списку \"- \" та **жирний** текст."
        );
        // No existing translation / context lines are appended.
        assert_eq!(
            msgs[1].content,
            "Виділений текст (en → de): \"In Old English you did not need the auxiliary verb in questions.\""
        );
    }

    #[test]
    fn build_ai_messages_omits_context_when_it_equals_text() {
        let msgs = build_ai_messages(BuildAiMessagesParams {
            text: "  auxiliary  ",
            context_sentence: "auxiliary",
            source_lang: "en",
            target_lang: "uk",
            existing_translation: "",
        });
        assert_eq!(msgs[1].content, "Виділений текст (en → uk): \"auxiliary\"");
    }

    #[test]
    fn build_ai_messages_language_label_falls_back_to_code() {
        assert_eq!(language_name("uk"), "українська");
        assert_eq!(language_name("zh-CN"), "китайська");
        assert_eq!(language_name("xx"), "xx");

        let msgs = build_ai_messages(BuildAiMessagesParams {
            text: "hello",
            target_lang: "xx",
            ..BuildAiMessagesParams::new("hello")
        });
        assert!(msgs[0].content.contains("Відповідай мовою: xx."));
    }

    // ---- SSE line parsing (core.test.mjs fixture) ----

    #[test]
    fn parse_sse_lines_handles_split_chunks_comments_and_done() {
        let chunk1 = ": OPENROUTER PROCESSING\ndata: {\"model\":\"test/m:free\",\"choices\":[{\"delta\":{\"content\":\"При\"}}]}\ndata: {\"choices\":[{\"del";
        let step1 = parse_sse_lines(chunk1);
        assert_eq!(step1.events.len(), 1);
        match &step1.events[0] {
            SseEvent::Data(v) => {
                assert_eq!(sse_delta_content(v), Some("При"));
            }
            SseEvent::Done => panic!("expected Data event"),
        }

        let chunk2 = step1.remainder + "ta\":{\"content\":\"віт\"}}]}\ndata: [DONE]\n";
        let step2 = parse_sse_lines(&chunk2);
        assert_eq!(step2.events.len(), 2);
        match &step2.events[0] {
            SseEvent::Data(v) => assert_eq!(sse_delta_content(v), Some("віт")),
            SseEvent::Done => panic!("expected Data event"),
        }
        assert_eq!(step2.events[1], SseEvent::Done);
        assert_eq!(step2.remainder, "");
    }

    #[test]
    fn parse_sse_lines_normalizes_crlf_and_ignores_junk() {
        let out = parse_sse_lines(
            ": keep-alive\r\nevent: message\r\ndata:\r\ndata: not json\r\ndata: {\"a\":1}\r\nno-newline-tail",
        );
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.events[0], SseEvent::Data(json!({"a": 1})));
        // The unterminated tail stays in the remainder for the next chunk.
        assert_eq!(out.remainder, "no-newline-tail");
    }

    #[test]
    fn flush_sse_buffer_parses_trailing_line_without_newline() {
        let events = flush_sse_buffer("data: {\"choices\":[{\"delta\":{\"content\":\"кінець\"}}]}");
        assert_eq!(events.len(), 1);
        match &events[0] {
            SseEvent::Data(v) => assert_eq!(sse_delta_content(v), Some("кінець")),
            SseEvent::Done => panic!("expected Data event"),
        }
        assert!(flush_sse_buffer("").is_empty());
    }

    #[test]
    fn sse_payload_extractors_read_model_error_usage_and_reasoning() {
        let v = json!({
            "model": "google/gemma-4-26b-a4b-it:free",
            "choices": [{"delta": {"reasoning_content": "thinking", "content": ""}}],
            "usage": {"completion_tokens": 20}
        });
        assert_eq!(sse_model(&v), Some("google/gemma-4-26b-a4b-it:free"));
        assert_eq!(sse_completion_tokens(&v), Some(20));
        // `reasoning` absent -> falls back to `reasoning_content` (JS `||`).
        assert_eq!(sse_reasoning_delta(&v), Some("thinking"));
        assert_eq!(sse_delta_content(&v), Some(""));
        assert_eq!(sse_error_message(&v), None);

        let err = json!({"error": {"message": "provider failed"}});
        assert_eq!(sse_error_message(&err), Some("provider failed"));

        let zero_usage = json!({"usage": {"completion_tokens": 0}});
        assert_eq!(sse_completion_tokens(&zero_usage), None);

        let no_choices = json!({"model": "m"});
        assert_eq!(sse_delta_content(&no_choices), None);
        assert_eq!(sse_reasoning_delta(&no_choices), None);
    }

    // ---- Stream accumulator (pure port of the JS streaming loop) ----

    #[test]
    fn stream_accumulator_reports_model_and_thinking_once_and_collects_text() {
        let mut acc = SseStreamAccumulator::new();

        let o1 = acc
            .process_payload(&json!({
                "model": "google/gemma-4-26b-a4b-it:free",
                "choices": [{"delta": {"reasoning": "thinking"}}]
            }))
            .unwrap();
        assert_eq!(o1.model.as_deref(), Some("google/gemma-4-26b-a4b-it:free"));
        assert!(o1.thinking_status);
        assert_eq!(o1.chunk, None);

        let o2 = acc
            .process_payload(&json!({
                "model": "google/gemma-4-26b-a4b-it:free",
                "choices": [{"delta": {"reasoning": "more", "content": "- **Граматика:** "}}]
            }))
            .unwrap();
        assert_eq!(o2.model, None); // model reported only once
        assert!(!o2.thinking_status); // thinking reported only once (and text started)
        assert_eq!(o2.chunk.as_deref(), Some("- **Граматика:** "));

        let o3 = acc
            .process_payload(&json!({
                "choices": [{"delta": {"content": "Past Simple"}}],
                "usage": {"completion_tokens": 42}
            }))
            .unwrap();
        assert_eq!(o3.chunk.as_deref(), Some("Past Simple"));

        assert_eq!(acc.full_text(), "- **Граматика:** Past Simple");
        assert_eq!(acc.chunk_count(), 2);
        assert_eq!(acc.completion_tokens(), Some(42));
    }

    #[test]
    fn stream_accumulator_surfaces_error_objects() {
        let mut acc = SseStreamAccumulator::new();
        let err = acc
            .process_payload(&json!({"error": {"message": "model overloaded"}}))
            .unwrap_err();
        assert_eq!(err, "model overloaded");
        assert_eq!(acc.full_text(), "");
    }

    #[test]
    fn stream_accumulator_done_event_yields_no_outcome() {
        let mut acc = SseStreamAccumulator::new();
        assert_eq!(acc.process_event(&SseEvent::Done).unwrap(), None);
        let out = acc
            .process_event(&SseEvent::Data(
                json!({"choices": [{"delta": {"content": "x"}}]}),
            ))
            .unwrap();
        assert_eq!(out.unwrap().chunk.as_deref(), Some("x"));
    }

    // ---- Request body builder + 400 fallbacks (core.test.mjs fixtures) ----

    fn sample_messages() -> Vec<AiMessage> {
        build_ai_messages(BuildAiMessagesParams::new(
            "Hello world, this is a long sentence.",
        ))
    }

    #[test]
    fn auto_free_models_match_extension_list() {
        assert_eq!(
            AUTO_FREE_MODELS,
            [
                "google/gemma-4-26b-a4b-it:free",
                "nvidia/nemotron-3.5-lightning:free",
                "openrouter/free",
            ]
        );
        assert!(AUTO_FREE_MODELS.len() <= 3);
    }

    #[test]
    fn request_body_auto_mode_uses_fallback_models_and_disabled_reasoning() {
        let msgs = sample_messages();
        let body =
            build_openrouter_request_body("openrouter/free", &msgs, ReasoningVariant::Disabled);

        assert_eq!(body["model"], json!("google/gemma-4-26b-a4b-it:free"));
        assert_eq!(body["models"], json!(AUTO_FREE_MODELS));
        assert_eq!(
            body["provider"],
            json!({"sort": "latency", "allow_fallbacks": true})
        );
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["temperature"], json!(0.2));
        assert_eq!(body["max_tokens"], json!(1500));
        assert_eq!(body["reasoning"], json!({"enabled": false}));
        assert_eq!(body["messages"][0]["role"], json!("system"));
        assert_eq!(body["messages"][1]["role"], json!("user"));
    }

    #[test]
    fn request_body_sequence_is_disabled_then_minimal_then_default() {
        let msgs = sample_messages();
        let attempts = openrouter_request_attempts("nvidia/nemotron-3.5-lightning:free", &msgs);

        assert_eq!(attempts.len(), 3);
        assert_eq!(attempts[0].reasoning, ReasoningVariant::Disabled);
        assert_eq!(attempts[0].max_tokens, 1500);
        assert_eq!(attempts[0].body["reasoning"], json!({"enabled": false}));

        assert_eq!(attempts[1].reasoning, ReasoningVariant::Minimal);
        assert_eq!(attempts[1].max_tokens, 2048);
        assert_eq!(
            attempts[1].body["reasoning"],
            json!({"effort": "minimal", "exclude": true})
        );

        assert_eq!(attempts[2].reasoning, ReasoningVariant::Default);
        assert_eq!(attempts[2].max_tokens, 2048);
        assert!(attempts[2].body.get("reasoning").is_none());

        // Non-auto model: explicit model, no `models` fallback array.
        for a in &attempts {
            assert_eq!(a.body["model"], json!("nvidia/nemotron-3.5-lightning:free"));
            assert!(a.body.get("models").is_none());
        }
        assert_eq!(
            REASONING_FALLBACK_SEQUENCE,
            [
                ReasoningVariant::Disabled,
                ReasoningVariant::Minimal,
                ReasoningVariant::Default
            ]
        );
    }

    #[test]
    fn request_body_empty_model_defaults_to_auto_free() {
        let msgs = sample_messages();
        assert!(is_auto_free_model("openrouter/free"));
        assert!(is_auto_free_model("  openrouter/free  "));
        assert!(is_auto_free_model("")); // JS: empty -> 'openrouter/free'
        assert!(!is_auto_free_model("google/gemma-4-26b-a4b-it:free"));

        let body = build_openrouter_request_body("", &msgs, ReasoningVariant::Default);
        assert_eq!(body["model"], json!(AUTO_FREE_MODELS[0]));
        assert_eq!(body["models"], json!(AUTO_FREE_MODELS));
    }

    // ---- Ukrainian error messages ----

    #[test]
    fn missing_api_key_is_detected_after_trimming() {
        assert!(is_api_key_missing(""));
        assert!(is_api_key_missing("   "));
        assert!(!is_api_key_missing("sk-or-test"));
        assert!(NO_API_KEY_MESSAGE.contains("OpenRouter API key"));
    }

    #[test]
    fn openrouter_error_messages_match_extension_wording() {
        assert_eq!(
            openrouter_error_message(429, "openrouter/free", None),
            "Ліміт запитів OpenRouter (429): на безкоштовному тарифі до 20/хв і 50/день, або модель тимчасово перевантажена."
        );
        assert_eq!(
            openrouter_error_message(404, "some/model:free", None),
            "Модель \"some/model:free\" недоступна (404). Спробуй вказати openrouter/free у налаштуваннях."
        );
        // Other statuses: API-provided message wins, otherwise the generic line.
        assert_eq!(
            openrouter_error_message(500, "openrouter/free", Some("provider exploded")),
            "provider exploded"
        );
        assert_eq!(
            openrouter_error_message(503, "openrouter/free", None),
            "Помилка OpenRouter (HTTP 503)."
        );
        assert_eq!(
            openrouter_error_message(500, "openrouter/free", Some("")),
            "Помилка OpenRouter (HTTP 500)."
        );
    }

    #[test]
    fn openrouter_401_message_mentions_invalid_key() {
        let msg = openrouter_error_message(401, "openrouter/free", Some("bad key"));
        assert!(msg.contains("401"), "unexpected 401 message: {msg}");
        assert!(
            msg.contains("OpenRouter API key"),
            "unexpected 401 message: {msg}"
        );
    }

    #[test]
    fn empty_stream_message_matches_extension() {
        assert_eq!(
            EMPTY_STREAM_MESSAGE,
            "OpenRouter повернув порожній потік відповіді."
        );
        assert_eq!(
            OPENROUTER_CHAT_COMPLETIONS_URL,
            "https://openrouter.ai/api/v1/chat/completions"
        );
    }
}
