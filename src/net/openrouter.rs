//! Async OpenRouter streaming transport: posts the request attempts built
//! by [`crate::core::ai::openrouter_request_attempts`] (reasoning disabled,
//! then minimal, then default — retrying only on HTTP 400, as in the
//! extension), then feeds the SSE byte stream through
//! [`crate::core::ai::parse_sse_lines`] and
//! [`crate::core::ai::SseStreamAccumulator`], reporting progress to the UI
//! as [`AiUiEvent`]s. All prompt/error/SSE logic lives in
//! [`crate::core::ai`]; this module only moves bytes.

use crate::core::ai::{
    self, AiMessage, EMPTY_STREAM_MESSAGE, NO_API_KEY_MESSAGE, OPENROUTER_CHAT_COMPLETIONS_URL,
    SseEvent, SseStreamAccumulator, THINKING_STATUS,
};
use crate::net::CANCELLED_MESSAGE;
use futures_util::StreamExt;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// UI events emitted by [`stream_explanation`], in stream order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiUiEvent {
    /// Transient status line (e.g. [`THINKING_STATUS`], shown once).
    Status(String),
    /// The model that actually answered (reported once).
    Model(String),
    /// Full accumulated answer text so far (not just the latest delta).
    Text(String),
    /// Stream finished successfully; no further events follow.
    Done,
}

/// Maximum silence between two streamed chunks before the request fails.
pub const CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Error returned when no chunk arrives within [`CHUNK_IDLE_TIMEOUT`].
pub const STREAM_IDLE_TIMEOUT_MESSAGE: &str =
    "Час очікування відповіді OpenRouter вичерпано (тайм-аут потоку).";

fn cancelled() -> String {
    CANCELLED_MESSAGE.to_string()
}

fn network_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "Час очікування відповіді OpenRouter вичерпано.".to_string()
    } else {
        format!("Помилка мережі OpenRouter: {error}")
    }
}

/// Decode one network chunk, keeping any trailing incomplete UTF-8 sequence
/// in `pending` for the next chunk (a multi-byte character may be split
/// across TCP segments). Invalid bytes are replaced lossily, as the JS
/// `TextDecoder` with streaming would do.
fn decode_utf8_preserving_tail(pending: &mut Vec<u8>, chunk: &[u8]) -> String {
    pending.extend_from_slice(chunk);
    match std::str::from_utf8(pending) {
        Ok(valid) => {
            let out = valid.to_owned();
            pending.clear();
            out
        }
        Err(error) if error.error_len().is_none() => {
            // The tail is an incomplete sequence: emit the valid prefix and
            // keep the tail pending. `valid_up_to` is a char boundary.
            let valid_up_to = error.valid_up_to();
            let out = std::str::from_utf8(&pending[..valid_up_to])
                .unwrap_or("")
                .to_owned();
            pending.drain(..valid_up_to);
            out
        }
        Err(error) => {
            // Genuinely invalid bytes: lossily decode up to and including
            // them, keep whatever follows for the next chunk.
            let valid_up_to = error.valid_up_to();
            let end = valid_up_to + error.error_len().unwrap_or(0);
            let out = String::from_utf8_lossy(&pending[..end]).into_owned();
            pending.drain(..end);
            out
        }
    }
}

/// Stream an AI explanation for `messages` from OpenRouter, invoking
/// `on_event` for model/status/text updates. The client should come from
/// [`crate::net::build_client`] (10s connect timeout); a 60s idle timeout
/// applies between chunks here. Stops immediately when `cancel` fires,
/// returning [`CANCELLED_MESSAGE`] and emitting no [`AiUiEvent::Done`].
pub async fn stream_explanation(
    client: &reqwest::Client,
    api_key: &str,
    model: &str,
    messages: &[AiMessage],
    cancel: &CancellationToken,
    on_event: impl FnMut(AiUiEvent),
) -> Result<(), String> {
    stream_explanation_at(
        client,
        OPENROUTER_CHAT_COMPLETIONS_URL,
        api_key,
        model,
        messages,
        cancel,
        CHUNK_IDLE_TIMEOUT,
        on_event,
    )
    .await
}

async fn stream_explanation_at(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    model: &str,
    messages: &[AiMessage],
    cancel: &CancellationToken,
    idle_timeout: Duration,
    mut on_event: impl FnMut(AiUiEvent),
) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    if ai::is_api_key_missing(api_key) {
        return Err(NO_API_KEY_MESSAGE.to_string());
    }
    let key = api_key.trim();
    let attempts = ai::openrouter_request_attempts(model, messages);

    for (index, attempt) in attempts.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let request = client
            .post(url)
            .bearer_auth(key)
            .header(
                "HTTP-Referer",
                "https://github.com/chrome-hotkey-translator",
            )
            .header("X-Title", "Hotkey AI Translator")
            .json(&attempt.body);
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled()),
            result = request.send() => match result {
                Ok(response) => response,
                Err(error) => {
                    return Err(if cancel.is_cancelled() {
                        cancelled()
                    } else {
                        network_error(&error)
                    });
                }
            },
        };

        let status = response.status();
        // 400-fallback: reasoning config rejected — try the next variant.
        if status.as_u16() == 400 && index + 1 < attempts.len() {
            continue;
        }
        if !status.is_success() {
            let body_text = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(cancelled()),
                result = response.text() => result.unwrap_or_default(),
            };
            let api_error = serde_json::from_str::<serde_json::Value>(&body_text)
                .ok()
                .and_then(|value| ai::sse_error_message(&value).map(str::to_owned));
            return Err(ai::openrouter_error_message(
                status.as_u16(),
                model,
                api_error.as_deref(),
            ));
        }

        if response.content_length() == Some(0) {
            return Err(EMPTY_STREAM_MESSAGE.to_string());
        }
        return stream_response(response, cancel, idle_timeout, &mut on_event).await;
    }

    // Unreachable with the three built-in attempts, but keep the loop total.
    Err(EMPTY_STREAM_MESSAGE.to_string())
}

/// Consume a successful streaming response, emitting UI events. `[DONE]`
/// (or a clean EOF after some text) finishes with [`AiUiEvent::Done`]; a
/// stream that produced no text at all is [`EMPTY_STREAM_MESSAGE`].
async fn stream_response(
    response: reqwest::Response,
    cancel: &CancellationToken,
    idle_timeout: Duration,
    on_event: &mut impl FnMut(AiUiEvent),
) -> Result<(), String> {
    let mut stream = response.bytes_stream();
    let mut accumulator = SseStreamAccumulator::new();
    let mut buffer = String::new();
    let mut pending_utf8: Vec<u8> = Vec::new();

    let mut saw_done = false;
    'stream: loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled()),
            result = tokio::time::timeout(idle_timeout, stream.next()) => match result {
                Err(_elapsed) => return Err(STREAM_IDLE_TIMEOUT_MESSAGE.to_string()),
                Ok(None) => break 'stream,
                Ok(Some(Err(error))) => {
                    return Err(if cancel.is_cancelled() {
                        cancelled()
                    } else {
                        network_error(&error)
                    });
                }
                Ok(Some(Ok(bytes))) => bytes,
            },
        };
        if chunk.is_empty() {
            continue;
        }
        buffer.push_str(&decode_utf8_preserving_tail(&mut pending_utf8, &chunk));
        let parsed = ai::parse_sse_lines(&buffer);
        buffer = parsed.remainder;
        for event in &parsed.events {
            match process_event(event, &mut accumulator, on_event)? {
                EventStep::Done => {
                    saw_done = true;
                    break 'stream;
                }
                EventStep::Continue => {}
            }
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
        }
    }

    if !saw_done {
        // EOF without [DONE]: flush any undecoded tail bytes and the
        // unterminated final line, mirroring the extension's final pass.
        if !pending_utf8.is_empty() {
            buffer.push_str(&String::from_utf8_lossy(&pending_utf8));
            pending_utf8.clear();
        }
        for event in &ai::flush_sse_buffer(&buffer) {
            match process_event(event, &mut accumulator, on_event)? {
                EventStep::Done => {}
                EventStep::Continue => {}
            }
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
        }
    }

    if accumulator.full_text().is_empty() {
        return Err(EMPTY_STREAM_MESSAGE.to_string());
    }
    on_event(AiUiEvent::Done);
    Ok(())
}

enum EventStep {
    Continue,
    Done,
}

/// Fold one SSE event into the accumulator and emit the corresponding UI
/// events (model, then thinking status, then accumulated text — the
/// extension's order). In-stream error objects become `Err(message)`.
fn process_event(
    event: &SseEvent,
    accumulator: &mut SseStreamAccumulator,
    on_event: &mut impl FnMut(AiUiEvent),
) -> Result<EventStep, String> {
    match accumulator.process_event(event) {
        Ok(Some(outcome)) => {
            if let Some(model) = outcome.model {
                on_event(AiUiEvent::Model(model));
            }
            if outcome.thinking_status {
                on_event(AiUiEvent::Status(THINKING_STATUS.to_string()));
            }
            if outcome.chunk.is_some() {
                on_event(AiUiEvent::Text(accumulator.full_text().to_owned()));
            }
            Ok(EventStep::Continue)
        }
        Ok(None) => Ok(EventStep::Done),
        Err(message) => Err(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::{
        AiMessage, EMPTY_STREAM_MESSAGE, NO_API_KEY_MESSAGE, THINKING_STATUS,
        openrouter_error_message,
    };
    use crate::net::CANCELLED_MESSAGE;
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::rc::Rc;
    use std::thread;
    use std::time::{Duration, Instant};

    fn messages() -> Vec<AiMessage> {
        vec![AiMessage::new("user", "hello")]
    }

    struct MockResponse {
        status: u16,
        body: String,
        content_type: &'static str,
        split_at: Option<usize>,
        delay_after_first_write: Duration,
    }

    impl MockResponse {
        fn new(status: u16, body: String) -> Self {
            Self {
                status,
                body,
                content_type: "application/json",
                split_at: None,
                delay_after_first_write: Duration::ZERO,
            }
        }
        fn sse(body: String) -> Self {
            Self {
                status: 200,
                body,
                content_type: "text/event-stream",
                split_at: None,
                delay_after_first_write: Duration::ZERO,
            }
        }
        fn split(mut self, at: usize, delay: Duration) -> Self {
            self.split_at = Some(at);
            self.delay_after_first_write = delay;
            self
        }
    }

    fn read_request(stream: &mut std::net::TcpStream) -> String {
        let mut raw: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            // Stop once the header block and its Content-Length body arrived.
            if let Some(header_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&raw[..header_end]).to_lowercase();
                let content_length: usize = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                if raw.len() >= header_end + 4 + content_length {
                    break;
                }
            }
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&raw).into_owned()
    }

    fn serve<F>(expected: usize, mut handler: F) -> (String, thread::JoinHandle<Vec<String>>)
    where
        F: FnMut(usize, &str) -> MockResponse + Send + 'static,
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
                let raw_text = read_request(&mut stream);
                requests.push(raw_text.clone());
                let resp = handler(idx, &raw_text);
                let reason = match resp.status {
                    200 => "OK",
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    _ => "Error",
                };
                let split = resp
                    .split_at
                    .unwrap_or(resp.body.len())
                    .min(resp.body.len());
                let head = format!(
                    "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp.status,
                    reason,
                    resp.content_type,
                    resp.body.len()
                );
                // Write body bytes (not &str slices): split points may fall
                // inside a multi-byte UTF-8 sequence on purpose.
                let body_bytes = resp.body.as_bytes();
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body_bytes[..split]);
                let _ = stream.flush();
                if split < body_bytes.len() {
                    // Split writes exercise the client's SSE reassembly and
                    // incremental UTF-8 decoding.
                    if !resp.delay_after_first_write.is_zero() {
                        thread::sleep(resp.delay_after_first_write);
                    }
                    let _ = stream.write_all(&body_bytes[split..]);
                    let _ = stream.flush();
                }
            }
            requests
        });
        (format!("http://{addr}/chat/completions"), handle)
    }

    fn collector() -> (Rc<RefCell<Vec<AiUiEvent>>>, impl FnMut(AiUiEvent)) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        (events, move |event| sink.borrow_mut().push(event))
    }

    #[test]
    fn decode_preserves_split_utf8_sequences() {
        let text = "Привіт — тест, ";
        let mut pending: Vec<u8> = Vec::new();
        let mut decoded = String::new();
        for chunk in text.as_bytes().chunks(3) {
            decoded.push_str(&decode_utf8_preserving_tail(&mut pending, chunk));
        }
        decoded.push_str(&String::from_utf8_lossy(&pending));
        assert_eq!(decoded, "Привіт — тест, ");
    }

    #[tokio::test]
    async fn missing_key_errors_without_network() {
        let (events, on_event) = collector();
        let err = stream_explanation_at(
            &crate::net::build_client(),
            "http://127.0.0.1:1/unused",
            "  ",
            "openrouter/free",
            &messages(),
            &CancellationToken::new(),
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap_err();
        assert_eq!(err, NO_API_KEY_MESSAGE);
        assert!(events.borrow().is_empty());
    }

    #[tokio::test]
    async fn cancelled_before_start_errors_without_network() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (events, on_event) = collector();
        let err = stream_explanation_at(
            &crate::net::build_client(),
            "http://127.0.0.1:1/unused",
            "sk-test",
            "openrouter/free",
            &messages(),
            &cancel,
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap_err();
        assert_eq!(err, CANCELLED_MESSAGE);
        assert!(events.borrow().is_empty());
    }

    #[tokio::test]
    async fn streams_model_status_text_and_done() {
        let body = concat!(
            "data: {\"model\":\"test/model:free\",\"choices\":[{\"delta\":{\"reasoning\":\"thinking\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"При\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"віт\"}}]}\n\n",
            "data: [DONE]\n\n",
        )
        .to_string();
        // Split inside the multi-byte 'и' of "При" so the client must
        // reassemble both the line buffer and the UTF-8 sequence.
        let split_at = body.find("При").unwrap() + 3;
        let (url, server) = serve(1, move |_, _| {
            MockResponse::sse(body.clone()).split(split_at, Duration::from_millis(20))
        });
        let (events, on_event) = collector();
        stream_explanation_at(
            &crate::net::build_client(),
            &url,
            "sk-test",
            "openrouter/free",
            &messages(),
            &CancellationToken::new(),
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap();
        assert_eq!(
            *events.borrow(),
            vec![
                AiUiEvent::Model("test/model:free".to_string()),
                AiUiEvent::Status(THINKING_STATUS.to_string()),
                AiUiEvent::Text("При".to_string()),
                AiUiEvent::Text("Привіт".to_string()),
                AiUiEvent::Done,
            ]
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains("Bearer sk-test"), "{}", requests[0]);
        assert!(requests[0].contains("\"stream\":true"), "{}", requests[0]);
        assert!(requests[0].contains("\"enabled\":false"), "{}", requests[0]);
    }

    #[tokio::test]
    async fn retries_only_on_400_with_minimal_reasoning() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n"
            .to_string();
        let (url, server) = serve(2, move |idx, _| {
            if idx == 0 {
                MockResponse::new(
                    400,
                    "{\"error\":{\"message\":\"reasoning not supported\"}}".to_string(),
                )
            } else {
                MockResponse::sse(sse.clone())
            }
        });
        let (events, on_event) = collector();
        stream_explanation_at(
            &crate::net::build_client(),
            &url,
            "sk-test",
            "openrouter/free",
            &messages(),
            &CancellationToken::new(),
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap();
        assert_eq!(
            *events.borrow(),
            vec![AiUiEvent::Text("ok".to_string()), AiUiEvent::Done]
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("\"enabled\":false"), "{}", requests[0]);
        assert!(
            requests[1].contains("\"effort\":\"minimal\""),
            "{}",
            requests[1]
        );
        assert!(
            requests[1].contains("\"max_tokens\":2048"),
            "{}",
            requests[1]
        );
    }

    #[tokio::test]
    async fn does_not_retry_on_401_and_maps_error() {
        let (url, server) = serve(1, |_, _| {
            MockResponse::new(401, "{\"error\":{\"message\":\"bad key\"}}".to_string())
        });
        let (events, on_event) = collector();
        let err = stream_explanation_at(
            &crate::net::build_client(),
            &url,
            "sk-test",
            "openrouter/free",
            &messages(),
            &CancellationToken::new(),
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap_err();
        assert_eq!(
            err,
            openrouter_error_message(401, "openrouter/free", Some("bad key"))
        );
        assert!(events.borrow().is_empty());
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
    }

    #[tokio::test]
    async fn empty_stream_is_an_error() {
        let (url, server) = serve(1, |_, _| MockResponse::sse(String::new()));
        let (events, on_event) = collector();
        let err = stream_explanation_at(
            &crate::net::build_client(),
            &url,
            "sk-test",
            "openrouter/free",
            &messages(),
            &CancellationToken::new(),
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap_err();
        assert_eq!(err, EMPTY_STREAM_MESSAGE);
        assert!(events.borrow().is_empty());
        let _ = server.join();
    }

    #[tokio::test]
    async fn in_stream_error_surfaces_without_done() {
        let body = concat!(
            "data: {\"error\":{\"message\":\"provider exploded\"}}\n\n",
            "data: [DONE]\n\n",
        )
        .to_string();
        let (url, server) = serve(1, move |_, _| MockResponse::sse(body.clone()));
        let (events, on_event) = collector();
        let err = stream_explanation_at(
            &crate::net::build_client(),
            &url,
            "sk-test",
            "openrouter/free",
            &messages(),
            &CancellationToken::new(),
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap_err();
        assert_eq!(err, "provider exploded");
        assert!(events.borrow().is_empty());
        let _ = server.join();
    }

    #[tokio::test]
    async fn cancel_mid_stream_stops_immediately() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"second\"}}]}\n\n",
            "data: [DONE]\n\n",
        )
        .to_string();
        // First TCP write carries only the "first" event; the rest is delayed
        // well past the moment the callback cancels the token.
        let split_at = body.find("\n\n").unwrap() + 2;
        let (url, server) = serve(1, move |_, _| {
            MockResponse::sse(body.clone()).split(split_at, Duration::from_millis(300))
        });
        let cancel = CancellationToken::new();
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        let cancel_in_callback = cancel.clone();
        let on_event = move |event: AiUiEvent| {
            let is_text = matches!(event, AiUiEvent::Text(_));
            sink.borrow_mut().push(event);
            if is_text {
                cancel_in_callback.cancel();
            }
        };
        let err = stream_explanation_at(
            &crate::net::build_client(),
            &url,
            "sk-test",
            "openrouter/free",
            &messages(),
            &cancel,
            Duration::from_secs(60),
            on_event,
        )
        .await
        .unwrap_err();
        assert_eq!(err, CANCELLED_MESSAGE);
        assert_eq!(*events.borrow(), vec![AiUiEvent::Text("first".to_string())]);
        let _ = server.join();
    }

    #[tokio::test]
    async fn chunk_idle_timeout_errors() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n",
            "data: [DONE]\n\n",
        )
        .to_string();
        let split_at = body.find("\n\n").unwrap() + 2;
        let (url, server) = serve(1, move |_, _| {
            MockResponse::sse(body.clone()).split(split_at, Duration::from_millis(300))
        });
        let (events, on_event) = collector();
        let err = stream_explanation_at(
            &crate::net::build_client(),
            &url,
            "sk-test",
            "openrouter/free",
            &messages(),
            &CancellationToken::new(),
            Duration::from_millis(50),
            on_event,
        )
        .await
        .unwrap_err();
        assert_eq!(err, STREAM_IDLE_TIMEOUT_MESSAGE);
        assert!(!events.borrow().contains(&AiUiEvent::Done));
        let _ = server.join();
    }
}
