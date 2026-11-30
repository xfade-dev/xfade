#![allow(dead_code)]

use axum::{
    body::Body, extract::Request, http::StatusCode, response::Response, routing::any, Router,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use xfade_core::models::{Provider, ProviderProtocol, ToolKind};
use xfade_core::proxy::{CircuitBreaker, ProxyService};
use xfade_core::service::Core;

#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub path: String,
    pub body: String,
}

impl RecordedRequest {
    pub fn model_field(&self) -> Option<String> {
        serde_json::from_str::<serde_json::Value>(&self.body)
            .ok()
            .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(str::to_string))
    }
}

#[derive(Clone)]
pub enum MockAction {
    StatusJson(StatusCode, String),
    StatusJsonWithHeaders(StatusCode, Vec<(String, String)>, String),
    Sse(StatusCode, Vec<String>),
    SseDelayed(StatusCode, Duration, Vec<String>),
    SseErrorMidStream(StatusCode, Vec<String>),
    SseStallMidStream(StatusCode, Vec<String>, Duration),
    Sequence(Vec<MockAction>),
}

pub struct MockServer {
    pub url: String,
    pub requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl MockServer {
    pub async fn spawn(action: MockAction) -> Self {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::new(Mutex::new(action));
        let req_clone = requests.clone();

        let app = Router::new().fallback(any(move |req: Request| {
            let req_clone = req_clone.clone();
            let state_clone = state.clone();
            async move {
                let (parts, body) = req.into_parts();
                let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
                let recorded = RecordedRequest {
                    path: parts.uri.path().to_string(),
                    body: String::from_utf8_lossy(&bytes).to_string(),
                };
                req_clone.lock().unwrap().push(recorded);

                let current_action = {
                    let mut lock = state_clone.lock().unwrap();
                    match &mut *lock {
                        MockAction::Sequence(seq) => {
                            if seq.is_empty() {
                                MockAction::StatusJson(StatusCode::OK, "{}".to_string())
                            } else if seq.len() == 1 {
                                seq[0].clone()
                            } else {
                                seq.remove(0)
                            }
                        }
                        other => other.clone(),
                    }
                };

                match current_action {
                    MockAction::StatusJson(status, resp_body) => Response::builder()
                        .status(status)
                        .header("content-type", "application/json")
                        .body(Body::from(resp_body))
                        .unwrap(),
                    MockAction::StatusJsonWithHeaders(status, headers, resp_body) => {
                        let mut b = Response::builder().status(status);
                        for (k, v) in headers {
                            b = b.header(k, v);
                        }
                        b.body(Body::from(resp_body)).unwrap()
                    }
                    MockAction::Sse(status, lines) => {
                        let mut payload = Vec::new();
                        for line in lines {
                            payload.extend_from_slice(line.as_bytes());
                            payload.extend_from_slice(b"\n\n");
                        }
                        Response::builder()
                            .status(status)
                            .header("content-type", "text/event-stream")
                            .body(Body::from(payload))
                            .unwrap()
                    }
                    MockAction::SseDelayed(status, delay, lines) => {
                        let s = futures::stream::unfold(
                            (lines, 0usize, delay),
                            |(lines, idx, delay)| async move {
                                if idx == 0 {
                                    tokio::time::sleep(delay).await;
                                }
                                if idx < lines.len() {
                                    let mut payload = lines[idx].as_bytes().to_vec();
                                    payload.extend_from_slice(b"\n\n");
                                    Some((
                                        Ok::<axum::body::Bytes, std::io::Error>(
                                            axum::body::Bytes::from(payload),
                                        ),
                                        (lines, idx + 1, Duration::ZERO),
                                    ))
                                } else {
                                    None
                                }
                            },
                        );
                        Response::builder()
                            .status(status)
                            .header("content-type", "text/event-stream")
                            .body(Body::from_stream(s))
                            .unwrap()
                    }
                    MockAction::SseErrorMidStream(status, lines) => {
                        let s = futures::stream::unfold(
                            (lines, 0usize, false),
                            |(lines, idx, yielded_err)| async move {
                                if idx < lines.len() {
                                    let mut payload = lines[idx].as_bytes().to_vec();
                                    payload.extend_from_slice(b"\n\n");
                                    Some((
                                        Ok::<axum::body::Bytes, std::io::Error>(
                                            axum::body::Bytes::from(payload),
                                        ),
                                        (lines, idx + 1, false),
                                    ))
                                } else if !yielded_err {
                                    tokio::time::sleep(Duration::from_millis(20)).await;
                                    Some((
                                        Err(std::io::Error::new(
                                            std::io::ErrorKind::ConnectionAborted,
                                            "upstream connection dropped mid-stream",
                                        )),
                                        (lines, idx, true),
                                    ))
                                } else {
                                    None
                                }
                            },
                        );
                        Response::builder()
                            .status(status)
                            .header("content-type", "text/event-stream")
                            .body(Body::from_stream(s))
                            .unwrap()
                    }
                    MockAction::SseStallMidStream(status, lines, stall) => {
                        let s = futures::stream::unfold(
                            (lines, 0usize, stall),
                            |(lines, idx, stall)| async move {
                                if idx < lines.len() {
                                    let mut payload = lines[idx].as_bytes().to_vec();
                                    payload.extend_from_slice(b"\n\n");
                                    Some((
                                        Ok::<axum::body::Bytes, std::io::Error>(
                                            axum::body::Bytes::from(payload),
                                        ),
                                        (lines, idx + 1, stall),
                                    ))
                                } else if idx == lines.len() {
                                    tokio::time::sleep(stall).await;
                                    Some((
                                        Ok::<axum::body::Bytes, std::io::Error>(
                                            axum::body::Bytes::from_static(b"data: [DONE]\n\n"),
                                        ),
                                        (lines, idx + 1, stall),
                                    ))
                                } else {
                                    None
                                }
                            },
                        );
                        Response::builder()
                            .status(status)
                            .header("content-type", "text/event-stream")
                            .body(Body::from_stream(s))
                            .unwrap()
                    }
                    MockAction::Sequence(_) => unreachable!(),
                }
            }
        }));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        Self { url, requests }
    }
}

pub async fn spawn_proxy_with_svc(svc: ProxyService) -> (String, Arc<CircuitBreaker>) {
    let cb = svc.circuit_breaker.clone();
    let app = svc.build_router();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (url, cb)
}

pub fn setup_test_core(
    dir: &tempfile::TempDir,
    providers: &[(&str, &str, ProviderProtocol)],
) -> Core {
    setup_test_core_for_tool(dir, ToolKind::Aider, providers)
}

pub fn setup_test_core_for_tool(
    dir: &tempfile::TempDir,
    tool: ToolKind,
    providers: &[(&str, &str, ProviderProtocol)],
) -> Core {
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let secrets = Arc::new(xfade_core::store::secrets::MockStore::default());
    let core = Core::with_paths(&home, &data, secrets).unwrap();

    let mut route_ids = Vec::new();
    for (id, url, proto) in providers {
        core.secrets()
            .set(&format!("ref:{id}"), "sk-mock-key")
            .unwrap();
        let p = Provider::new(*id, tool, Some(url.to_string())).with_protocol(*proto);
        core.db().upsert(&p).unwrap();
        route_ids.push(id.to_string());
    }
    core.db()
        .set_tool_routes(tool.as_str(), &route_ids, None, "chat")
        .unwrap();
    core.db().set_routes(&route_ids, None, "chat").unwrap();
    core
}
