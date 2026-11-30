//! The HTTP service: `cfsolve-server`. Configured entirely by environment variables; see
//! `docs/deploy.md`. Refuses to start when a variable is bad or a built-in profile fails to
//! load or verify, since a service that starts misconfigured looks healthy while solving
//! nothing.

use std::path::Path;

use anyhow::{Context, Result};
use cfsolve::server::{Profiles, Server, from_env};
use tokio::runtime::Builder;

fn main() -> Result<()> {
    let runtime = Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(serve())
}

async fn serve() -> Result<()> {
    // Before any client exists: wreq would otherwise inherit a proxy from the environment.
    // SAFETY: nothing else runs yet.
    let cleared = unsafe { cfsolve::server::clear_proxy_env() };
    let config =
        from_env().map_err(|error| anyhow::anyhow!("{} {}", error.variable, error.reason))?;
    cfsolve::server::logging::init(&config.log_level)
        .with_context(|| format!("LOG_LEVEL {:?} is not a filter directive", config.log_level))?;
    tracing::info!(cleared = cleared.len(), names = ?cleared, "cleared proxy environment variables");
    tracing::info!(
        host = %config.host,
        port = config.port,
        max_concurrency = config.max_concurrency,
        queue_limit = config.queue_limit,
        authentication = config.token.is_some(),
        "starting"
    );
    let profiles = Profiles::load(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles"),
        &config.default_profile,
    )
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    let names: Vec<_> = profiles.names();
    tracing::info!(profiles = ?names, default = %config.default_profile, "profiles loaded and verified");
    let server = Server::new(config, profiles);
    cfsolve::server::run(server).await.map_err(Into::into)
}
