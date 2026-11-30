//! The closed set of error codes, with the HTTP status each one answers.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Every error code the service can answer. A closed set: the service never invents one at
/// run time. `docs/api/errors-and-backpressure.md` documents each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    ProxyRequired,
    InvalidProxy,
    UnknownProfile,
    MissingSetCookies,
    Unauthorized,
    NotFound,
    MethodNotAllowed,
    PayloadTooLarge,
    NotAChallengePage,
    ChallengePageNotCleared,
    QueueFull,
    InternalError,
    InternalStorageError,
    UnsupportedChallenge,
    UpstreamUnreachable,
    CloudflareRejected,
    ClearanceSubmitUnknown,
    QueueTimeout,
    ShuttingDown,
    SolveTimeout,
}

impl ErrorCode {
    /// The wire name, as it appears in `code`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::ProxyRequired => "proxy_required",
            Self::InvalidProxy => "invalid_proxy",
            Self::UnknownProfile => "unknown_profile",
            Self::MissingSetCookies => "missing_set_cookies",
            Self::Unauthorized => "unauthorized",
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::PayloadTooLarge => "payload_too_large",
            Self::NotAChallengePage => "not_a_challenge_page",
            Self::ChallengePageNotCleared => "challenge_page_not_cleared",
            Self::QueueFull => "queue_full",
            Self::InternalError => "internal_error",
            Self::InternalStorageError => "internal_storage_error",
            Self::UnsupportedChallenge => "unsupported_challenge",
            Self::UpstreamUnreachable => "upstream_unreachable",
            Self::CloudflareRejected => "cloudflare_rejected",
            Self::ClearanceSubmitUnknown => "clearance_submit_unknown",
            Self::QueueTimeout => "queue_timeout",
            Self::ShuttingDown => "shutting_down",
            Self::SolveTimeout => "solve_timeout",
        }
    }

    /// Every code, in the order the contract's table lists them.
    pub const ALL: [Self; 21] = [
        Self::InvalidRequest,
        Self::ProxyRequired,
        Self::InvalidProxy,
        Self::UnknownProfile,
        Self::MissingSetCookies,
        Self::Unauthorized,
        Self::NotFound,
        Self::MethodNotAllowed,
        Self::PayloadTooLarge,
        Self::NotAChallengePage,
        Self::ChallengePageNotCleared,
        Self::QueueFull,
        Self::InternalError,
        Self::InternalStorageError,
        Self::UnsupportedChallenge,
        Self::UpstreamUnreachable,
        Self::CloudflareRejected,
        Self::ClearanceSubmitUnknown,
        Self::QueueTimeout,
        Self::ShuttingDown,
        Self::SolveTimeout,
    ];

    /// This code's position in [`ALL`](Self::ALL).
    ///
    /// For tables that hold one value per code — `error_total{code}` on `/metrics` — this is
    /// how the domain stays equal to the enum: the index is looked up in `ALL`, so a variant
    /// that is missing there cannot silently get a bucket of its own.
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|code| *code == self)
            .expect("every code is in ALL")
    }
}
