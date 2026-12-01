//! The nine Prometheus series, exposed as hand-written exposition text.
//!
//! Every value here is computed from this process's own counters: nothing is aggregated across
//! replicas, and nothing is cached. Four of the series are not counters of events at all — they
//! are reads of state the rest of the service already holds, taken at scrape time:
//! `queue_depth` and `inflight` come from the [`super::Gate`], `cancelled_inflight` from
//! [`Server::cancelled`], and `upstream_build_info` from [`super::Build`]. A scrape therefore
//! cannot disagree with `/ready`, which reads the same atomics ([`gauges`]).
//!
//! # The one piece of state that spans requests
//!
//! `solve_batch_failures_total` keeps a [`BATCH_WINDOW`]-wide window of `upstream_unreachable`
//! answers, so that a round of solves whose connections all died together — 06a measured four
//! concurrent solves dropping in the same millisecond — counts once instead of four times.
//! [ADR-0002](../../docs/adr/0002-stateless-service.md) forbids cross-request *business* state:
//! what one solve does must never depend on what another did. This window is outside every
//! decision the service makes — no response, no retry, no admission reads it, it only ever
//! adds to a counter that is exposed and never consumed — so the promise holds. Credentials,
//! tokens, and page content never reach these labels: `kind`, `outcome`, `reason`, `code`, and
//! `build` are all values the service itself enumerates.

use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{Endpoint, Server};
use crate::Error;
use crate::contract::ErrorCode;

/// The histogram's bucket boundaries, in seconds: the measured 8–12 s solves land in the 8 and
/// the 16 bucket, and 180 is the contract's ceiling for `max_timeout`. **These boundaries are
/// part of the API contract** (`docs/api/API.md`), not an implementation detail.
pub(crate) const BUCKETS: [u64; 9] = [1, 2, 4, 8, 16, 32, 64, 128, 180];

/// The endpoints, in the order the exposition lists them.
const KINDS: [Endpoint; 3] = [
    Endpoint::Turnstile,
    Endpoint::Clearance,
    Endpoint::FromResponse,
];

/// The `reason` label's values: the codes [`super::retry::should_retry`] answers with. 07b named
/// the first two; `internal_error` is here because 09 made a program-analysis failure retryable
/// under that code, and a retry that is not counted would be the one blind spot in this series.
const RETRY_REASONS: [&str; 3] = [
    "upstream_unreachable",
    "cloudflare_rejected",
    "internal_error",
];

/// How wide a "round" is for `solve_batch_failures_total`. 06a's synchronized connection drops
/// landed in the same millisecond; 100 ms gathers one round without gathering two.
const BATCH_WINDOW: Duration = Duration::from_millis(100);

/// How a solve ended, as the `outcome` label spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Ok,
    Error,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Ok => 0,
            Self::Error => 1,
        }
    }
}

/// One endpoint's `solve_duration_seconds`: its buckets, its sum, and its count.
#[derive(Debug, Default)]
struct Histogram {
    /// Observations in each `BUCKETS` interval, non-cumulative; the `_bucket` lines are summed
    /// as they are rendered, which is what the exposition format asks for.
    buckets: [AtomicU64; BUCKETS.len()],
    /// The sum of the observations, **in microseconds**. Microseconds because `_sum` must add up
    /// without losing a fraction and `AtomicU64::fetch_add` takes an integer: a float would need
    /// a compare-and-swap loop on `f64::to_bits`, and microseconds resolve far below the 1 s
    /// granularity of the bucket boundaries. The exposition divides by 1e6.
    sum_micros: AtomicU64,
    count: AtomicU64,
}

impl Histogram {
    fn observe(&self, duration: Duration) {
        let seconds = duration.as_secs_f64();
        if let Some(index) = BUCKETS.iter().position(|bound| seconds <= *bound as f64) {
            self.buckets[index].fetch_add(1, Ordering::Relaxed);
        }
        // An observation above the last boundary only reaches the `+Inf` line, which is
        // `count`; that is the format's rule, not a gap.
        self.sum_micros
            .fetch_add(duration.as_micros() as u64, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

/// The 100 ms window `solve_batch_failures_total` counts in.
#[derive(Debug)]
struct Window {
    start: Instant,
    /// `upstream_unreachable` answers in this window. Only the second one adds to the counter:
    /// a round is defined by the first *other* solve failing too.
    count: u32,
}

/// The service's counters. Held as `Arc<Metrics>` by [`Server`], shared by every handler.
#[derive(Debug, Default)]
pub struct Metrics {
    /// `solve_total{kind,outcome}`, indexed `kind * 2 + outcome`.
    solves: [AtomicU64; KINDS.len() * 2],
    /// `solve_duration_seconds{kind}`, one histogram per kind.
    durations: [Histogram; KINDS.len()],
    /// `retry_total{reason}`, indexed as [`RETRY_REASONS`].
    retries: [AtomicU64; RETRY_REASONS.len()],
    /// `error_total{code}`, indexed by [`ErrorCode::index`], so the label's domain and the
    /// enum cannot drift apart.
    errors: [AtomicU64; ErrorCode::ALL.len()],
    /// `solve_batch_failures_total`.
    batches: AtomicU64,
    /// The current window, `None` before the first `upstream_unreachable`.
    window: Mutex<Option<Window>>,
}

impl Metrics {
    /// Empty counters. Everything is zero until something happens.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one solve: `solve_total{kind,outcome}` and `solve_duration_seconds{kind}`.
    /// Validation and admission refusals are not solves and are only in `error_total`.
    pub(crate) fn solve(&self, kind: Endpoint, outcome: Outcome, duration: Duration) {
        let index = kind_index(kind) * 2 + outcome.index();
        self.solves[index].fetch_add(1, Ordering::Relaxed);
        self.durations[kind_index(kind)].observe(duration);
    }

    /// Records one answered error. An `upstream_unreachable` also enters the batch window.
    pub(crate) fn error(&self, code: ErrorCode) {
        self.errors[code.index()].fetch_add(1, Ordering::Relaxed);
        if code == ErrorCode::UpstreamUnreachable {
            self.upstream_unreachable_at(Instant::now());
        }
    }

    /// Records one internal retry, by the failure that caused it.
    pub(crate) fn retry(&self, error: &Error) {
        let Some(reason) = reason_of(error) else {
            // The policy only retries what `reason_of` names; a caller that retries anything
            // else would be a bug, and a panic here would cost a request.
            tracing::warn!(error_chain = %format!("{error:#}"), "retrying a failure with no reason label");
            return;
        };
        self.retries[reason].fetch_add(1, Ordering::Relaxed);
    }

    /// Enters `upstream_unreachable` into the window that opens at `now`, and counts the round
    /// when the second one arrives inside it. A third failure in the same window does not count
    /// again: one round, one increment.
    fn upstream_unreachable_at(&self, now: Instant) {
        let mut window = self.window.lock().expect("the batch window");
        match *window {
            Some(Window {
                start,
                ref mut count,
            }) if now.saturating_duration_since(start) <= BATCH_WINDOW => {
                *count += 1;
                if *count == 2 {
                    self.batches.fetch_add(1, Ordering::Relaxed);
                }
            }
            _ => {
                *window = Some(Window {
                    start: now,
                    count: 1,
                });
            }
        }
    }

    /// The whole exposition, read from the server: the counters here and the gauges the rest of
    /// the service already keeps.
    #[must_use]
    pub(crate) fn render(&self, server: &Server) -> String {
        self.exposition(gauges(server), server.build.latest().as_deref())
    }

    /// The exposition for a given gauge reading and build. `build` is `None` until a solve
    /// reaches the loader; `upstream_build_info` is then absent rather than carrying an empty
    /// label.
    pub(crate) fn exposition(&self, gauges: Gauges, build: Option<&str>) -> String {
        let mut out = String::with_capacity(4096);

        header(
            &mut out,
            "solve_total",
            "counter",
            "Solves run, by endpoint and outcome.",
        );
        for kind in KINDS {
            for outcome in [Outcome::Ok, Outcome::Error] {
                let index = kind_index(kind) * 2 + outcome.index();
                let value = self.solves[index].load(Ordering::Relaxed);
                let _ = writeln!(
                    out,
                    "solve_total{{kind=\"{}\",outcome=\"{}\"}} {value}",
                    kind.as_str(),
                    outcome.as_str()
                );
            }
        }

        header(
            &mut out,
            "solve_duration_seconds",
            "histogram",
            "How long a solve took, from the slot to the answer.",
        );
        for kind in KINDS {
            self.durations[kind_index(kind)].write(&mut out, kind.as_str());
        }

        header(
            &mut out,
            "queue_depth",
            "gauge",
            "Requests waiting for a slot, not counting those solving.",
        );
        let _ = writeln!(out, "queue_depth {}", gauges.queue_depth);

        header(
            &mut out,
            "inflight",
            "gauge",
            "Requests holding a slot and solving.",
        );
        let _ = writeln!(out, "inflight {}", gauges.inflight);

        header(
            &mut out,
            "cancelled_inflight",
            "gauge",
            "Solves cancelled by a timeout whose deobfuscation thread still runs, so their \
             slot is still held.",
        );
        let _ = writeln!(out, "cancelled_inflight {}", gauges.cancelled_inflight);

        header(
            &mut out,
            "retry_total",
            "counter",
            "Internal retries, by the failure that caused them.",
        );
        for (index, reason) in RETRY_REASONS.iter().enumerate() {
            let value = self.retries[index].load(Ordering::Relaxed);
            let _ = writeln!(out, "retry_total{{reason=\"{reason}\"}} {value}");
        }

        header(
            &mut out,
            "error_total",
            "counter",
            "Answered errors, by the contract's code.",
        );
        for code in ErrorCode::ALL {
            let value = self.errors[code.index()].load(Ordering::Relaxed);
            let _ = writeln!(out, "error_total{{code=\"{}\"}} {value}", code.as_str());
        }

        header(
            &mut out,
            "upstream_build_info",
            "gauge",
            "The api.js build this replica last observed. Absent until a solve reaches the \
             loader (`cf_build` in `GET /`).",
        );
        if let Some(build) = build {
            let _ = writeln!(out, "upstream_build_info{{build=\"{}\"}} 1", escape(build));
        }

        header(
            &mut out,
            "solve_batch_failures_total",
            "counter",
            "Rounds in which more than one solve answered `upstream_unreachable` within 100 ms.",
        );
        let _ = writeln!(
            out,
            "solve_batch_failures_total {}",
            self.batches.load(Ordering::Relaxed)
        );

        out
    }
}

impl Histogram {
    /// The `_bucket`, `_sum`, and `_count` lines of one endpoint.
    fn write(&self, out: &mut String, kind: &str) {
        let mut cumulative = 0;
        for (index, bound) in BUCKETS.iter().enumerate() {
            cumulative += self.buckets[index].load(Ordering::Relaxed);
            let _ = writeln!(
                out,
                "solve_duration_seconds_bucket{{kind=\"{kind}\",le=\"{bound}\"}} {cumulative}"
            );
        }
        let count = self.count.load(Ordering::Relaxed);
        let _ = writeln!(
            out,
            "solve_duration_seconds_bucket{{kind=\"{kind}\",le=\"+Inf\"}} {count}"
        );
        let micros = self.sum_micros.load(Ordering::Relaxed);
        // `f64`'s own formatting prints the shortest exact form, and 1e-6 steps are exact in
        // microseconds: `12.345678`, `2`. Prometheus reads both.
        let _ = writeln!(
            out,
            "solve_duration_seconds_sum{{kind=\"{kind}\"}} {}",
            micros as f64 / 1_000_000.0
        );
        let _ = writeln!(
            out,
            "solve_duration_seconds_count{{kind=\"{kind}\"}} {count}"
        );
    }
}

/// The three gauges, read from the same atomics `/ready` answers from: one implementation, so
/// the scrape and the readiness body cannot disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Gauges {
    pub queue_depth: usize,
    pub inflight: usize,
    pub cancelled_inflight: u64,
}

#[must_use]
pub(crate) fn gauges(server: &Server) -> Gauges {
    Gauges {
        queue_depth: server.gate.queue_depth(),
        inflight: server.gate.inflight(),
        cancelled_inflight: server.cancelled.load(Ordering::Relaxed),
    }
}

/// The `# HELP` and `# TYPE` lines of one metric.
fn header(out: &mut String, name: &str, kind: &str, help: &str) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {kind}");
}

/// A label value, escaped as the exposition format requires: a backslash, a double quote, and a
/// newline are the three characters it names.
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// One endpoint's position in [`KINDS`].
fn kind_index(kind: Endpoint) -> usize {
    match kind {
        Endpoint::Turnstile => 0,
        Endpoint::Clearance => 1,
        Endpoint::FromResponse => 2,
    }
}

/// The `reason` label for a failure the retry policy accepts, as its index in
/// [`RETRY_REASONS`].
fn reason_of(error: &Error) -> Option<usize> {
    match error {
        Error::Network(_) => Some(0),
        Error::Rejected { .. } => Some(1),
        Error::Analysis(_) => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PageDocument;
    use std::collections::BTreeMap;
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

    /// One parsed exposition line: a metric name, its labels, and its value.
    #[derive(Debug, PartialEq)]
    struct Sample {
        name: String,
        labels: BTreeMap<String, String>,
        value: f64,
    }

    /// A strict reader for the format: every sample line is `name{labels} value` or `name
    /// value`, every label value is quoted with only the three escapes the format allows, a
    /// `# HELP` and a `# TYPE` line precede each metric's first sample, and every value is a
    /// number.
    fn parse(exposition: &str) -> Vec<Sample> {
        let mut samples = Vec::new();
        let mut declared: BTreeMap<String, String> = BTreeMap::new();
        for line in exposition.lines() {
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("# HELP ") {
                let name = rest.split(' ').next().expect("a name");
                assert!(
                    !rest[name.len()..].trim().is_empty(),
                    "a help line needs text"
                );
                assert!(
                    declared
                        .insert(name.to_owned(), "help into".to_owned())
                        .is_none()
                );
                continue;
            }
            if let Some(rest) = line.strip_prefix("# TYPE ") {
                let mut parts = rest.split(' ');
                let name = parts.next().expect("a name");
                let kind = parts.next().expect("a type");
                assert!(
                    ["counter", "gauge", "histogram"].contains(&kind),
                    "{kind} is a type"
                );
                let entry = declared.get_mut(name).expect("HELP before TYPE");
                *entry = kind.to_owned();
                continue;
            }
            assert!(!line.starts_with('#'), "{line}");
            let (head, value) = line.rsplit_once(' ').expect("a value");
            let value: f64 = value
                .parse()
                .unwrap_or_else(|_| panic!("{value} is a value"));
            let (name, labels) = match head.split_once('{') {
                Some((name, rest)) => {
                    let rest = rest.strip_suffix('}').expect("labels close");
                    (name.to_owned(), labels(rest))
                }
                None => (head.to_owned(), BTreeMap::new()),
            };
            assert!(
                name.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
                "metric names are [a-zA-Z_][a-zA-Z0-9_]*, not {name}"
            );
            // `_bucket`, `_sum`, and `_count` belong to the family their base name declares.
            let base = ["_bucket", "_sum", "_count"]
                .iter()
                .find_map(|suffix| name.strip_suffix(suffix))
                .unwrap_or(&name);
            assert!(
                declared.get(base).is_some_and(|kind| !kind.is_empty()),
                "{name} has no TYPE line"
            );
            samples.push(Sample {
                name,
                labels,
                value,
            });
        }
        // All nine names are declared by HELP and TYPE lines, whether or not they have a
        // sample yet (`upstream_build_info` has none until a solve reaches the loader).
        for name in [
            "solve_total",
            "solve_duration_seconds",
            "queue_depth",
            "inflight",
            "cancelled_inflight",
            "retry_total",
            "error_total",
            "upstream_build_info",
            "solve_batch_failures_total",
        ] {
            assert!(declared.contains_key(name), "{name} is missing");
        }
        samples
    }

    /// `key="value",key="value"` into a map, unescaping as it goes.
    fn labels(text: &str) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        let mut rest = text;
        while !rest.is_empty() {
            let (key, tail) = rest.split_once('=').expect("a key");
            let tail = tail.strip_prefix('"').expect("a quoted value");
            let mut value = String::new();
            let mut characters = tail.chars();
            loop {
                match characters.next().expect("a closing quote") {
                    '"' => break,
                    '\\' => match characters.next().expect("an escape") {
                        '\\' => value.push('\\'),
                        '"' => value.push('"'),
                        'n' => value.push('\n'),
                        other => panic!("{other} is not an escape the format allows"),
                    },
                    other => value.push(other),
                }
            }
            map.insert(key.to_owned(), value);
            rest = characters.as_str().strip_prefix(',').unwrap_or("");
        }
        map
    }

    fn gauges() -> Gauges {
        Gauges {
            queue_depth: 3,
            inflight: 2,
            cancelled_inflight: 1,
        }
    }

    fn find<'a>(samples: &'a [Sample], name: &str, labels: &[(&str, &str)]) -> &'a Sample {
        samples
            .iter()
            .find(|sample| {
                sample.name == name
                    && labels.iter().all(|(key, value)| {
                        sample.labels.get(*key).map(String::as_str) == Some(*value)
                    })
            })
            .unwrap_or_else(|| panic!("no {name}{labels:?} line"))
    }

    /// The whole exposition parses, every name is declared, and the gauges are the ones the
    /// caller measured — nowhere stored twice.
    #[test]
    fn the_exposition_parses_and_carries_the_gauges() {
        let metrics = Metrics::new();
        let text = metrics.exposition(gauges(), Some("b9d4778be3d9"));
        let samples = parse(&text);
        assert_eq!(find(&samples, "queue_depth", &[]).value, 3.0);
        assert_eq!(find(&samples, "inflight", &[]).value, 2.0);
        assert_eq!(find(&samples, "cancelled_inflight", &[]).value, 1.0);
        assert_eq!(find(&samples, "solve_batch_failures_total", &[]).value, 0.0);
        assert_eq!(
            find(
                &samples,
                "upstream_build_info",
                &[("build", "b9d4778be3d9")]
            )
            .value,
            1.0
        );
        // Every endpoint has both outcomes and a histogram with nine buckets plus `+Inf`.
        for kind in ["turnstile", "clearance", "from_response"] {
            for outcome in ["ok", "error"] {
                assert_eq!(
                    find(
                        &samples,
                        "solve_total",
                        &[("kind", kind), ("outcome", outcome)]
                    )
                    .value,
                    0.0
                );
            }
            let buckets: Vec<_> = samples
                .iter()
                .filter(|sample| {
                    sample.name == "solve_duration_seconds_bucket"
                        && sample.labels.get("kind").map(String::as_str) == Some(kind)
                })
                .collect();
            assert_eq!(buckets.len(), BUCKETS.len() + 1, "{kind}");
            assert_eq!(
                find(&samples, "solve_duration_seconds_count", &[("kind", kind)]).value,
                0.0
            );
        }
    }

    /// A solve lands in `solve_total`, gets its own `kind`, and reaches its bucket, its sum, and
    /// its count.
    #[test]
    fn solves_reach_the_counters_and_the_buckets() {
        let metrics = Metrics::new();
        metrics.solve(
            Endpoint::Turnstile,
            Outcome::Ok,
            Duration::from_millis(3_500),
        );
        metrics.solve(
            Endpoint::Turnstile,
            Outcome::Error,
            Duration::from_secs(200),
        );
        let text = metrics.exposition(gauges(), None);
        let samples = parse(&text);
        assert_eq!(
            find(
                &samples,
                "solve_total",
                &[("kind", "turnstile"), ("outcome", "ok")]
            )
            .value,
            1.0
        );
        assert_eq!(
            find(
                &samples,
                "solve_total",
                &[("kind", "turnstile"), ("outcome", "error")]
            )
            .value,
            1.0
        );
        assert_eq!(
            find(
                &samples,
                "solve_total",
                &[("kind", "clearance"), ("outcome", "ok")]
            )
            .value,
            0.0
        );
        // 3.5 s is in `le="4"` and above, and the 200 s solve only in `+Inf`.
        let bucket = |le: &str| {
            find(
                &samples,
                "solve_duration_seconds_bucket",
                &[("kind", "turnstile"), ("le", le)],
            )
            .value
        };
        assert_eq!(bucket("1"), 0.0);
        assert_eq!(bucket("2"), 0.0);
        assert_eq!(bucket("4"), 1.0);
        assert_eq!(bucket("8"), 1.0);
        assert_eq!(bucket("180"), 1.0);
        assert_eq!(bucket("+Inf"), 2.0);
        assert_eq!(
            find(
                &samples,
                "solve_duration_seconds_count",
                &[("kind", "turnstile")]
            )
            .value,
            2.0
        );
        assert_eq!(
            find(
                &samples,
                "solve_duration_seconds_sum",
                &[("kind", "turnstile")]
            )
            .value,
            203.5
        );
    }

    /// `error_total`'s label domain is the `ErrorCode` enum: every variant has a line, and each
    /// one's label is the code's own wire name. A code added to the enum without a line here
    /// fails the test rather than dropping out of the metric.
    #[test]
    fn every_error_code_is_in_the_domain() {
        let metrics = Metrics::new();
        for code in ErrorCode::ALL {
            metrics.error(code);
        }
        let text = metrics.exposition(gauges(), None);
        let samples = parse(&text);
        let lines: Vec<_> = samples
            .iter()
            .filter(|sample| sample.name == "error_total")
            .collect();
        assert_eq!(lines.len(), ErrorCode::ALL.len());
        for code in ErrorCode::ALL {
            // The same name the JSON body carries, from the contract's own serialization.
            let wire: String =
                serde_json::from_str(&serde_json::to_string(&code).unwrap()).unwrap();
            assert_eq!(wire, code.as_str());
            assert_eq!(
                find(&samples, "error_total", &[("code", &wire)]).value,
                1.0,
                "{wire}"
            );
        }
        // The lines are in `ALL` order and carry no code twice.
        let names: Vec<_> = lines
            .iter()
            .map(|sample| sample.labels["code"].clone())
            .collect();
        let expected: Vec<_> = ErrorCode::ALL.iter().map(|code| code.as_str()).collect();
        assert_eq!(names, expected);
    }

    /// The three gauges are reads, not copies: they change with the gate between two scrapes
    /// with no recording in between.
    #[test]
    fn gauges_are_read_not_stored() {
        let metrics = Metrics::new();
        let first = metrics.exposition(
            Gauges {
                queue_depth: 0,
                inflight: 0,
                cancelled_inflight: 0,
            },
            None,
        );
        let second = metrics.exposition(gauges(), None);
        assert_ne!(first, second);
        assert_eq!(parse(&second).len(), parse(&first).len(), "same lines");
    }

    /// Without a build the metric is absent rather than present with an empty label.
    #[test]
    fn a_missing_build_leaves_the_metric_out() {
        let metrics = Metrics::new();
        let text = metrics.exposition(gauges(), None);
        assert!(
            text.contains("# TYPE upstream_build_info gauge"),
            "declared"
        );
        assert!(
            !text
                .lines()
                .any(|line| line.starts_with("upstream_build_info{")),
            "no sample line"
        );
        let samples = parse(&text);
        assert!(
            samples
                .iter()
                .all(|sample| sample.name != "upstream_build_info")
        );
    }

    /// A build with the three characters the format escapes is still one well-formed label, and
    /// the value survives a round trip.
    #[test]
    fn label_values_are_escaped() {
        let metrics = Metrics::new();
        let build = "a\\b\"c\nd";
        let text = metrics.exposition(gauges(), Some(build));
        assert!(
            text.contains(r#"upstream_build_info{build="a\\b\"c\nd"} 1"#),
            "{text}"
        );
        let samples = parse(&text);
        assert_eq!(
            find(&samples, "upstream_build_info", &[("build", build)]).value,
            1.0
        );
    }

    /// A round is two `upstream_unreachable` answers inside the window: the second counts the
    /// batch, a third in the same window does not count it again, and a later round counts its
    /// own.
    #[test]
    fn batch_failures_count_once_per_round() {
        let metrics = Metrics::new();
        let start = Instant::now();
        let text = || metrics.exposition(gauges(), None);
        let batches = || {
            let samples = parse(&text());
            find(&samples, "solve_batch_failures_total", &[]).value
        };
        // One failure is not a round.
        metrics.upstream_unreachable_at(start);
        assert_eq!(batches(), 0.0);
        metrics.upstream_unreachable_at(start + Duration::from_millis(1));
        assert_eq!(batches(), 1.0, "two in the same millisecond");
        // A third in the same window does not add a second batch.
        metrics.upstream_unreachable_at(start + Duration::from_millis(2));
        assert_eq!(batches(), 1.0);
        // After the window closes, a new round begins with the next failure.
        metrics.upstream_unreachable_at(start + BATCH_WINDOW + Duration::from_millis(1));
        assert_eq!(batches(), 1.0, "the first of a new round");
        metrics.upstream_unreachable_at(start + BATCH_WINDOW + Duration::from_millis(2));
        assert_eq!(batches(), 2.0, "the second of the new round");
    }

    /// Only `upstream_unreachable` opens the window: other codes are counted and nothing more.
    #[test]
    fn other_errors_do_not_form_batches() {
        let metrics = Metrics::new();
        for code in [
            ErrorCode::CloudflareRejected,
            ErrorCode::CloudflareRejected,
            ErrorCode::SolveTimeout,
        ] {
            metrics.error(code);
        }
        let samples = parse(&metrics.exposition(gauges(), None));
        assert_eq!(find(&samples, "solve_batch_failures_total", &[]).value, 0.0);
        assert_eq!(
            find(&samples, "error_total", &[("code", "cloudflare_rejected")]).value,
            2.0
        );
    }

    /// `retry_total` is labelled by the failure, and every failure the retry policy accepts has
    /// a label: a retry that could not be counted would be a blind spot.
    #[test]
    fn every_retried_failure_has_a_reason() {
        use crate::Stage;
        let metrics = Metrics::new();
        let network = Error::Network(anyhow::anyhow!("reset"));
        let refused = Error::Rejected {
            stage: Stage::Interaction,
            error: anyhow::anyhow!("refused"),
        };
        let analysis = Error::Analysis(anyhow::anyhow!("record token field not found"));
        for error in [&network, &refused, &analysis] {
            assert!(
                super::super::retry::should_retry(error, Duration::from_secs(60)),
                "the policy retries it"
            );
            assert!(reason_of(error).is_some(), "so it must have a reason label");
            metrics.retry(error);
        }
        let samples = parse(&metrics.exposition(gauges(), None));
        for reason in RETRY_REASONS {
            assert_eq!(
                find(&samples, "retry_total", &[("reason", reason)]).value,
                1.0,
                "{reason}"
            );
        }
        // A failure the policy does not retry has no label, and recording it changes nothing.
        metrics.retry(&unchallenged());
        let after = parse(&metrics.exposition(gauges(), None));
        assert_eq!(after, samples, "an unlabelled retry is not counted");
    }
}
