//! Host-side metadata adapter. Only /api/tags, /api/show and /api/ps are used.
use crate::{select, Capability, Decision, Model, RoutingError, RoutingRequest};
use futures::{stream, StreamExt};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Default)]
struct Snapshot {
    models: Option<Result<Vec<Model>, String>>,
    fetched: Option<Instant>,
    residency_checked: Option<Instant>,
}

pub struct OllamaRouter {
    client: reqwest::Client,
    endpoints: Mutex<HashMap<String, Arc<Mutex<Snapshot>>>>,
}

#[derive(Deserialize)]
struct Tags {
    models: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    size: u64,
}

#[derive(Deserialize)]
struct Show {
    #[serde(default)]
    capabilities: Vec<String>,
}

#[derive(Deserialize)]
struct Running {
    models: Vec<RunningModel>,
}

#[derive(Deserialize)]
struct RunningModel {
    name: String,
}

impl OllamaRouter {
    pub fn new() -> Result<Self, RoutingError> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(2))
                .build()
                .map_err(|e| RoutingError(e.to_string()))?,
            endpoints: Mutex::new(HashMap::new()),
        })
    }

    pub async fn route(
        &self,
        endpoint: &str,
        request: RoutingRequest<'_>,
    ) -> Result<Decision, RoutingError> {
        select(&self.inventory(endpoint).await?, request)
    }

    pub async fn inventory(&self, endpoint: &str) -> Result<Vec<Model>, RoutingError> {
        let endpoint = endpoint.trim_end_matches('/');
        let url = reqwest::Url::parse(endpoint).map_err(|e| RoutingError(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(RoutingError("Ollama endpoint must be an HTTP(S) base URL without credentials, query, or fragment".into()));
        }
        let entry = {
            let mut endpoints = self.endpoints.lock().await;
            if endpoints.len() >= 16 && !endpoints.contains_key(endpoint) {
                if let Some(key) = endpoints.keys().next().cloned() {
                    endpoints.remove(&key);
                }
            }
            endpoints.entry(endpoint.into()).or_default().clone()
        };
        // One metadata refresh per endpoint even when multiple tabs submit together.
        let mut snapshot = entry.lock().await;
        let ttl = if matches!(snapshot.models, Some(Err(_))) {
            5
        } else {
            60
        };
        let fresh = snapshot
            .fetched
            .is_some_and(|t| t.elapsed() < Duration::from_secs(ttl));
        if !fresh {
            let result =
                match tokio::time::timeout(Duration::from_secs(8), self.fetch_inventory(endpoint))
                    .await
                {
                    Ok(result) => result,
                    Err(_) => Err("Ollama model discovery timed out after 8 seconds".into()),
                };
            snapshot.models = Some(result);
            snapshot.fetched = Some(Instant::now());
            snapshot.residency_checked = None;
        }
        let mut models = snapshot
            .models
            .as_ref()
            .ok_or_else(|| RoutingError("Model inventory is unavailable".into()))?
            .clone()
            .map_err(RoutingError)?;
        if !snapshot
            .residency_checked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        {
            // Failure to read residency must not invalidate known capabilities.
            let running = self.client.get(format!("{endpoint}/api/ps")).send().await;
            let names = match running {
                Ok(response) if response.status().is_success() => response
                    .json::<Running>()
                    .await
                    .map(|r| r.models.into_iter().map(|m| m.name).collect::<Vec<_>>())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            for model in &mut models {
                model.loaded = names.contains(&model.name);
            }
            snapshot.models = Some(Ok(models.clone()));
            snapshot.residency_checked = Some(Instant::now());
        }
        Ok(models)
    }

    async fn fetch_inventory(&self, endpoint: &str) -> Result<Vec<Model>, String> {
        let tags = self
            .client
            .get(format!("{endpoint}/api/tags"))
            .send()
            .await
            .map_err(|e| format!("Cannot discover Ollama models: {e}"))?
            .error_for_status()
            .map_err(|e| format!("Ollama inventory HTTP error: {e}"))?
            .json::<Tags>()
            .await
            .map_err(|e| format!("Invalid Ollama inventory: {e}"))?;
        if tags.models.len() > 256 {
            return Err("Ollama inventory exceeds 256 models".into());
        }
        let results = stream::iter(tags.models)
            .map(|tag| async move {
                let response = self
                    .client
                    .post(format!("{endpoint}/api/show"))
                    .json(&serde_json_body(&tag.name))
                    .send()
                    .await
                    .map_err(|e| format!("Cannot inspect '{}': {e}", tag.name))?
                    .error_for_status()
                    .map_err(|e| format!("Cannot inspect '{}': {e}", tag.name))?
                    .json::<Show>()
                    .await
                    .map_err(|e| format!("Invalid capabilities for '{}': {e}", tag.name))?;
                Ok::<_, String>(Model {
                    name: tag.name,
                    size_bytes: tag.size,
                    capabilities: response
                        .capabilities
                        .iter()
                        .filter_map(|c| Capability::parse(c))
                        .collect(),
                    loaded: false,
                })
            })
            .buffer_unordered(4)
            .collect::<Vec<_>>()
            .await;
        // A failed inspection cannot become an assumed capability or arbitrary fallback.
        results.into_iter().collect()
    }
}

#[derive(serde::Serialize)]
struct ShowRequest<'a> {
    model: &'a str,
}

fn serde_json_body(model: &str) -> ShowRequest<'_> {
    ShowRequest { model }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TaskKind;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn server(capabilities: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = calls.clone();
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let n = socket.read(&mut buffer).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|s| s.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let request = String::from_utf8(bytes).unwrap();
                let path = request
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap();
                log.lock().await.push(path.into());
                let body = match path {
                    "/api/tags" => r#"{"models":[{"name":"agent:4b","size":3000}]}"#,
                    "/api/show" => capabilities,
                    "/api/ps" => r#"{"models":[{"name":"agent:4b"}]}"#,
                    _ => panic!("Routing made a non-metadata request: {path}"),
                };
                let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (endpoint, calls)
    }

    #[tokio::test]
    async fn discovery_is_single_flight_cached_and_never_runs_inference() {
        let (endpoint, calls) = server(r#"{"capabilities":["completion","tools"]}"#).await;
        let router = OllamaRouter::new().unwrap();
        let (one, two) = futures::join!(router.inventory(&endpoint), router.inventory(&endpoint));
        assert!(one.unwrap()[0].loaded);
        assert_eq!(two.unwrap()[0].name, "agent:4b");
        assert_eq!(*calls.lock().await, ["/api/tags", "/api/show", "/api/ps"]);
    }

    #[tokio::test]
    async fn endpoints_do_not_share_inventory() {
        let (one, _) = server(r#"{"capabilities":["completion","tools"]}"#).await;
        let (two, _) = server(r#"{"capabilities":["embedding"]}"#).await;
        let router = OllamaRouter::new().unwrap();
        assert!(router.inventory(&one).await.unwrap()[0].supports(Capability::Tools));
        assert!(!router.inventory(&two).await.unwrap()[0].supports(Capability::Tools));
    }

    #[tokio::test]
    async fn missing_capabilities_fail_closed() {
        let (endpoint, _) = server(r#"{}"#).await;
        let router = OllamaRouter::new().unwrap();
        assert!(router
            .route(
                &endpoint,
                RoutingRequest {
                    task: TaskKind::ToolUse,
                    require_tools: true,
                    preferred_model: None,
                    max_model_bytes: None,
                }
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn invalid_metadata_is_an_error_not_a_model_guess() {
        let (endpoint, _) = server("invalid JSON").await;
        assert!(OllamaRouter::new()
            .unwrap()
            .inventory(&endpoint)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn discovery_failures_are_cached_instead_of_retried_by_every_tab() {
        let (endpoint, calls) = server("invalid JSON").await;
        let router = OllamaRouter::new().unwrap();
        assert!(router.inventory(&endpoint).await.is_err());
        assert!(router.inventory(&endpoint).await.is_err());
        assert_eq!(*calls.lock().await, ["/api/tags", "/api/show"]);
    }

    #[tokio::test]
    async fn expired_capabilities_are_refreshed() {
        let (endpoint, calls) = server(r#"{"capabilities":["completion","tools"]}"#).await;
        let router = OllamaRouter::new().unwrap();
        router.inventory(&endpoint).await.unwrap();
        let entry = router.endpoints.lock().await[&endpoint].clone();
        entry.lock().await.fetched = Some(Instant::now() - Duration::from_secs(61));
        router.inventory(&endpoint).await.unwrap();
        assert_eq!(calls.lock().await.len(), 6);
    }

    #[tokio::test]
    async fn credentials_and_non_http_endpoints_are_rejected_before_discovery() {
        let router = OllamaRouter::new().unwrap();
        for endpoint in [
            "file:///tmp/models",
            "http://user:password@localhost",
            "http://localhost/?key=value",
        ] {
            assert!(router.inventory(endpoint).await.is_err());
        }
    }

    #[tokio::test]
    #[ignore = "Explicit metadata-only smoke check against a configured local Ollama endpoint"]
    async fn local_inventory_smoke() {
        let endpoint = std::env::var("NEXUS_ROUTING_SMOKE_ENDPOINT")
            .expect("set NEXUS_ROUTING_SMOKE_ENDPOINT explicitly");
        let router = OllamaRouter::new().unwrap();
        for task in [TaskKind::FastChat, TaskKind::CodeFix, TaskKind::DeepReason] {
            let decision = router
                .route(
                    &endpoint,
                    RoutingRequest {
                        task,
                        require_tools: true,
                        preferred_model: None,
                        max_model_bytes: Some(8 * 1024 * 1024 * 1024),
                    },
                )
                .await
                .unwrap();
            println!(
                "{} -> {} ({})",
                task.as_str(),
                decision.model,
                decision.reason
            );
        }
    }
}
