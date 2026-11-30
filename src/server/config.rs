//! Configuration from the environment, read once at startup.
//!
//! The service has no flags: every knob is a variable, which suits a container. Bad values
//! refuse to start with the variable named, since a service that silently runs with the wrong
//! concurrency would be worse than one that does not run.

use std::time::Duration;

/// Everything the service needs to run.
#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    /// The profile a request without `profile` uses. It must be one of the built-in ones.
    pub default_profile: String,
    pub max_concurrency: usize,
    pub queue_limit: usize,
    pub queue_wait: Duration,
    /// The default solve budget, which a request's `max_timeout` replaces.
    pub solve_timeout: Duration,
    /// The `RUST_LOG`-style filter for the JSON logs.
    pub log_level: String,
    /// The bearer token callers must send, when the deployment sets one.
    pub token: Option<String>,
}

/// A variable with a bad value.
#[derive(Debug)]
pub struct Invalid {
    pub variable: &'static str,
    pub reason: String,
}

/// The proxy variables wreq would inherit. Upper and lower case, as environments set both.
pub const PROXY_ENV: [&str; 6] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

/// Reads the environment.
///
/// # Errors
///
/// The first variable with a value that does not parse or is out of range. The caller logs
/// [`Invalid::variable`] and [`Invalid::reason`] and refuses to start.
pub fn from_env() -> Result<Config, Invalid> {
    let token = match std::env::var("CFSOLVE_SERVER_TOKEN") {
        Ok(token) if token.is_empty() => Token::Empty,
        Ok(token) => Token::Set(token),
        Err(std::env::VarError::NotPresent) => Token::Unset,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(Invalid {
                variable: "CFSOLVE_SERVER_TOKEN",
                reason: "is not Unicode text".into(),
            });
        }
    };
    Ok(Config {
        host: string("HOST", "0.0.0.0"),
        port: number("PORT", 8080, 1, 65_535)? as u16,
        default_profile: string("DEFAULT_PROFILE", "chrome-158-windows"),
        max_concurrency: number("MAX_CONCURRENCY", 4, 1, 1_024)? as usize,
        queue_limit: number("QUEUE_LIMIT", 32, 0, 100_000)? as usize,
        queue_wait: Duration::from_millis(number("QUEUE_TIMEOUT_MS", 30_000, 0, 3_600_000)?),
        solve_timeout: Duration::from_millis(number("SOLVE_TIMEOUT_MS", 60_000, 35_000, 180_000)?),
        log_level: string("LOG_LEVEL", "info"),
        token: match token {
            Token::Unset => {
                tracing::warn!("CFSOLVE_SERVER_TOKEN unset; the API is open");
                None
            }
            // Set but empty is the unset state, said out loud: serving without authentication
            // by accident is the worst default.
            Token::Empty => {
                tracing::warn!(
                    "CFSOLVE_SERVER_TOKEN is set but empty; treating it as unset, the API is open"
                );
                None
            }
            Token::Set(token) => Some(token),
        },
    })
}

enum Token {
    Unset,
    Empty,
    Set(String),
}

/// Removes the proxy variables, so wreq cannot inherit one. wreq reads them when no proxy is
/// configured and would send `direct` solves through a container's leftover proxy, binding the
/// clearance to an address the caller does not know. Returns the names removed, for the startup
/// log, which is written even when the list is empty so the defense is seen to work.
///
/// # Safety
///
/// No other thread may read or set the environment while this runs: call it before the runtime
/// starts.
pub unsafe fn clear_proxy_env() -> Vec<&'static str> {
    let mut cleared = Vec::new();
    for name in PROXY_ENV {
        if std::env::var_os(name).is_some() {
            // SAFETY: the caller guarantees exclusive access to the environment.
            unsafe { std::env::remove_var(name) };
            cleared.push(name);
        }
    }
    cleared
}

/// The proxy variables present now.
#[cfg(test)]
#[must_use]
pub(crate) fn proxy_env_present() -> Vec<&'static str> {
    PROXY_ENV
        .into_iter()
        .filter(|name| std::env::var_os(name).is_some())
        .collect()
}

fn string(name: &'static str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

fn number(name: &'static str, default: u64, min: u64, max: u64) -> Result<u64, Invalid> {
    let Some(raw) = std::env::var_os(name) else {
        return Ok(default);
    };
    let invalid = |reason: String| Invalid {
        variable: name,
        reason,
    };
    let value: u64 = raw
        .to_string_lossy()
        .trim()
        .parse()
        .map_err(|_| invalid("is not an unsigned integer".into()))?;
    if !(min..=max).contains(&value) {
        return Err(invalid(format!("is outside {min}–{max}")));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Environment changes are process-wide, so every test that touches them takes this lock.
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_vars<T>(vars: &[(&'static str, Option<&str>)], read: impl FnOnce() -> T) -> T {
        let _guard = ENV.lock().expect("the environment lock");
        let previous: Vec<_> = vars
            .iter()
            .map(|(name, _)| (*name, std::env::var_os(name)))
            .collect();
        // SAFETY: the lock serializes every test that touches the environment.
        unsafe {
            for (name, value) in vars {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
        let result = read();
        // SAFETY: as above.
        unsafe {
            for (name, previous) in &previous {
                match previous {
                    Some(previous) => std::env::set_var(name, previous),
                    None => std::env::remove_var(name),
                }
            }
        }
        result
    }

    /// Unset variables take their defaults, and every default is the one the contract states.
    #[test]
    fn defaults_match_the_contract() {
        let names = [
            "HOST",
            "PORT",
            "DEFAULT_PROFILE",
            "MAX_CONCURRENCY",
            "QUEUE_LIMIT",
            "QUEUE_TIMEOUT_MS",
            "SOLVE_TIMEOUT_MS",
            "LOG_LEVEL",
            "CFSOLVE_SERVER_TOKEN",
        ];
        let vars: Vec<_> = names.iter().map(|name| (*name, None)).collect();
        let config = with_vars(&vars, from_env).unwrap();
        assert_eq!(config.host, "0.0.0.0");
        assert_eq!(config.port, 8080);
        assert_eq!(config.max_concurrency, 4);
        assert_eq!(config.queue_limit, 32);
        assert_eq!(config.queue_wait, Duration::from_millis(30_000));
        assert_eq!(config.solve_timeout, Duration::from_millis(60_000));
        assert_eq!(config.log_level, "info");
        assert_eq!(config.token, None);
    }

    /// Set variables are read, and the token's three states are kept apart.
    #[test]
    fn reads_set_variables() {
        let vars = [
            ("PORT", Some("9000")),
            ("MAX_CONCURRENCY", Some(" 8 ")),
            ("QUEUE_LIMIT", Some("0")),
            ("CFSOLVE_SERVER_TOKEN", Some("secret")),
        ];
        let config = with_vars(&vars, from_env).unwrap();
        assert_eq!(config.port, 9000);
        assert_eq!(config.max_concurrency, 8);
        assert_eq!(config.queue_limit, 0);
        assert_eq!(config.token.as_deref(), Some("secret"));
        let config = with_vars(&[("CFSOLVE_SERVER_TOKEN", Some(""))], from_env).unwrap();
        assert_eq!(config.token, None, "an empty token is the unset state");
    }

    /// A value that does not parse or is out of range names the variable and refuses.
    #[test]
    fn bad_values_name_the_variable() {
        for (name, value, reason) in [
            ("PORT", Some("http"), "is not an unsigned integer"),
            ("PORT", Some("0"), "is outside 1–65535"),
            ("MAX_CONCURRENCY", Some("0"), "is outside 1–1024"),
            (
                "SOLVE_TIMEOUT_MS",
                Some("34_999"),
                "is not an unsigned integer",
            ),
            ("SOLVE_TIMEOUT_MS", Some("34000"), "is outside 35000–180000"),
            ("QUEUE_TIMEOUT_MS", Some("-1"), "is not an unsigned integer"),
        ] {
            let error = with_vars(&[(name, value)], from_env).expect_err("refuses");
            assert_eq!(error.variable, name, "{name}={value:?}");
            assert_eq!(error.reason, reason, "{name}={value:?}");
        }
    }

    /// Clearing removes upper and lower case names and reports them.
    #[test]
    fn clearing_removes_every_case() {
        let vars = [
            ("HTTPS_PROXY", Some("http://leftover:3128")),
            ("http_proxy", Some("http://leftover:3128")),
            ("no_proxy", Some("localhost")),
        ];
        with_vars(&vars, || {
            assert_eq!(proxy_env_present(), ["HTTPS_PROXY", "http_proxy"]);
            // SAFETY: the lock is held and no runtime is running.
            let cleared = unsafe { clear_proxy_env() };
            assert_eq!(cleared, ["HTTPS_PROXY", "http_proxy"]);
            assert!(proxy_env_present().is_empty());
            // `no_proxy` is left alone: with no proxy to bypass it changes nothing.
            assert!(std::env::var_os("no_proxy").is_some());
        });
    }
}
