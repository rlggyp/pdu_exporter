use crate::{Error, config, pdu::RAW_DATA_LENGTH};

use std::time::Duration;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

// A real status.cgi body is a few KiB; anything far larger is not a PDU.
const MAX_BODY: usize = 256 * 1024;

#[derive(Clone)]
pub struct Client {
    http_client: reqwest::Client,
}

impl Client {
    pub fn new(config: config::ScrapeConfigs) -> Result<Self, Error> {
        let http_client = reqwest::ClientBuilder::new()
            .http1_only()
            .http1_ignore_invalid_headers_in_responses(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(config.connect_timeout_seconds))
            .timeout(Duration::from_secs(config.scrape_timeout_seconds))
            .build()?;

        let client = Self { http_client };

        Ok(client)
    }

    pub async fn fetch_data(&self, target: &str) -> Result<Box<[Box<str>]>, Response> {
        let Some(url) = status_url(target) else {
            tracing::debug!("Rejected invalid target: {}", target);
            return Err((StatusCode::BAD_REQUEST, "Invalid `target` parameter").into_response());
        };

        let mut response = self.http_client
            .get(url)
            .send()
            .await
            .map_err(|e| {
                tracing::debug!("Request to {} failed: {}", target, e);
                (StatusCode::SERVICE_UNAVAILABLE, "PDU Unreachable").into_response()
            })?;

        
        if response.status() != StatusCode::OK {
            tracing::debug!("Device at {} returned error: {}", target, response.status().as_str());
            return Err((StatusCode::BAD_GATEWAY, "Device returned error").into_response());
        }

        if response.content_length().is_some_and(|n| n > MAX_BODY as u64) {
            tracing::debug!("Response from {} exceeds {} bytes (Content-Length)", target, MAX_BODY);
            return Err((StatusCode::BAD_GATEWAY, "Response from device too large").into_response());
        }

        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            tracing::debug!("Failed to read body from {}: {}", target, e);
            (StatusCode::INTERNAL_SERVER_ERROR, "Failed to read body").into_response()
        })? {
            if buf.len() + chunk.len() > MAX_BODY {
                tracing::debug!("Response from {} exceeds {} bytes", target, MAX_BODY);
                return Err((StatusCode::BAD_GATEWAY, "Response from device too large").into_response());
            }
            buf.extend_from_slice(&chunk);
        }
        // Lossy, like the previous response.text(): invalid bytes become U+FFFD.
        let body = String::from_utf8_lossy(&buf);

        let data: Box<[Box<str>]> = body.split("?")
            .map(|s| s.trim().into())
            .collect::<Vec<_>>()
            .into_boxed_slice();

        if data.len() < RAW_DATA_LENGTH {
            tracing::debug!("Incomplete data from {}: expected at least {}, got {}", target, RAW_DATA_LENGTH, data.len());
            return Err((StatusCode::BAD_GATEWAY, "Malformed or truncated response from device").into_response());
        }

        tracing::debug!("Successfully fetched data from {}", target);
        Ok(data)
    }
}

/// `http://<target>/status.cgi`, or `None` unless `target` is a plain `host[:port]`.
fn status_url(target: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(&format!("http://{target}/status.cgi")).ok()?;
    let plain = url.path() == "/status.cgi"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    plain.then_some(url)
}

#[cfg(test)]
mod tests {
    use super::status_url;

    // Documentation-only addresses (RFC 5737, RFC 3849, .test TLD), not real devices.
    #[test]
    fn accepts_plain_host_and_port() {
        for target in ["192.0.2.10", "192.0.2.10:8080", "pdu.example.test", "[2001:db8::1]:80", "192.168.1.10", "192.168.1.10:8080", "pdu1.local"] {
            assert!(status_url(target).is_some(), "{target}");
        }
    }

    #[test]
    fn rejects_anything_but_host_and_port() {
        for target in [
            "",
            "user@192.0.2.10",
            "user:pw@192.0.2.10",
            "192.0.2.10/admin",
            "192.0.2.10?x=1",
            "192.0.2.10#x",
            "192.0.2.10:99999",
            "bad host",
            "host/admin",
            "user@host",
            "host?x=1",
            "host#frag",
        ] {
            assert!(status_url(target).is_none(), "{target}");
        }
    }
}
