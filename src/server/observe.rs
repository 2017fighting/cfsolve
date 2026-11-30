//! Per-request observations from the solver: the last stage reached, and the loader's build.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use crate::Stage;

/// What one solve reported as it ran. Shared between the solver's callbacks and the request,
/// which reads it after a timeout, when no [`Error`](crate::Error) exists to ask.
#[derive(Default)]
pub struct Observe {
    /// The last stage whose POST was announced, as its ordinal, 0 for none.
    stage: AtomicU8,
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

    fn cf_build(&self, _build: &str, _route: &str) {
        // The build is reported to the server's shared record by the wrapper that has it.
    }
}

/// The latest api.js build this replica saw, for `GET /`.
#[derive(Default)]
pub struct Build {
    latest: Mutex<Option<(String, String)>>,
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

    fn record(&self, build: &str, route: &str) {
        *self.latest.lock().expect("the build record") = Some((build.to_owned(), route.to_owned()));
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
        if let Some(record) = &self.build {
            record.record(build, route);
        }
    }
}
