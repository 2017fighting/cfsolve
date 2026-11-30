//! Classifies solve failures to help callers decide whether to retry. The wrapped error chain
//! retains the details.

use std::error::Error as StdError;
use std::{fmt, io};

use wreq::StatusCode;

use crate::session::{SinkFailed, Stage};

/// A failed solve, or a profile that cannot solve.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The profile or options are invalid. Found before any network access.
    Config(anyhow::Error),
    /// A request failed or timed out. Retrying may succeed.
    Network(anyhow::Error),
    /// The page answered with an error status and no challenge.
    Blocked {
        /// HTTP status of the response that blocked navigation.
        status: StatusCode,
    },
    /// A Turnstile solve received a challenge page with `status` instead of the requested page.
    /// Use [`Browser::clear`](crate::Browser::clear) to clear it.
    Challenged {
        /// HTTP status of the challenge-page response.
        status: StatusCode,
    },
    /// The page answered without a challenge page, so there was nothing to clear.
    NotChallenged,
    /// Cloudflare refused the answers it was sent at `stage`. A new solve may succeed.
    Rejected {
        /// Payload stage whose answers were refused.
        stage: Stage,
        /// Rejection details, including request context.
        error: anyhow::Error,
    },
    /// The [`Sink`](crate::Sink) failed to save an artifact, so the solve stopped rather than
    /// lose its diagnostics.
    Sink(anyhow::Error),
    /// The solver cannot handle this page or challenge, for example because it uses a new
    /// challenge build. Retrying will not help.
    Unsupported(anyhow::Error),
}

impl Error {
    /// The payload stage the solve had reached when it failed, if it had sent one. [`Rejected`]
    /// reports its own stage; the other variants carry a marker, [`AtStage`], on the wrapped
    /// chain from the first POST on. Failures after the clearance form's report are sticky at
    /// [`Stage::Clearance`], since the form submission that follows can have side effects at
    /// the site. A navigation or probe that fails before any POST returns `None`.
    ///
    /// [`Rejected`]: Self::Rejected
    pub fn stage(&self) -> Option<Stage> {
        match self {
            Self::Rejected { stage, .. } => Some(*stage),
            Self::Config(error)
            | Self::Network(error)
            | Self::Sink(error)
            | Self::Unsupported(error) => stage_on(error),
            Self::Blocked { .. } | Self::Challenged { .. } | Self::NotChallenged => None,
        }
    }

    /// Classifies a failure using a wrapped `Error`, if present, a sink failure, or the first
    /// recognized marker or transport error in the chain. Other failures are [`Unsupported`].
    ///
    /// I/O errors count as network failures: once the sink's own failures are set apart, they
    /// come from reading response bodies, such as a truncated compressed body.
    ///
    /// [`Unsupported`]: Self::Unsupported
    pub(crate) fn classify(error: anyhow::Error) -> Self {
        let error = match error.downcast::<Self>() {
            Ok(error) => return error,
            Err(error) => error,
        };
        if error.downcast_ref::<SinkFailed>().is_some() {
            return Self::Sink(error);
        }
        let found = scan(&error, |cause| {
            cause
                .downcast_ref::<Refused>()
                .map(|refused| Found::Refused(refused.stage))
                .or_else(|| {
                    (cause.is::<wreq::Error>() || cause.is::<io::Error>())
                        .then_some(Found::Transport)
                })
        });
        match found {
            Some(Found::Refused(stage)) => Self::Rejected { stage, error },
            Some(Found::Transport) => Self::Network(error),
            None => Self::Unsupported(error),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error)
            | Self::Network(error)
            | Self::Rejected { error, .. }
            | Self::Sink(error)
            | Self::Unsupported(error) => fmt::Display::fmt(error, formatter),
            Self::Blocked { status } => write!(formatter, "the page answered HTTP {status}"),
            Self::Challenged { status } => write!(
                formatter,
                "the page answered HTTP {status} with a challenge page; clear it before solving its widget"
            ),
            Self::NotChallenged => {
                formatter.write_str("the page answered without a challenge page")
            }
        }
    }
}

impl StdError for Error {
    /// The wrapped error's source, since `Display` already shows the wrapped error itself.
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Config(error)
            | Self::Network(error)
            | Self::Rejected { error, .. }
            | Self::Sink(error)
            | Self::Unsupported(error) => error.source(),
            Self::Blocked { .. } | Self::Challenged { .. } | Self::NotChallenged => None,
        }
    }
}

/// Marks a failure caused by Cloudflare refusing the answers sent at `stage`.
#[derive(Debug)]
pub(crate) struct Refused {
    stage: Stage,
    message: String,
}

impl Refused {
    pub(crate) fn new(stage: Stage, message: impl Into<String>) -> Self {
        Self {
            stage,
            message: message.into(),
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl StdError for Refused {}

/// Marks a failure with the payload stage whose POST was sent when it happened. It carries no
/// meaning for [`Error::classify`], which sees through it to the cause; [`Error::stage`] finds
/// it on the chain, however many contexts were added above it.
#[derive(Debug)]
pub(crate) struct AtStage {
    pub(crate) stage: Stage,
    inner: anyhow::Error,
}

/// Adds the stage to an error, keeping its chain and its text.
pub(crate) trait AtStageExt {
    fn at(self, stage: Stage) -> anyhow::Error;
}

impl AtStageExt for anyhow::Error {
    fn at(self, stage: Stage) -> anyhow::Error {
        anyhow::Error::new(AtStage { stage, inner: self })
    }
}

impl fmt::Display for AtStage {
    /// The cause's whole chain: the marker adds a link, not a message.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:#}", self.inner)
    }
}

impl StdError for AtStage {
    /// `Display` already lists the cause's chain; a source here would repeat it. [`scan`]
    /// reaches the cause through the marker for what needs its type.
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        None
    }
}

/// What `classify` found on a chain.
enum Found {
    Refused(Stage),
    Transport,
}

/// Walks an error's chain from the outside in, passing through stage markers to the error
/// each one wraps, which `StdError::source` does not reach. Stops when `visit` accepts a cause.
fn scan<T>(
    error: &anyhow::Error,
    mut visit: impl FnMut(&(dyn StdError + 'static)) -> Option<T>,
) -> Option<T> {
    let mut next: Option<&(dyn StdError + 'static)> = Some(error.as_ref());
    while let Some(cause) = next {
        if let Some(at) = cause.downcast_ref::<AtStage>() {
            next = Some(at.inner.as_ref());
            continue;
        }
        if let Some(found) = visit(cause) {
            return Some(found);
        }
        next = cause.source();
    }
    None
}

/// The outermost stage marker on the chain, which is the latest one: the clearance marker is
/// added above everything after it.
fn stage_on(error: &anyhow::Error) -> Option<Stage> {
    let mut stage = None;
    let mut current: Option<&(dyn StdError + 'static)> = Some(error.as_ref());
    while let Some(cause) = current {
        if let Some(at) = cause.downcast_ref::<AtStage>() {
            stage = Some(at.stage);
            current = Some(at.inner.as_ref());
            continue;
        }
        current = cause.source();
    }
    stage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_by_the_marker_beneath_any_context() {
        let refused = anyhow::Error::new(Refused::new(Stage::Probes, "refused"))
            .context("sending the probes");
        let refused = Error::classify(refused);
        assert!(matches!(refused, Error::Rejected { stage, .. } if stage == Stage::Probes));
        // `anyhow` displays the classified error's chain as it did before classification.
        let refused = anyhow::Error::new(refused);
        assert_eq!(format!("{refused:#}"), "sending the probes: refused");
        let blocked = anyhow::Error::new(Error::Blocked {
            status: StatusCode::FORBIDDEN,
        });
        let blocked = Error::classify(blocked.context("solving the widget"));
        assert!(matches!(blocked, Error::Blocked { status } if status == 403));
        assert_eq!(blocked.to_string(), "the page answered HTTP 403 Forbidden");
        let unknown = Error::classify(anyhow::anyhow!("no orchestrator path"));
        assert!(matches!(unknown, Error::Unsupported(_)));
    }

    #[test]
    fn sets_apart_sink_and_transport_failures() {
        struct Full;
        impl crate::Sink for Full {
            fn artifact(&self, _: &str, _: &[u8]) -> anyhow::Result<()> {
                Err(io::Error::from(io::ErrorKind::StorageFull).into())
            }
            fn progress(&self, _: &str) {}
        }
        let sink: &dyn crate::Sink = &Full;
        let failed = sink
            .save("page.html", b"")
            .unwrap_err()
            .context("loading the page");
        let failed = Error::classify(failed);
        assert!(matches!(failed, Error::Sink(_)));
        assert!(failed.to_string().starts_with("loading the page"));
        let truncated = anyhow::Error::new(io::Error::from(io::ErrorKind::UnexpectedEof))
            .context("decoding the response body");
        assert!(matches!(Error::classify(truncated), Error::Network(_)));
    }

    /// The stage a failure reports: its own when refused, the sticky marker otherwise, and
    /// none before any POST. Markers beneath contexts count, as `Refused` does.
    #[test]
    fn reports_the_stage_of_the_post_that_failed() {
        let transport = || io::Error::from(io::ErrorKind::ConnectionReset);
        let navigation = anyhow::Error::new(transport()).context("navigating");
        let navigation = Error::classify(navigation);
        assert_eq!(navigation.stage(), None);
        // The marker sits under any number of contexts, and the chain's text is unchanged.
        let sent = anyhow::Error::new(transport())
            .at(Stage::Probes)
            .context("sending the probes");
        // The marker adds no text of its own to the chain.
        assert_eq!(format!("{sent:#}"), "sending the probes: connection reset");
        let sent = Error::classify(sent);
        assert!(matches!(sent, Error::Network(_)));
        assert_eq!(sent.stage(), Some(Stage::Probes));
        // The clearance marker is sticky over everything that follows the report.
        let form = anyhow::anyhow!("reading the clearance program")
            .at(Stage::Clearance)
            .context("submitting the clearance form");
        let form = Error::classify(form);
        assert!(matches!(form, Error::Unsupported(_)));
        assert_eq!(form.stage(), Some(Stage::Clearance));
        // The marker adds nothing to the text, which the contract's message carries as is.
        assert_eq!(
            format!("{form:#}"),
            "submitting the clearance form: reading the clearance program"
        );
        // The same chain with a context inside the marker keeps its text too.
        let deep = anyhow::Error::new(transport())
            .context("submitting the form")
            .at(Stage::Clearance);
        assert_eq!(format!("{deep:#}"), "submitting the form: connection reset");
        let no_cookie =
            anyhow::anyhow!("the clearance form set no `cf_clearance` cookie").at(Stage::Clearance);
        assert_eq!(Error::classify(no_cookie).stage(), Some(Stage::Clearance));
        let refused = anyhow::Error::new(Refused::new(Stage::Interaction, "refused"));
        assert_eq!(Error::classify(refused).stage(), Some(Stage::Interaction));
        assert_eq!(Error::NotChallenged.stage(), None);
    }
}
