//! Per-request observations from the solver — the last stage reached and the loader's build — and
//! the replica's record of the builds it has seen.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use crate::Stage;

/// What one solve reported as it ran. Shared between the solver's callbacks and the request,
/// which reads it after a timeout, when no [`Error`](crate::Error) exists to ask.
#[derive(Default)]
pub struct Observe {
    /// The last stage whose POST was announced, as its ordinal, 0 for none.
    stage: AtomicU8,
    /// The api.js build this solve read, when it reached the loader.
    build: Mutex<Option<String>>,
}

impl Observe {
    /// A fresh observer for one solve.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The last stage announced, `None` before any POST.
    #[must_use]
    pub fn last_stage(&self) -> Option<Stage> {
        match self.stage.load(Ordering::SeqCst) {
            0 => None,
            1 => Some(Stage::Initial),
            2 => Some(Stage::Probes),
            3 => Some(Stage::Interaction),
            4 => Some(Stage::Orchestrator),
            5 => Some(Stage::Clearance),
            _ => None,
        }
    }

    /// The api.js build this solve read, `None` when it failed before the loader.
    #[must_use]
    pub fn build(&self) -> Option<String> {
        self.build.lock().expect("the build observation").clone()
    }
}

impl crate::solver::Observe for Observe {
    fn stage(&self, stage: Stage) {
        let ordinal = match stage {
            Stage::Initial => 1,
            Stage::Probes => 2,
            Stage::Interaction => 3,
            Stage::Orchestrator => 4,
            Stage::Clearance => 5,
        };
        // Ordered so a reader after the solve sees the latest announcement.
        self.stage.store(ordinal, Ordering::SeqCst);
    }

    fn cf_build(&self, build: &str, _route: &str) {
        *self.build.lock().expect("the build observation") = Some(build.to_owned());
    }
}

/// The latest api.js build this replica saw, for `GET /`, and the build of its last successful
/// solve, which classifies a program-analysis failure.
#[derive(Default)]
pub struct Build {
    latest: Mutex<Option<(String, String)>>,
    /// The build the last solve that succeeded read. Only a success is a reference: a solve that
    /// failed has already recorded its own build above, and comparing a failure with itself
    /// would call every such failure a build change.
    successful: Mutex<Option<String>>,
}

impl Build {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The build seen most recently, if any solve has loaded the loader.
    #[must_use]
    pub fn latest(&self) -> Option<String> {
        self.latest
            .lock()
            .expect("the build record")
            .as_ref()
            .map(|(build, _)| build.clone())
    }

    /// The build the last successful solve read, which a failure is compared against.
    #[must_use]
    fn successful(&self) -> Option<String> {
        self.successful.lock().expect("the build record").clone()
    }

    fn record(&self, build: &str, route: &str) {
        *self.latest.lock().expect("the build record") = Some((build.to_owned(), route.to_owned()));
    }

    pub(crate) fn record_success(&self, build: &str) {
        *self.successful.lock().expect("the build record") = Some(build.to_owned());
    }

    /// Whether the build this solve read is one the last successful solve did not: the challenge
    /// changed under the library's feet.
    ///
    /// `false` when there is nothing to compare — a fresh process, or a solve that failed before
    /// the loader — because no evidence of a change is not evidence of one. The caller then keeps
    /// the failure as its own (`internal_error`), which is the answer that costs a retry rather
    /// than a wrong claim that a profile needs updating.
    #[must_use]
    pub(crate) fn changed(&self, observed: Option<&str>) -> bool {
        match (observed, self.successful()) {
            (Some(observed), Some(successful)) => observed != successful,
            _ => false,
        }
    }
}

/// An observer that logs each stage under a request id and records the build for `GET /`.
pub(crate) struct Logging {
    pub(crate) request_id: String,
    pub(crate) observe: Arc<Observe>,
    pub(crate) build: Option<Arc<Build>>,
}

impl crate::Observe for Logging {
    fn stage(&self, stage: Stage) {
        self.observe.stage(stage);
        tracing::info!(request_id = %self.request_id, stage = crate::server::error_map::stage_name(stage), "stage");
    }

    fn cf_build(&self, build: &str, route: &str) {
        tracing::info!(request_id = %self.request_id, cf_build = build, route, "loader");
        crate::solver::Observe::cf_build(&*self.observe, build, route);
        if let Some(record) = &self.build {
            record.record(build, route);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loader's build reaches both records: the one `GET /` answers from, and the one
    /// `Build::changed` compares a later failure against.
    #[test]
    fn the_loader_build_is_recorded() {
        let record = Arc::new(Build::new());
        assert_eq!(record.latest(), None, "nothing has run yet");
        let observe = Observe::new();
        assert_eq!(observe.build(), None);
        let logging = Logging {
            request_id: "r".to_owned(),
            observe: Arc::clone(&observe),
            build: Some(Arc::clone(&record)),
        };
        crate::solver::Observe::cf_build(&logging, "b9d4778be3d9", "/cdn-cgi/challenge-platform/x");
        assert_eq!(observe.build().as_deref(), Some("b9d4778be3d9"));
        assert_eq!(record.latest().as_deref(), Some("b9d4778be3d9"));
        record.record_success("b9d4778be3d9");
        assert!(!record.changed(observe.build().as_deref()));
        assert!(record.changed(Some("0f0f0f0f0f0f")), "a new build");
    }

    /// Without a reference, or without this solve's build, nothing claims a change.
    #[test]
    fn a_change_needs_both_builds() {
        let record = Build::new();
        assert!(!record.changed(Some("b9d4778be3d9")), "a fresh process");
        record.record_success("b9d4778be3d9");
        assert!(!record.changed(None), "this solve never reached the loader");
        assert!(!record.changed(Some("b9d4778be3d9")));
        assert!(record.changed(Some("ffffffffffff")));
        // A solve that failed records its own build, which is not a reference: only a success is.
        let record = Build::new();
        record.record("ffffffffffff", "/cdn-cgi/challenge-platform/x");
        assert_eq!(record.latest().as_deref(), Some("ffffffffffff"));
        assert!(!record.changed(Some("ffffffffffff")));
    }
}
