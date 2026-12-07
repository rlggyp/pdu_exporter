use crate::{Error, config, pdu::RAW_DATA_LENGTH};

use std::time::Duration;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

#[derive(Clone)]
pub struct Client {
    http_client: reqwest::Client,
}

impl Client {
    pub fn new(config: config::ScrapeConfigs) -> Result<Self, Error> {
        let http_client = reqwest::ClientBuilder::new()
            .http1_only()
            .http1_ignore_invalid_headers_in_responses(true)
            .connect_timeout(Duration::from_secs(config.connect_timeout_seconds))
            .timeout(Duration::from_secs(config.scrape_timeout_seconds))
            .build()?;

        let client = Self { http_client };

        Ok(client)
    }

    pub async fn fetch_data(&self, target: &str) -> Result<Box<[Box<str>]>, Response> {
        let url = format!("http://{}/status.cgi", target);

        let response = self.http_client
            .get(&url)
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

        let body: String = response.text().await.map_err(|e| {
            tracing::debug!("Failed to read body from {}: {}", target, e);
            (StatusCode::INTERNAL_SERVER_ERROR, "Failed to read body").into_response()
        })?;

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
