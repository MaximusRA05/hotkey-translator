pub mod google;
pub mod openrouter;

use std::time::Duration;

/// TCP connect timeout for [`build_client`] (the OpenRouter transport layers
/// an additional per-chunk idle timeout on top of this client).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// User-facing error returned when a request is aborted through its
/// [`tokio_util::sync::CancellationToken`].
pub const CANCELLED_MESSAGE: &str = "Скасовано.";

/// Shared HTTP client: rustls TLS, app user agent, 10s connect timeout.
/// No total request timeout is set — streaming AI responses may legitimately
/// take longer than any single total deadline.
pub fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .use_rustls_tls()
        .user_agent(format!(
            "{}/{}",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION")
        ))
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .expect("failed to build HTTP client")
}
