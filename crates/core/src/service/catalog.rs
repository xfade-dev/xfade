//! Provider catalog refresh and probing (`impl Core` + free probe helpers).

use super::*;
use crate::store::db::ModelCatalogEntry;

impl Core {
    pub async fn refresh_provider_catalog(
        &self,
        provider_id: Option<&str>,
    ) -> Result<CatalogRefreshReport> {
        let all = self.list(None)?;
        let filtered: Vec<Provider> = match provider_id {
            Some(pid) => all.into_iter().filter(|p| p.id == pid).collect(),
            None => all,
        };
        let targets = Self::unique_probe_targets(&filtered);
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .map_err(|e| CoreError::Proxy(format!("http client: {e}")))?;

        let mut outcomes: std::collections::BTreeMap<String, Vec<std::result::Result<(), String>>> =
            std::collections::BTreeMap::new();
        let mut probes = Vec::new();
        for p in targets {
            let pid = p.id.clone();
            match self.resolve_probe_params(p) {
                Ok((base_url, proto, key)) => {
                    let client = client.clone();
                    let provider = p.clone();
                    probes.push(async move {
                        let res = probe_model_catalog_http_with_client(
                            &client,
                            &base_url,
                            proto,
                            key.as_deref(),
                        )
                        .await;
                        (provider, res)
                    });
                }
                Err(e) => outcomes.entry(pid).or_default().push(Err(e.to_string())),
            }
        }
        for (provider, res) in futures::future::join_all(probes).await {
            let entry = outcomes.entry(provider.id.clone()).or_default();
            match res {
                Ok(models) => {
                    self.db
                        .upsert_provider_catalog_entries(&provider, &models)?;
                    entry.push(Ok(()));
                }
                Err(e) => entry.push(Err(e)),
            }
        }
        let mut per_provider = std::collections::BTreeMap::new();
        for (id, results) in outcomes {
            let any_ok = results.iter().any(std::result::Result::is_ok);
            let unique_count = if any_ok {
                self.db.list_provider_catalog(Some(&id))?.len()
            } else {
                0
            };
            per_provider.insert(id, (unique_count, results));
        }
        Ok(Self::aggregate_catalog_status(per_provider))
    }

    pub(super) fn unique_probe_targets(providers: &[Provider]) -> Vec<&Provider> {
        let mut seen: std::collections::HashSet<(ToolKind, &str, Option<&str>, ProviderProtocol)> =
            std::collections::HashSet::new();
        let mut out = Vec::new();
        for p in providers {
            if seen.insert((p.tool, p.id.as_str(), p.base_url.as_deref(), p.protocol)) {
                out.push(p);
            }
        }
        out
    }

    /// Aggregate per-(id, url, protocol) probe outcomes into one [`ProviderCatalogStatus`]
    /// per provider id, sorted by id.
    pub(super) fn aggregate_catalog_status(
        per_provider: std::collections::BTreeMap<
            String,
            (usize, Vec<std::result::Result<(), String>>),
        >,
    ) -> CatalogRefreshReport {
        let mut total_models = 0usize;
        let mut providers = Vec::with_capacity(per_provider.len());
        for (provider_id, (models_count, results)) in per_provider {
            let any_ok = results.iter().any(std::result::Result::is_ok);
            if any_ok {
                total_models += models_count;
                providers.push(ProviderCatalogStatus {
                    provider_id,
                    models_count,
                    error: None,
                });
            } else {
                let errs: Vec<String> = results
                    .into_iter()
                    .filter_map(std::result::Result::err)
                    .collect();
                providers.push(ProviderCatalogStatus {
                    provider_id,
                    models_count: 0,
                    error: Some(if errs.is_empty() {
                        "no probe targets".to_string()
                    } else {
                        errs.join("; ")
                    }),
                });
            }
        }
        CatalogRefreshReport {
            total_models,
            providers,
        }
    }

    /// Resolve the upstream endpoint, protocol, and optional credential needed to
    /// probe a provider's `/v1/models` catalog out-of-band (e.g. from the TUI).
    pub fn resolve_probe_params(
        &self,
        provider: &Provider,
    ) -> std::result::Result<(String, ProviderProtocol, Option<String>), ProbeParamError> {
        let base_url = provider
            .base_url
            .clone()
            .ok_or(ProbeParamError::OfficialProvider)?;
        if !matches!(self.is_domain_allowed(&base_url), Ok(true)) {
            return Err(ProbeParamError::EgressBlocked);
        }
        // Only fall back to the global key when the provider's own key is
        // genuinely absent. A keyring backend error (e.g. user denied/canceled
        // the macOS Keychain prompt) must surface directly instead of popping up
        // a second prompt for the global key.
        let auth_key = match self.secrets().get(&provider.key_ref) {
            Ok(key) => Some(key),
            Err(CoreError::SecretNotFound(_)) => match self.secrets().get(GLOBAL_API_KEY_REF) {
                Ok(key) => Some(key),
                Err(CoreError::SecretNotFound(_)) => None,
                Err(e) => return Err(ProbeParamError::Keyring(e.to_string())),
            },
            Err(e) => return Err(ProbeParamError::Keyring(e.to_string())),
        };
        Ok((base_url, provider.protocol, auth_key))
    }
}

/// Error returned by [`Core::resolve_probe_params`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeParamError {
    #[error("official provider has no base_url")]
    OfficialProvider,
    #[error("blocked by egress policy")]
    EgressBlocked,
    #[error("keyring: {0}")]
    Keyring(String),
}

/// Probe a provider's `/v1/models` endpoint and return the discovered models
/// with any context-window / output-token metadata the provider advertises.
pub async fn probe_model_catalog_http(
    base_url: &str,
    protocol: ProviderProtocol,
    auth_key: Option<&str>,
    timeout: std::time::Duration,
) -> std::result::Result<Vec<ModelCatalogEntry>, String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    probe_model_catalog_http_with_client(&client, base_url, protocol, auth_key).await
}

/// Probe a provider's `/v1/models` endpoint and return the discovered model IDs.
pub async fn probe_models_http(
    base_url: &str,
    protocol: ProviderProtocol,
    auth_key: Option<&str>,
    timeout: std::time::Duration,
) -> std::result::Result<Vec<String>, String> {
    probe_model_catalog_http(base_url, protocol, auth_key, timeout)
        .await
        .map(|models| models.into_iter().map(|m| m.id).collect())
}

async fn probe_model_catalog_http_with_client(
    client: &reqwest::Client,
    base_url: &str,
    protocol: ProviderProtocol,
    auth_key: Option<&str>,
) -> std::result::Result<Vec<ModelCatalogEntry>, String> {
    let base = crate::adapters::with_v1_if_bare_host(base_url);
    let url = format!("{base}/models");

    let mut req = client.get(&url);
    if let Some(key) = auth_key {
        req = req.header("Authorization", format!("Bearer {key}"));
        if protocol == ProviderProtocol::Messages {
            req = req
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
        }
    }

    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    const MAX_MODELS_PROBE_BYTES: usize = 10 * 1024 * 1024; // 10 MB
    let bytes =
        crate::proxy::pricing_sync::read_response_bytes_capped(resp, MAX_MODELS_PROBE_BYTES, &url)
            .await
            .map_err(|e| e.to_string())?;
    parse_models_catalog_response(&bytes)
}

/// TCP connect timing for probing a provider endpoint. Returns elapsed
/// milliseconds, or `None` when the endpoint is unreachable within `timeout`.
pub fn probe_latency(host: &str, port: u16, timeout: std::time::Duration) -> Option<u128> {
    use std::net::{TcpStream, ToSocketAddrs};
    let addr = (host, port).to_socket_addrs().ok()?.next()?;
    let start = std::time::Instant::now();
    TcpStream::connect_timeout(&addr, timeout).ok()?;
    Some(start.elapsed().as_millis())
}

/// Parse `host:port` out of a base URL for the TCP latency probe.
/// Returns `None` when unparseable or the scheme has no known default port.
pub fn probe_target(base_url: &str) -> Option<(String, u16)> {
    let url = reqwest::Url::parse(base_url).ok()?;
    // url::Url's host_str() brackets IPv6 literals; normalize to the bare form.
    let host = url
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = url.port_or_known_default()?;
    Some((host, port))
}

/// Parse model IDs from a `/v1/models` JSON payload (`{data:[{id}]}`,
/// `{models:[...]}`, or a top-level array), preserving order and deduplicating.
pub fn parse_models_response(bytes: &[u8]) -> std::result::Result<Vec<String>, String> {
    parse_models_catalog_response(bytes).map(|models| models.into_iter().map(|m| m.id).collect())
}

/// Parse models and their advertised limits from a `/v1/models` JSON payload
/// (`{data:[{id}]}`, `{models:[...]}`, or a top-level array), preserving order
/// and deduplicating by model ID.
pub fn parse_models_catalog_response(
    bytes: &[u8],
) -> std::result::Result<Vec<ModelCatalogEntry>, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid JSON: {e}"))?;

    let items = value
        .get("data")
        .and_then(|v| v.as_array())
        .or_else(|| value.get("models").and_then(|v| v.as_array()))
        .or_else(|| value.as_array())
        .ok_or_else(|| "missing models array in response".to_string())?;

    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    for item in items {
        let id = item
            .as_str()
            .or_else(|| item.get("id").and_then(|v| v.as_str()))
            .or_else(|| item.get("name").and_then(|v| v.as_str()));
        if let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) {
            if seen.insert(id.to_string()) {
                let context_window = first_positive_u32(
                    item,
                    &[
                        "/max_input_tokens",
                        "/context_window",
                        "/context_length",
                        "/max_context_length",
                        "/max_model_len",
                        "/input_token_limit",
                        "/top_provider/context_length",
                    ],
                );
                let max_output_tokens = first_positive_u32(
                    item,
                    &[
                        "/max_output_tokens",
                        "/max_completion_tokens",
                        "/output_token_limit",
                        "/top_provider/max_completion_tokens",
                    ],
                );
                let capabilities = crate::model_capability::parse_model_reasoning_capability(
                    item,
                    max_output_tokens,
                );
                models.push(ModelCatalogEntry {
                    id: id.to_string(),
                    context_window,
                    max_output_tokens,
                    capabilities,
                });
            }
        }
    }
    Ok(models)
}

fn first_positive_u32(item: &serde_json::Value, pointers: &[&str]) -> Option<u32> {
    pointers
        .iter()
        .find_map(|ptr| positive_u32(item.pointer(ptr)))
}

fn positive_u32(value: Option<&serde_json::Value>) -> Option<u32> {
    let value = value?;
    let raw = value
        .as_u64()
        .or_else(|| value.as_i64().filter(|n| *n > 0).map(|n| n as u64))
        .or_else(|| value.as_str()?.trim().parse::<u64>().ok())?;
    if raw == 0 {
        return None;
    }
    u32::try_from(raw).ok()
}
