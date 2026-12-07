mod auth;
mod config;
mod pdu;

use auth::basic_auth::{basic_auth, BasicAuth};
use config::Config;

use axum::{http::StatusCode, extract::State, response::IntoResponse, routing::{get, post}, Router};
use std::sync::Arc;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::{RwLock, watch};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone)]
pub struct AppConfig {
    basic_auth: BasicAuth,
    client: pdu::client::Client,
}

impl AppConfig {
    fn new(config: Config) -> Result<Self, Error> {
        let credentials = config.basic_auth_users.clone();
        let client = pdu::client::Client::new(config.scrape_configs)?;

        let app_config = Self {
            basic_auth: BasicAuth::new(credentials),
            client,
        };

        Ok(app_config)
    }
}

pub struct AppState {
    config: RwLock<Arc<AppConfig>>,
    reload_tx: watch::Sender<()>,
}

impl AppState {
    pub fn new(config: Config) -> Result<Arc<Self>, Error> {
        let config = AppConfig::new(config)?;

        let (reload_tx, reload_rx) = watch::channel(());
        let config = RwLock::new(Arc::new(config));

        let app_state = Arc::new(AppState {
            config,
            reload_tx,
        });

        AppState::spawn_reload_config_subscriber(app_state.clone(), reload_rx);
        AppState::spawn_sighup_handler(app_state.clone());

        Ok(app_state)
    }

    async fn reload(&self) -> Result<(), Error> {
        let new_config = Config::get_config().and_then(AppConfig::new)?;
        *self.config.write().await = Arc::new(new_config);
        Ok(())
    }

    fn spawn_reload_config_subscriber(app_state: Arc<AppState>, mut reload_rx: watch::Receiver<()>) {
        tokio::spawn(async move {
            while reload_rx.changed().await.is_ok() {
                tracing::info!("Reload triggered by subscriber...");
                match app_state.reload().await {
                    Ok(()) => tracing::info!("Reload complete."),
                    Err(e) => tracing::error!("Failed to reload config: {}.", e),
                }
            }
        });
    }

    fn spawn_sighup_handler(app_state: Arc<AppState>) {
        tokio::spawn(async move {
            let mut hup = signal(SignalKind::hangup())
                .expect("failed to bind SIGHUP");

            while hup.recv().await.is_some() {
                tracing::info!("Received SIGHUP, sending reload signal...");
                let _ = app_state.reload_tx.send(());
            }
        });
    }
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let config = Config::get_config()?;

    let base_path = config.base_path.trim_matches('/').to_string();
    let app_state = AppState::new(config)?;

    let app = Router::new()
        .route("/-/reload", post(reload_config).put(reload_config))
        .route("/pdu", get(pdu::handler::pdu_metrics))
        .route("/api/pdu-names", get(pdu::handler::pdu_names))
        .route("/api/pdu-metrics", get(pdu::handler::pdu_metrics_json))
        .route("/api/rack-names", get(pdu::handler::rack_names))
        .route("/api/rack-metrics", get(pdu::handler::rack_metrics))
        .route_layer(axum::middleware::from_fn_with_state(app_state.clone(), basic_auth))
        .with_state(app_state.clone());
    // Serve under a prefix when behind a reverse proxy that does not strip it.
    let app = if base_path.is_empty() { app } else { Router::new().nest(&format!("/{base_path}"), app) };

    let bind_address = "0.0.0.0:9117";
    tracing::info!("Server running on http://0.0.0.0:9117");

    let listener = tokio::net::TcpListener::bind(bind_address).await.unwrap();
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .unwrap();

    Ok(())
}

async fn shutdown_signal() {
    let mut sigint = signal(SignalKind::interrupt()).expect("failed to bind SIGINT handler");
    let mut sigterm = signal(SignalKind::terminate()).expect("failed to bind SIGTERM handler");

    tokio::select! {
        _ = sigint.recv() => tracing::info!("SIGINT received, Gracefully shutting down."),
        _ = sigterm.recv() => tracing::info!("SIGTERM received, Gracefully shutting down."),
    }
}

async fn reload_config(State(app_state): State<Arc<AppState>>) -> axum::response::Response {
    tracing::info!("Reload triggered by HTTP request...");
    match app_state.reload().await {
        Ok(()) => {
            tracing::info!("Reload complete.");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => {
            tracing::error!("Failed to reload config: {}.", e);
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
