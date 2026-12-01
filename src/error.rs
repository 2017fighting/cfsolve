//! Classifies solve failures to help callers decide whether to retry. The wrapped error chain
//! retains the details.

use std::error::Error as StdError;
use std::{fmt, io};

use wreq::StatusCode;

use crate::http::PageDocument;
use crate::session::{SinkFailed, Stage};

/// A failed solve, or a profile that cannot solve.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The profile or options are invalid. Found before any network access.
    Config(anyhow::Error),
    /// A request failed or timed out. Retrying may succeed.
    Network(anyhow::Error),
    /// The page answered with an error status and no challenge. `page` is that response, for
    /// a service that was asked to return it.
    #[non_exhaustive]
    Blocked {
        /// HTTP status of the response that blocked navigation.
        status: StatusCode,
        /// The response that blocked navigation, boxed so [`Error`] stays pointer-sized.
        page: Box<PageDocument>,
    },
    /// A Turnstile solve received a challenge page with `status` instead of the requested page.
    /// Use [`Browser::clear`](crate::Browser::clear) to clear it.
    Challenged {
        /// HTTP status of the challenge-page response.
        status: StatusCode,
    },
    /// The page answered without a challenge page, so there was nothing to clear. `page` is
    /// that response, for a service that was asked to return it.
    #[non_exhaustive]
    NotChallenged {
        /// The response that held no challenge, boxed so [`Error`] stays pointer-sized.
        page: Box<PageDocument>,
    },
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
    /// The library's program analysis could not read the challenge it was given: a field, term,
    /// or probe the analysis needs was absent. The page itself was the expected shape, so a
    /// retry may succeed, and a challenge build change is a question only the caller can answer.
    /// [`Error::classify`] sets this when the failure carries [`AnalysisFailed`].
    Analysis(anyhow::Error),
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
            | Self::Analysis(error)
            | Self::Unsupported(error) => stage_on(error),
            Self::Blocked { .. } | Self::Challenged { .. } | Self::NotChallenged { .. } => None,
        }
    }

    /// The response the solve stopped on, when the page itself was the failure: [`Blocked`] and
    /// [`NotChallenged`] hold the document they answered with. The other variants hold none.
    ///
    /// [`Blocked`]: Self::Blocked
    /// [`NotChallenged`]: Self::NotChallenged
    pub fn page(&self) -> Option<&PageDocument> {
        match self {
            Self::Blocked { page, .. } | Self::NotChallenged { page } => Some(page.as_ref()),
            Self::Config(_)
            | Self::Network(_)
            | Self::Challenged { .. }
            | Self::Rejected { .. }
            | Self::Sink(_)
            | Self::Analysis(_)
            | Self::Unsupported(_) => None,
        }
    }

    /// Classifies a failure using a wrapped `Error`, if present, a sink failure, or the first
    /// recognized marker or transport error in the chain. A failure marked [`AnalysisFailed`]
    /// is this library's own analysis giving up, which [`Analysis`](Self::Analysis) keeps apart
    /// from a challenge it does not recognize. Other failures are [`Unsupported`].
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
        // The analysis mark is remembered rather than reported, so a transport failure inside the
        // analysis stays a transport failure: the caller retries both, but for different reasons.
        let mut analysis = false;
        let found = scan(&error, |cause| {
            analysis |= cause.is::<AnalysisFailed>();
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
            None if analysis => Self::Analysis(error),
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
            | Self::Analysis(error)
            | Self::Unsupported(error) => fmt::Display::fmt(error, formatter),
            Self::Blocked { status, .. } => write!(formatter, "the page answered HTTP {status}"),
            Self::Challenged { status } => write!(
                formatter,
                "the page answered HTTP {status} with a challenge page; clear it before solving its widget"
            ),
            Self::NotChallenged { .. } => {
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
            | Self::Analysis(error)
            | Self::Unsupported(error) => error.source(),
            Self::Blocked { .. } | Self::Challenged { .. } | Self::NotChallenged { .. } => None,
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

/// Marks a failure that happened inside the library's program analysis of a challenge response:
/// the response was the expected shape, but a record field, term, or probe the analysis needs was
/// not where it looks. The analyst knows no more than that; whether Cloudflare changed its build
/// is for whoever holds a reference build to judge, which is why the marker leaves
/// [`Error::Unsupported`] free for "this does not look like the challenge I know".
///
/// Only analysis entry points mark their failures, so a marker on the chain is an explicit claim
/// by the code that failed, not a guess from a message.
#[derive(Debug)]
pub(crate) struct AnalysisFailed {
    inner: anyhow::Error,
}

/// Marks an error as [`AnalysisFailed`], keeping its chain.
pub(crate) trait AnalysisFailedExt {
    fn analysis_failed(self) -> anyhow::Error;
}

impl AnalysisFailedExt for anyhow::Error {
    fn analysis_failed(self) -> anyhow::Error {
        anyhow::Error::new(AnalysisFailed { inner: self })
    }
}

impl fmt::Display for AnalysisFailed {
    /// The cause's whole chain: the marker adds a link, not a message.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:#}", self.inner)
    }
}

impl StdError for AnalysisFailed {
    /// `Display` already lists the cause's chain; [`scan`] reaches the cause through the marker.
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        None
    }
}

/// What `classify` found on a chain.
enum Found {
    Refused(Stage),
    Transport,
}

/// Walks an error's chain from the outside in, passing through stage markers and analysis marks
/// to the error each one wraps, which `StdError::source` does not reach. Stops when `visit`
/// accepts a cause; every other cause, marks included, is shown to `visit` first.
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
        // A mark is visited — so the caller can record it — and then passed through, so a cause
        // beneath it is classified as it would be without the analysis in the way.
        if let Some(analysis) = cause.downcast_ref::<AnalysisFailed>() {
            next = Some(analysis.inner.as_ref());
            continue;
        }
        next = cause.source();
    }
    None
}

/// The outermost stage marker on the chain, which is the latest one: the clearance marker is
/// added above everything after it. Analysis marks are transparent, as they are for [`scan`].
fn stage_on(error: &anyhow::Error) -> Option<Stage> {
    let mut stage = None;
    let mut current: Option<&(dyn StdError + 'static)> = Some(error.as_ref());
    while let Some(cause) = current {
        if let Some(at) = cause.downcast_ref::<AtStage>() {
            stage = Some(at.stage);
            current = Some(at.inner.as_ref());
            continue;
        }
        if let Some(analysis) = cause.downcast_ref::<AnalysisFailed>() {
            current = Some(analysis.inner.as_ref());
            continue;
        }
        current = cause.source();
    }
    stage
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;
    use url::Url;

    /// `Error` rides on every failure path, so the two variants that carry a page hold it by
    /// pointer: the enum must stay as small as it was before they carried one. This is the same
    /// budget `clippy::result_large_err` holds every `Result` over `Error` to.
    #[test]
    fn carrying_a_page_does_not_grow_the_error() {
        assert!(
            size_of::<Error>() <= 2 * size_of::<usize>(),
            "`Error` is {} bytes; the page must be held by a `Box`",
            size_of::<Error>()
        );
    }

    #[test]
    fn the_page_is_on_the_variants_whose_page_was_the_problem() {
        let not_challenged = Error::NotChallenged {
            page: blocked_page(),
        };
        assert_eq!(page_html(&not_challenged), Some("<h1>403</h1>"));
        assert!(
            Error::Challenged {
                status: StatusCode::OK,
            }
            .page()
            .is_none()
        );
        assert!(Error::Unsupported(anyhow::anyhow!("x")).page().is_none());
    }

    /// A page the solve stopped on, as the tests build one: a 403 without a challenge by default.
    fn blocked_page() -> Box<PageDocument> {
        Box::new(PageDocument::new(
            Url::parse("https://example.com/").unwrap(),
            StatusCode::FORBIDDEN,
            "<h1>403</h1>".to_owned(),
            None,
        ))
    }

    /// The page an error carries, as the tests compare it.
    fn page_html(error: &Error) -> Option<&str> {
        error.page().map(|page| page.html.as_str())
    }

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
            page: blocked_page(),
        });
        let blocked = Error::classify(blocked.context("solving the widget"));
        assert!(matches!(blocked, Error::Blocked { status, .. } if status == 403));
        assert_eq!(blocked.to_string(), "the page answered HTTP 403 Forbidden");
        assert_eq!(page_html(&blocked), Some("<h1>403</h1>"));
        let unknown = Error::classify(anyhow::anyhow!("no orchestrator path"));
        assert!(matches!(unknown, Error::Unsupported(_)));
    }

    /// A mark from the analysis keeps the failure apart from an unknown challenge, and adds no
    /// text: the chain reads as it did before classification.
    #[test]
    fn marks_program_analysis_failures_apart() {
        let analysis = anyhow::anyhow!("record token field not found")
            .analysis_failed()
            .context("analyzing the first response's program");
        assert_eq!(
            format!("{analysis:#}"),
            "analyzing the first response's program: record token field not found"
        );
        let classified = Error::classify(analysis);
        assert!(matches!(classified, Error::Analysis(_)));
        // The classified error keeps the whole chain, as `Unsupported` does.
        assert_eq!(
            format!("{classified:#}"),
            "analyzing the first response's program: record token field not found"
        );
        // A transport failure inside the analysis is still a transport failure.
        let reset = anyhow::Error::new(io::Error::from(io::ErrorKind::ConnectionReset))
            .context("reading the program")
            .analysis_failed();
        assert!(matches!(Error::classify(reset), Error::Network(_)));
        // The mark is transparent to a stage marker on either side of it.
        let sent = anyhow::anyhow!("record token field not found")
            .analysis_failed()
            .at(Stage::Interaction);
        let sent = Error::classify(sent);
        assert!(matches!(sent, Error::Analysis(_)));
        assert_eq!(sent.stage(), Some(Stage::Interaction));
        let inside = anyhow::anyhow!("record token field not found")
            .at(Stage::Interaction)
            .analysis_failed();
        assert_eq!(Error::classify(inside).stage(), Some(Stage::Interaction));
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
        assert_eq!(
            Error::NotChallenged {
                page: blocked_page()
            }
            .stage(),
            None
        );
    }
}
