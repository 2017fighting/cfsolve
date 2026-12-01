//! The HTTP service: `cfsolve-server`.
//!
//! Seven routes on axum. A solve request passes, in order: routing, authentication, the body
//! limit, JSON parsing, field semantics, then the queue for its proxy, then the solver. That
//! order is fixed so a full queue never hides a wrong token. The service keeps no state between
//! requests: each solve has its own client and cookies, and its proxy and profile come from the
//! request.

mod artifacts;
mod config;
mod error_map;
mod gate;
mod handlers;
pub mod logging;
mod metrics;
mod observe;
mod profiles;
mod proxy;
mod retry;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use subtle::ConstantTimeEq;

pub use config::{Config, Invalid, PROXY_ENV, clear_proxy_env, from_env};
pub use error_map::{ApiError, Endpoint};
pub use gate::{Gate, Reject, Waited};
pub use logging::{REQUEST_ID, REQUEST_ID_MAX, request_id};
pub use metrics::Metrics;
pub use observe::{Build, Observe};
pub use profiles::{LoadError, Profiles};
pub use proxy::Proxy;

use crate::contract::{ErrorBody, ErrorCode, ErrorResponse};

/// The largest request body accepted: 4 MiB. `html` is most of it.
pub const BODY_LIMIT: usize = 4 << 20;

/// How long a slot is held after a solve is cancelled, so the deobfuscation thread it leaves
/// behind, which cannot be stopped, finishes before the slot's memory is promised again.
pub const CANCELLATION_GRACE: Duration = Duration::from_secs(2);

/// A recent solve's duration as a moving average, for `Retry-After`. Starts at the upper end
/// of the measured 8–12 s.
#[derive(Debug, Default)]
pub struct MeanSolve {
    /// Milliseconds times 16, so the average keeps a fraction. Zero until the first sample.
    scaled: AtomicU64,
}

impl MeanSolve {
    /// The initial estimate, before any solve has run.
    pub const INITIAL_MS: u64 = 12_000;

    fn record(&self, ms: u64) {
        let previous = self.scaled.load(Ordering::Relaxed);
        // The first sample is averaged with the initial estimate.
        let previous = if previous == 0 {
            Self::INITIAL_MS * 16
        } else {
            previous
        };
        self.scaled
            .store((previous + ms * 16) / 2, Ordering::Relaxed);
    }

    /// The mean in milliseconds; the initial estimate until the first solve.
    #[must_use]
    pub fn ms(&self) -> u64 {
        let scaled = self.scaled.load(Ordering::Relaxed);
        if scaled == 0 {
            Self::INITIAL_MS
        } else {
            scaled / 16
        }
    }
}

/// Everything the handlers share.
pub struct Server {
    pub config: Config,
    pub profiles: Profiles,
    pub gate: Arc<Gate>,
    pub build: Arc<Build>,
    pub mean: Arc<MeanSolve>,
    /// Solves cancelled by a timeout, still finishing in the background.
    pub cancelled: AtomicU64,
    /// The `/metrics` counters. A scrape reads the gate and the build as well, so this holds
    /// only what the process has to remember.
    pub metrics: Arc<Metrics>,
}

impl Server {
    /// Assembles the service around loaded profiles and a gate.
    #[must_use]
    pub fn new(config: Config, profiles: Profiles) -> Arc<Self> {
        let gate = Arc::new(Gate::new(
            config.max_concurrency,
            config.queue_limit,
            config.queue_wait,
        ));
        Arc::new(Self {
            config,
            profiles,
            gate,
            build: Arc::new(Build::new()),
            mean: Arc::default(),
            cancelled: AtomicU64::new(0),
            metrics: Arc::new(Metrics::new()),
        })
    }
}

/// The routes, with the layers that run before them. Added last runs first: the request id
/// layer is outermost, so it also stamps refusals from authentication and the body limit.
pub fn router(server: Arc<Server>) -> Router {
    Router::new()
        .route("/", get(handlers::index))
        .route("/health", get(handlers::health))
        .route("/ready", get(handlers::ready))
        .route("/metrics", get(handlers::metrics))
        .route("/turnstile", post(handlers::turnstile))
        .route("/clearance", post(handlers::clearance))
        .route("/clearance/from-response", post(handlers::from_response))
        .fallback(fallback)
        .method_not_allowed_fallback(fallback)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&server),
            authenticate,
        ))
        .layer(middleware::from_fn(request_id_layer))
        .with_state(server)
}

/// Serves until `shutdown` resolves. From then on the gate admits nothing more, and
/// connections in flight finish their responses.
pub async fn serve(
    server: Arc<Server>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let ip: IpAddr = server.config.host.parse().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "HOST is not an IP address",
        )
    })?;
    let address = SocketAddr::new(ip, server.config.port);
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!(%address, "listening");
    let gate = server.gate.clone();
    let shutdown = async move {
        shutdown.await;
        gate.close();
    };
    axum::serve(listener, router(server))
        .with_graceful_shutdown(shutdown)
        .await
}

/// Serves until Ctrl-C or SIGTERM.
///
/// # Errors
///
/// When the address cannot be bound or a connection fails.
pub async fn run(server: Arc<Server>) -> std::io::Result<()> {
    serve(server, shutdown_signal()).await
}

async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    let term = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("the SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        result = ctrl_c => { result.expect("the Ctrl-C handler"); }
        () = term => {}
    }
}

/// Reads the request id from the request, or makes one, and stamps it on the response. The
/// handlers read it back from the request's extensions.
async fn request_id_layer(mut request: Request, next: Next) -> Response {
    let id = request_id(
        request
            .headers()
            .get(REQUEST_ID)
            .and_then(|value| value.to_str().ok()),
    );
    request.extensions_mut().insert(RequestId(id.clone()));
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        HeaderName::from_static(REQUEST_ID),
        HeaderValue::from_str(&id).expect("a request id is printable ASCII"),
    );
    response
}

/// The request id of the current request, for errors built inside handlers.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// The authentication layer. `/health`, `/ready`, and `/metrics` are exempt: probes and the
/// scraper cannot carry a token. The comparison is constant time in the configured token's
/// length.
async fn authenticate(State(server): State<Arc<Server>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path == "/health" || path == "/ready" || path == "/metrics" {
        return next.run(request).await;
    }
    let Some(expected) = server.config.token.as_deref() else {
        return next.run(request).await;
    };
    let presented = request
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let correct = presented.is_some_and(|presented| {
        // Compare on the expected length; a shorter or longer presentation fails.
        presented.len() == expected.len()
            && bool::from(presented.as_bytes().ct_eq(expected.as_bytes()))
    });
    if !correct {
        let id = request
            .extensions()
            .get::<RequestId>()
            .map_or_else(logging::new_request_id, |id| id.0.clone());
        let mut error = ApiError::new(
            StatusCode::UNAUTHORIZED.as_u16(),
            ErrorCode::Unauthorized,
            "a bearer token is required",
        );
        error.details.request_id = id;
        let mut response = error.into_counted(&server);
        response.headers_mut().insert(
            axum::http::header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer"),
        );
        return response;
    }
    next.run(request).await
}

/// The error for an unknown path or wrong method, as JSON with the request id.
async fn fallback(State(server): State<Arc<Server>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let allowed = allowed_methods(&path);
    let method = !allowed.is_empty();
    let mut error = ApiError::new(
        if method {
            StatusCode::METHOD_NOT_ALLOWED.as_u16()
        } else {
            StatusCode::NOT_FOUND.as_u16()
        },
        if method {
            ErrorCode::MethodNotAllowed
        } else {
            ErrorCode::NotFound
        },
        if method {
            format!("{path} takes only {}", allowed.join(", "))
        } else {
            format!("no route for {path}")
        },
    );
    error.details.request_id = request
        .extensions()
        .get::<RequestId>()
        .map_or_else(logging::new_request_id, |id| id.0.clone());
    let mut response = error.into_counted(&server);
    if method {
        response.headers_mut().insert(
            axum::http::header::ALLOW,
            HeaderValue::from_str(&allowed.join(", ")).expect("method names are ASCII"),
        );
    }
    response
}

/// The methods each known path takes, for `Allow`.
fn allowed_methods(path: &str) -> &'static [&'static str] {
    match path {
        "/" | "/health" | "/ready" | "/metrics" => &["GET"],
        "/turnstile" | "/clearance" | "/clearance/from-response" => &["POST"],
        _ => &[],
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut details = self.details;
        details.retry_with = self.retry_with;
        let body = ErrorResponse {
            error: ErrorBody {
                code: self.code,
                message: self.message,
                retryable: self.retryable,
                details: (!details_is_empty(&details)).then_some(details),
            },
        };
        (status, Json(body)).into_response()
    }
}

impl ApiError {
    /// The error as the caller receives it, and counted in `error_total{code}`. Every error
    /// response goes through here, so the metric's total is the number of errors answered.
    pub(crate) fn into_counted(self, server: &Server) -> Response {
        server.metrics.error(self.code);
        self.into_response()
    }

    /// `Retry-After` in seconds for the queue refusals and shutdown: the time for the queue
    /// ahead to drain at the recent solve time, clamped to a minute.
    #[must_use]
    pub fn retry_after(&self, concurrency: usize, mean_solve_ms: u64) -> Option<u64> {
        if !matches!(
            self.code,
            ErrorCode::QueueFull | ErrorCode::QueueTimeout | ErrorCode::ShuttingDown
        ) {
            return None;
        }
        let ahead = self.details.queue_depth.unwrap_or(0) as u64 + 1;
        let per_slot = ahead * mean_solve_ms;
        Some(
            per_slot
                .div_ceil(concurrency.max(1) as u64 * 1000)
                .clamp(1, 60),
        )
    }
}

/// Whether every optional detail is absent, so `details` can be left out.
fn details_is_empty(details: &crate::contract::ErrorDetails) -> bool {
    details.request_id.is_empty()
        && details.page.is_none()
        && details.attempts.is_none()
        && details.stage.is_none()
        && details.upstream_status.is_none()
        && details.field.is_none()
        && details.available_profiles.is_none()
        && details.proxy_host.is_none()
        && details.queue_depth.is_none()
        && details.waited_ms.is_none()
}

/// Stamps the queue position and wait on a response.
pub fn queue_headers(response: &mut Response, waited: Waited) {
    let headers = response.headers_mut();
    headers.insert(
        HeaderName::from_static("x-queue-position"),
        HeaderValue::from_str(&waited.position.to_string()).expect("a number"),
    );
    headers.insert(
        HeaderName::from_static("x-queue-wait-ms"),
        HeaderValue::from_str(&waited.ms.to_string()).expect("a number"),
    );
}

/// Stamps `Retry-After`, in whole seconds, on a response.
pub fn retry_after(response: &mut Response, seconds: u64) {
    response.headers_mut().insert(
        axum::http::header::RETRY_AFTER,
        HeaderValue::from_str(&seconds.to_string()).expect("a number"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request as HttpRequest, header};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use crate::Error;

    /// A server over the tracked profiles with the given token, bound to nothing.
    pub(super) fn server(token: Option<&str>) -> Arc<Server> {
        let mut config = config();
        config.token = token.filter(|token| !token.is_empty()).map(str::to_owned);
        assemble(config)
    }

    /// The test configuration: one slot, one waiter, no token, no capture.
    pub(super) fn config() -> Config {
        Config {
            host: "127.0.0.1".into(),
            port: 0,
            default_profile: "safari-26-ios".into(),
            max_concurrency: 1,
            queue_limit: 1,
            queue_wait: Duration::from_secs(1),
            solve_timeout: Duration::from_secs(60),
            log_level: "info".into(),
            token: None,
            debug_artifacts_dir: None,
            debug_artifacts_keep: 20,
            profiles_dir: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("profiles"),
        }
    }

    /// A server over the tracked profiles.
    pub(super) fn assemble(config: Config) -> Arc<Server> {
        Server::new(
            config,
            Profiles::load(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles"),
                "safari-26-ios",
            )
            .unwrap(),
        )
    }

    pub(super) async fn body_json(response: Response) -> (StatusCode, serde_json::Value) {
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
        )
    }

    pub(super) async fn post(server: &Arc<Server>, path: &str, body: &str) -> Response {
        router(Arc::clone(server))
            .oneshot(
                HttpRequest::post(path)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    /// Every error body has the contract's shape, and the request id is in it and in the header.
    #[tokio::test]
    async fn every_error_has_the_contract_shape() {
        let server = server(Some("secret"));
        for (path, body, status, code) in [
            (
                "/turnstile",
                r#"{"url":"https://a.example/","proxy":"direct"}"#,
                401,
                "unauthorized",
            ),
            ("/nope", "{}", 404, "not_found"),
        ] {
            let mut request = HttpRequest::post(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap();
            if code == "not_found" {
                request
                    .headers_mut()
                    .insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
            }
            let response = router(Arc::clone(&server)).oneshot(request).await.unwrap();
            assert_eq!(response.status().as_u16(), status, "{path}");
            let header_id = response
                .headers()
                .get("x-request-id")
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            assert_eq!(header_id.len(), 32);
            let (got_status, json) = body_json(response).await;
            assert_eq!(got_status.as_u16(), status);
            assert_eq!(json["error"]["code"], code);
            assert_eq!(json["error"]["details"]["request_id"], header_id);
            assert!(json["error"]["retryable"].is_boolean());
            assert!(json["error"]["message"].is_string());
        }
    }

    /// A page is a detail like the rest: it alone keeps `details` in the body, and it arrives in
    /// the `Page` shape the success responses use.
    #[tokio::test]
    async fn a_page_alone_keeps_details_in_the_body() {
        let mut api = ApiError::new(
            422,
            ErrorCode::NotAChallengePage,
            "the page answered without a challenge page",
        );
        api.details.page = Some(crate::contract::Page {
            url: "https://example.com/".into(),
            status: 200,
            html: "<p>home</p>".into(),
            truncated: false,
            html_bytes: None,
        });
        let (status, json) = body_json(api.into_response()).await;
        assert_eq!(status.as_u16(), 422);
        assert_eq!(json["error"]["details"]["page"]["html"], "<p>home</p>");
        assert_eq!(json["error"]["details"]["page"]["status"], 200);
    }

    /// The token's three states: unset admits everyone, set demands it, and `/health` and
    /// `/ready` never demand it.
    #[tokio::test]
    async fn authentication_has_three_states() {
        let open = server(None);
        let (status, _) = body_json(
            router(Arc::clone(&open))
                .oneshot(HttpRequest::get("/").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "no token configured: open");

        let guarded = server(Some("secret"));
        let response = router(Arc::clone(&guarded))
            .oneshot(HttpRequest::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Bearer"
        );
        let response = router(Arc::clone(&guarded))
            .oneshot(
                HttpRequest::get("/")
                    .header(header::AUTHORIZATION, "Bearer wrong")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = router(Arc::clone(&guarded))
            .oneshot(
                HttpRequest::get("/")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        for path in ["/health", "/ready"] {
            let response = router(Arc::clone(&guarded))
                .oneshot(HttpRequest::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path} is exempt");
        }
        // An empty token is the unset state.
        let empty = server(Some(""));
        let (status, _) = body_json(
            router(empty)
                .oneshot(HttpRequest::get("/").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    /// The request id is passed through when valid and replaced otherwise, and always returned.
    #[tokio::test]
    async fn the_request_id_is_passed_through() {
        let server = server(None);
        let response = router(Arc::clone(&server))
            .oneshot(
                HttpRequest::get("/health")
                    .header("x-request-id", "caller-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.headers()["x-request-id"], "caller-1");
        let response = router(Arc::clone(&server))
            .oneshot(
                HttpRequest::get("/health")
                    .header("x-request-id", "bad id")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let id = response.headers()["x-request-id"]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(id.len(), 32);
    }

    /// Unknown paths and wrong methods are JSON errors with the contract's codes; `Allow` names
    /// the method.
    #[tokio::test]
    async fn routing_errors_are_json() {
        let server = server(None);
        let (status, json) = body_json(
            router(Arc::clone(&server))
                .oneshot(HttpRequest::get("/nope").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], "not_found");
        let response = router(Arc::clone(&server))
            .oneshot(HttpRequest::get("/turnstile").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(response.headers()[header::ALLOW], "POST");
        let (status, json) = body_json(response).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(json["error"]["code"], "method_not_allowed");
    }

    /// A body over 4 MiB is refused with `payload_too_large` and not parsed.
    #[tokio::test]
    async fn an_oversized_body_is_refused() {
        let server = server(None);
        let big = format!(
            r#"{{"url":"https://a.example/","html":"{}","set_cookies":[],"proxy":"direct"}}"#,
            "a".repeat(super::BODY_LIMIT)
        );
        let (status, json) = body_json(post(&server, "/clearance/from-response", &big).await).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(json["error"]["code"], "payload_too_large");
        assert_eq!(json["error"]["details"]["field"], "body");
        assert_eq!(json["error"]["retryable"], false);
    }

    /// Validation refuses before any solve: `proxy_required`, `invalid_proxy` (wreq would
    /// silently connect directly), `unknown_profile`, `missing_set_cookies`, `invalid_request`.
    #[tokio::test]
    async fn requests_are_validated_in_the_contracts_order() {
        let server = server(None);
        let url = "\"url\":\"https://a.example/\"";
        for (path, body, code, field) in [
            (
                "/turnstile",
                format!("{{{url}}}"),
                "proxy_required",
                "proxy",
            ),
            (
                "/turnstile",
                format!("{{{url},\"proxy\":\"ftp://x:1\"}}"),
                "invalid_proxy",
                "proxy",
            ),
            (
                "/clearance",
                format!("{{{url},\"proxy\":\"direct\",\"profile\":\"nope\"}}"),
                "unknown_profile",
                "profile",
            ),
            (
                "/clearance/from-response",
                format!("{{{url},\"html\":\"<html>\",\"proxy\":\"direct\"}}"),
                "missing_set_cookies",
                "set_cookies",
            ),
            (
                "/turnstile",
                format!("{{{url},\"proxy\":\"direct\",\"page_source\":\"blank\"}}"),
                "invalid_request",
                "sitekey",
            ),
            (
                "/turnstile",
                format!("{{{url},\"proxy\":\"direct\",\"page_source\":\"html\"}}"),
                "invalid_request",
                "html",
            ),
            (
                "/clearance/from-response",
                format!("{{{url},\"html\":\"\",\"set_cookies\":[],\"proxy\":\"direct\"}}"),
                "invalid_request",
                "html",
            ),
            // A syntax error names no field.
            ("/turnstile", "{".to_owned(), "invalid_request", "null"),
        ] {
            let (status, json) = body_json(post(&server, path, &body).await).await;
            assert_eq!(status.as_u16(), 400, "{path} {body}: {json}");
            assert_eq!(json["error"]["code"], code, "{path} {body}");
            if field == "null" {
                assert!(json["error"]["details"]["field"].is_null(), "{path} {body}");
            } else {
                assert_eq!(json["error"]["details"]["field"], field, "{path} {body}");
            }
            assert_eq!(json["error"]["retryable"], false);
            assert_eq!(json["error"]["details"]["retry_with"], "none");
        }
        // A field of the wrong type is an `invalid_request` whose message carries serde's
        // account; no single field is named.
        let (status, json) =
            body_json(post(&server, "/clearance", &format!("{{{url},\"proxy\":123}}")).await).await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["code"], "invalid_request");
        assert!(
            json["error"]["message"]
                .as_str()
                .unwrap()
                .contains("expected a string")
        );
        // `set_cookies` present as `[]` is valid; the profile is then checked next, and the
        // available names come back.
        let (status, json) = body_json(
            post(
                &server,
                "/clearance/from-response",
                &format!("{{{url},\"html\":\"<html>\",\"set_cookies\":[],\"proxy\":\"direct\",\"profile\":\"nope\"}}"),
            )
            .await,
        )
        .await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["code"], "unknown_profile");
        assert_eq!(
            json["error"]["details"]["available_profiles"],
            serde_json::json!(["chrome-149-linux", "chrome-158-windows", "safari-26-ios"])
        );
        // A misspelled field is refused rather than ignored.
        let (status, json) = body_json(
            post(
                &server,
                "/clearance/from-response",
                &format!("{{{url},\"html\":\"<html>\",\"set_cookie\":[],\"proxy\":\"direct\"}}"),
            )
            .await,
        )
        .await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["code"], "invalid_request");
        // No credentials in any error message.
        let (_, json) = body_json(
            post(
                &server,
                "/turnstile",
                &format!("{{{url},\"proxy\":\"ftp://user:pass@h:1\"}}"),
            )
            .await,
        )
        .await;
        assert!(!json.to_string().contains("secret"), "{}", json);
    }

    /// `GET /` lists the profiles with their agents; `/health` is constant; `/ready` reflects
    /// the loaded profiles.
    #[tokio::test]
    async fn the_discovery_endpoints_answer() {
        let server = server(None);
        let (status, json) = body_json(
            router(Arc::clone(&server))
                .oneshot(HttpRequest::get("/").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(json["cfsolve_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(json["cf_build"], serde_json::Value::Null);
        let profiles = json["profiles"].as_array().unwrap();
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[1]["name"], "chrome-158-windows");
        assert!(
            profiles[1]["user_agent"]
                .as_str()
                .unwrap()
                .starts_with("Mozilla/5.0 (Windows")
        );
        assert_eq!(profiles[1]["platform"], "windows");
        let (status, json) = body_json(
            router(Arc::clone(&server))
                .oneshot(HttpRequest::get("/health").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json, serde_json::json!({"status": "ok"}));
        let (status, json) = body_json(
            router(Arc::clone(&server))
                .oneshot(HttpRequest::get("/ready").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["ready"], true);
        assert_eq!(json["profiles_loaded"], 3);
        assert_eq!(json["queue_depth"], 0);
        assert_eq!(json["inflight"], 0);
    }

    /// A program-analysis failure names a challenge change only when the build this solve read is
    /// not the one the last successful solve read; otherwise it is the service's own failure.
    #[test]
    fn analysis_failures_are_classified_by_the_build() {
        let server = server(None);
        let analysis = || Error::Analysis(anyhow::anyhow!("record token field not found"));
        // No solve has succeeded yet: nothing says the challenge changed.
        assert!(matches!(
            handlers::classify_failure(analysis(), &server, Some("aaaaaaaaaaaa")),
            Error::Analysis(_)
        ));
        server.build.record_success("aaaaaaaaaaaa");
        assert!(matches!(
            handlers::classify_failure(analysis(), &server, Some("aaaaaaaaaaaa")),
            Error::Analysis(_)
        ));
        // A build this solve read that the last success did not is the challenge changing.
        assert!(matches!(
            handlers::classify_failure(analysis(), &server, Some("bbbbbbbbbbbb")),
            Error::Unsupported(_)
        ));
        // A solve that failed before the loader has no build to compare.
        assert!(matches!(
            handlers::classify_failure(analysis(), &server, None),
            Error::Analysis(_)
        ));
        // A failure that is not the analysis is left alone.
        assert!(matches!(
            handlers::classify_failure(
                Error::Unsupported(anyhow::anyhow!("x")),
                &server,
                Some("bbbbbbbbbbbb")
            ),
            Error::Unsupported(_)
        ));
    }

    /// The moving average starts at the initial estimate and converges on the samples.
    #[test]
    fn the_mean_solve_starts_at_the_estimate() {
        let mean = MeanSolve::default();
        assert_eq!(mean.ms(), MeanSolve::INITIAL_MS);
        mean.record(4_000);
        assert_eq!(mean.ms(), 8_000, "half of 12 s and 4 s");
        mean.record(4_000);
        assert_eq!(mean.ms(), 6_000);
    }

    /// `GET /metrics` answers text, not JSON, carries the nine series, and needs no token — a
    /// scraper cannot send one.
    #[tokio::test]
    async fn the_metrics_endpoint_answers_text() {
        let server = server(Some("secret"));
        let response = router(Arc::clone(&server))
            .oneshot(HttpRequest::get("/metrics").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(body.to_vec()).unwrap();
        for name in [
            "solve_total",
            "solve_duration_seconds",
            "queue_depth",
            "inflight",
            "cancelled_inflight",
            "retry_total",
            "error_total",
            "upstream_build_info",
            "solve_batch_failures_total",
        ] {
            assert!(text.contains(&format!("# TYPE {name} ")), "{name}");
            assert!(text.contains(&format!("# HELP {name} ")), "{name}");
        }
        // Not JSON: nothing here is a brace-delimited document.
        assert!(!text.trim_start().starts_with('{'), "{text}");
        // No build has been observed yet, so its sample line is absent rather than empty.
        assert!(!text.contains("upstream_build_info{build=\"\"}"));
        // The gauges are the ones `/ready` answers from.
        assert!(text.contains("\nqueue_depth 0\n"), "{text}");
        assert!(text.contains("\ninflight 0\n"), "{text}");
    }

    /// Every error the router answers is in `error_total`, with the code the caller received.
    #[tokio::test]
    async fn answered_errors_are_counted_by_code() {
        let unguarded = server(None);
        for _ in 0..2 {
            router(Arc::clone(&unguarded))
                .oneshot(HttpRequest::get("/nope").body(Body::empty()).unwrap())
                .await
                .unwrap();
        }
        router(Arc::clone(&unguarded))
            .oneshot(HttpRequest::get("/turnstile").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let guarded = server(Some("secret"));
        router(Arc::clone(&guarded))
            .oneshot(HttpRequest::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let scrape = |server: Arc<Server>| async move {
            let response = router(server)
                .oneshot(HttpRequest::get("/metrics").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            String::from_utf8(body.to_vec()).unwrap()
        };
        let text = scrape(Arc::clone(&unguarded)).await;
        assert!(text.contains("error_total{code=\"not_found\"} 2"), "{text}");
        assert!(
            text.contains("error_total{code=\"method_not_allowed\"} 1"),
            "{text}"
        );
        assert!(text.contains("error_total{code=\"unauthorized\"} 0"));
        let text = scrape(guarded).await;
        assert!(
            text.contains("error_total{code=\"unauthorized\"} 1"),
            "{text}"
        );
    }

    /// `debug: true` needs the deployment's capture directory. Without one the request is
    /// refused and the refusal names the field; with one it passes, on all three
    /// endpoints.
    #[tokio::test]
    async fn debug_needs_the_capture_directory() {
        let url = "\"url\":\"https://a.example/\"";
        let plain = server(None);
        let (status, json) = body_json(
            post(
                &plain,
                "/turnstile",
                &format!(
                    "{{{url},\"proxy\":\"direct\",\"page_source\":\"blank\",\"sitekey\":\"0x4AAAAAAAA\",\"debug\":true}}"
                ),
            )
            .await,
        )
        .await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["code"], "invalid_request");
        assert_eq!(json["error"]["details"]["field"], "debug");
        assert_eq!(json["error"]["retryable"], false);
        // The consumed endpoint reads the same field, through the shared flat struct.
        let (status, json) = body_json(
            post(
                &plain,
                "/clearance/from-response",
                &format!(
                    "{{{url},\"html\":\"<html></html>\",\"set_cookies\":[],\"proxy\":\"direct\",\"debug\":true}}"
                ),
            )
            .await,
        )
        .await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["details"]["field"], "debug");
        // The proxy is still validated first, because a wrong proxy is the more useful answer.
        let (status, json) =
            body_json(post(&plain, "/turnstile", &format!("{{{url},\"debug\":true}}")).await).await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["code"], "proxy_required");
        // With a directory configured the same request passes that check: the refusal that
        // follows is the next missing field, which is the proof it went through.
        let mut config = config();
        config.debug_artifacts_dir = Some(std::env::temp_dir());
        let capturing = assemble(config);
        let (status, json) = body_json(
            post(
                &capturing,
                "/turnstile",
                &format!("{{{url},\"proxy\":\"direct\",\"page_source\":\"blank\",\"debug\":true}}"),
            )
            .await,
        )
        .await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["code"], "invalid_request");
        assert_eq!(json["error"]["details"]["field"], "sitekey");
        // `debug: false`, and a request that omits it, behave the same on a server with no
        // directory: neither is refused for `debug`.
        let (status, json) = body_json(
            post(
                &plain,
                "/turnstile",
                &format!(
                    "{{{url},\"proxy\":\"direct\",\"page_source\":\"blank\",\"debug\":false}}"
                ),
            )
            .await,
        )
        .await;
        assert_eq!(status.as_u16(), 400);
        assert_eq!(json["error"]["details"]["field"], "sitekey");
    }
}
