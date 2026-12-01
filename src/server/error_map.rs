//! Maps a failure to the contract's error: a code from the closed set, an HTTP status, and
//! whether the same request may be sent again.
//!
//! `retryable` depends on the endpoint as well as the code. `/clearance/from-response` consumes
//! its input: the challenge page it is given expires, and its last step submits a form to the
//! site. So once a solve started there, every error says `retry_with: refetch_input` and
//! `retryable: false`, whatever the code. `details.retry_with` is the one instruction a caller
//! must read; the status class says nothing (502 holds both `upstream_unreachable`, to resend,
//! and `clearance_submit_unknown`, never to).

use crate::Error;
use crate::contract::{ErrorCode, ErrorDetails, RetryWith};
#[cfg(test)]
use crate::error::AtStageExt;

/// Which endpoint a solve was for. Decides how its errors are retried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Turnstile,
    Clearance,
    FromResponse,
}

impl Endpoint {
    /// The name logs carry.
    #[must_use]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Turnstile => "turnstile",
            Self::Clearance => "clearance",
            Self::FromResponse => "from_response",
        }
    }
}

/// An error ready to send.
#[derive(Clone, Debug)]
pub struct ApiError {
    pub(crate) status: u16,
    pub(crate) code: ErrorCode,
    pub(crate) message: String,
    pub(crate) retryable: bool,
    pub(crate) retry_with: RetryWith,
    pub(crate) details: ErrorDetails,
}

impl ApiError {
    /// An error with no details but the retry instruction. The caller sets `request_id`.
    pub(crate) fn new(status: u16, code: ErrorCode, message: impl Into<String>) -> Self {
        let retryable = status_is_retryable(code);
        Self {
            status,
            code,
            message: message.into(),
            retryable,
            retry_with: if retryable {
                RetryWith::SameRequest
            } else {
                RetryWith::None
            },
            details: ErrorDetails {
                retry_with: if retryable {
                    RetryWith::SameRequest
                } else {
                    RetryWith::None
                },
                ..ErrorDetails::default()
            },
        }
    }

    /// A field semantic error, which names the field at fault.
    pub(crate) fn field(
        status: u16,
        code: ErrorCode,
        field: &str,
        message: impl Into<String>,
    ) -> Self {
        let mut error = Self::new(status, code, message);
        error.details.field = Some(field.to_owned());
        error
    }

    /// Adds the queue facts, for refusals at admission.
    #[must_use]
    pub(crate) fn with_queue(mut self, depth: usize, waited_ms: Option<u64>) -> Self {
        self.details.queue_depth = Some(depth);
        self.details.waited_ms = waited_ms;
        self
    }

    /// Notes how many solves started.
    #[must_use]
    pub(crate) fn with_attempts(mut self, attempts: u8) -> Self {
        self.details.attempts = Some(attempts);
        self
    }
}

/// Whether the code is retryable on the endpoints whose input is not consumed.
///
/// `internal_error` is here for one reason: a program-analysis failure whose build says the
/// challenge did not change is the library giving up on a response a retry may read, not the
/// caller's input being wrong (`src/server/retry.rs` retries it once before answering).
fn status_is_retryable(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::InternalError
            | ErrorCode::QueueFull
            | ErrorCode::QueueTimeout
            | ErrorCode::ShuttingDown
            | ErrorCode::UpstreamUnreachable
            | ErrorCode::CloudflareRejected
            | ErrorCode::SolveTimeout
    )
}

/// Whether the error can be retried with the same request on `endpoint`, and how.
#[must_use]
pub(crate) fn retry_with(code: ErrorCode, endpoint: Option<Endpoint>) -> (bool, RetryWith) {
    let retryable = status_is_retryable(code);
    let consumed = endpoint == Some(Endpoint::FromResponse);
    match (retryable, consumed) {
        (true, true) => (false, RetryWith::RefetchInput),
        (true, false) => (true, RetryWith::SameRequest),
        (false, _) => (false, RetryWith::None),
    }
}

/// Maps a solve's failure. `stage` is the last stage the solve reported, from
/// [`Error::stage`](crate::Error::stage) or, after a timeout, from the observer. Once it is
/// `Clearance` the form may have reached the site, so the code is `clearance_submit_unknown`
/// and nothing is retried, whatever the failure was.
///
/// `attempts` is how many solves started. `proxy_host` is the redacted proxy, present since
/// validation passed.
pub(crate) fn map_solve(
    error: &Error,
    endpoint: Endpoint,
    attempts: u8,
    proxy_host: &str,
) -> ApiError {
    let stage = error.stage();
    let mut api = solve_error(error);
    api.details.attempts = Some(attempts);
    api.details.proxy_host = Some(proxy_host.to_owned());
    api.details.stage = stage.map(|stage| stage_name(stage).to_owned());
    // A refusal at `Clearance` is Cloudflare answering the clearance form itself: the outcome
    // is known, so it stays `cloudflare_rejected`, with the stage for its low retry value.
    if stage == Some(crate::Stage::Clearance) && !matches!(error, Error::Rejected { .. }) {
        // The report of the widget's completion was sent; the form submission that follows it
        // may have reached the site, and this failure says nothing about whether it landed.
        // Nothing here may be retried.
        return ApiError::new(
            502,
            ErrorCode::ClearanceSubmitUnknown,
            "the solve failed after reporting the widget's completion; the clearance form \
             may have reached the site",
        )
        .with_attempts(attempts)
        .with_proxy(proxy_host)
        .with_stage();
    }
    let (retryable, retry_with) = retry_with(api.code, Some(endpoint));
    api.retryable = retryable;
    api.retry_with = retry_with;
    api.details.retry_with = retry_with;
    api
}

/// Maps a timeout. `stage` is the last one the observer saw, `None` before any POST.
pub(crate) fn map_timeout(
    stage: Option<crate::Stage>,
    endpoint: Endpoint,
    attempts: u8,
) -> ApiError {
    match stage {
        Some(crate::Stage::Clearance) => ApiError::new(
            502,
            ErrorCode::ClearanceSubmitUnknown,
            "the solve timed out after reporting the widget's completion; the clearance form \
             may have reached the site",
        )
        .with_attempts(attempts)
        .with_stage(),
        _ => {
            let mut api = ApiError::new(
                504,
                ErrorCode::SolveTimeout,
                "the solve exceeded its time budget before the clearance form was submitted",
            )
            .with_attempts(attempts);
            api.details.stage = stage.map(stage_name).map(str::to_owned);
            let (retryable, retry_with) = retry_with(api.code, Some(endpoint));
            api.retryable = retryable;
            api.retry_with = retry_with;
            api.details.retry_with = retry_with;
            api
        }
    }
}

impl ApiError {
    /// Sets the stage to clearance.
    #[must_use]
    pub(crate) fn with_stage(mut self) -> Self {
        self.details.stage = Some(stage_name(crate::Stage::Clearance).to_owned());
        self
    }

    /// Notes the proxy.
    #[must_use]
    pub(crate) fn with_proxy(mut self, proxy_host: &str) -> Self {
        self.details.proxy_host = Some(proxy_host.to_owned());
        self
    }
}

/// The contract's name for a stage.
#[must_use]
pub(crate) fn stage_name(stage: crate::Stage) -> &'static str {
    match stage {
        crate::Stage::Initial => "initial",
        crate::Stage::Probes => "probes",
        crate::Stage::Interaction => "interaction",
        crate::Stage::Orchestrator => "orchestrator",
        crate::Stage::Clearance => "clearance",
    }
}

/// The code, status, and message for a solve's failure, before the endpoint's retry rule.
fn solve_error(error: &Error) -> ApiError {
    match error {
        Error::Config(_) => internal(
            "the profile or the proxy could not be applied; the server's configuration is at \
             fault",
        ),
        Error::Network(_) => ApiError::new(
            502,
            ErrorCode::UpstreamUnreachable,
            "a request to the challenge failed on the network",
        ),
        Error::Blocked { status, .. } => not_a_challenge_page(status.as_u16()),
        Error::Challenged { status } => {
            let mut api = ApiError::new(
                422,
                ErrorCode::ChallengePageNotCleared,
                "the page answered with a challenge page; clear it with `/clearance` or \
                 `/clearance/from-response` first",
            );
            api.details.upstream_status = Some(status.as_u16());
            api
        }
        Error::NotChallenged { page } => {
            let mut api = ApiError::new(
                422,
                ErrorCode::NotAChallengePage,
                "the page answered without a challenge page",
            );
            // The page is the answer: report the status it actually came with, not a assumed 200.
            api.details.upstream_status = Some(page.status.as_u16());
            api
        }
        Error::Rejected { stage, .. } => {
            let mut api = ApiError::new(
                502,
                ErrorCode::CloudflareRejected,
                format!(
                    "Cloudflare refused the answers sent at the {} stage",
                    stage_name(*stage)
                ),
            );
            api.details.stage = Some(stage_name(*stage).to_owned());
            api
        }
        Error::Sink(_) => internal_storage(),
        Error::Analysis(_) => internal(
            "the library's program analysis could not read the challenge's response; the api.js \
             build did not change, so this retry may read it",
        ),
        Error::Unsupported(error) => {
            // The chain is the library's own account, with credentials redacted by the caller
            // of the log, and is the signal that the profile or the library needs updating.
            let chain = format!("{error:#}");
            ApiError::new(501, ErrorCode::UnsupportedChallenge, chain)
        }
    }
}

/// The default for variants added after this map was written.
fn internal(message: &str) -> ApiError {
    ApiError::new(500, ErrorCode::InternalError, message)
}

fn internal_storage() -> ApiError {
    ApiError::new(
        500,
        ErrorCode::InternalStorageError,
        "saving a debug artifact failed",
    )
}

fn not_a_challenge_page(status: u16) -> ApiError {
    let mut api = ApiError::new(
        422,
        ErrorCode::NotAChallengePage,
        format!("the page answered HTTP {status} without a challenge page"),
    );
    api.details.upstream_status = Some(status);
    api
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stage;
    use crate::server::retry::should_retry;
    use std::time::Duration;
    use wreq::StatusCode;

    fn network() -> Error {
        Error::Network(anyhow::anyhow!(std::io::Error::other("reset")))
    }

    /// A page that answered `status` without a challenge, as the tests build one.
    fn stopped_at(status: StatusCode, html: &str) -> Box<crate::PageDocument> {
        Box::new(crate::PageDocument::new(
            url::Url::parse("https://example.com/").unwrap(),
            status,
            html.to_owned(),
            None,
        ))
    }

    fn refused(stage: Stage) -> Error {
        Error::Rejected {
            stage,
            error: anyhow::anyhow!("refused"),
        }
    }

    /// Every code has a status, and the retry flag follows the contract's table: the queue
    /// refusals, the two solve failures before clearance, and `internal_error` — which carries a
    /// program-analysis failure a retry may read — are retryable.
    #[test]
    fn the_retryable_matrix_follows_the_table() {
        let cases = [
            (ErrorCode::InvalidRequest, 400, false),
            (ErrorCode::ProxyRequired, 400, false),
            (ErrorCode::InvalidProxy, 400, false),
            (ErrorCode::UnknownProfile, 400, false),
            (ErrorCode::MissingSetCookies, 400, false),
            (ErrorCode::Unauthorized, 401, false),
            (ErrorCode::NotFound, 404, false),
            (ErrorCode::MethodNotAllowed, 405, false),
            (ErrorCode::PayloadTooLarge, 413, false),
            (ErrorCode::NotAChallengePage, 422, false),
            (ErrorCode::ChallengePageNotCleared, 422, false),
            (ErrorCode::QueueFull, 429, true),
            (ErrorCode::InternalError, 500, true),
            (ErrorCode::InternalStorageError, 500, false),
            (ErrorCode::UnsupportedChallenge, 501, false),
            (ErrorCode::UpstreamUnreachable, 502, true),
            (ErrorCode::CloudflareRejected, 502, true),
            (ErrorCode::ClearanceSubmitUnknown, 502, false),
            (ErrorCode::QueueTimeout, 503, true),
            (ErrorCode::ShuttingDown, 503, true),
            (ErrorCode::SolveTimeout, 504, true),
        ];
        assert_eq!(cases.len(), ErrorCode::ALL.len());
        for (code, status, retryable) in cases {
            assert_eq!(code.as_str(), snake(code), "{}", code.as_str());
            let error = ApiError::new(status, code, "x");
            assert_eq!(error.retryable, retryable, "{}", code.as_str());
        }
        // Every code round-trips through its wire name.
        for code in ErrorCode::ALL {
            let wire = serde_json::to_string(&code).unwrap();
            assert_eq!(wire, format!("\"{}\"", code.as_str()));
            assert_eq!(
                serde_json::from_str::<ErrorCode>(&wire).unwrap(),
                code,
                "{code:?}"
            );
        }
        // The set is closed and complete: the test's list and the enum agree, in order.
        let documented: Vec<_> = cases.iter().map(|(code, _, _)| *code).collect();
        assert_eq!(documented, ErrorCode::ALL.to_vec());
    }

    fn snake(code: ErrorCode) -> String {
        let debug = format!("{code:?}");
        let mut out = String::new();
        for (index, letter) in debug.chars().enumerate() {
            if letter.is_uppercase() && index > 0 {
                out.push('_');
            }
            out.extend(letter.to_lowercase());
        }
        out
    }

    /// On `from-response`, failures after the solve started say `refetch_input`, whatever their
    /// code: the page given is spent.
    #[test]
    fn from_response_errors_ask_for_new_input() {
        for error in [network(), refused(Stage::Probes)] {
            let api = map_solve(&error, Endpoint::FromResponse, 1, "direct");
            assert!(!api.retryable);
            assert_eq!(api.retry_with, RetryWith::RefetchInput);
            assert_eq!(api.details.retry_with, RetryWith::RefetchInput);
        }
        // Elsewhere the same failures are resent as they are.
        let api = map_solve(&network(), Endpoint::Turnstile, 1, "direct");
        assert!(api.retryable);
        assert_eq!(api.retry_with, RetryWith::SameRequest);
        // `unsupported_challenge` is never refetched: a new page meets the same build.
        let unsupported = Error::Unsupported(anyhow::anyhow!("new build"));
        let api = map_solve(&unsupported, Endpoint::FromResponse, 1, "direct");
        assert_eq!(api.code, ErrorCode::UnsupportedChallenge);
        assert!(!api.retryable);
        assert_eq!(api.retry_with, RetryWith::None);
    }

    /// Any failure at or after the clearance stage is `clearance_submit_unknown`, not
    /// retried, on every endpoint, whatever the underlying error was.
    #[test]
    fn failures_at_clearance_are_unknown_submissions() {
        for error in [
            Error::Unsupported(
                anyhow::anyhow!("reading the clearance program").at(Stage::Clearance),
            ),
            Error::Network(anyhow::Error::new(std::io::Error::other("reset")).at(Stage::Clearance)),
        ] {
            for endpoint in [
                Endpoint::Turnstile,
                Endpoint::Clearance,
                Endpoint::FromResponse,
            ] {
                let api = map_solve(&error, endpoint, 1, "http://h:1");
                assert_eq!(api.code, ErrorCode::ClearanceSubmitUnknown, "{endpoint:?}");
                assert_eq!(api.status, 502);
                assert!(!api.retryable);
                assert_eq!(api.retry_with, RetryWith::None);
                assert_eq!(api.details.stage.as_deref(), Some("clearance"));
                assert_eq!(api.details.proxy_host.as_deref(), Some("http://h:1"));
            }
        }
    }

    /// Cloudflare refusing the clearance form is a known outcome: `cloudflare_rejected` with
    /// `stage: clearance`, never retried by the service, and resent only with a new page on
    /// `from-response`.
    #[test]
    fn a_refusal_at_clearance_is_a_known_refusal() {
        let refused = Error::Rejected {
            stage: Stage::Clearance,
            error: anyhow::anyhow!("the clearance form returned HTTP 403 without the page"),
        };
        let api = map_solve(&refused, Endpoint::Clearance, 1, "direct");
        assert_eq!(api.code, ErrorCode::CloudflareRejected);
        assert_eq!(api.status, 502);
        assert!(api.retryable);
        assert_eq!(api.details.stage.as_deref(), Some("clearance"));
        assert!(
            !should_retry(&refused, Duration::from_secs(60)),
            "not by the service"
        );
        let api = map_solve(&refused, Endpoint::FromResponse, 1, "direct");
        assert_eq!(api.retry_with, RetryWith::RefetchInput);
    }

    /// A timeout at clearance is an unknown submission; before it, `solve_timeout`.
    #[test]
    fn timeouts_split_at_clearance() {
        let early = map_timeout(Some(Stage::Probes), Endpoint::Clearance, 1);
        assert_eq!(early.code, ErrorCode::SolveTimeout);
        assert_eq!(early.status, 504);
        assert!(early.retryable);
        assert_eq!(early.details.stage.as_deref(), Some("probes"));
        let late = map_timeout(Some(Stage::Clearance), Endpoint::Clearance, 1);
        assert_eq!(late.code, ErrorCode::ClearanceSubmitUnknown);
        assert_eq!(late.status, 502);
        assert!(!late.retryable);
        let none = map_timeout(None, Endpoint::FromResponse, 1);
        assert_eq!(none.code, ErrorCode::SolveTimeout);
        assert!(!none.retryable);
        assert_eq!(none.retry_with, RetryWith::RefetchInput);
        assert_eq!(none.details.stage, None);
    }

    /// Each library error maps to its code with the facts of the contract's table.
    #[test]
    fn library_errors_map_to_codes() {
        let cases: Vec<(Error, ErrorCode, u16)> = vec![
            (
                Error::Config(anyhow::anyhow!("x")),
                ErrorCode::InternalError,
                500,
            ),
            (network(), ErrorCode::UpstreamUnreachable, 502),
            (
                Error::Blocked {
                    status: StatusCode::FORBIDDEN,
                    page: stopped_at(StatusCode::FORBIDDEN, "<h1>403</h1>"),
                },
                ErrorCode::NotAChallengePage,
                422,
            ),
            (
                Error::Challenged {
                    status: StatusCode::TOO_MANY_REQUESTS,
                },
                ErrorCode::ChallengePageNotCleared,
                422,
            ),
            (
                Error::NotChallenged {
                    page: stopped_at(StatusCode::OK, "<h1>home</h1>"),
                },
                ErrorCode::NotAChallengePage,
                422,
            ),
            (
                refused(Stage::Orchestrator),
                ErrorCode::CloudflareRejected,
                502,
            ),
            (
                Error::Sink(anyhow::anyhow!("full")),
                ErrorCode::InternalStorageError,
                500,
            ),
            (
                Error::Analysis(anyhow::anyhow!("record token field not found")),
                ErrorCode::InternalError,
                500,
            ),
            (
                Error::Unsupported(anyhow::anyhow!("x")),
                ErrorCode::UnsupportedChallenge,
                501,
            ),
        ];
        for (error, code, status) in cases {
            let api = map_solve(&error, Endpoint::Clearance, 1, "direct");
            assert_eq!(api.code, code, "{error}");
            assert_eq!(api.status, status, "{error}");
            assert_eq!(api.details.attempts, Some(1));
        }
        let blocked = map_solve(
            &Error::Blocked {
                status: StatusCode::SERVICE_UNAVAILABLE,
                page: stopped_at(StatusCode::SERVICE_UNAVAILABLE, "<h1>503</h1>"),
            },
            Endpoint::Clearance,
            1,
            "direct",
        );
        assert_eq!(blocked.details.upstream_status, Some(503));
        assert_eq!(blocked.details.field, None);
    }

    /// A program-analysis failure is the service's own account of a response, not a challenge the
    /// library does not know: 500, retryable, and retried once by the solve loop.
    #[test]
    fn analysis_failures_are_the_services_own() {
        let analysis = || Error::Analysis(anyhow::anyhow!("record token field not found"));
        let api = map_solve(&analysis(), Endpoint::Turnstile, 1, "direct");
        assert_eq!(api.status, 500);
        assert_eq!(api.code, ErrorCode::InternalError);
        assert!(api.retryable);
        assert_eq!(api.retry_with, RetryWith::SameRequest);
        assert!(should_retry(&analysis(), Duration::from_secs(60)));
        // The consumed input is refetched, not resent.
        let api = map_solve(&analysis(), Endpoint::FromResponse, 1, "direct");
        assert_eq!(api.retry_with, RetryWith::RefetchInput);
        assert!(!api.retryable);
        // After the clearance stage it is an unknown submission, like every other failure there.
        let sent = Error::Analysis(anyhow::anyhow!("x").at(Stage::Clearance));
        let api = map_solve(&sent, Endpoint::Turnstile, 1, "direct");
        assert_eq!(api.code, ErrorCode::ClearanceSubmitUnknown);
        assert!(!api.retryable);
    }

    /// The router's catch-all is a 500 `internal_error`, the fallback the contract names for
    /// anything unrecognized. `solve_error` itself matches every variant of `Error` without a
    /// wildcard arm, so a variant added later fails to compile there instead of slipping
    /// through unmapped.
    #[test]
    fn the_fallback_is_an_internal_error() {
        let api = internal("a variant added later");
        assert_eq!(api.status, 500);
        assert_eq!(api.code, ErrorCode::InternalError);
        assert!(api.retryable);
        assert_eq!(api.retry_with, RetryWith::SameRequest);
        assert_eq!(api.details.retry_with, RetryWith::SameRequest);
    }
}
