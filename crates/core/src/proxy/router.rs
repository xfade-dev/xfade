use super::*;

impl ProxyService {
    /// Start the proxy; shut down gracefully when the `shutdown` future completes. host/port come from self fields.
    pub async fn serve_with_shutdown(
        self,
        shutdown: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> Result<()> {
        if !auth::is_loopback_host(&self.host) && self.auth_token.is_none() {
            return Err(crate::error::CoreError::Proxy(format!(
                "refusing to listen on non-loopback address '{}' without an auth token; \
                 pass --auth-token-file <path> (or bind 127.0.0.1)",
                self.host
            )));
        }
        let addr = format!("{}:{}", self.host, self.port);
        let db = self.core.db().clone();
        let app = self.build_router();
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| crate::error::CoreError::Proxy(format!("bind {addr}: {e}")))?;
        let served = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
            .map_err(|e| crate::error::CoreError::Proxy(format!("serve: {e}")));
        // Don't lose the last queued log/audit rows on shutdown.
        db.flush_writes();
        served?;
        Ok(())
    }

    /// For the CLI: block until interrupted (never triggers a graceful shutdown signal).
    pub async fn serve(self) -> Result<()> {
        self.serve_with_shutdown(std::future::pending::<()>()).await
    }

    pub fn build_router(self) -> Router {
        let state = Arc::new(self);
        let protected = Router::<Arc<ProxyService>>::new()
            .route("/v1/chat/completions", post(forward::handle))
            .route("/v1/responses", post(forward::handle))
            .route("/v1/messages", post(forward::handle))
            .route("/v1/models", get(forward::handle_get))
            .route(
                "/v1beta/models/{*rest}",
                post(forward::handle).get(forward::handle_get),
            )
            .route("/v1beta/models", get(forward::handle_get))
            .route("/__xfade/status", get(status::handle))
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                auth::auth_guard,
            ));
        Router::<Arc<ProxyService>>::new()
            .route(
                "/health",
                get(|| async {
                    axum::Json(serde_json::json!({
                        "status": "ok",
                        "app": "xfade",
                        "version": env!("CARGO_PKG_VERSION")
                    }))
                }),
            )
            .merge(protected)
            .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                auth::host_origin_guard,
            ))
            .with_state(state)
    }
}
