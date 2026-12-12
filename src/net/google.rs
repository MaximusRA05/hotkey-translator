//! Async Google Translate transport: one `fetchGoogleOnce` port (the
//! unofficial `translate.googleapis.com` endpoint, exactly as in the
//! extension's `background/translate.js`) plus the reverse-to-English
//! re-request. All parsing/language/error logic lives in
//! [`crate::core::translate`]; this module only moves bytes.

use crate::core::translate::{
    self, DictionaryEntry, EMPTY_TEXT_ERROR, GoogleTranslation, UNEXPECTED_RESPONSE_ERROR,
};
use crate::net::CANCELLED_MESSAGE;
use tokio_util::sync::CancellationToken;

pub const GOOGLE_TRANSLATE_URL: &str = "https://translate.googleapis.com/translate_a/single";

/// Result of [`translate_with_google`]: the (possibly reverse-to-English)
/// translation plus the extras the popup renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateOutcome {
    pub translation: String,
    pub dictionary: Vec<DictionaryEntry>,
    pub transliteration: String,
    pub detected_lang: String,
    /// Target actually requested last: `"en"` when the reverse-to-English
    /// rule fired, otherwise the requested target.
    pub effective_target: String,
    /// True when the text was truncated to 4,000 chars before sending.
    pub truncated: bool,
}

/// Translate `text` to `target` (source `source`, empty meaning `"auto"`),
/// truncating to 4,000 characters and reversing to English when the text is
/// already in the target language. Aborts promptly when `cancel` fires,
/// returning [`CANCELLED_MESSAGE`].
pub async fn translate_with_google(
    client: &reqwest::Client,
    text: &str,
    source: &str,
    target: &str,
    cancel: &CancellationToken,
) -> Result<TranslateOutcome, String> {
    translate_with_google_at(client, GOOGLE_TRANSLATE_URL, text, source, target, cancel).await
}

fn source_or_auto(source: &str) -> &str {
    let trimmed = source.trim();
    if trimmed.is_empty() { "auto" } else { trimmed }
}

fn target_or_default(target: &str) -> &str {
    let trimmed = target.trim();
    if trimmed.is_empty() { "uk" } else { trimmed }
}

/// Query string exactly as the extension's `fetchGoogleOnce` builds it:
/// `client=gtx, sl, tl, q`, then repeated `dt=t`, `dt=bd`, `dt=rm`
/// (no `dt=at` — the JS does not send it).
fn build_google_url(base_url: &str, text: &str, source: &str, target: &str) -> String {
    let mut url = reqwest::Url::parse(base_url).expect("google translate base URL must parse");
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("client", "gtx");
        query.append_pair("sl", source_or_auto(source));
        query.append_pair("tl", target_or_default(target));
        query.append_pair("q", text);
        query.append_pair("dt", "t");
        query.append_pair("dt", "bd");
        query.append_pair("dt", "rm");
    }
    url.to_string()
}

fn cancelled() -> String {
    CANCELLED_MESSAGE.to_string()
}

fn network_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "Час очікування відповіді Google Translate вичерпано.".to_string()
    } else {
        format!("Помилка мережі Google Translate: {error}")
    }
}

/// One GET against the unofficial endpoint (JS `fetchGoogleOnce`).
async fn fetch_google_once(
    client: &reqwest::Client,
    base_url: &str,
    text: &str,
    source: &str,
    target: &str,
    cancel: &CancellationToken,
) -> Result<GoogleTranslation, String> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let url = build_google_url(base_url, text, source, target);
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(cancelled()),
        result = client.get(&url).header(reqwest::header::ACCEPT, "application/json").send() => {
            match result {
                Ok(response) => response,
                Err(error) => {
                    return Err(if cancel.is_cancelled() {
                        cancelled()
                    } else {
                        network_error(&error)
                    });
                }
            }
        }
    };

    let status = response.status();
    if !status.is_success() {
        return Err(translate::google_http_error_message(status.as_u16()));
    }

    let data: serde_json::Value = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(cancelled()),
        result = response.json() => {
            match result {
                Ok(data) => data,
                Err(_) => return Err(UNEXPECTED_RESPONSE_ERROR.to_string()),
            }
        }
    };
    translate::parse_google_translate_response(&data)
}

async fn translate_with_google_at(
    client: &reqwest::Client,
    base_url: &str,
    text: &str,
    source: &str,
    target: &str,
    cancel: &CancellationToken,
) -> Result<TranslateOutcome, String> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let clean_text = text.trim();
    if clean_text.is_empty() {
        return Err(EMPTY_TEXT_ERROR.to_string());
    }
    let (send_text, truncated) = translate::truncate_for_translation(clean_text);
    let requested_target = target_or_default(target);

    let first = fetch_google_once(
        client,
        base_url,
        send_text,
        source,
        requested_target,
        cancel,
    )
    .await?;

    if translate::should_reverse_to_english(&first.detected_lang, requested_target) {
        let reversed = fetch_google_once(client, base_url, send_text, source, "en", cancel).await?;
        Ok(TranslateOutcome {
            translation: reversed.translation,
            dictionary: reversed.dictionary,
            transliteration: reversed.transliteration,
            detected_lang: reversed.detected_lang,
            effective_target: "en".to_string(),
            truncated,
        })
    } else {
        Ok(TranslateOutcome {
            effective_target: translate::effective_target_lang(
                &first.detected_lang,
                requested_target,
            ),
            translation: first.translation,
            dictionary: first.dictionary,
            transliteration: first.transliteration,
            detected_lang: first.detected_lang,
            truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::translate::{EMPTY_TEXT_ERROR, MAX_TEXT_LENGTH, google_http_error_message};
    use crate::net::CANCELLED_MESSAGE;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration, Instant};

    fn query_pairs(url: &str) -> Vec<(String, String)> {
        reqwest::Url::parse(url)
            .unwrap()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    #[test]
    fn build_google_url_uses_exact_params_from_js() {
        let url = build_google_url(GOOGLE_TRANSLATE_URL, "hello world", "", "uk");
        assert_eq!(
            query_pairs(&url),
            vec![
                ("client".to_string(), "gtx".to_string()),
                ("sl".to_string(), "auto".to_string()),
                ("tl".to_string(), "uk".to_string()),
                ("q".to_string(), "hello world".to_string()),
                ("dt".to_string(), "t".to_string()),
                ("dt".to_string(), "bd".to_string()),
                ("dt".to_string(), "rm".to_string()),
            ]
        );
        assert!(url.starts_with("https://translate.googleapis.com/translate_a/single?"));
    }

    #[test]
    fn build_google_url_defaults_empty_target_to_uk() {
        let url = build_google_url(GOOGLE_TRANSLATE_URL, "x", "  ", " ");
        let pairs = query_pairs(&url);
        assert_eq!(pairs[1], ("sl".to_string(), "auto".to_string()));
        assert_eq!(pairs[2], ("tl".to_string(), "uk".to_string()));
    }

    #[test]
    fn build_google_url_preserves_explicit_source_and_target() {
        let url = build_google_url(GOOGLE_TRANSLATE_URL, "x", "zh-CN", "pl");
        let pairs = query_pairs(&url);
        assert_eq!(pairs[1], ("sl".to_string(), "zh-CN".to_string()));
        assert_eq!(pairs[2], ("tl".to_string(), "pl".to_string()));
    }

    struct MockResponse {
        status: u16,
        body: String,
    }

    /// Serves `expected` sequential HTTP requests on a std TcpListener thread.
    /// Returns (base_url, handle yielding the raw captured requests).
    fn serve<F>(expected: usize, mut handler: F) -> (String, thread::JoinHandle<Vec<String>>)
    where
        F: FnMut(usize, &str, &str) -> MockResponse + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(5);
            for idx in 0..expected {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if Instant::now() >= deadline {
                                return requests;
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("accept failed: {e}"),
                    }
                };
                // On Windows an accepted socket inherits the listener's
                // non-blocking mode; force blocking for the simple I/O below.
                stream.set_nonblocking(false).ok();
                stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let raw_text = String::from_utf8_lossy(&raw).into_owned();
                let target = raw_text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("")
                    .to_string();
                requests.push(raw_text.clone());
                let resp = handler(idx, &target, &raw_text);
                let reason = match resp.status {
                    200 => "OK",
                    429 => "Too Many Requests",
                    _ => "Bad Request",
                };
                let response = format!(
                    "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp.status,
                    reason,
                    resp.body.len(),
                    resp.body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
            requests
        });
        (format!("http://{addr}/translate_a/single"), handle)
    }

    fn tl_of(target: &str) -> String {
        reqwest::Url::parse(&format!("http://x{target}"))
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "tl")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn translate_returns_first_response_when_not_reversed() {
        let (base, server) = serve(1, |_, _, _| MockResponse {
            status: 200,
            body: serde_json::json!([[["Привіт, ", "Hello, "], ["світе!", "world!"]], null, "en"])
                .to_string(),
        });
        let outcome = translate_with_google_at(
            &crate::net::build_client(),
            &base,
            "Hello, world!",
            "auto",
            "uk",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.translation, "Привіт, світе!");
        assert_eq!(outcome.detected_lang, "en");
        assert_eq!(outcome.effective_target, "uk");
        assert!(!outcome.truncated);
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains("tl=uk"), "request: {}", requests[0]);
        assert!(requests[0].contains("dt=t"));
        assert!(requests[0].contains("dt=bd"));
        assert!(requests[0].contains("dt=rm"));
    }

    #[tokio::test]
    async fn translate_reverses_to_english_when_detected_equals_target() {
        let (base, server) = serve(2, |_, target, _| {
            let body = if tl_of(target) == "en" {
                serde_json::json!([[["Hello"]], null, "uk"]).to_string()
            } else {
                serde_json::json!([[["Привіт"]], null, "uk"]).to_string()
            };
            MockResponse { status: 200, body }
        });
        let outcome = translate_with_google_at(
            &crate::net::build_client(),
            &base,
            "Привіт",
            "auto",
            "uk",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.translation, "Hello");
        assert_eq!(outcome.detected_lang, "uk");
        assert_eq!(outcome.effective_target, "en");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("tl=uk"), "first: {}", requests[0]);
        assert!(requests[1].contains("tl=en"), "second: {}", requests[1]);
    }

    #[tokio::test]
    async fn translate_truncates_to_4000_chars_and_reports_it() {
        let (base, server) = serve(1, |_, _, _| MockResponse {
            status: 200,
            body: serde_json::json!([[["ok"]], null, "en"]).to_string(),
        });
        let long = "a".repeat(MAX_TEXT_LENGTH + 1);
        let outcome = translate_with_google_at(
            &crate::net::build_client(),
            &base,
            &long,
            "auto",
            "uk",
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(outcome.truncated);
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        let target = requests[0]
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap();
        let pairs = query_pairs(&format!("http://x{target}"));
        let q = pairs.iter().find(|(k, _)| k == "q").unwrap().1.clone();
        assert_eq!(q.chars().count(), MAX_TEXT_LENGTH);
    }

    #[tokio::test]
    async fn translate_empty_text_errors_without_network() {
        let err = translate_with_google_at(
            &crate::net::build_client(),
            GOOGLE_TRANSLATE_URL,
            "   ",
            "auto",
            "uk",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, EMPTY_TEXT_ERROR);
    }

    #[tokio::test]
    async fn translate_cancelled_before_start_errors_without_network() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = translate_with_google_at(
            &crate::net::build_client(),
            GOOGLE_TRANSLATE_URL,
            "hello",
            "auto",
            "uk",
            &cancel,
        )
        .await
        .unwrap_err();
        assert_eq!(err, CANCELLED_MESSAGE);
    }

    #[tokio::test]
    async fn translate_maps_http_429_via_core_message() {
        let (base, server) = serve(1, |_, _, _| MockResponse {
            status: 429,
            body: "rate limited".to_string(),
        });
        let err = translate_with_google_at(
            &crate::net::build_client(),
            &base,
            "hello",
            "auto",
            "uk",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, google_http_error_message(429));
        let _ = server.join();
    }
}
