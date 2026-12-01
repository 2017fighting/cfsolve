//! The route handlers: parse, validate, admit, solve, and answer.
//!
//! The handlers hold no business rules of their own: validation lives in [`super::proxy`] and
//! the contract types, admission in [`super::Gate`], the retry decision in [`super::retry`],
//! and the mapping to errors in [`super::error_map`]. A solve runs under one admission, which
//! is held through any retry, since releasing the proxy lock between attempts would let
//! another solve for the same proxy in between.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::{FromRequest, Request, State};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use url::Url;
use wreq::StatusCode as Status;
use wreq::cookie::Cookie as JarCookie;

use super::error_map::{map_solve, map_timeout};
use super::observe::Logging;
use super::proxy::{InvalidProxy, Proxy, redact_proxy};
use super::retry::{self, backoff};
use super::{ApiError, CANCELLATION_GRACE, Endpoint, RequestId, Server, Waited};
use crate::contract::{
    ClearanceRequest, ClearanceResponse, Common, Cookie, ErrorCode, ErrorDetails,
    FromResponseRequest, HealthResponse, IndexResponse, Page, PageSource, ReadyResponse,
    SolveFields, TurnstileRequest, TurnstileResponse,
};
use crate::server::observe::Observe;
use crate::server::{queue_headers, retry_after};
use crate::solver::PageSource as SolvePage;
use crate::{Browser, Error, FetchedPage, Options, Turnstile, Widget};

/// The clamps on a request's `max_timeout`, in milliseconds.
const MIN_TIMEOUT_MS: u32 = 35_000;
const MAX_TIMEOUT_MS: u32 = 180_000;

/// The largest `page.html`, in characters.
pub(super) const HTML_LIMIT: usize = 2 << 20;

/// The `Content-Type` of `/metrics`. The exposition format is text; a scraper reads it, not a
/// JSON client.
pub(super) const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// What the solver is asked to do.
enum Input {
    Turnstile(Turnstile),
    Clearance(Url),
    FromResponse(FetchedPage),
}

/// What a solve produced.
enum Solved {
    Token(String),
    Clearance(crate::Clearance),
}

/// A request that failed validation, ready to answer. Conversion from [`ApiError`] keeps
/// validation code short, and the box keeps the error small enough to return by value.
struct Rejected(Box<ApiError>);

impl From<ApiError> for Rejected {
    fn from(error: ApiError) -> Self {
        Self(Box::new(error))
    }
}

impl IntoResponse for Rejected {
    fn into_response(self) -> Response {
        (*self.0).into_response()
    }
}

/// Answers a request refused before validation, counted in `error_total` like every other error.
fn refuse(server: &Server, rejected: Rejected) -> Response {
    (*rejected.0).into_counted(server)
}

/// Runs one attempt of the input through the browser.
async fn attempt(browser: &Browser, input: &Input, options: &Options) -> Result<Solved, Error> {
    match input {
        Input::Turnstile(turnstile) => browser
            .solve_turnstile(turnstile.clone(), options)
            .await
            .map(Solved::Token),
        Input::Clearance(url) => browser.clear(url, options).await.map(Solved::Clearance),
        Input::FromResponse(page) => browser
            .clear_fetched(page.clone(), options)
            .await
            .map(Solved::Clearance),
    }
}

/// Uniformly spread bits, for the retry pause.
fn jitter() -> u64 {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).expect("operating-system entropy for the retry pause");
    u64::from_le_bytes(bytes)
}

/// Milliseconds since the Unix epoch.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// `GET /`.
pub(crate) async fn index(State(server): State<Arc<Server>>) -> Response {
    Json(IndexResponse {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        cfsolve_version: env!("CARGO_PKG_VERSION").to_owned(),
        cf_build: server.build.latest(),
        profiles: server.profiles.infos().to_vec(),
    })
    .into_response()
}

/// `GET /health`: a constant body, so liveness depends on the process alone.
pub(crate) async fn health() -> Response {
    Json(HealthResponse {
        status: "ok".to_owned(),
    })
    .into_response()
}

/// `GET /ready`: 200 when a profile loaded, 503 otherwise, with the same body.
pub(crate) async fn ready(State(server): State<Arc<Server>>) -> Response {
    let loaded = server.profiles.infos().len();
    // The same reads `/metrics` exposes as gauges, through one function: the readiness body and
    // the scrape cannot disagree about the queue.
    let gauges = super::metrics::gauges(&server);
    let body = ReadyResponse {
        ready: loaded > 0,
        profiles_loaded: loaded,
        queue_depth: gauges.queue_depth,
        inflight: gauges.inflight,
    };
    let status = if loaded > 0 {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(body)).into_response()
}

/// `GET /metrics`: the nine series in Prometheus text exposition format.
///
/// Same port and same exemption from authentication as `/health`: a scraper carries no token.
/// The gauges are read from the gate and the cancellation count as the scrape runs; nothing
/// here is stored twice.
pub(crate) async fn metrics(State(server): State<Arc<Server>>) -> Response {
    let body = server.metrics.render(&server);
    (
        [(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static(METRICS_CONTENT_TYPE),
        )],
        body,
    )
        .into_response()
}

/// The common fields of a solve request, read once for all three endpoints.
struct Parsed<T> {
    input: T,
    solve: SolveFields,
    include_response: bool,
}

/// `POST /turnstile`.
pub(crate) async fn turnstile(State(server): State<Arc<Server>>, request: Request) -> Response {
    let request_id = request_id_of(&request);
    let body: TurnstileRequest = match read_json(request).await {
        Ok(body) => body,
        Err(rejected) => return refuse(&server, rejected),
    };
    let TurnstileRequest {
        url,
        solve,
        page_source,
        html,
        sitekey,
        action,
        cdata,
        referrer_policy,
    } = body;
    let prepared = (|| -> Result<Parsed<Input>, Rejected> {
        let url = parse_url(&url)?;
        let widget = match (&page_source, sitekey) {
            (PageSource::Blank, None) => {
                return Err(ApiError::field(
                    400,
                    ErrorCode::InvalidRequest,
                    "sitekey",
                    "`page_source: \"blank\"` renders no widget of its own; name its `sitekey`",
                )
                .into());
            }
            (_, Some(sitekey)) => Some(Widget {
                sitekey,
                action,
                cdata,
            }),
            // The page's own values are read from its container.
            (_, None) => None,
        };
        let page = match page_source {
            PageSource::Navigate => SolvePage::Navigate,
            PageSource::Html => {
                let html = html.ok_or_else(|| {
                    ApiError::field(
                        400,
                        ErrorCode::InvalidRequest,
                        "html",
                        "`page_source: \"html\"` needs the page in `html`",
                    )
                })?;
                check_html(&html)?;
                SolvePage::Html {
                    html,
                    referrer_policy,
                }
            }
            PageSource::Blank => SolvePage::Blank,
        };
        Ok(Parsed {
            input: Input::Turnstile(Turnstile { url, page, widget }),
            solve,
            // `/turnstile` has no `include_response`: it never returns a page.
            include_response: false,
        })
    })();
    solve_route(server, request_id, Endpoint::Turnstile, prepared).await
}

/// `POST /clearance`.
pub(crate) async fn clearance(State(server): State<Arc<Server>>, request: Request) -> Response {
    let request_id = request_id_of(&request);
    let body: ClearanceRequest = match read_json(request).await {
        Ok(body) => body,
        Err(rejected) => return refuse(&server, rejected),
    };
    let ClearanceRequest {
        url,
        solve,
        include_response,
    } = body;
    let prepared = parse_url(&url).map(|url| Parsed {
        input: Input::Clearance(url),
        solve,
        include_response,
    });
    solve_route(server, request_id, Endpoint::Clearance, prepared).await
}

/// `POST /clearance/from-response`.
pub(crate) async fn from_response(State(server): State<Arc<Server>>, request: Request) -> Response {
    let request_id = request_id_of(&request);
    let body: FromResponseRequest = match read_json(request).await {
        Ok(body) => body,
        Err(rejected) => return refuse(&server, rejected),
    };
    let FromResponseRequest {
        url,
        html,
        set_cookies,
        status,
        referrer_policy,
        solve,
        include_response,
    } = body;
    // `set_cookies` is required: the key must be present, though it may be empty. Without it
    // the returned cookies would lack the ones the caller's navigation set.
    let prepared = (|| -> Result<Parsed<Input>, Rejected> {
        // `set_cookies` is required: the key must be present, though it may be empty. Without
        // it the returned cookies would lack the ones the caller's navigation set.
        let set_cookies = set_cookies.ok_or_else(|| {
            ApiError::field(
                400,
                ErrorCode::MissingSetCookies,
                "set_cookies",
                "`set_cookies` is required: every `Set-Cookie` of the response and its redirects, or `[]`",
            )
        })?;
        check_html(&html)?;
        let status = Status::from_u16(status.unwrap_or(403)).map_err(|_| {
            ApiError::field(
                400,
                ErrorCode::InvalidRequest,
                "status",
                "`status` is not an HTTP status code",
            )
        })?;
        Ok(Parsed {
            input: Input::FromResponse(FetchedPage {
                url: parse_url(&url)?,
                status,
                html,
                referrer_policy,
                set_cookies,
            }),
            solve,
            include_response,
        })
    })();
    solve_route(server, request_id, Endpoint::FromResponse, prepared).await
}

/// Reads a request body as JSON, with the rejections the contract names. `deny_unknown_fields`
/// on the contract types makes a misspelled field an error rather than a silently ignored one.
async fn read_json<T: serde::de::DeserializeOwned>(request: Request) -> Result<T, Rejected> {
    let request_id = request_id_of(&request);
    // `Json` reads the body through `Bytes`, which the body limit applies to.
    match Json::<T>::from_request(request, &()).await {
        Ok(Json(value)) => Ok(value),
        Err(rejection) => {
            let text = rejection.body_text();
            let status = rejection.status();
            let mut details = ErrorDetails::default();
            let mut error = if status == StatusCode::PAYLOAD_TOO_LARGE {
                details.field = Some("body".to_owned());
                ApiError {
                    details,
                    ..ApiError::field(
                        413,
                        ErrorCode::PayloadTooLarge,
                        "body",
                        "the request body exceeds 4 MiB; send the response body as received, not base64 or a HAR",
                    )
                }
            } else if status == StatusCode::UNSUPPORTED_MEDIA_TYPE {
                ApiError::new(
                    400,
                    ErrorCode::InvalidRequest,
                    "the body must be `application/json`",
                )
            } else {
                // serde's own account names the type and position; the contract's `field`
                // is for the field semantics checked below, which know the field.
                ApiError::new(
                    400,
                    ErrorCode::InvalidRequest,
                    format!("the body is not a valid request: {text}"),
                )
            };
            error.details.request_id = request_id;
            Err(Rejected(Box::new(error)))
        }
    }
}

/// The request id from the request's extensions.
fn request_id_of(request: &Request) -> String {
    request
        .extensions()
        .get::<RequestId>()
        .map_or_else(super::logging::new_request_id, |id| id.0.clone())
}

/// Parses the `url` field.
fn parse_url(text: &str) -> Result<Url, Rejected> {
    Url::parse(text).map_err(|_| {
        ApiError::field(
            400,
            ErrorCode::InvalidRequest,
            "url",
            "`url` is not an absolute URL",
        )
        .into()
    })
}

/// An empty `html` is refused before it reaches the solver.
fn check_html(html: &str) -> Result<(), Rejected> {
    if html.is_empty() {
        return Err(
            ApiError::field(400, ErrorCode::InvalidRequest, "html", "`html` is empty").into(),
        );
    }
    Ok(())
}

/// Validates the common fields, in the contract's order: proxy, then profile.
fn validate_common(
    solve: &SolveFields,
    server: &Server,
) -> Result<(Proxy, Arc<Browser>, Arc<str>), Box<ApiError>> {
    // 5. `proxy_required`, then `invalid_proxy`. The refusal names what was wrong without
    // echoing the proxy, which may carry credentials; only its redacted form is quoted.
    let Some(proxy_text) = solve
        .proxy
        .as_deref()
        .map(str::trim)
        .filter(|proxy| !proxy.is_empty())
    else {
        return Err(Box::new(ApiError::field(
            400,
            ErrorCode::ProxyRequired,
            "proxy",
            "`proxy` is required; send `direct` for a direct connection",
        )));
    };
    let proxy = Proxy::parse(proxy_text).map_err(|reason: InvalidProxy| {
        let redacted = redact_proxy(proxy_text);
        Box::new(ApiError::field(
            400,
            ErrorCode::InvalidProxy,
            "proxy",
            format!("`proxy` {redacted:?} is refused: {reason}"),
        ))
    })?;
    // Then `unknown_profile`.
    let (name, browser) = server.profiles.resolve(solve.profile.as_deref()).map_err(
        |available| {
            let mut error = ApiError::new(
                400,
                ErrorCode::UnknownProfile,
                format!(
                    "`profile` {:?} is not built in; see `details.available_profiles` or `GET /`",
                    solve.profile.as_deref().unwrap_or_default()
                ),
            );
            error.details.field = Some("profile".to_owned());
            error.details.available_profiles = Some(available);
            error.details.proxy_host = Some(proxy.key().to_owned());
            Box::new(error)
        },
    )?;
    Ok((proxy, browser, name.clone()))
}

/// The solve budget: the request's `max_timeout`, clamped, else the configured default.
fn budget(solve: &SolveFields, default: Duration) -> Duration {
    // `0` means the default too, as `null` does: the contract's ways to omit the budget.
    solve
        .max_timeout
        .filter(|ms| *ms > 0)
        .map(|ms| Duration::from_millis(u64::from(ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS))))
        .unwrap_or(default)
}

/// Validate, admit, solve with retry, and answer. The queue headers go on every response
/// after admission, success or failure.
async fn solve_route(
    server: Arc<Server>,
    request_id: String,
    endpoint: Endpoint,
    prepared: Result<Parsed<Input>, Rejected>,
) -> Response {
    let error = |mut api: ApiError| {
        api.details.request_id = request_id.clone();
        api
    };
    // 4. Field semantics of the endpoint, then 5. of the common fields.
    let common = match prepared {
        Ok(common) => common,
        Err(rejected) => return (*rejected.0).into_counted(&server),
    };
    let (proxy, browser, profile) = match validate_common(&common.solve, &server) {
        Ok(resolved) => resolved,
        Err(api) => return error(*api).into_counted(&server),
    };
    let Parsed {
        input,
        include_response,
        solve,
    } = common;
    // `debug` asks for a capability of this deployment, not for a field value: with no directory
    // configured the request is refused rather than served with nothing written, since a caller
    // that asked for artifacts and got none would debug the wrong thing.
    if solve.debug && server.config.debug_artifacts_dir.is_none() {
        return error(ApiError::field(
            400,
            ErrorCode::InvalidRequest,
            "debug",
            "`debug: true` needs this server's `DEBUG_ARTIFACTS_DIR`; none is configured",
        ))
        .into_counted(&server);
    }
    let budget = budget(&solve, server.config.solve_timeout);
    tracing::info!(
        request_id = %request_id,
        kind = endpoint.as_str(),
        profile = %profile,
        proxy_host = %proxy.key(),
        "queued"
    );

    // 6. and 7. The queue, then the wait for a slot.
    let admission = match server.gate.acquire(proxy.key()).await {
        Ok(admission) => admission,
        Err(reject) => {
            let api = admission_error(&reject, &server);
            let mut response = error(api.clone()).into_counted(&server);
            if let Some(seconds) = api.retry_after(server.gate.concurrency(), server.mean.ms()) {
                retry_after(&mut response, seconds);
            }
            return response;
        }
    };
    let waited: Waited = admission.waited();
    // The debug sink is built after admission, so a refused request creates no directory; the
    // artifacts themselves appear only when the solver writes its first one.
    let sink: Option<Arc<dyn crate::Sink>> = match (&server.config.debug_artifacts_dir, solve.debug)
    {
        (Some(root), true) => Some(Arc::new(super::artifacts::Artifacts::new(
            root.clone(),
            &request_id,
            server.config.debug_artifacts_keep,
        ))),
        _ => None,
    };
    let mut response = run(
        &server,
        browser.clone(),
        &profile,
        &proxy,
        &input,
        endpoint,
        budget,
        request_id,
        waited,
        include_response,
        sink,
    )
    .await;
    queue_headers(&mut response, waited);
    drop(admission);
    response
}

/// The queue refusal as an error.
fn admission_error(reject: &super::Reject, server: &Server) -> ApiError {
    let depth = server.gate.queue_depth();
    match reject {
        super::Reject::QueueFull => ApiError::new(
            429,
            ErrorCode::QueueFull,
            "the queue is full; nothing was started",
        )
        .with_queue(depth, None),
        super::Reject::QueueTimeout { waited_ms } => ApiError::new(
            503,
            ErrorCode::QueueTimeout,
            "the wait for a slot exceeded the queue budget; nothing was started",
        )
        .with_queue(depth, Some(*waited_ms)),
        super::Reject::ShuttingDown => ApiError::new(
            503,
            ErrorCode::ShuttingDown,
            "the server is shutting down; nothing was started",
        )
        .with_queue(depth, None),
    }
}

/// One request's solve, under its admission: up to two attempts within the budget, then the
/// answer.
#[allow(clippy::too_many_arguments)]
async fn run(
    server: &Arc<Server>,
    browser: Arc<Browser>,
    profile: &str,
    proxy: &Proxy,
    input: &Input,
    endpoint: Endpoint,
    budget: Duration,
    request_id: String,
    waited: Waited,
    include_response: bool,
    sink: Option<Arc<dyn crate::Sink>>,
) -> Response {
    let started_at = now_ms();
    let started = Instant::now();
    let observe = Arc::new(Logging {
        request_id: request_id.clone(),
        observe: Observe::new(),
        build: Some(Arc::clone(&server.build)),
    });
    let options = Options {
        proxy: (proxy.key() != "direct").then(|| proxy.raw().to_owned()),
        sink,
        observe: Some(observe.clone()),
        ..Options::default()
    };

    let mut attempts: u8 = 0;
    let outcome: Result<Solved, Outcome> = loop {
        attempts += 1;
        let remaining = budget.saturating_sub(started.elapsed());
        match tokio::time::timeout(remaining, attempt(&browser, input, &options)).await {
            Ok(Ok(solved)) => {
                // The build this solve read is the reference the next program-analysis failure is
                // compared against, so a challenge that changed its build is told apart from this
                // library's own analysis giving up.
                if let Some(build) = observe.observe.build() {
                    server.build.record_success(&build);
                }
                break Ok(solved);
            }
            Ok(Err(error)) => {
                let remaining = budget.saturating_sub(started.elapsed());
                if attempts < 2 && retry::should_retry(&error, remaining) {
                    server.metrics.retry(&error);
                    tracing::warn!(
                        request_id = %request_id,
                        kind = endpoint.as_str(),
                        attempts,
                        error_chain = %format!("{error:#}"),
                        "retrying"
                    );
                    tokio::time::sleep(backoff(jitter())).await;
                    continue;
                }
                break Err(Outcome::Failed(error));
            }
            Err(_elapsed) => break Err(Outcome::TimedOut),
        }
    };
    let elapsed = started.elapsed();
    let duration_ms = elapsed.as_millis() as u64;
    server.mean.record(duration_ms);
    // One solve, one `solve_total` line and one observation in its histogram — whatever the
    // outcome. Validation and admission refusals never reach here and are only errors.
    server.metrics.solve(
        endpoint,
        if outcome.is_ok() {
            super::metrics::Outcome::Ok
        } else {
            super::metrics::Outcome::Error
        },
        elapsed,
    );
    let common = Common {
        profile: profile.to_owned(),
        user_agent: browser.user_agent().to_owned(),
        proxy_host: proxy.key().to_owned(),
        attempts,
        started_at,
        finished_at: now_ms(),
        duration_ms: duration_ms as i64,
        queue_wait_ms: waited.ms,
        max_timeout_applied: budget.as_millis() as u32,
    };

    match outcome {
        Ok(Solved::Token(token)) => {
            info_summary(&request_id, endpoint, &common, "200", "");
            Json(TurnstileResponse { token, common }).into_response()
        }
        Ok(Solved::Clearance(clearance)) => {
            info_summary(&request_id, endpoint, &common, "200", "");
            let (cookies, cookie_header) = cookies_of(&clearance.cookies);
            Json(ClearanceResponse {
                cf_clearance: clearance.clearance,
                cookies,
                cookie_header,
                page: include_response.then(|| page_of(&clearance.page)),
                common,
            })
            .into_response()
        }
        Err(Outcome::Failed(error)) => {
            // An analysis failure is only the challenge changing when the build this solve read is
            // not the one the last successful solve read; otherwise it is the service's own to
            // retry.
            let error = classify_failure(error, server, observe.observe.build().as_deref());
            let mut api = map_solve(&error, endpoint, attempts, proxy.key());
            api.details.page = stopped_page(&error, include_response);
            api.details.request_id = request_id.clone();
            api.details.queue_depth = Some(server.gate.queue_depth());
            warn_failure(&request_id, endpoint, &common, &api, &format!("{error:#}"));
            api.into_counted(server)
        }
        Err(Outcome::TimedOut) => {
            // The future is dropped, so there is no error to ask; the observer knows the stage.
            let stage = observe.observe.last_stage();
            let mut api = map_timeout(stage, endpoint, attempts);
            api.details.request_id = request_id.clone();
            api.details.proxy_host = Some(proxy.key().to_owned());
            // Hold the slot a moment: the deobfuscation thread the dropped solve leaves
            // behind cannot be stopped, and still holds its memory.
            server
                .cancelled
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tokio::time::sleep(CANCELLATION_GRACE).await;
            server
                .cancelled
                .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            warn_failure(&request_id, endpoint, &common, &api, "timed out");
            api.into_counted(server)
        }
    }
}

enum Outcome {
    Failed(Error),
    TimedOut,
}

/// Turns a program-analysis failure into `unsupported_challenge` when the build says the challenge
/// changed. Everything else is returned unchanged: the map names the code.
pub(super) fn classify_failure(error: Error, server: &Server, observed: Option<&str>) -> Error {
    match error {
        Error::Analysis(inner) if server.build.changed(observed) => Error::Unsupported(inner),
        error => error,
    }
}

/// The one summary line of a successful solve.
fn info_summary(request_id: &str, endpoint: Endpoint, common: &Common, status: &str, code: &str) {
    tracing::info!(
        request_id,
        kind = endpoint.as_str(),
        profile = %common.profile,
        proxy_host = %common.proxy_host,
        status,
        duration_ms = common.duration_ms,
        queue_wait_ms = common.queue_wait_ms,
        attempts = common.attempts,
        code,
        "solved"
    );
}

/// The summary line of a failed solve, with the library's error chain. Credentials never
/// appear in it: the chain holds the solver's own messages, and the proxy was redacted before.
fn warn_failure(
    request_id: &str,
    endpoint: Endpoint,
    common: &Common,
    api: &ApiError,
    error_chain: &str,
) {
    if api.status >= 500 {
        tracing::error!(
            request_id,
            kind = endpoint.as_str(),
            profile = %common.profile,
            proxy_host = %common.proxy_host,
            status = api.status,
            duration_ms = common.duration_ms,
            queue_wait_ms = common.queue_wait_ms,
            attempts = common.attempts,
            code = api.code.as_str(),
            error_chain,
            "failed"
        );
        return;
    }
    tracing::warn!(
        request_id,
        kind = endpoint.as_str(),
        profile = %common.profile,
        proxy_host = %common.proxy_host,
        status = api.status,
        duration_ms = common.duration_ms,
        queue_wait_ms = common.queue_wait_ms,
        attempts = common.attempts,
        code = api.code.as_str(),
        error_chain,
        "failed"
    );
}

/// The page the solve stopped on, for `details.page`: only when the caller asked for it with
/// `include_response`, since it can be 2 MiB and a caller who wanted a clearance has no use for
/// the site's error page. Only the failures whose page was the problem carry one.
fn stopped_page(error: &Error, include_response: bool) -> Option<Page> {
    if !include_response {
        return None;
    }
    error.page().map(page_of)
}

/// A page as the contract returns it, cut at the character limit: the cleared page on success,
/// or the page a solve stopped on for `details.page`.
fn page_of(document: &crate::PageDocument) -> Page {
    let html_bytes = document.html.len() as u64;
    let truncated = document.html.chars().count() > HTML_LIMIT;
    let html = match document.html.char_indices().nth(HTML_LIMIT) {
        Some((at, _)) => document.html[..at].to_owned(),
        None => document.html.clone(),
    };
    Page {
        url: document.url.to_string(),
        status: document.status.as_u16(),
        html,
        truncated,
        html_bytes: truncated.then_some(html_bytes),
    }
}

/// The cookies the browser would send, as the contract lists them, and the `Cookie` header.
fn cookies_of(jar: &[JarCookie<'static>]) -> (Vec<Cookie>, String) {
    let cookies: Vec<Cookie> = jar
        .iter()
        .map(|cookie| Cookie {
            name: cookie.name().to_owned(),
            value: cookie.value().to_owned(),
            domain: cookie.domain().map(str::to_owned),
            path: cookie.path().map(str::to_owned),
            expires: cookie
                .expires()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map(|since| since.as_millis() as i64),
            http_only: cookie.http_only(),
            secure: cookie.secure(),
        })
        .collect();
    let header = cookies
        .iter()
        .map(|cookie| format!("{}={}", cookie.name, cookie.value))
        .collect::<Vec<_>>()
        .join("; ");
    (cookies, header)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page over the limit is cut at a character boundary and marked; one under it is whole.
    #[test]
    fn pages_are_cut_at_character_boundaries() {
        let whole = document("<p>short</p>");
        let page = page_of(&whole);
        assert!(!page.truncated);
        assert_eq!(page.html_bytes, None);
        assert_eq!(page.html, "<p>short</p>");

        // Every character is three bytes, so the byte length is three times the character count.
        let big: String = "字".repeat(HTML_LIMIT + 5);
        let document = document_owned(big.clone());
        let page = page_of(&document);
        assert!(page.truncated);
        assert_eq!(page.html.chars().count(), HTML_LIMIT);
        assert_eq!(
            page.html_bytes,
            Some(((HTML_LIMIT + 5) * 3) as u64),
            "five three-byte characters over"
        );
        assert!(page.html.ends_with('字'), "cut on a boundary");
        // Exactly at the limit is not truncated.
        let exact = document_owned("a".repeat(HTML_LIMIT));
        let page = page_of(&exact);
        assert!(!page.truncated);
    }

    fn document(html: &str) -> crate::PageDocument {
        document_owned(html.to_owned())
    }

    fn document_owned(html: String) -> crate::PageDocument {
        crate::PageDocument::new(
            Url::parse("https://example.com/").unwrap(),
            Status::OK,
            html,
            None,
        )
    }

    fn stopped_at(status: Status, html: &str) -> crate::PageDocument {
        crate::PageDocument::new(
            Url::parse("https://example.com/").unwrap(),
            status,
            html.to_owned(),
            None,
        )
    }

    /// The page the solve stopped on reaches the caller as `details.page` — address, status and
    /// content included — only when the caller asked for it, and only when that page was the
    /// problem.
    #[test]
    fn the_stopped_page_is_returned_only_when_asked_for() {
        let stopped = Error::Blocked {
            status: Status::FORBIDDEN,
            page: Box::new(stopped_at(Status::FORBIDDEN, "<h1>403</h1>")),
        };
        let mut asked = map_solve(&stopped, Endpoint::Clearance, 1, "direct");
        asked.details.page = stopped_page(&stopped, true);
        let details = serde_json::to_value(&asked.details).unwrap();
        assert_eq!(details["page"]["url"], "https://example.com/");
        assert_eq!(details["page"]["status"], 403);
        assert_eq!(details["page"]["html"], "<h1>403</h1>");
        assert_eq!(details["page"].get("truncated"), None, "under the limit");

        let mut not_asked = map_solve(&stopped, Endpoint::Clearance, 1, "direct");
        not_asked.details.page = stopped_page(&stopped, false);
        let details = serde_json::to_value(&not_asked.details).unwrap();
        assert_eq!(details.get("page"), None, "not asked for, not sent");

        let unsupported = Error::Unsupported(anyhow::anyhow!("no orchestrator path"));
        assert!(stopped_page(&unsupported, true).is_none());
    }

    /// The budget applies the request's clamped value, else the default.
    #[test]
    fn budgets_are_clamped() {
        let default = Duration::from_millis(60_000);
        let mut solve = SolveFields::default();
        assert_eq!(budget(&solve, default), default);
        for (ms, expected) in [
            (0u32, 60_000u128),
            (1_000, 35_000),
            (90_000, 90_000),
            (999_999, 180_000),
        ] {
            solve.max_timeout = Some(ms);
            assert_eq!(budget(&solve, default).as_millis(), expected, "{ms}");
        }
        solve.max_timeout = None;
        assert_eq!(budget(&solve, default), default);
    }

    /// The common fields validate in order: the proxy first, then the profile.
    #[test]
    fn the_common_fields_validate_in_order() {
        let server = Server::new(
            super::super::Config {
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
            },
            crate::server::Profiles::load(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles"),
                "safari-26-ios",
            )
            .unwrap(),
        );
        let mut solve = SolveFields {
            proxy: Some(String::new()),
            ..SolveFields::default()
        };
        let error = *validate_common(&solve, &server).err().unwrap();
        assert_eq!(error.code, ErrorCode::ProxyRequired);
        assert_eq!(error.details.field.as_deref(), Some("proxy"));
        solve.proxy = Some("ftp://user:pass@h:1".into());
        let error = *validate_common(&solve, &server).err().unwrap();
        assert_eq!(error.code, ErrorCode::InvalidProxy);
        assert!(
            !error.message.contains("secret"),
            "no credentials in the message"
        );
        solve.proxy = Some("direct".into());
        solve.profile = Some("no-such-profile".into());
        let error = *validate_common(&solve, &server).err().unwrap();
        assert_eq!(error.code, ErrorCode::UnknownProfile);
        assert_eq!(
            error.details.available_profiles,
            Some(
                ["chrome-149-linux", "chrome-158-windows", "safari-26-ios"]
                    .map(String::from)
                    .to_vec()
            )
        );
        solve.profile = None;
        let (proxy, _, name) = validate_common(&solve, &server).unwrap();
        assert_eq!(proxy.key(), "direct");
        assert_eq!(&*name, "safari-26-ios");
    }
}
