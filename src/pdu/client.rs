use crate::{Error, config, pdu::{RAW_DATA_LENGTH, snmp}};

use std::time::Duration;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

const MAX_BODY: usize = 256 * 1024;
const DEFAULT_AUTH: &str = "public_v2";

#[derive(Clone)]
pub struct Client {
    http_client: reqwest::Client,
    snmp: Option<config::SnmpConfig>,
}

impl Client {
    pub fn new(config: config::ScrapeConfigs, snmp: Option<config::SnmpConfig>) -> Result<Self, Error> {
        let http_client = reqwest::ClientBuilder::new()
            .http1_only()
            .http1_ignore_invalid_headers_in_responses(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(config.connect_timeout_seconds))
            .timeout(Duration::from_secs(config.scrape_timeout_seconds))
            .build()?;

        let client = Self { http_client, snmp };

        Ok(client)
    }

    pub async fn fetch_data(&self, target: &str, auth: Option<&str>) -> Result<Box<[Box<str>]>, Response> {
        let community = self.community(auth)?;
        let http_error = match self.fetch_http(target).await {
            Ok(data) => return Ok(data),
            Err(response) => response,
        };
        let (Some((config, community)), Some(url)) = (community, status_url(target)) else {
            return Err(http_error);
        };

        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
        match snmp::fetch(host, config, community).await {
            Ok(data) => {
                tracing::warn!("HTTP to {} failed with {}, served from SNMP", target, http_error.status());
                Ok(data)
            }
            Err(e) => {
                tracing::warn!("HTTP to {} failed with {}, SNMP fallback failed: {}", target, http_error.status(), e);
                Err(http_error)
            }
        }
    }

    fn community(&self, auth: Option<&str>) -> Result<Option<(&config::SnmpConfig, &str)>, Response> {
        let found = self.snmp.as_ref().and_then(|config| {
            let entry = config.auths.get(auth.unwrap_or(DEFAULT_AUTH))?;
            Some((config, entry.community.as_str()))
        });
        if auth.is_some() && found.is_none() {
            tracing::debug!("Unknown `auth` parameter");
            return Err((StatusCode::BAD_REQUEST, "Unknown `auth` parameter").into_response());
        }
        Ok(found)
    }

    pub async fn fetch_http(&self, target: &str) -> Result<Box<[Box<str>]>, Response> {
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
    use super::*;

    fn client(config: &str) -> Client {
        let config: config::Config = yaml_serde::from_str(config).unwrap();
        Client::new(config.scrape_configs, config.snmp).unwrap()
    }

    #[test]
    fn selects_the_community_by_auth_name() {
        let with_default = client("snmp: {auths: {public_v2: {community: one}, site_x: {community: two}}}");
        let community = |auth| with_default.community(auth).map(|found| found.map(|(_, community)| community));
        assert_eq!(community(None).unwrap(), Some("one"));
        assert_eq!(community(Some("site_x")).unwrap(), Some("two"));
        assert_eq!(community(Some("nope")).unwrap_err().status(), StatusCode::BAD_REQUEST);

        assert!(client("snmp: {auths: {site_x: {community: two}}}").community(None).unwrap().is_none());
        assert!(client("{}").community(None).unwrap().is_none());
        assert!(client("{}").community(Some("site_x")).is_err());
    }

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
