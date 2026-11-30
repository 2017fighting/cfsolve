//! Structured JSON logs, and the request id that ties a response to its lines.
//!
//! One object per line, with a fixed set of fields. Every line that belongs to a request
//! carries `request_id`; the solve's summary carries `kind`, `profile`, `proxy_host` (without
//! credentials), `status`, `duration_ms`, `queue_wait_ms`, `attempts`, and `code`. A proxy's
//! credentials, a turnstile token, a `cf_clearance` value, and page HTML never reach a log
//! line: the proxy is redacted where it is parsed, and the others are never logged.

use std::sync::LazyLock;

use regex::Regex;

/// The request id header, which callers may send and always receive.
pub const REQUEST_ID: &str = "x-request-id";

/// The longest request id accepted from a caller.
pub const REQUEST_ID_MAX: usize = 128;

static PRINTABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[!-~]+$").expect("a static regex"));

/// The request id for a request: the caller's, when it is printable ASCII up to
/// [`REQUEST_ID_MAX`], else a fresh one. A caller's id that cannot be logged safely is
/// replaced rather than echoed.
#[must_use]
pub fn request_id(incoming: Option<&str>) -> String {
    match incoming {
        Some(id)
            if id.len() <= REQUEST_ID_MAX && PRINTABLE.is_match(id) && !id.contains(['{', '}']) =>
        {
            id.to_owned()
        }
        _ => new_request_id(),
    }
}

/// A request id of 16 random bytes in lowercase hex.
#[must_use]
pub fn new_request_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("operating-system entropy for a request id");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Stamps each line with the UTC time in RFC 3339.
struct Rfc3339;

impl tracing_subscriber::fmt::time::FormatTime for Rfc3339 {
    fn format_time(
        &self,
        output: &mut tracing_subscriber::fmt::format::Writer<'_>,
    ) -> std::fmt::Result {
        write!(output, "{}", chrono::Utc::now().to_rfc3339())
    }
}

/// Installs the JSON subscriber filtered by `level`, a `RUST_LOG`-style directive.
///
/// # Errors
///
/// When the directive does not parse, such as a typo in a target name.
pub fn init(level: &str) -> Result<(), tracing_subscriber::filter::ParseError> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let filter = tracing_subscriber::EnvFilter::try_new(level)?;
    let json = tracing_subscriber::fmt::layer()
        .json()
        // System time as an RFC 3339 string, without pulling the `time` crate in.
        .with_timer(Rfc3339)
        .with_target(true)
        .with_span_list(false)
        .with_file(false)
        .with_line_number(false);
    tracing_subscriber::registry()
        .with(filter)
        .with(json)
        .init();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid caller id passes through unchanged; anything else is replaced.
    #[test]
    fn request_ids_are_passed_through_or_replaced() {
        assert_eq!(request_id(Some("abc-123")), "abc-123");
        let long = "a".repeat(REQUEST_ID_MAX);
        assert_eq!(request_id(Some(&long)), long);
        let too_long = "a".repeat(REQUEST_ID_MAX + 1);
        let replaced = request_id(Some(&too_long));
        assert_ne!(replaced, too_long);
        assert_eq!(replaced.len(), 32);
        for bad in ["", "has space", "tab\there", "new\nline", "ünïcode", "{x}"] {
            let replaced = request_id(Some(bad));
            assert_eq!(replaced.len(), 32, "{bad:?}");
            assert!(replaced.bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
    }

    /// A generated id is 16 bytes of lowercase hex, and two differ.
    #[test]
    fn generated_ids_are_hex_and_differ() {
        let a = new_request_id();
        let b = new_request_id();
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(
            a.bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
    }
}
