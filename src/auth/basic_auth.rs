use crate::AppState;

use std::{collections::{HashMap, HashSet}, sync::Arc};
use axum::{extract::{Request, State}, http::{HeaderMap, HeaderValue, StatusCode, header}, middleware::Next, response::{IntoResponse, Response}};
use base64::{engine::general_purpose, Engine};
use tokio::sync::{RwLock, Semaphore};

// bcrypt hash (cost 12) of a random, discarded secret. Verified against for unknown usernames
// so they take as long as known ones. Keep the cost equal to the hashes in basic_auth_users.
const DUMMY_BCRYPT_HASH: &str = "$2b$12$NaoIKmeNT0UVg2veijoLwuFn9Giyj9aY934qfWm3nsdOiRAXy9FGe";

#[derive(Clone)]
pub struct Credential {
    pub encoded: String,
    pub decoded: String,
}

#[derive(Clone)]
pub struct BasicAuth {
    pub credentials: HashMap<String, String>,
    pub hashed_credential_cache: Arc<RwLock<HashSet<String>>>,
    pub cache_key: [u8; 32],
    pub bcrypt_permits: Arc<Semaphore>,
}

impl BasicAuth {
    pub fn new(credentials: HashMap<String, String>) -> Self {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).expect("Failed to generate random key");
        
        Self {
            credentials,
            hashed_credential_cache: Arc::new(RwLock::new(HashSet::new())),
            cache_key: key,
            bcrypt_permits: Arc::new(Semaphore::new(
                std::thread::available_parallelism().map_or(1, |n| n.get()),
            )),
        }
    }

    fn hash_credential(key: &[u8; 32], credential: &str) -> String {
        let hash = blake3::keyed_hash(key, credential.as_bytes());
        hash.to_hex().to_string()
    }

    fn is_valid_basic_auth_header(auth_header: &str) -> Option<Credential> {
        tracing::debug!("Checking if Authorization header is valid Basic Auth");

        let Some((scheme, encoded)) = auth_header.split_once(' ') else {
            tracing::debug!("Auth header has no scheme separator");
            return None;
        };

        if !scheme.eq_ignore_ascii_case("basic") {
            tracing::debug!("Auth header scheme is not `Basic`");
            return None;
        }

        let encoded = encoded.trim().to_string();

        let decoded = match general_purpose::STANDARD.decode(&encoded) {
            Ok(bytes) =>  match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(_) => {
                    tracing::debug!("Failed to decode base64 to UTF-8");
                    return None;
                },
            },
            Err(_) => {
                tracing::debug!("Failed to decode base64 from auth header");
                return None;
            },
        };

        let credential = Credential {
            encoded,
            decoded,
        };

        Some(credential)
    }

    fn parse_user_pass(&self, credential: &String) -> Option<(String, String)> {
        let parts: Vec<&str> = credential.splitn(2,':').collect();

        if parts.len() != 2 {
            tracing::debug!("Credential does not contain a valid `user:pass` format");
            return None;
        }

        let username = parts[0].to_string();
        let password = parts[1].to_string();

        tracing::debug!("Parsed username: {}, password: [REDACTED]", username);
        Some((username, password))
    }

    /// `Err(503)` when too many bcrypt checks are already running.
    async fn verify(&self, credential: Credential) -> Result<bool, StatusCode> {
        let Some((username, password)) = self.parse_user_pass(&credential.decoded) else {
            return Ok(false);
        };

        let Ok(permit) = self.bcrypt_permits.clone().try_acquire_owned() else {
            tracing::warn!("Too many concurrent bcrypt verifications, rejecting request");
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        };

        let user_hash = self.credentials.get(&username).cloned();
        let user_exists = user_hash.is_some();
        let hash = user_hash.unwrap_or_else(|| DUMMY_BCRYPT_HASH.to_string());

        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit; // released when bcrypt finishes, even if the request was dropped
            bcrypt::verify(password, &hash)
        })
        .await;

        let verified = match result {
            Ok(Ok(is_valid)) => user_exists && is_valid,
            Ok(Err(e)) => {
                tracing::warn!("Bcrypt verification error for user '{}': {}", username, e);
                false
            }
            Err(e) => {
                tracing::error!("Bcrypt verification task failed: {}", e);
                false
            }
        };

        if verified {
            let hashed_credential = BasicAuth::hash_credential(&self.cache_key, &credential.encoded);

            let is_cached = self.hashed_credential_cache.read().await.contains(&hashed_credential);
            if !is_cached {
                let mut cache = self.hashed_credential_cache.write().await;
                cache.insert(hashed_credential);
            }
        }

        tracing::debug!("Password verification for user {} (exists: {}): {}", username, user_exists, verified);
        Ok(verified)
    }
}

pub async fn basic_auth(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next
) -> Result<Response, impl IntoResponse> {
    let mut headers = HeaderMap::new();
    headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Basic realm=\"PDU Exporter\""));

    let is_valid_userpass;

    {
        let state: Arc<crate::AppConfig> = state.config.read().await.clone();

        if state.basic_auth.credentials.is_empty() {
            tracing::debug!("No credentials configured, skipping auth");
            return Ok(next.run(request).await);
        }

        let auth_header = request.headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|header| header.to_str().ok());
    
        let Some(auth_header) = auth_header else {
            tracing::debug!("No Authorization header found");
            return Err((StatusCode::UNAUTHORIZED, headers))
        };

        let Some(credential) = BasicAuth::is_valid_basic_auth_header(auth_header) else {
            return Err((StatusCode::UNAUTHORIZED, headers))
        };

        {
            let hashed_credential = BasicAuth::hash_credential(&state.basic_auth.cache_key, &credential.encoded);

            let is_cached = state.basic_auth.hashed_credential_cache.read().await.contains(&hashed_credential);
            if is_cached {
                tracing::debug!("Authorization header found in cache, skipping further verification");
                return Ok(next.run(request).await);
            }
        }

        is_valid_userpass = match state.basic_auth.verify(credential).await {
            Ok(is_valid) => is_valid,
            Err(status) => return Err((status, HeaderMap::new())),
        };
    }

    if is_valid_userpass {
        tracing::debug!("Authorization successful");
        Ok(next.run(request).await)
    } else {
        tracing::debug!("Authorization failed");
        Err((StatusCode::UNAUTHORIZED, headers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_scheme_case_insensitively() {
        // "dXNlcjpwYXNz" = base64("user:pass")
        for header in ["Basic dXNlcjpwYXNz", "basic dXNlcjpwYXNz", "BASIC dXNlcjpwYXNz"] {
            let credential = BasicAuth::is_valid_basic_auth_header(header).expect(header);
            assert_eq!(credential.decoded, "user:pass");
        }
    }

    #[test]
    fn rejects_malformed_headers() {
        for header in ["BasicdXNlcjpwYXNz", "Bearer dXNlcjpwYXNz", "Basic", "Basic !!!"] {
            assert!(BasicAuth::is_valid_basic_auth_header(header).is_none(), "{header}");
        }
    }

    #[test]
    fn keeps_colons_in_password() {
        let credential = BasicAuth::is_valid_basic_auth_header("Basic dXNlcjpwYTpzcw==").expect("valid header");
        assert_eq!(credential.decoded, "user:pa:ss");
        let auth = BasicAuth::new(HashMap::new());
        assert_eq!(auth.parse_user_pass(&credential.decoded), Some(("user".to_string(), "pa:ss".to_string())));
    }

    #[test]
    fn rejects_credential_without_colon() {
        let auth = BasicAuth::new(HashMap::new());
        assert_eq!(auth.parse_user_pass(&"userpass".to_string()), None);
    }

    #[test]
    fn dummy_hash_is_valid_bcrypt() {
        // An invalid hash would make bcrypt return Err instantly and reopen the timing leak.
        assert_eq!(bcrypt::verify("not-the-secret", DUMMY_BCRYPT_HASH).ok(), Some(false));
    }
}
