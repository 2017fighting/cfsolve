//! The retry policy for a solve that failed: whether, after how long, and never past the
//! clearance stage.

use std::time::Duration;

use crate::Error;

/// One more attempt helps only for a transport failure or a refusal, never once the clearance
/// form may have been submitted, and only with time left for a whole solve.
#[must_use]
pub(crate) fn should_retry(error: &Error, remaining: Duration) -> bool {
    matches!(error, Error::Network(_) | Error::Rejected { .. })
        && error.stage() != Some(crate::Stage::Clearance)
        && remaining >= MIN_BUDGET
}

/// The budget a retry needs. A solve takes 8–12 s; below this the retry would be cut short.
pub(crate) const MIN_BUDGET: Duration = Duration::from_millis(15_000);

/// A pause in `250..750` ms, from the lower bits of `jitter`, which the caller draws at random,
/// so retries from one caller do not align.
#[must_use]
pub(crate) fn backoff(jitter: u64) -> Duration {
    Duration::from_millis(250 + jitter % 501)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stage;

    #[test]
    fn only_transport_failures_and_refusals_before_clearance_retry() {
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
        for error in [
            Error::Config(anyhow::anyhow!("x")),
            Error::Unsupported(anyhow::anyhow!("x")),
            Error::Sink(anyhow::anyhow!("x")),
            Error::NotChallenged,
        ] {
            assert!(!should_retry(&error, Duration::from_secs(60)), "{error}");
        }
        let sent = Error::Rejected {
            stage: Stage::Clearance,
            error: anyhow::anyhow!("refused"),
        };
        assert!(!should_retry(&sent, Duration::from_secs(60)));
    }

    #[test]
    fn backoff_is_between_250_and_750_ms() {
        assert_eq!(backoff(0), Duration::from_millis(250));
        assert_eq!(backoff(500), Duration::from_millis(750));
        assert_eq!(backoff(501), Duration::from_millis(250));
    }
}
