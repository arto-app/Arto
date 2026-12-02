use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::io::Read;
use std::time::Duration;

/// Slite's REST API, as the driver asks it: one GET at a time.
///
/// A trait so the driver can be tested against answers kept in memory.
pub trait Api: Send + Sync {
    /// GET `path` (with its query) relative to the API's base URL.
    fn get(&self, path: &str) -> Result<serde_json::Value, ApiError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    #[error(
        "Slite refused the API key; check it, or make a new one under Settings > API in Slite"
    )]
    Unauthorized,
    #[error("Slite has no such note")]
    NotFound,
    #[error("Slite asked to slow down; try again in a minute")]
    RateLimited,
    #[error("there are more notes than the driver reads in one list")]
    TooMany,
    #[error("could not reach Slite: {0}")]
    Unreachable(String),
    #[error("Slite answered something unexpected: {0}")]
    Malformed(String),
}

pub fn get<T: DeserializeOwned>(api: &dyn Api, path: &str) -> Result<T, ApiError> {
    let value = api.get(path)?;
    serde_json::from_value(value).map_err(|error| ApiError::Malformed(error.to_string()))
}

pub const DEFAULT_BASE_URL: &str = "https://api.slite.com/v1";

/// The largest answer read: a note's Markdown with room to spare.
const MAX_BODY: u64 = 32 * 1024 * 1024;

pub struct HttpApi {
    base_url: String,
    key: String,
    timeout: Duration,
}

impl HttpApi {
    pub fn new(base_url: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            key: key.into(),
            timeout: Duration::from_secs(25),
        }
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    message: String,
}

impl Api for HttpApi {
    fn get(&self, path: &str) -> Result<serde_json::Value, ApiError> {
        let url = format!("{}{}", self.base_url, path);
        let response = ureq::get(&url)
            .header("x-slite-api-key", &self.key)
            .header("accept", "application/json")
            .config()
            .timeout_global(Some(self.timeout))
            .http_status_as_error(false)
            .build()
            .call()
            .map_err(|error| ApiError::Unreachable(error.to_string()))?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_BODY)
            .read_to_end(&mut body)
            .map_err(|error| ApiError::Unreachable(error.to_string()))?;
        match status {
            200..=299 => serde_json::from_slice(&body)
                .map_err(|error| ApiError::Malformed(error.to_string())),
            401 | 403 => Err(ApiError::Unauthorized),
            404 => Err(ApiError::NotFound),
            429 => Err(ApiError::RateLimited),
            _ => {
                let message = serde_json::from_slice::<ErrorBody>(&body)
                    .map(|error| error.message)
                    .unwrap_or_default();
                Err(ApiError::Unreachable(format!("HTTP {status} {message}")))
            }
        }
    }
}
