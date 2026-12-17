use super::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default drain budget from first shutdown signal to forced exit (incl. flush).
pub const DRAIN_BUDGET: Duration = Duration::from_secs(15);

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
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| crate::error::CoreError::Proxy(format!("bind {addr}: {e}")))?;
        self.serve_with_listener_and_shutdown(listener, shutdown)
            .await
    }

    /// Serve on an already-bound listener (so callers can publish the real port first).
    pub async fn serve_with_listener_and_shutdown(
        self,
        listener: tokio::net::TcpListener,
        shutdown: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> Result<()> {
        if !auth::is_loopback_host(&self.host) && self.auth_token.is_none() {
            return Err(crate::error::CoreError::Proxy(format!(
                "refusing to listen on non-loopback address '{}' without an auth token; \
                 pass --auth-token-file <path> (or bind 127.0.0.1)",
                self.host
            )));
        }
        let drain_budget = self.drain_budget;
        let db = self.core.db().clone();
        let app = self.build_router();

        let signal_at: Arc<std::sync::Mutex<Option<Instant>>> =
            Arc::new(std::sync::Mutex::new(None));
        // watch(false→true) survives notify-before-wait; Notify can drop that edge.
        let (fired_tx, fired_rx) = tokio::sync::watch::channel(false);

        let signal_at_for_shutdown = signal_at.clone();
        let graceful = async move {
            shutdown.await;
            if let Ok(mut guard) = signal_at_for_shutdown.lock() {
                if guard.is_none() {
                    *guard = Some(Instant::now());
                }
            }
            let _ = fired_tx.send(true);
        };

        let serve = axum::serve(listener, app).with_graceful_shutdown(graceful);

        let force_exit = async move {
            let mut rx = fired_rx;
            let _ = rx.wait_for(|v| *v).await;
            tokio::time::sleep(drain_budget).await;
        };

        let served = tokio::select! {
            r = serve => r.map_err(|e| crate::error::CoreError::Proxy(format!("serve: {e}"))),
            _ = force_exit => {
                eprintln!(
                    "[xfade] graceful drain budget ({}s) exhausted; forcing shutdown",
                    drain_budget.as_secs().max(1)
                );
                Ok(())
            }
        };

        let elapsed = signal_at
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|t| t.elapsed())
            .unwrap_or(Duration::ZERO);
        let remaining = drain_budget.saturating_sub(elapsed);
        // Cap flush so drain budget and default flush cannot stack to 25s.
        let flush_budget = remaining
            .min(Duration::from_secs(2))
            .max(Duration::from_millis(50));
        let _ = db.flush_writes_with_timeout(flush_budget);
        served?;
        Ok(())
    }

    /// Block until SIGINT/SIGTERM (Unix) or Ctrl-C, then drain with the service budget.
    pub async fn serve(self) -> Result<()> {
        self.serve_with_shutdown(os_shutdown_signal()).await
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

async fn os_shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            eprintln!("[xfade] failed to install Ctrl-C handler: {e}");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(e) => {
                eprintln!("[xfade] failed to install SIGTERM handler: {e}");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
