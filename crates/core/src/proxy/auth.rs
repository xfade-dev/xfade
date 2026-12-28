use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::net::IpAddr;
use std::sync::Arc;

use super::ProxyService;
use crate::models::ToolKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIdentity(pub ToolKind);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileOverride(pub String);

/// True for `localhost` and any loopback IP literal (`127.0.0.0/8`, `::1`),
/// with or without IPv6 brackets.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    if h.eq_ignore_ascii_case("localhost") {
        return true;
    }
    h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Hostname part of a `Host` header value (`host`, `host:port`, `[v6]:port`).
fn host_of_authority(authority: &str) -> &str {
    let a = authority.trim();
    if let Some(rest) = a.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match a.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => a,
    }
}

/// Hostname part of an `Origin` header value (`scheme://authority`).
fn host_of_origin(origin: &str) -> Option<&str> {
    let (_, authority) = origin.trim().split_once("://")?;
    Some(host_of_authority(authority))
}

use crate::store::tokens::token_matches;

/// The credential a client presented: `Authorization: Bearer <t>` (OpenAI-style
/// clients), `x-api-key: <t>` (Anthropic-native clients), or `x-goog-api-key: <t>`
/// (Google Gemini / Antigravity CLI clients).
fn presented_header_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(t) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        return Some(t);
    }
    headers
        .get("x-api-key")
        .or_else(|| headers.get("x-goog-api-key"))
        .and_then(|v| v.to_str().ok())
}

/// First `key` query parameter, percent-decoded (e.g. Gemini `?key=`).
fn presented_query_key(uri: &axum::http::Uri) -> Option<String> {
    let query = uri.query()?;
    let parsed = reqwest::Url::parse(&format!("http://_/x?{query}")).ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k == "key")
        .map(|(_, v)| v.into_owned())
}

/// Remove client credential headers and every `key` query parameter.
fn strip_client_credentials(req: &mut Request) {
    let headers = req.headers_mut();
    headers.remove(header::AUTHORIZATION);
    headers.remove("x-api-key");
    headers.remove("x-goog-api-key");
    headers.remove(header::COOKIE);
    headers.remove(header::PROXY_AUTHORIZATION);

    let uri = req.uri().clone();
    let Some(query) = uri.query() else {
        return;
    };
    let Ok(parsed) = reqwest::Url::parse(&format!("http://_/x?{query}")) else {
        return;
    };
    let kept: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| k != "key")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let path = uri.path();
    let new_uri = if kept.is_empty() {
        path.to_string()
    } else {
        let mut tmp = reqwest::Url::parse("http://_/x").expect("static url");
        {
            let mut qp = tmp.query_pairs_mut();
            qp.clear();
            for (k, v) in &kept {
                qp.append_pair(k, v);
            }
        }
        match tmp.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.to_string(),
        }
    };
    if let Ok(parsed_uri) = new_uri.parse() {
        *req.uri_mut() = parsed_uri;
    }
}

/// Browser-origin defence for loopback-bound listeners.
///
/// Any web page can make a browser send requests to `127.0.0.1`, and DNS
/// rebinding can make an attacker's hostname resolve there. Both would let a
/// malicious site spend the user's upstream keys through the proxy. We reject
/// requests whose `Host` is not a loopback name, and requests that carry a
/// non-loopback `Origin` (browsers always attach one to cross-site calls;
/// CLI/SDK clients do not). When the operator deliberately binds a
/// non-loopback address a token is mandatory (enforced at startup) and these
/// checks are skipped.
pub async fn host_origin_guard(
    State(svc): State<Arc<ProxyService>>,
    req: Request,
    next: Next,
) -> Response {
    if is_loopback_host(&svc.host) {
        let headers = req.headers();
        if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
            if !is_loopback_host(host_of_authority(host)) {
                return (StatusCode::FORBIDDEN, "forbidden: unexpected Host header")
                    .into_response();
            }
        }
        if let Some(origin) = headers.get(header::ORIGIN) {
            let ok = origin
                .to_str()
                .ok()
                .and_then(host_of_origin)
                .is_some_and(is_loopback_host);
            if !ok {
                return (StatusCode::FORBIDDEN, "forbidden: cross-origin request").into_response();
            }
        }
    }
    next.run(req).await
}

/// auth_token check middleware: when a token is set, require it as
/// `Authorization: Bearer <token>`, `x-api-key` / `x-goog-api-key`, or query
/// `key`; with `require_client_token`, only a valid per-tool client token is
/// accepted; otherwise pass through. On every accepted request, client
/// credential headers and query `key` parameters are stripped before the
/// handler runs. Applies to /v1/* and /__xfade/status; /health does not mount
/// this layer.
pub async fn auth_guard(
    State(svc): State<Arc<ProxyService>>,
    mut req: Request,
    next: Next,
) -> Response {
    let header_tok = presented_header_token(req.headers()).map(str::to_owned);
    let query_tok = presented_query_key(req.uri());
    // Header credentials take priority over query `key` when both are present.
    let presented = header_tok.as_deref().or(query_tok.as_deref());

    let mut identity: Option<ClientIdentity> = None;
    let mut profile_override: Option<ProfileOverride> = None;
    if let Some(tok) = presented {
        if let Some((tool, profile)) = svc.token_manager.validate_scoped(tok) {
            identity = Some(ClientIdentity(tool));
            profile_override = profile.map(ProfileOverride);
        } else if tok.starts_with("xfade-local-") || tok.starts_with("xfade-prof-") {
            // Invalid virtual tokens must not fall back to a query key.
            return (
                StatusCode::UNAUTHORIZED,
                "unauthorized: invalid client token",
            )
                .into_response();
        }
    }

    if identity.is_none() {
        if let Some(token) = &svc.auth_token {
            let ok = presented.is_some_and(|p| token_matches(token, p));
            if !ok {
                return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
            }
        } else if svc.require_client_token {
            return (
                StatusCode::UNAUTHORIZED,
                "unauthorized: a valid xfade client token is required (run `xfade use`)",
            )
                .into_response();
        }
    }

    if let Some(id) = identity {
        req.extensions_mut().insert(id);
    }
    if let Some(profile) = profile_override {
        req.extensions_mut().insert(profile);
    }
    strip_client_credentials(&mut req);
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn credentials_are_stripped_for_all_accepted_auth_modes() {
        use axum::{middleware::from_fn_with_state, routing::get, Router};
        use tower::ServiceExt;

        for mode in ["permissive", "virtual", "static", "query"] {
            let dir = tempfile::tempdir().unwrap();
            let core = crate::proxy::testsupport::test_core(&dir, &[]);
            let mut svc = ProxyService::new(core);
            let token = svc.token_manager.get_or_create(ToolKind::Agy).unwrap();
            if mode == "static" {
                svc = svc.with_auth_token(Some("static-secret".into()));
            } else if mode != "permissive" {
                svc = svc.with_require_client_token(true);
            }
            let credential = match mode {
                "virtual" | "query" => token.as_str(),
                "static" => "static-secret",
                _ => "unrecognized-client-secret",
            };
            let captured = Arc::new(std::sync::Mutex::new(None));
            let sink = captured.clone();
            let app = Router::new()
                .route(
                    "/test",
                    get(move |req: Request| async move {
                        *sink.lock().unwrap() = Some((
                            req.headers().clone(),
                            req.uri().clone(),
                            req.extensions().get::<ClientIdentity>().copied(),
                        ));
                        StatusCode::OK
                    }),
                )
                .layer(from_fn_with_state(Arc::new(svc), auth_guard));
            let mut request = Request::builder()
                .uri(format!(
                    "/test?%6bey={credential}&key=second-secret&alt=sse"
                ))
                .header("cookie", "private-cookie")
                .header("proxy-authorization", "private-proxy")
                .header("x-custom", "keep-me");
            if mode != "query" {
                request = request.header("x-goog-api-key", credential);
            }
            let response = app
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{mode}");
            let (headers, uri, identity) = captured.lock().unwrap().take().unwrap();
            for header in [
                "authorization",
                "x-api-key",
                "x-goog-api-key",
                "cookie",
                "proxy-authorization",
            ] {
                assert!(!headers.contains_key(header), "{mode}: {header}");
            }
            assert_eq!(uri.query(), Some("alt=sse"), "{mode}");
            assert_eq!(headers["x-custom"], "keep-me");
            if mode == "virtual" || mode == "query" {
                assert_eq!(identity, Some(ClientIdentity(ToolKind::Agy)));
            }
        }
    }

    #[test]
    fn loopback_detection() {
        for h in [
            "localhost",
            "LOCALHOST",
            "127.0.0.1",
            "127.9.9.9",
            "::1",
            "[::1]",
        ] {
            assert!(is_loopback_host(h), "{h}");
        }
        for h in [
            "evil.com",
            "127.0.0.1.evil.com",
            "localhost.evil.com",
            "0.0.0.0",
            "192.168.1.5",
            "",
        ] {
            assert!(!is_loopback_host(h), "{h}");
        }
    }

    #[test]
    fn authority_and_origin_parsing() {
        assert_eq!(host_of_authority("127.0.0.1:24860"), "127.0.0.1");
        assert_eq!(host_of_authority("localhost"), "localhost");
        assert_eq!(host_of_authority("[::1]:24860"), "::1");
        assert_eq!(host_of_authority("evil.com:80"), "evil.com");
        assert_eq!(host_of_origin("http://localhost:3000"), Some("localhost"));
        assert_eq!(host_of_origin("https://evil.com"), Some("evil.com"));
        assert_eq!(host_of_origin("null"), None);
    }

    #[test]
    fn token_comparison() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("abc", "abcd"));
        assert!(!token_matches("abc", ""));
    }

    async fn test_auth_call_with_token(
        tm: Arc<crate::store::tokens::TokenManager>,
        token: &str,
    ) -> (StatusCode, Option<ClientIdentity>) {
        use axum::middleware::from_fn_with_state;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let core = crate::proxy::testsupport::test_core(&dir, &[]);
        let mut svc = ProxyService::new(core);
        svc.token_manager = tm;
        let svc = Arc::new(svc);

        let captured = Arc::new(std::sync::Mutex::new(None));
        let captured_clone = captured.clone();

        let app = Router::new()
            .route(
                "/test",
                post(|req: axum::extract::Request| async move {
                    let id = req.extensions().get::<ClientIdentity>().copied();
                    *captured_clone.lock().unwrap() = id;
                    StatusCode::OK
                }),
            )
            .layer(from_fn_with_state(svc, auth_guard));

        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/test")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let id = captured.lock().unwrap().take();
        (status, id)
    }

    #[tokio::test]
    async fn test_auth_guard_accepts_client_token_and_tags_identity() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(crate::store::Db::open_in_dir(dir.path()).unwrap());
        let tm = Arc::new(crate::store::tokens::TokenManager::new(db));
        let token = tm.get_or_create(ToolKind::ClaudeCode).unwrap();

        let (status, identity) = test_auth_call_with_token(tm.clone(), &token).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(identity, Some(ClientIdentity(ToolKind::ClaudeCode)));
    }

    #[tokio::test]
    async fn auth_middleware_attaches_profile_override_extension() {
        use axum::middleware::from_fn_with_state;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(crate::store::Db::open_in_dir(dir.path()).unwrap());
        let tm = Arc::new(crate::store::tokens::TokenManager::new(db));
        let normal = tm.get_or_create(ToolKind::Codex).unwrap();
        let scoped = tm.create_profile_token(ToolKind::Codex, "heavy").unwrap();

        for (tok, expected_profile) in [
            (normal.as_str(), None),
            (scoped.as_str(), Some(ProfileOverride("heavy".into()))),
        ] {
            let core = crate::proxy::testsupport::test_core(&dir, &[]);
            let mut svc = ProxyService::new(core);
            svc.token_manager = tm.clone();
            let svc = Arc::new(svc);
            let captured = Arc::new(std::sync::Mutex::new((None, None)));
            let cap = captured.clone();
            let app = Router::new()
                .route(
                    "/test",
                    post(|req: axum::extract::Request| async move {
                        let id = req.extensions().get::<ClientIdentity>().copied();
                        let prof = req.extensions().get::<ProfileOverride>().cloned();
                        *cap.lock().unwrap() = (id, prof);
                        StatusCode::OK
                    }),
                )
                .layer(from_fn_with_state(svc, auth_guard));
            let req = axum::http::Request::builder()
                .method("POST")
                .uri("/test")
                .header("Authorization", format!("Bearer {tok}"))
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = app.oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let (id, prof) = captured.lock().unwrap().clone();
            assert_eq!(id, Some(ClientIdentity(ToolKind::Codex)));
            assert_eq!(prof, expected_profile);
        }
    }

    #[tokio::test]
    async fn test_auth_guard_accepts_x_api_key_and_strips_headers() {
        use axum::middleware::from_fn_with_state;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(crate::store::Db::open_in_dir(dir.path()).unwrap());
        let tm = Arc::new(crate::store::tokens::TokenManager::new(db));
        let token = tm.get_or_create(ToolKind::Codex).unwrap();

        let core = crate::proxy::testsupport::test_core(&dir, &[]);
        let mut svc = ProxyService::new(core);
        svc.token_manager = tm.clone();
        let svc = Arc::new(svc);

        let captured_headers = Arc::new(std::sync::Mutex::new(None));
        let captured_clone = captured_headers.clone();

        let app = Router::new()
            .route(
                "/test",
                post(|req: axum::extract::Request| async move {
                    *captured_clone.lock().unwrap() = Some(req.headers().clone());
                    StatusCode::OK
                }),
            )
            .layer(from_fn_with_state(svc, auth_guard));

        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/test")
            .header("x-api-key", &token)
            .header("x-other-header", "keep-me")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let hdrs = captured_headers.lock().unwrap().take().unwrap();
        assert!(
            !hdrs.contains_key("x-api-key"),
            "x-api-key must be stripped"
        );
        assert!(
            !hdrs.contains_key("authorization"),
            "authorization must be stripped"
        );
        assert_eq!(hdrs.get("x-other-header").unwrap(), "keep-me");
    }

    /// Call `/test` through `auth_guard` with an optional bearer credential and
    /// the given proxy auth settings; returns the response status.
    async fn guard_status(
        require_client_token: bool,
        static_token: Option<&str>,
        bearer: Option<&str>,
    ) -> StatusCode {
        use axum::middleware::from_fn_with_state;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(crate::store::Db::open_in_dir(dir.path()).unwrap());
        let tm = Arc::new(crate::store::tokens::TokenManager::new(db));
        let client_token = tm.get_or_create(ToolKind::Codex).unwrap();
        let core = crate::proxy::testsupport::test_core(&dir, &[]);
        let mut svc = ProxyService::new(core)
            .with_require_client_token(require_client_token)
            .with_auth_token(static_token.map(str::to_string));
        svc.token_manager = tm;
        let app = Router::new()
            .route("/test", post(|| async { StatusCode::OK }))
            .layer(from_fn_with_state(Arc::new(svc), auth_guard));

        let mut req = axum::http::Request::builder().method("POST").uri("/test");
        if let Some(b) = bearer {
            let b = if b == "CLIENT" {
                client_token.as_str()
            } else {
                b
            };
            req = req.header("Authorization", format!("Bearer {b}"));
        }
        app.oneshot(req.body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn default_mode_still_allows_unauthenticated_loopback_requests() {
        assert_eq!(guard_status(false, None, None).await, StatusCode::OK);
        assert_eq!(
            guard_status(false, None, Some("anything")).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn require_client_token_rejects_missing_and_unknown_credentials() {
        assert_eq!(
            guard_status(true, None, None).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            guard_status(true, None, Some("sk-whatever")).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            guard_status(true, None, Some("xfade-local-codex-deadbeef")).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn require_client_token_accepts_a_valid_client_token() {
        assert_eq!(
            guard_status(true, None, Some("CLIENT")).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn static_auth_token_still_works_alongside_require_client_token() {
        assert_eq!(
            guard_status(true, Some("admin-secret"), Some("admin-secret")).await,
            StatusCode::OK
        );
        assert_eq!(
            guard_status(true, Some("admin-secret"), Some("nope")).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn test_auth_guard_rejects_invalid_local_token() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(crate::store::Db::open_in_dir(dir.path()).unwrap());
        let tm = Arc::new(crate::store::tokens::TokenManager::new(db));

        let (status, identity) =
            test_auth_call_with_token(tm, "xfade-local-claude-fake123456").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(identity, None);
    }
}
