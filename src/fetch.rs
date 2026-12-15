//! Network reads, with record and replay.
//!
//! Every read has a short name (`cg_prices`, `cg_info_<mint>`, `jup_order`, ...). In replay
//! mode the response is read from `<dir>/<name>.json` instead of the network, so judges and
//! tests can run the whole check without keys. In record mode a live response is also
//! written there. Responses never contain our API keys (they travel in headers only), so a
//! recording is safe to commit. Recordings must be labelled as recordings, never shown as
//! live results.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// Network failure, timeout, or a non-2xx status.
    Unavailable(String),
    /// The service said we are sending too many requests.
    RateLimited,
    /// The body was not JSON.
    NotJson,
    /// Replay mode and the recording is missing.
    NoRecording(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(s) => write!(f, "unavailable: {s}"),
            Self::RateLimited => f.write_str("rate limited"),
            Self::NotJson => f.write_str("response was not JSON"),
            Self::NoRecording(s) => write!(f, "no recording named {s}.json"),
        }
    }
}

/// Where responses come from.
#[derive(Debug)]
pub enum Fetcher {
    Live {
        agent: ureq::Agent,
        record: Option<PathBuf>,
    },
    Replay {
        dir: PathBuf,
    },
}

/// One request. Headers carry keys, so they are never logged or recorded.
#[derive(Debug)]
pub struct Request<'a> {
    pub name: String,
    pub url: String,
    pub headers: Vec<(&'a str, String)>,
    /// `Some` for a JSON-RPC POST.
    pub body: Option<Value>,
}

impl Fetcher {
    #[must_use]
    pub fn live(record: Option<PathBuf>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(12))
            .user_agent("cairnbit-pricecheck/0.1")
            .build();
        Self::Live { agent, record }
    }

    #[must_use]
    pub const fn replay(dir: PathBuf) -> Self {
        Self::Replay { dir }
    }

    #[must_use]
    pub const fn is_replay(&self) -> bool {
        matches!(self, Self::Replay { .. })
    }

    /// Run one request.
    ///
    /// # Errors
    /// See [`FetchError`].
    pub fn get(&self, req: &Request<'_>) -> Result<Value, FetchError> {
        match self {
            Self::Replay { dir } => {
                let path = dir.join(format!("{}.json", req.name));
                let text = std::fs::read_to_string(&path)
                    .map_err(|_| FetchError::NoRecording(req.name.clone()))?;
                serde_json::from_str(&text).map_err(|_| FetchError::NotJson)
            }
            Self::Live { agent, record } => {
                let value = live(agent, req)?;
                if let Some(dir) = record {
                    // Best effort: a failed write must not change the check's result.
                    let _ = std::fs::create_dir_all(dir);
                    let _ = std::fs::write(
                        dir.join(format!("{}.json", req.name)),
                        serde_json::to_string_pretty(&value).unwrap_or_default(),
                    );
                }
                Ok(value)
            }
        }
    }
}

fn live(agent: &ureq::Agent, req: &Request<'_>) -> Result<Value, FetchError> {
    let mut r = match req.body {
        Some(_) => agent.post(&req.url),
        None => agent.get(&req.url),
    };
    r = r.set("accept", "application/json");
    for (k, v) in &req.headers {
        r = r.set(k, v);
    }
    let resp = match &req.body {
        Some(body) => r.send_json(body.clone()),
        None => r.call(),
    };
    match resp {
        Ok(ok) => ok.into_json::<Value>().map_err(|_| FetchError::NotJson),
        Err(ureq::Error::Status(429, _)) => Err(FetchError::RateLimited),
        // Never echo the URL: some providers put keys in query strings.
        Err(ureq::Error::Status(code, _)) => Err(FetchError::Unavailable(format!(
            "{} answered HTTP {code}",
            host(&req.url)
        ))),
        Err(ureq::Error::Transport(t)) => Err(FetchError::Unavailable(format!(
            "{}: {}",
            host(&req.url),
            t.kind()
        ))),
    }
}

/// The host part of a URL, for error messages.
#[must_use]
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?']).next().unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn host_only() {
        assert_eq!(
            host("https://pro-api.coingecko.com/api/v3/x?y=1"),
            "pro-api.coingecko.com"
        );
        assert_eq!(
            host("https://api.mainnet-beta.solana.com"),
            "api.mainnet-beta.solana.com"
        );
    }
}
