//! The retry policy for a solve that failed: whether, after how long, and never past the
//! clearance stage.

use std::time::Duration;

use crate::Error;

/// One more attempt helps for a transport failure, a refusal, or this library's program analysis
/// giving up on a response; never once the clearance form may have been submitted, and only with
/// time left for a whole solve.
#[must_use]
pub(crate) fn should_retry(error: &Error, remaining: Duration) -> bool {
    matches!(
        error,
        Error::Network(_) | Error::Rejected { .. } | Error::Analysis(_)
    ) && error.stage() != Some(crate::Stage::Clearance)
        && remaining >= MIN_BUDGET
}

/// The budget a retry needs. A whole solve measured 9–14 s per attempt in the 06a runs
/// (`research/06a-harness.md`), and the first attempt always spends part of the request's budget
/// before failing, so a retry that starts with less than this would be cut off by the request's
/// own deadline: the caller would get `solve_timeout` instead of the first attempt's more
/// informative failure. 8 s covers most solves and still leaves the deadline room to answer.
pub(crate) const MIN_BUDGET: Duration = Duration::from_millis(8_000);

/// A pause in `250..750` ms, from the lower bits of `jitter`, which the caller draws at random,
/// so retries from one caller do not align.
#[must_use]
pub(crate) fn backoff(jitter: u64) -> Duration {
    Duration::from_millis(250 + jitter % 501)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PageDocument;
    use crate::Stage;
    use url::Url;
    use wreq::StatusCode;

    /// A page that answered 200 without a challenge, as the tests build one.
    fn unchallenged() -> Error {
        Error::NotChallenged {
            page: Box::new(PageDocument::new(
                Url::parse("https://example.com/").unwrap(),
                StatusCode::OK,
                String::new(),
                None,
            )),
        }
    }

    #[test]
    fn only_transport_failures_refusals_and_analysis_retry() {
        let network = Error::Network(anyhow::anyhow!("reset"));
        assert!(should_retry(&network, MIN_BUDGET));
        assert!(!should_retry(
            &network,
            MIN_BUDGET - Duration::from_millis(1)
        ));
        let refused = Error::Rejected {
            stage: Stage::Interaction,
            error: anyhow::anyhow!("refused"),
        };
        assert!(should_retry(&refused, Duration::from_secs(30)));
        let analysis = Error::Analysis(anyhow::anyhow!("record token field not found"));
        assert!(should_retry(&analysis, MIN_BUDGET));
        assert!(!should_retry(
            &analysis,
            MIN_BUDGET - Duration::from_millis(1)
        ));
        for error in [
            Error::Config(anyhow::anyhow!("x")),
            Error::Unsupported(anyhow::anyhow!("x")),
            Error::Sink(anyhow::anyhow!("x")),
            unchallenged(),
        ] {
            assert!(!should_retry(&error, Duration::from_secs(60)), "{error}");
        }
        let sent = Error::Rejected {
            stage: Stage::Clearance,
            error: anyhow::anyhow!("refused"),
        };
        assert!(!should_retry(&sent, Duration::from_secs(60)));
    }

    /// The threshold is the measured solve time, not a round number: 06a timed 9–14 s per attempt.
    #[test]
    fn the_retry_threshold_is_eight_seconds() {
        assert_eq!(MIN_BUDGET, Duration::from_millis(8_000));
    }

    #[test]
    fn backoff_is_between_250_and_750_ms() {
        assert_eq!(backoff(0), Duration::from_millis(250));
        assert_eq!(backoff(500), Duration::from_millis(750));
        assert_eq!(backoff(501), Duration::from_millis(250));
    }
}
