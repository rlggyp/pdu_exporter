use axum::{extract::{Query, State}, http::{header, StatusCode}, response::IntoResponse, Json};
use std::collections::HashMap;
use std::sync::Arc;

use crate::AppState;

use super::{CURRENT, ENERGY, NAME, POWER, POWER_FACTOR, SENSORS, SENSOR_CHANNELS, VOLTAGE, blocks, metrics::process_metrics};

#[derive(Debug, serde::Serialize)]
struct Pdu {
    address: String,
    name: String,
    voltage: f32,
    current: f32,
    power: f32,
    power_factor: f32,
    energy_total: f32,
}

#[derive(serde::Serialize)]
struct Name {
    address: String,
    name: String,
}

fn target_param(params: &HashMap<String, String>) -> axum::response::Result<&str> {
    let target = params.get("target").ok_or_else(|| {
        tracing::debug!("Missing `target` parameter");
        (StatusCode::BAD_REQUEST, "Missing `target` parameter")
    })?;
    Ok(target)
}

async fn fetch_pdu_data(
    state: &Arc<AppState>,
    params: &HashMap<String, String>
) -> axum::response::Result<Box<[Box<str>]>> {
    let target = target_param(params)?;
    let auth = params.get("auth").map(String::as_str);

    let state: Arc<crate::AppConfig> = state.config.read().await.clone();
    Ok(state.client.fetch_data(target, auth).await?)
}

pub async fn pdu_metrics(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>
) -> axum::response::Result<impl IntoResponse> {
    tracing::debug!("pdu_metrics called with params: {:?}", params);
    let data = fetch_pdu_data(&state, &params).await?;
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], process_metrics(&data)).into_response())
}

pub async fn pdu_metrics_json(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>
) -> axum::response::Result<impl IntoResponse> {
    tracing::debug!("pdu_metrics_json called with params: {:?}", params);
    let data = fetch_pdu_data(&state, &params).await?;

    let mut pdus: Vec<Pdu> = Vec::new();

    let mut total_current: f64 = 0.0;
    let mut total_power: f64 = 0.0;
    let mut temperature_sum: f32 = 0.0;
    let mut humidity_sum: f32 = 0.0;
    let mut sensor_count: usize = 0;

    for (index, block) in blocks(&data).enumerate() {
        let address = index + 1;
        let name = block[NAME].to_string();

        let current = block[CURRENT].parse::<f32>().unwrap_or(0.0);
        let voltage = block[VOLTAGE].parse::<f32>().unwrap_or(0.0);
        let power = block[POWER].parse::<f32>().unwrap_or(0.0);
        let power_factor = block[POWER_FACTOR].parse::<f32>().unwrap_or(0.0);
        let energy_total = block[ENERGY].parse::<f32>().unwrap_or(0.0);

        let pdu = Pdu {
            address: address.to_string(),
            name,
            current,
            voltage,
            power,
            power_factor,
            energy_total,
        };

        for j in 0..SENSOR_CHANNELS {
            let index = SENSORS + (j * 3);
            let channel = (j + 1).to_string();
            if !block[index].is_empty() {
                tracing::debug!("Processing temperature/humidity for address={}, channel={}", address, channel);

                let temperature = block[index+1].parse::<f32>().unwrap_or(0.0);
                let humidity = block[index+2].parse::<f32>().unwrap_or(0.0);

                temperature_sum += temperature;
                humidity_sum += humidity;
                sensor_count += 1;
            } else {
                tracing::debug!("No temperature/humidity data for address={}, channel={}", address, channel);
            }
        }

        total_current += block[CURRENT].parse::<f64>().unwrap_or(0.0);
        total_power += block[POWER].parse::<f64>().unwrap_or(0.0);

        pdus.push(pdu);
    }

    let (average_temperature, average_humidity) = if sensor_count > 0 {
        (temperature_sum / sensor_count as f32, humidity_sum / sensor_count as f32)
    } else {
        (0.0, 0.0)
    };

    #[derive(serde::Serialize)]
    struct Summary {
        total_current: f64,
        total_power: f64,
        average_temperature: f32,
        average_humidity: f32,
    }

    #[derive(serde::Serialize)]
    struct Response {
        metrics: Vec<Pdu>,
        summary: Summary,
    }

    let summary = Summary {
        total_current,
        total_power,
        average_temperature,
        average_humidity
    };

    let response = Response { metrics: pdus, summary };

    Ok((StatusCode::OK, Json(response)).into_response())
}

pub async fn pdu_names(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>
) -> axum::response::Result<impl IntoResponse> {
    tracing::debug!("pdu_names called with params: {:?}", params);
    let target = target_param(&params)?;
    let state: Arc<crate::AppConfig> = state.config.read().await.clone();
    let data = state.client.fetch_http(target).await?;

    let names: Vec<Name> = blocks(&data).enumerate()
        .map(|(index, block)| Name { address: (index + 1).to_string(), name: block[NAME].to_string() })
        .collect();

    #[derive(serde::Serialize)]
    struct Response {
        names: Vec<Name>,
    }

    Ok((StatusCode::OK, Json(Response { names })).into_response())
}
