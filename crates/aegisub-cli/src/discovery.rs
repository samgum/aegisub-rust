//! Local Control Bridge discovery and HTTP client.
//!
//! Faithful port of the discovery and HTTP transport layer in upstream `src/cli_main.cpp`:
//! - Discovery precedence:
//!   1. CLI `--url` / `--token`
//!   2. `AEGISUB_CONTROL_URL` / `AEGISUB_CONTROL_TOKEN` environment variables
//!   3. CLI `--control-file` (when explicitly specified)
//!   4. `AEGISUB_CONTROL_FILE` environment variable
//!   5. Platform user config directories (`control_bridge.json`):
//!      - Windows: `%APPDATA%/Aegisub/control_bridge.json`
//!      - macOS: `~/Library/Application Support/Aegisub/control_bridge.json`
//!      - Linux / Unix / Android:
//!        - `$XDG_CONFIG_HOME/aegisub/control_bridge.json`
//!        - `~/.aegisub/control_bridge.json`
//!        - `~/.config/aegisub/control_bridge.json`
//! - Async `reqwest::Client` (`rustls-tls`, zero OpenSSL) with Bearer token authentication.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CliError, Result};

/// Resolved connection target for Aegisub's local loopback Control Bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeConnection {
    /// Base URL without trailing slash (e.g. `"http://127.0.0.1:54321"`).
    pub url: String,
    /// Per-session 32-hex-character Bearer token (may be empty if unauthenticated).
    pub token: String,
}

impl BridgeConnection {
    /// Construct a new [`BridgeConnection`], normalizing the URL.
    pub fn new(url: impl Into<String>, token: impl Into<String>) -> Result<Self> {
        let normalized = normalize_bridge_url(&url.into())?;
        Ok(Self {
            url: normalized,
            token: token.into(),
        })
    }
}

/// Optional CLI overrides supplied to bridge discovery.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DiscoveryOverrides {
    pub url: Option<String>,
    pub token: Option<String>,
    pub control_file: Option<PathBuf>,
}

/// Raw HTTP response returned by [`BridgeClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeResponse {
    pub status: u16,
    pub body: String,
}

impl BridgeResponse {
    /// Returns `true` for HTTP 2xx responses.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Parse the response body as JSON.
    pub fn json(&self) -> std::result::Result<Value, serde_json::Error> {
        serde_json::from_str(&self.body)
    }
}

/// Normalize and validate a Control Bridge base URL (matching upstream `parse_url_host_port`).
///
/// Accepts forms such as `"http://127.0.0.1:12345"`, `"http://127.0.0.1:12345/"`,
/// `"127.0.0.1:12345"`, or `"https://localhost:8443"`.
pub fn normalize_bridge_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CliError::Bridge("Bridge URL cannot be empty.".to_string()));
    }

    let (scheme, rest) = if let Some(after) = trimmed.strip_prefix("http://") {
        ("http", after)
    } else if let Some(after) = trimmed.strip_prefix("https://") {
        ("https", after)
    } else {
        ("http", trimmed)
    };

    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err(CliError::Bridge(format!("Invalid bridge URL: {raw}")));
    }

    // Handle bracketed IPv6 like [::1]:8080 as well as IPv4/hostnames
    let (host, port_opt) = if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .ok_or_else(|| CliError::Bridge(format!("Invalid IPv6 host in URL: {raw}")))?;
        let ipv6_host = &authority[..=close + 1];
        let remainder = &after_open[close + 1..];
        if remainder.is_empty() {
            (ipv6_host, None)
        } else if let Some(p_str) = remainder.strip_prefix(':') {
            (ipv6_host, Some(p_str))
        } else {
            return Err(CliError::Bridge(format!("Invalid bridge URL: {raw}")));
        }
    } else if let Some(colon) = authority.rfind(':') {
        (&authority[..colon], Some(&authority[colon + 1..]))
    } else {
        (authority, None)
    };

    if host.is_empty() {
        return Err(CliError::Bridge(format!("Missing host in URL: {raw}")));
    }

    if let Some(p_str) = port_opt {
        let port: u16 = p_str
            .parse::<u16>()
            .map_err(|_| CliError::Bridge(format!("Invalid port in URL: {raw}")))?;
        if port == 0 {
            return Err(CliError::Bridge(format!("Invalid port 0 in URL: {raw}")));
        }
        Ok(format!("{scheme}://{host}:{port}"))
    } else {
        let default_port = if scheme == "https" { 443 } else { 80 };
        Ok(format!("{scheme}://{host}:{default_port}"))
    }
}

fn push_unique(paths: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !paths.iter().any(|p| p == &candidate) {
        paths.push(candidate);
    }
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Try this GUI’s profile, followed by the original platform discovery paths.
pub fn platform_discovery_paths() -> Vec<PathBuf> {
    // ProjectDirs includes the application qualifier and a config suffix on Windows.
    let mut paths = vec![aegisub_core::PathManager::new().decode("?user/control_bridge.json")];

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = env_non_empty("APPDATA") {
            push_unique(
                &mut paths,
                PathBuf::from(appdata)
                    .join("Aegisub")
                    .join("control_bridge.json"),
            );
        }
        if let Some(base) = directories::BaseDirs::new() {
            push_unique(
                &mut paths,
                base.config_dir()
                    .join("Aegisub")
                    .join("control_bridge.json"),
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env_non_empty("HOME") {
            push_unique(
                &mut paths,
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("Aegisub")
                    .join("control_bridge.json"),
            );
        }
        if let Some(base) = directories::BaseDirs::new() {
            push_unique(
                &mut paths,
                base.config_dir()
                    .join("Aegisub")
                    .join("control_bridge.json"),
            );
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = env_non_empty("XDG_CONFIG_HOME") {
            push_unique(
                &mut paths,
                PathBuf::from(xdg)
                    .join("aegisub")
                    .join("control_bridge.json"),
            );
        }
        if let Some(home) = env_non_empty("HOME") {
            let home_path = PathBuf::from(home);
            push_unique(
                &mut paths,
                home_path.join(".aegisub").join("control_bridge.json"),
            );
            push_unique(
                &mut paths,
                home_path
                    .join(".config")
                    .join("aegisub")
                    .join("control_bridge.json"),
            );
        }
        if let Some(base) = directories::BaseDirs::new() {
            push_unique(
                &mut paths,
                base.config_dir()
                    .join("aegisub")
                    .join("control_bridge.json"),
            );
        }
    }

    paths
}

/// Return all candidate `control_bridge.json` discovery paths in exact upstream order:
/// `AEGISUB_CONTROL_FILE` first, followed by platform user config directories.
pub fn candidate_discovery_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(env_file) = env_non_empty("AEGISUB_CONTROL_FILE") {
        push_unique(&mut paths, PathBuf::from(env_file));
    }
    for p in platform_discovery_paths() {
        push_unique(&mut paths, p);
    }
    paths
}

/// Read a [`BridgeConnection`] from a `control_bridge.json` discovery file.
pub fn load_connection_from_file(
    path: &Path,
    override_token: Option<&str>,
) -> Result<BridgeConnection> {
    let content = fs::read_to_string(path)?;
    let root: Value = serde_json::from_str(&content)?;
    let obj = root.as_object().ok_or_else(|| {
        CliError::Bridge(format!(
            "Invalid control bridge file (expected JSON object): {}",
            path.display()
        ))
    })?;

    let host = obj
        .get("host")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("127.0.0.1");

    let port = obj
        .get("port")
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(0);

    let url = if port > 0 {
        format!("http://{host}:{port}")
    } else if let Some(u) = obj
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        normalize_bridge_url(u)?
    } else {
        return Err(CliError::Bridge(format!(
            "Control bridge file missing valid port or url: {}",
            path.display()
        )));
    };

    let token = match override_token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => obj
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    };

    Ok(BridgeConnection { url, token })
}

/// Discover a [`BridgeConnection`] using explicit inputs (useful for deterministic unit tests
/// without mutating process-global environment variables).
pub fn discover_bridge_with_env(
    overrides: &DiscoveryOverrides,
    env_url: Option<&str>,
    env_token: Option<&str>,
    env_control_file: Option<&str>,
    platform_candidates: &[PathBuf],
) -> Result<BridgeConnection> {
    let override_token = overrides
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let resolved_env_token = env_token.map(str::trim).filter(|s| !s.is_empty());

    // 1. CLI --url / --token
    if let Some(cli_url) = overrides
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let url = normalize_bridge_url(cli_url)?;
        let token = override_token
            .or(resolved_env_token)
            .unwrap_or("")
            .to_string();
        return Ok(BridgeConnection { url, token });
    }

    // 2. AEGISUB_CONTROL_URL / AEGISUB_CONTROL_TOKEN
    if let Some(u) = env_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(url) = normalize_bridge_url(u) {
            let token = override_token
                .or(resolved_env_token)
                .unwrap_or("")
                .to_string();
            return Ok(BridgeConnection { url, token });
        }
    }

    // 3. Explicit CLI --control-file
    if let Some(ref explicit_path) = overrides.control_file {
        return load_connection_from_file(explicit_path, override_token).map_err(|e| {
            CliError::Bridge(format!(
                "Failed to load control bridge file '{}': {e}",
                explicit_path.display()
            ))
        });
    }

    // 4. AEGISUB_CONTROL_FILE + 5. Platform user config dirs
    let mut candidates = Vec::new();
    if let Some(cf) = env_control_file.map(str::trim).filter(|s| !s.is_empty()) {
        push_unique(&mut candidates, PathBuf::from(cf));
    }
    for p in platform_candidates {
        push_unique(&mut candidates, p.clone());
    }

    for path in candidates {
        if !path.exists() {
            continue;
        }
        if let Ok(conn) = load_connection_from_file(&path, override_token) {
            tracing::debug!("Discovered Aegisub Control Bridge at {}", path.display());
            return Ok(conn);
        }
    }

    Err(CliError::Bridge(
        "Aegisub local control bridge not found. Make sure Aegisub is running with \
         'Tools -> Local Control Bridge (CLI / MCP)' enabled."
            .to_string(),
    ))
}

/// Discover the active Aegisub Control Bridge connection using exact upstream precedence:
/// CLI `--url`/`--token` -> `AEGISUB_CONTROL_URL`/`AEGISUB_CONTROL_TOKEN` ->
/// `--control-file` -> `AEGISUB_CONTROL_FILE` -> platform user config dirs.
pub fn discover_bridge(overrides: &DiscoveryOverrides) -> Result<BridgeConnection> {
    let env_url = env_non_empty("AEGISUB_CONTROL_URL");
    let env_token = env_non_empty("AEGISUB_CONTROL_TOKEN");
    let env_control_file = env_non_empty("AEGISUB_CONTROL_FILE");
    let platform_paths = platform_discovery_paths();

    discover_bridge_with_env(
        overrides,
        env_url.as_deref(),
        env_token.as_deref(),
        env_control_file.as_deref(),
        &platform_paths,
    )
}

/// Async HTTP client for talking to Aegisub's loopback Control Bridge REST API.
#[derive(Debug, Clone)]
pub struct BridgeClient {
    client: reqwest::Client,
    connection: BridgeConnection,
}

impl BridgeClient {
    /// Create a new [`BridgeClient`] targeting `connection`.
    ///
    /// Configures a 180-second timeout (matching upstream `cli_main.cpp`) and disables
    /// system HTTP proxies so loopback `127.0.0.1` traffic is never misrouted.
    pub fn new(connection: BridgeConnection) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(180))
            .user_agent("aegisub-cli/1.0")
            .no_proxy()
            .build()?;
        Ok(Self { client, connection })
    }

    /// Return the underlying [`BridgeConnection`].
    pub fn connection(&self) -> &BridgeConnection {
        &self.connection
    }

    fn endpoint_url(&self, endpoint: &str) -> String {
        let base = self.connection.url.trim_end_matches('/');
        if endpoint.starts_with('/') {
            format!("{base}{endpoint}")
        } else {
            format!("{base}/{endpoint}")
        }
    }

    /// Perform an unauthenticated `GET /health` check against the Control Bridge.
    pub async fn get_health(&self) -> Result<BridgeResponse> {
        let url = self.endpoint_url("/health");
        let resp = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        Ok(BridgeResponse { status, body })
    }

    /// Perform an authenticated `GET` request against `endpoint`.
    pub async fn get_api(&self, endpoint: &str) -> Result<BridgeResponse> {
        let url = self.endpoint_url(endpoint);
        let mut req = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json");
        if !self.connection.token.is_empty() {
            req = req.bearer_auth(&self.connection.token);
        }
        let resp = req.send().await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        Ok(BridgeResponse { status, body })
    }

    /// Perform an authenticated `POST` request with a JSON `Value` payload.
    pub async fn post_api(&self, endpoint: &str, body: &Value) -> Result<BridgeResponse> {
        let raw = serde_json::to_string(body)?;
        self.post_raw(endpoint, &raw).await
    }

    /// Perform an authenticated `POST` request with a raw JSON string body.
    pub async fn post_raw(&self, endpoint: &str, raw_json: &str) -> Result<BridgeResponse> {
        let url = self.endpoint_url(endpoint);
        let payload = if raw_json.trim().is_empty() {
            "{}".to_string()
        } else {
            raw_json.to_string()
        };
        let mut req = self
            .client
            .post(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )
            .body(payload);
        if !self.connection.token.is_empty() {
            req = req.bearer_auth(&self.connection.token);
        }
        let resp = req.send().await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        Ok(BridgeResponse { status, body })
    }
}
