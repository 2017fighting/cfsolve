//! The API contract: the request and response bodies of every endpoint, and the OpenAPI
//! document generated from them.
//!
//! The server, the acceptance harness, and `examples/check_api_docs.rs` share these types, so
//! the implementation, the harness's assertions, and `docs/api/` cannot drift apart. Field
//! names are snake_case; HTTP header names keep their conventional case.

mod error_code;
mod openapi;

pub use error_code::ErrorCode;
pub use openapi::{API_VERSION, openapi};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Fields every successful solve response carries, whichever endpoint produced it.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Common {
    /// The profile that solved, as `GET /` lists it.
    pub profile: String,
    /// The `User-Agent` this solve sent. Later requests must send this exact value.
    pub user_agent: String,
    /// The proxy without credentials, as `scheme://host:port`, or `direct`.
    pub proxy_host: String,
    /// How many solves this request started: 1, or 2 after one internal retry.
    pub attempts: u8,
    /// When the solve got its slot, in milliseconds since the Unix epoch.
    pub started_at: i64,
    /// When the solve ended, in milliseconds since the Unix epoch.
    pub finished_at: i64,
    /// `finished_at - started_at`.
    pub duration_ms: i64,
    /// From joining the queue to getting the slot, including the wait for the proxy lock.
    pub queue_wait_ms: u64,
    /// The solve budget that applied, after clamping.
    pub max_timeout_applied: u32,
}

/// A successful `POST /turnstile`: the token and the common fields.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct TurnstileResponse {
    /// The Turnstile token. Submit it with the site's form as is.
    pub token: String,
    #[serde(flatten)]
    pub common: Common,
}

/// A cookie as the browser would send it to the cleared page.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// The `Domain` attribute without its leading dot. `null` for a host-only cookie, which
    /// is valid for that exact host only.
    pub domain: Option<String>,
    /// The `Path` attribute. `null` leaves the browser's default derivation.
    pub path: Option<String>,
    /// When the cookie expires, in milliseconds since the Unix epoch. `null` for a session
    /// cookie.
    pub expires: Option<i64>,
    pub http_only: bool,
    pub secure: bool,
}

/// The cleared page: the site's response to the clearance form.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Page {
    /// The address the form's response ended at, after redirects.
    pub url: String,
    /// The site's status code. It can be 4xx or 5xx.
    pub status: u16,
    /// The response's HTML, cut at 2 MiB of characters when longer.
    pub html: String,
    /// Present, and `true`, only when `html` was cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Present only when `html` was cut: the size of the whole HTML in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_bytes: Option<u64>,
}

/// A successful `POST /clearance`: the clearance and the common fields.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ClearanceResponse {
    /// The `cf_clearance` cookie's value. It is also one of `cookies`.
    pub cf_clearance: String,
    /// Every cookie the browser would send to the cleared page.
    pub cookies: Vec<Cookie>,
    /// `cookies` as one `Cookie` header value: `name=value; name=value`.
    pub cookie_header: String,
    /// Present only when the request asked for it with `include_response`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
    #[serde(flatten)]
    pub common: Common,
}

/// A successful `POST /clearance/from-response`, which includes the page unless asked not to.
pub type FromResponseResponse = ClearanceResponse;

/// The response of `GET /`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct IndexResponse {
    /// The server's build version.
    pub version: String,
    /// The solver library's version.
    pub cfsolve_version: String,
    /// The api.js build this replica saw most recently. `null` until a solve loads it.
    pub cf_build: Option<String>,
    /// The built-in profiles that loaded at startup, by name.
    pub profiles: Vec<Profile>,
}

/// One built-in profile, as `GET /` lists it.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Profile {
    /// The name to pass as `profile`.
    pub name: String,
    /// The `User-Agent` every solve with this profile sends.
    pub user_agent: String,
    /// `windows`, `linux`, `macos`, `android`, or `ios`.
    pub platform: String,
}

/// The response of `GET /health`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct HealthResponse {
    /// Always `ok`: the process answers.
    pub status: String,
}

/// The response of `GET /ready`, with status 200 when `ready` and 503 otherwise.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ReadyResponse {
    /// Whether any profile loaded at startup.
    pub ready: bool,
    /// How many built-in profiles loaded at startup.
    pub profiles_loaded: usize,
    /// Requests waiting for a slot, not counting those solving.
    pub queue_depth: usize,
    /// Requests holding a slot. Cancelled solves finishing in the background are not counted.
    pub inflight: usize,
}

/// The body of every error response.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ErrorResponse {
    pub error: ErrorBody,
}

/// The `error` object of an [`ErrorResponse`].
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ErrorBody {
    /// A code from the closed set in `docs/api/errors-and-backpressure.md`.
    pub code: ErrorCode,
    /// For a person. Never credentials, tokens, or page content.
    pub message: String,
    /// Whether sending this request again unchanged can succeed.
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<ErrorDetails>,
}

/// Structured facts about an error, so callers need not parse `message`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct ErrorDetails {
    /// The response the solve stopped on, when the page itself was the failure and the caller
    /// asked for it with `include_response`: present on `not_a_challenge_page`, so a `/clearance`
    /// caller who only wanted the page need not fetch it again. On `/clearance/from-response` it
    /// is the `html` the caller sent. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
    /// Same as the `X-Request-Id` header.
    pub request_id: String,
    /// The one retry instruction to read: resend the same request, fetch new input first, or
    /// do neither.
    pub retry_with: RetryWith,
    /// How many solves started. Absent when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<u8>,
    /// The stage the solve had reached. Absent when no POST was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The site's status code, when a page was the problem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_status: Option<u16>,
    /// The request field at fault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The profiles this replica offers, when the named one is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_profiles: Option<Vec<String>>,
    /// The proxy without credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_host: Option<String>,
    /// The queue's depth when the request was refused or gave up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_depth: Option<usize>,
    /// How long the request waited for a slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_ms: Option<u64>,
}

/// What a caller should send after an error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RetryWith {
    /// Do not retry. The default when a response carries no error.
    #[default]
    None,
    /// The same request may succeed.
    SameRequest,
    /// Fetch a new challenge page first; this one is spent.
    RefetchInput,
}

/// Where `POST /turnstile` gets the page the widget is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageSource {
    /// The service navigates to `url`.
    #[default]
    Navigate,
    /// The request supplies the page in `html`.
    Html,
    /// A blank page at `url`, which needs a `sitekey`.
    Blank,
}

/// The common input fields of the three solve endpoints.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SolveFields {
    /// An `http://`, `https://`, `socks5://`, or `socks5h://` proxy with a port, or `direct`.
    /// Required; there is no default proxy. Absent, `null`, or empty answers `proxy_required`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// A profile name from `GET /`. The default profile when omitted.
    pub profile: Option<String>,
    /// The solve's budget in milliseconds, from the slot. Clamped to 35000–180000.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub max_timeout: Option<u32>,
    /// Whether to write this solve's artifacts to `DEBUG_ARTIFACTS_DIR`, for local debugging.
    /// The deployment must have set that directory: `true` without it answers `400
    /// invalid_request` rather than being ignored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub debug: bool,
}

/// Whether an optional number is absent, `null`, or `0`, which all mean the default.
fn is_zero(value: &Option<u32>) -> bool {
    matches!(value, None | Some(0))
}

/// The body of `POST /turnstile`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TurnstileRequest {
    /// The page the widget is on.
    pub url: String,
    #[serde(flatten)]
    pub solve: SolveFields,
    #[serde(default)]
    pub page_source: PageSource,
    /// The page's HTML, required with `page_source: "html"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// The widget's sitekey. Required with `page_source: "blank"`; otherwise the page's first
    /// `.cf-turnstile` container is solved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sitekey: Option<String>,
    /// The Turnstile `action`. Defaults to the container's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// The Turnstile `cdata`. Defaults to the container's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cdata: Option<String>,
    /// The response's `Referrer-Policy` header, with `page_source: "html"` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_policy: Option<String>,
}

/// The body of `POST /clearance`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClearanceRequest {
    /// The page to navigate to.
    pub url: String,
    #[serde(flatten)]
    pub solve: SolveFields,
    /// Whether to include the cleared page.
    #[serde(default)]
    pub include_response: bool,
}

/// The body of `POST /clearance/from-response`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FromResponseRequest {
    /// The address the caller's request ended at.
    pub url: String,
    /// The challenge page's response body, as received.
    pub html: String,
    /// Every `Set-Cookie` header of that response and its redirects. Required, though it may
    /// be empty: absent or `null` answers `missing_set_cookies`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_cookies: Option<Vec<String>>,
    /// The response's status code. Defaults to 403. Only read when `html` is not a challenge
    /// page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// The response's `Referrer-Policy` header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_policy: Option<String>,
    #[serde(flatten)]
    pub solve: SolveFields,
    /// Whether to include the cleared page. Defaults to `true` on this endpoint.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub include_response: bool,
}

/// Whether a boolean is `true`, the default of `include_response` where it is not omitted.
fn is_true(value: &bool) -> bool {
    *value
}

fn yes() -> bool {
    true
}
