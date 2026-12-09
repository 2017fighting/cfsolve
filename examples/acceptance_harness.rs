//! The acceptance harness for `cfsolve-server` (ticket 06a).
//!
//! Four subcommands. Every solve response the harness records is parsed with the shared
//! contract types before anything else is concluded from it, so a body the contract cannot
//! read fails the run instead of becoming an observation.
//!
//! - `chain --base-url http://127.0.0.1:PORT --out DIR [--retries N]`
//!   Runs the 2026-11-30 SL chain in seven steps. Steps 1, 2 and 4 go to a local mock of the
//!   site's shield form (the real one needs a residential proxy); steps 3, 5 and 7 go to the
//!   real service and, through it, to Cloudflare. Step 5 feeds the challenge page Cloudflare
//!   served to the harness's own `GET https://www.lionairthai.com/` (403) to
//!   `POST /clearance/from-response` as if it were the mock's 429: `ChallengePage::parse`
//!   reads only the HTML and the URL, and research 01 confirmed the two are one path.
//!   `page.status` and whether `page.html` carries `?verify=` are **observations, not
//!   assertions**. See research 06a.
//! - `canary --base-url …`
//!   One blank-page widget solve against Cloudflare's own test sitekey and one `POST
//!   /clearance` against `www.lionairthai.com`. Two VM programs; one passing does not imply
//!   the other. Emits one JSON line per solve and exits non-zero when either fails.
//! - `curve --concurrency 1,4,8 --rounds 5 --server PATH`
//!   Fires `rounds × concurrency` blank-page widget solves and reports p50/p95 wall time and
//!   the server's peak resident set (`VmHWM`). Starts the server itself, one process per
//!   concurrency level with `MAX_CONCURRENCY` set to that level, so each level's peak is its
//!   own. For a server already running, give `--base-url URL --pid PID` instead.
//! - `validate --file resp.json --type TurnstileResponse`
//!   Parses a recorded body with the named contract type.
//!
//! Nothing here touches `shield.lionairthai.com`. Tokens and clearances in the archive are
//! cut to their first 8 characters plus their length.
//!
//! `cargo run --example acceptance_harness --features server -- chain --base-url
//! http://127.0.0.1:18191 --out /tmp/cfsolve-06a/run-1`

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs};

use anyhow::{Context, Result, anyhow, bail, ensure};
use cfsolve::contract::{
    ClearanceResponse, Cookie, ErrorDetails, ErrorResponse, FromResponseResponse, HealthResponse,
    IndexResponse, Page, ReadyResponse, TurnstileResponse,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

/// The site behind Cloudflare's managed challenge. Public; the page Cloudflare serves it is
/// step 5's input.
const LIONAIR: &str = "https://www.lionairthai.com/";
/// Cloudflare's Turnstile troubleshooter, whose public test sitekey is live on the page.
const DEBUG_PAGE: &str = "https://debug.challenges.cloudflare.com/";
/// The profile the service ships: upstream's iOS Safari capture.
const PROFILE: &str = "safari-26-ios";
/// The User-Agent of that profile, for the requests the harness sends itself.
const PROFILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1";
/// The path of the site's form behind the token shield, on the mock.
const VERIFY_PATH: &str = "/shield/verify";
/// The status the mock answers the form POST with, as the capture's did.
const MOCK_STATUS: u16 = 429;
/// How much of a token or clearance the archive keeps.
const REDACTED_PREFIX: usize = 8;
/// The memory beyond which a level is reported against ticket 05's limit.
const RSS_LIMIT_MIB: f64 = 2048.0;

fn main() -> Result<()> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let Some((sub, rest)) = arguments.split_first() else {
        usage();
    };
    let mut flags = Flags::parse(rest)?;
    let command = match sub.as_str() {
        "chain" => Command::Chain {
            base_url: flags.required("base-url")?,
            out: PathBuf::from(flags.required("out")?),
            retries: flags
                .optional("retries")
                .map_or(Ok(2), |value| value.parse())
                .context("`--retries` is a count")?,
        },
        "canary" => Command::Canary {
            base_url: flags.required("base-url")?,
        },
        "curve" => {
            let concurrency: Vec<usize> = flags
                .optional("concurrency")
                .unwrap_or_else(|| "1,4,8".to_owned())
                .split(',')
                .map(|level| level.trim().parse())
                .collect::<Result<_, _>>()
                .context("`--concurrency` is a comma-separated list of counts")?;
            let rounds: usize = flags
                .optional("rounds")
                .unwrap_or_else(|| "5".to_owned())
                .parse()
                .context("`--rounds` is a count")?;
            let server = flags.optional("server").map(PathBuf::from);
            let pid: Option<u32> = match flags.optional("pid") {
                Some(value) => Some(value.parse().context("`--pid` is a process id")?),
                None => None,
            };
            let out = flags.optional("out").map(PathBuf::from);
            ensure!(!concurrency.is_empty(), "`--concurrency` names no level");
            ensure!(
                concurrency.iter().all(|level| (1..=1024).contains(level)),
                "`--concurrency` levels are 1–1024"
            );
            ensure!(rounds >= 1, "`--rounds` is at least 1");
            ensure!(
                server.is_none() || pid.is_none(),
                "give either `--server` or `--pid`, not both"
            );
            // `--base-url` is for a server already running. Without `--pid`, the harness starts
            // its own, so the address is not needed.
            let base_url = match flags.optional("base-url") {
                Some(base_url) => base_url,
                None if server.is_some() || pid.is_some() => String::new(),
                None => bail!(
                    "give `--base-url` and `--pid PID` of a running server, or `--server PATH` to have the harness start one"
                ),
            };
            Command::Curve {
                base_url,
                concurrency,
                rounds,
                server,
                pid,
                out,
            }
        }
        "validate" => Command::Validate {
            file: PathBuf::from(flags.required("file")?),
            kind: flags.required("type")?,
        },
        "help" | "--help" | "-h" => usage(),
        _ => bail!("unknown subcommand {sub:?}; run with `help` for the usage"),
    };
    flags.done()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run(command))
}

fn usage() -> ! {
    eprintln!(
        "acceptance_harness: the cfsolve-server acceptance harness

USAGE:
    acceptance_harness chain    --base-url http://127.0.0.1:PORT --out DIR [--retries N]
    acceptance_harness canary   --base-url http://127.0.0.1:PORT
    acceptance_harness curve    [--concurrency 1,4,8] [--rounds 5] [--out FILE.json]
                               (--server target/debug/cfsolve-server | --base-url URL --pid PID)
    acceptance_harness validate --file resp.json --type TurnstileResponse

TYPES: IndexResponse HealthResponse ReadyResponse TurnstileRequest TurnstileResponse
       ClearanceRequest ClearanceResponse FromResponseRequest FromResponseResponse Cookie
       Page ErrorResponse"
    );
    std::process::exit(2)
}

enum Command {
    Chain {
        base_url: String,
        out: PathBuf,
        retries: u8,
    },
    Canary {
        base_url: String,
    },
    Curve {
        base_url: String,
        concurrency: Vec<usize>,
        rounds: usize,
        server: Option<PathBuf>,
        pid: Option<u32>,
        out: Option<PathBuf>,
    },
    Validate {
        file: PathBuf,
        kind: String,
    },
}

/// `--name value` and `--name=value` arguments.
struct Flags(BTreeMap<String, String>);

impl Flags {
    fn parse(arguments: &[String]) -> Result<Self> {
        let mut values = BTreeMap::new();
        let mut index = 0;
        while let Some(argument) = arguments.get(index) {
            let Some(name) = argument.strip_prefix("--") else {
                bail!("unexpected argument {argument:?}");
            };
            let (name, inline) = match name.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (name, None),
            };
            let value = match inline {
                Some(value) => value,
                None => {
                    index += 1;
                    arguments
                        .get(index)
                        .with_context(|| format!("`--{name}` needs a value"))?
                        .clone()
                }
            };
            ensure!(
                values.insert(name.to_owned(), value).is_none(),
                "`--{name}` is given twice"
            );
            index += 1;
        }
        Ok(Self(values))
    }

    fn required(&mut self, name: &str) -> Result<String> {
        self.0
            .remove(name)
            .with_context(|| format!("`--{name}` is required"))
    }

    fn optional(&mut self, name: &str) -> Option<String> {
        self.0.remove(name)
    }

    fn done(&self) -> Result<()> {
        ensure!(
            self.0.is_empty(),
            "unknown arguments: {}",
            self.0.keys().cloned().collect::<Vec<_>>().join(", ")
        );
        Ok(())
    }
}

async fn run(command: Command) -> Result<()> {
    match command {
        Command::Chain {
            base_url,
            out,
            retries,
        } => chain(&base_url, &out, retries).await,
        Command::Canary { base_url } => canary(&base_url).await,
        Command::Curve {
            base_url,
            concurrency,
            rounds,
            server,
            pid,
            out,
        } => curve(&base_url, &concurrency, rounds, server, pid, out).await,
        Command::Validate { file, kind } => validate(&file, &kind),
    }
}

// ---------------------------------------------------------------------------------------
// The contract
// ---------------------------------------------------------------------------------------

/// The types `--type` and `validate --file` accept, each parsed with the shared contract.
fn parse_as(kind: &str, value: Value) -> Result<Value> {
    // Round trip: a body the type cannot read fails here, and one it can is written back in
    // the type's own shape.
    fn trip<T: DeserializeOwned + Serialize>(value: Value) -> Result<Value> {
        Ok(serde_json::to_value(
            serde_json::from_value::<T>(value).map_err(|error| anyhow!("{error}"))?,
        )?)
    }
    match kind {
        "IndexResponse" => trip::<IndexResponse>(value),
        "HealthResponse" => trip::<HealthResponse>(value),
        "ReadyResponse" => trip::<ReadyResponse>(value),
        "TurnstileRequest" => trip::<cfsolve::contract::TurnstileRequest>(value),
        "TurnstileResponse" => trip::<TurnstileResponse>(value),
        "ClearanceRequest" => trip::<cfsolve::contract::ClearanceRequest>(value),
        "ClearanceResponse" => trip::<ClearanceResponse>(value),
        "FromResponseRequest" => trip::<cfsolve::contract::FromResponseRequest>(value),
        "FromResponseResponse" => trip::<FromResponseResponse>(value),
        "Cookie" => trip::<Cookie>(value),
        "Page" => trip::<Page>(value),
        "ErrorResponse" => trip::<ErrorResponse>(value),
        other => bail!("no contract type named {other}"),
    }
}

/// Holds a recorded body to the contract: it must parse as `kind`, and the round trip must
/// not drop a key, which would mean the response carries a field the contract does not have.
fn validate_value(kind: &str, body: &Value) -> Result<()> {
    let after = parse_as(kind, body.clone())?;
    if let (Some(before), Some(after)) = (body.as_object(), after.as_object()) {
        for key in before.keys() {
            ensure!(
                after.contains_key(key),
                "the body carries `{key}`, which the contract type {kind} does not have"
            );
        }
    }
    Ok(())
}

/// The type a successful body of `path` must parse as.
fn success_type(path: &str) -> &'static str {
    match path {
        "/turnstile" => "TurnstileResponse",
        "/clearance" => "ClearanceResponse",
        "/clearance/from-response" => "FromResponseResponse",
        "/" => "IndexResponse",
        "/health" => "HealthResponse",
        "/ready" => "ReadyResponse",
        _ => "ErrorResponse",
    }
}

fn validate(file: &Path, kind: &str) -> Result<()> {
    let text = fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let value: Value =
        serde_json::from_str(&text).with_context(|| format!("{} is not JSON", file.display()))?;
    validate_value(kind, &value)?;
    println!("{} parses as {kind}", file.display());
    Ok(())
}

// ---------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------

/// A response as the harness records it. Repeated headers are joined with a newline, so
/// every `Set-Cookie` stays apart.
#[derive(Clone, Debug)]
struct Reply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    /// From starting to connect to having read the body.
    elapsed: Duration,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    fn set_cookies(&self) -> Vec<String> {
        self.header("set-cookie").map_or_else(Vec::new, |value| {
            value.split('\n').map(str::to_owned).collect()
        })
    }

    fn json(&self) -> Result<Value> {
        serde_json::from_slice(&self.body).context("the body is not JSON")
    }

    fn text(&self) -> Result<String> {
        String::from_utf8(self.body.clone()).context("the body is not UTF-8")
    }
}

/// Sends one request over a fresh plain HTTP/1.1 connection and reads the whole response.
/// The harness talks HTTP/1.1 without TLS to the service and to the mock, and uses the
/// repository's own client for HTTPS, so that what it sends to Cloudflare is what the
/// profile sends.
async fn http(
    method: &'static str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<Reply> {
    let parsed: cfsolve::Url = url.parse().context("`url` is not absolute")?;
    ensure!(
        parsed.scheme() == "http",
        "{url}: the plain client speaks http only"
    );
    let host = parsed.host_str().context("no host")?;
    let port = parsed.port_or_known_default().context("no port")?;
    let mut target = parsed.path().to_owned();
    if let Some(query) = parsed.query() {
        target.push('?');
        target.push_str(query);
    }
    let started = Instant::now();
    let stream = tokio::time::timeout(Duration::from_secs(30), TcpStream::connect((host, port)))
        .await
        .map_err(|_| anyhow!("connecting to {host}:{port} timed out"))??;
    let mut stream = BufReader::new(stream);
    let mut head =
        format!("{method} {target} HTTP/1.1\r\nhost: {host}:{port}\r\nconnection: close\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{}: {value}\r\n", name.to_ascii_lowercase()));
    }
    head.push_str(&format!(
        "content-length: {}\r\n\r\n",
        body.map_or(0, str::len)
    ));
    let mut bytes = head.into_bytes();
    if let Some(body) = body {
        bytes.extend_from_slice(body.as_bytes());
    }
    stream.get_mut().write_all(&bytes).await?;
    let (status, headers, body) = read_response(&mut stream).await?;
    Ok(Reply {
        status,
        headers,
        body,
        elapsed: started.elapsed(),
    })
}

/// Reads one HTTP/1.1 response: the head, then the body by `Content-Length`, by chunked
/// encoding, or to the end of the connection.
async fn read_response(
    stream: &mut BufReader<TcpStream>,
) -> Result<(u16, BTreeMap<String, String>, Vec<u8>)> {
    let mut head = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        let read = stream.read(&mut byte).await?;
        if read == 0 {
            break;
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            break;
        }
        ensure!(head.len() < 64 * 1024, "the response head is over 64 KiB");
    }
    let head = String::from_utf8(head).context("the response head is not UTF-8")?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .context("an empty response")?
        .split(' ')
        .nth(1)
        .context("no status code")?
        .parse()
        .context("the status code is not a number")?;
    let mut headers = BTreeMap::new();
    for line in lines.filter(|line| !line.is_empty()) {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            match headers.entry(name) {
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    let joined = format!("{}\n{value}", slot.get());
                    slot.insert(joined);
                }
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(value.to_owned());
                }
            }
        }
    }
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok());
    let mut body = Vec::new();
    if chunked {
        loop {
            let size = read_line(stream).await?;
            let size = usize::from_str_radix(size.split(';').next().unwrap_or_default().trim(), 16)
                .context("a chunk size is not hexadecimal")?;
            if size == 0 {
                read_line(stream).await?;
                break;
            }
            let mut chunk = vec![0u8; size + 2];
            stream.read_exact(&mut chunk).await?;
            body.extend_from_slice(&chunk[..size]);
        }
    } else if let Some(length) = length {
        body = vec![0u8; length];
        stream.read_exact(&mut body).await?;
    } else {
        stream.read_to_end(&mut body).await?;
    }
    Ok((status, headers, body))
}

async fn read_line(stream: &mut BufReader<TcpStream>) -> Result<String> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        let read = stream.read(&mut byte).await?;
        ensure!(read > 0, "the connection ended inside a line");
        if byte[0] == b'\n' {
            return Ok(String::from_utf8(line)?);
        }
        if byte[0] != b'\r' {
            line.push(byte[0]);
        }
        ensure!(line.len() < 16 * 1024, "a line is over 16 KiB");
    }
}

/// The error of a non-2xx reply from the service, held to the contract.
fn error_of(reply: &Reply) -> Result<ErrorResponse> {
    let value = reply.json()?;
    validate_value("ErrorResponse", &value)?;
    serde_json::from_value(value).map_err(|error| anyhow!("{error}"))
}

/// A step that failed because the service answered an error.
#[derive(Debug)]
struct StepFailure {
    step: &'static str,
    code: String,
    message: String,
    /// The error's `details`, for the stage and `upstream_status`.
    details: ErrorDetails,
}

impl std::fmt::Display for StepFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the service answered `{}` for {}: {}",
            self.code, self.step, self.message
        )
    }
}

impl std::error::Error for StepFailure {}

/// The `StepFailure` at the bottom of `error`, if any.
fn failure_in(error: &anyhow::Error) -> Option<&StepFailure> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<StepFailure>())
}

/// `POST`s `body` to the service and returns the success body, held to the contract. A
/// non-200 answer is an error carrying the service's code.
async fn solve(base_url: &str, path: &'static str, body: &Value) -> Result<(Value, Reply)> {
    let text = serde_json::to_string(body)?;
    let reply = http(
        "POST",
        &format!("{base_url}{path}"),
        &[
            ("content-type", "application/json"),
            ("accept", "application/json"),
        ],
        Some(&text),
    )
    .await?;
    if reply.status != 200 {
        let error = error_of(&reply)?;
        return Err(StepFailure {
            step: path,
            code: error.error.code.as_str().to_owned(),
            message: error.error.message,
            details: error.error.details.unwrap_or_default(),
        }
        .into());
    }
    let value = reply.json()?;
    validate_value(success_type(path), &value)?;
    Ok((value, reply))
}

/// Waits until the service answers `GET /health` with the contract's body.
async fn wait_ready(base_url: &str, limit: Duration) -> Result<()> {
    let started = Instant::now();
    while started.elapsed() < limit {
        if let Ok(reply) = http(
            "GET",
            &format!("{base_url}/health"),
            &[("accept", "application/json")],
            None,
        )
        .await
            && reply.status == 200
            && let Ok(value) = reply.json()
            && parse_as("HealthResponse", value).is_ok()
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    bail!(
        "the service at {base_url} did not answer /health within {} s",
        limit.as_secs()
    )
}

// ---------------------------------------------------------------------------------------
// The mock of the site's shield form
// ---------------------------------------------------------------------------------------

/// The site's form page, as step 2 receives it: the capture's structure, with the loader the
/// real page links (capture entry 138). The service reads the sitekey from the container and
/// the loader from the `script` tag, as a browser would.
fn form_page(d: &str, sitekey: &str, antiforgery: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>Verifying your request…</title>
<script src="https://challenges.cloudflare.com/turnstile/v0/api.js" async defer></script>
</head>
<body>
<form id="turnstileForm" method="post">
  <input type="hidden" name="d" value="{d}">
  <input type="hidden" name="localhost" value="false">
  <div class="cf-turnstile" data-sitekey="{sitekey}"
       data-appearance="interaction-only"
       data-callback="onTurnstileVerified" data-error-callback="onTurnstileError"></div>
  <input name="__RequestVerificationToken" type="hidden" value="{antiforgery}">
</form>
<script>
function onTurnstileVerified(token) {{ document.getElementById('turnstileForm').submit(); }}
function onTurnstileError() {{ document.getElementById('turnstileForm').submit(); }}
</script>
</body></html>
"#
    )
}

/// The page the mock answers the form POST with, and the `Set-Cookie` lines to send with it.
type Challenge = Arc<Mutex<Option<(String, Vec<String>)>>>;

/// The mock: a local HTTP server standing in for the site's shield host. Its `GET
/// /shield/verify?d=…` is the site's form page and sets the antiforgery cookie; its `POST
/// /shield/verify` answers `MOCK_STATUS` with `cf-mitigated: challenge` and the challenge
/// page Cloudflare served, which is refreshed before every run because its `cRay`,
/// `cITimeS`, `md` and `mdrd` are bound to when it was served.
struct Mock {
    base: String,
    /// The challenge page to serve on the form POST, with its `Set-Cookie` lines.
    challenge: Challenge,
    /// Every request the mock served, in order.
    served: Arc<Mutex<Vec<Value>>>,
    /// The `d` step 1 hands out.
    d: String,
}

impl Mock {
    async fn start(sitekey: String) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let challenge = Arc::new(Mutex::new(None));
        let served = Arc::new(Mutex::new(Vec::new()));
        let (challenge_task, served_task) = (Arc::clone(&challenge), Arc::clone(&served));
        let d = format!("mock-d-{}", random_hex(16));
        let antiforgery = format!("CfDJ8{}{}", random_hex(8), random_hex(32));
        let d_server = d.clone();
        let antiforgery_server = antiforgery.clone();
        let sitekey_task = sitekey.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (challenge, served, d, antiforgery, sitekey) = (
                    Arc::clone(&challenge_task),
                    Arc::clone(&served_task),
                    d_server.clone(),
                    antiforgery_server.clone(),
                    sitekey_task.clone(),
                );
                tokio::spawn(async move {
                    let _ = serve_mock(stream, challenge, served, &d, &antiforgery, &sitekey).await;
                });
            }
        });
        Ok(Self {
            base,
            challenge,
            served,
            d,
        })
    }

    /// Replaces the page the form POST answers with.
    async fn set_challenge(&self, html: String, set_cookies: Vec<String>) {
        *self.challenge.lock().await = Some((html, set_cookies));
    }

    async fn served(&self) -> Vec<Value> {
        self.served.lock().await.clone()
    }
}

/// One connection to the mock.
async fn serve_mock(
    stream: TcpStream,
    challenge: Challenge,
    served: Arc<Mutex<Vec<Value>>>,
    d: &str,
    antiforgery: &str,
    sitekey: &str,
) -> Result<()> {
    let mut stream = BufReader::new(stream);
    let (method, target, request_body) = read_request(&mut stream).await?;
    let path = target.split('?').next().unwrap_or_default();
    let (status, headers, body): (u16, Vec<(&'static str, String)>, Vec<u8>) = match (
        method.as_str(),
        path,
    ) {
        ("GET", VERIFY_PATH) => {
            let html = form_page(d, sitekey, antiforgery);
            (
                200,
                vec![
                    ("content-type", "text/html; charset=utf-8".to_owned()),
                    ("cache-control", "no-store".to_owned()),
                    (
                        "set-cookie",
                        format!(
                            ".AspNetCore.Antiforgery.=mock-{antiforgery}; path=/; secure; samesite=strict; httponly"
                        ),
                    ),
                ],
                html.into_bytes(),
            )
        }
        ("POST", VERIFY_PATH) => {
            let page = challenge
                .lock()
                .await
                .clone()
                .context("the mock has no challenge page to serve")?;
            let mut headers: Vec<(&'static str, String)> = vec![
                ("content-type", "text/html; charset=UTF-8".to_owned()),
                ("cf-mitigated", "challenge".to_owned()),
                ("server", "cloudflare".to_owned()),
                ("cache-control", "private, max-age=0".to_owned()),
            ];
            // The challenge page's own `Set-Cookie` lines, as the capture's 429 carried `__cf_bm`.
            for cookie in page.1 {
                headers.push(("set-cookie", cookie));
            }
            (MOCK_STATUS, headers, page.0.into_bytes())
        }
        _ => (
            404,
            vec![("content-type", "text/plain".to_owned())],
            b"not found".to_vec(),
        ),
    };
    let mut head = format!("HTTP/1.1 {status} X\r\n");
    for (name, value) in &headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(&body);
    stream.get_mut().write_all(&bytes).await?;
    stream.get_mut().shutdown().await?;
    served.lock().await.push(json!({
        "method": method,
        "path": path,
        "query": target.split_once('?').map(|(_, query)| query.to_owned()),
        "status": status,
        "form_body": if method == "POST" { Some(redact_body(&request_body)) } else { None },
    }));
    Ok(())
}

/// Reads a request head and body from the mock's side of the connection.
async fn read_request(stream: &mut BufReader<TcpStream>) -> Result<(String, String, String)> {
    let mut head = String::new();
    loop {
        let line = read_line(stream).await?;
        if line.is_empty() {
            break;
        }
        head.push_str(&line);
        head.push('\n');
        ensure!(head.len() < 64 * 1024, "the request head is over 64 KiB");
    }
    let mut lines = head.lines();
    let first = lines.next().context("an empty request")?;
    let mut parts = first.split(' ');
    let method = parts.next().context("no method")?.to_owned();
    let target = parts.next().context("no target")?.to_owned();
    let length: usize = lines
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim())
        })
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).await?;
    Ok((method, target, String::from_utf8(body)?))
}

/// A form body with every field's value cut, since one of them is the turnstile token.
fn redact_body(body: &str) -> String {
    body.split('&')
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => format!("{name}={}", redact(value)),
            None => pair.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The first `REDACTED_PREFIX` characters of a secret and its length.
fn redact(secret: &str) -> String {
    format!(
        "{}…({} chars)",
        secret.chars().take(REDACTED_PREFIX).collect::<String>(),
        secret.chars().count()
    )
}

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).expect("operating-system entropy");
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

// ---------------------------------------------------------------------------------------
// Live inputs from Cloudflare
// ---------------------------------------------------------------------------------------

/// A client that sends what `safari-26-ios` sends, for the harness's own requests to
/// Cloudflare: the challenge page, the sitekey, and the check of the clearance.
fn browser_client() -> Result<cfsolve::http::BrowserClient> {
    cfsolve::fingerprint::Transport::read(Path::new("profiles/safari-26-ios.json"))?
        .client(None, None)
}

/// The sitekey on Cloudflare's troubleshooter page, read live.
async fn debug_sitekey() -> Result<String> {
    let html = navigate(&browser_client()?, &DEBUG_PAGE.parse()?)
        .await?
        .html;
    let mut keys: Vec<String> = regex::Regex::new("0x4[A-Za-z0-9_-]{20,}")
        .expect("a valid pattern")
        .find_iter(&html)
        .map(|found| found.as_str().to_owned())
        .collect();
    keys.sort();
    keys.dedup();
    ensure!(
        keys.len() == 1,
        "expected one sitekey on {DEBUG_PAGE}, found {}",
        keys.len()
    );
    Ok(keys.remove(0))
}

/// `GET`s `url` with the profile's client, following redirects as the browser does.
async fn navigate(
    client: &cfsolve::http::BrowserClient,
    url: &cfsolve::Url,
) -> Result<cfsolve::PageDocument> {
    cfsolve::http::navigate(client, url)
        .await
        .map_err(|error| anyhow!("{error:#}"))
}

/// The challenge page Cloudflare serves to `GET LIONAIR`, with its status and every cookie the
/// navigation set, fresh. Read with the profile's own client, so the page is the one the
/// service will later see.
async fn fetch_challenge() -> Result<Fetched> {
    let client = browser_client()?;
    let url: cfsolve::Url = LIONAIR.parse()?;
    let document = navigate(&client, &url).await?;
    ensure!(
        document.status.as_u16() == 403 || document.status.as_u16() == 429,
        "{LIONAIR} answered {}: Cloudflare is not challenging this address now; nothing to feed step 5",
        document.status
    );
    ensure!(
        document.html.contains("/cdn-cgi/challenge-platform/")
            && document.html.contains("/orchestrate/"),
        "{LIONAIR} is not a challenge page"
    );
    // The library exposes the jar, not the raw headers, so the `Set-Cookie` lines are rebuilt
    // from it in the syntax the contract asks for. Only cookies, not the response's other
    // headers, so the harness never claims more than it read.
    let set_cookies = client
        .cookies(&document.url)
        .iter()
        .map(|cookie| cookie.to_string())
        .collect();
    Ok(Fetched {
        url: document.url.to_string(),
        status: document.status.as_u16(),
        html: document.html,
        set_cookies,
    })
}

/// A challenge page as the harness fetched it.
struct Fetched {
    url: String,
    status: u16,
    html: String,
    set_cookies: Vec<String>,
}

/// Reads `LIONAIR` with the clearance and the response's `user_agent`, through a client that
/// holds the response's cookies, to check that the clearance unlocks the protected page.
async fn read_protected(cookie_header: &str, user_agent: &str) -> Result<Reply> {
    let client = browser_client()?;
    let url: cfsolve::Url = LIONAIR.parse()?;
    for pair in cookie_header.split("; ") {
        client.add_cookie(pair, &url);
    }
    let started = Instant::now();
    let document = navigate(&client, &url).await?;
    let challenged = document.html.contains("/cdn-cgi/challenge-platform/")
        && document.html.contains("/orchestrate/");
    ensure!(
        user_agent == PROFILE_UA,
        "the response's `user_agent` is not {PROFILE}'s"
    );
    Ok(Reply {
        status: document.status.as_u16(),
        headers: BTreeMap::from([(
            "cf-mitigated".to_owned(),
            if challenged { "challenge" } else { "" }.to_owned(),
        )]),
        body: document.html.into_bytes(),
        elapsed: started.elapsed(),
    })
}

// ---------------------------------------------------------------------------------------
// chain
// ---------------------------------------------------------------------------------------

/// One step's record.
#[derive(Serialize, Debug)]
struct StepRecord {
    step: u8,
    name: &'static str,
    status: Option<u16>,
    duration_ms: Option<u64>,
    is_429: bool,
    has_verify: bool,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    notes: Vec<String>,
}

/// The chain's run record, written to `DIR/summary.json`.
#[derive(Serialize, Debug)]
struct Summary {
    started_at: i64,
    finished_at: i64,
    steps: Vec<StepRecord>,
    /// The observation of step 5 that the ticket asks for.
    step5: Step5,
    /// How many POSTs the mock received. One is step 4's; a second would be the clearance form,
    /// which cannot arrive: the service submits the form to the URL it was given,
    /// `www.lionairthai.com`, not to the mock.
    mock_posts: usize,
    /// Whether the mock received the clearance form, which it cannot.
    mock_saw_clearance_form: bool,
}

#[derive(Serialize, Debug)]
struct Step5 {
    /// The status of the page the clearance form's POST returned.
    page_status: u16,
    /// The page's final address.
    page_url: String,
    /// Whether `page.html` contains `?verify=`.
    has_verify: bool,
    /// Whether `page.html` is the site's small SPA shell, the cleared page of research 03b.
    is_cleared_page: bool,
    /// The page's size.
    html_bytes: usize,
}

/// Runs the chain once, archiving to `out/chain-N`. `attempt` numbers the directory.
async fn chain(base_url: &str, out: &Path, attempts: u8) -> Result<()> {
    let mut last: Option<anyhow::Error> = None;
    for attempt in 1..=attempts {
        match chain_once(base_url, out, attempt).await {
            Ok(()) => return Ok(()),
            Err(error) => {
                let retry = failure_in(&error)
                    .is_some_and(|failure| failure.code == "upstream_unreachable");
                eprintln!("chain: attempt {attempt} failed: {error:#}");
                if retry && attempt < attempts {
                    eprintln!(
                        "chain: `upstream_unreachable` is the known connect flakiness; retrying with fresh pages"
                    );
                    continue;
                }
                last = Some(error);
                break;
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("the chain did not run")))
}

/// A chain run's steps, archived whether the run finishes or fails: the steps that did finish,
/// and the service's error, are what the ticket's four-way classification is made from.
struct Steps {
    dir: PathBuf,
    started_at: i64,
    steps: Vec<StepRecord>,
}

impl Steps {
    fn push(&mut self, step: StepRecord) {
        self.steps.push(step);
    }

    /// Writes the failure record before the error goes back to the caller.
    fn failed(&self, error: &anyhow::Error) {
        let failure = match failure_in(error) {
            Some(failure) => json!({
                "step": failure.step,
                "code": failure.code,
                "message": failure.message,
                "details": failure.details,
            }),
            None => json!({ "message": format!("{error:#}") }),
        };
        let record = json!({ "started_at": self.started_at, "finished_at": now_ms(), "steps": self.steps, "failure": failure });
        let _ = fs::write(
            self.dir.join("failure.json"),
            serde_json::to_vec_pretty(&record).unwrap_or_default(),
        );
    }
}

async fn chain_once(base_url: &str, out: &Path, attempt: u8) -> Result<()> {
    let dir = out.join(format!("chain-{attempt}"));
    fs::create_dir_all(&dir)?;
    let started = now_ms();
    let mut steps = Steps {
        dir: dir.clone(),
        started_at: started,
        steps: Vec::new(),
    };
    let result = chain_steps(base_url, &dir, &mut steps).await;
    if let Err(error) = &result {
        steps.failed(error);
    }
    result
}

/// The seven steps, archiving to `dir`. Each finished step is recorded as it completes, so a
/// failure leaves the earlier ones on file.
async fn chain_steps(base_url: &str, dir: &Path, steps: &mut Steps) -> Result<()> {
    let mut exchanges: Vec<Value> = Vec::new();
    let sitekey = debug_sitekey().await.context("reading the test sitekey")?;
    let challenge = fetch_challenge()
        .await
        .context("fetching the challenge page")?;
    let mock = Mock::start(sitekey.clone()).await?;
    mock.set_challenge(challenge.html.clone(), challenge.set_cookies.clone())
        .await;

    // 1. The caller asks the site for `d`. The mock mints it.
    let (d, t) = (mock.d.clone(), Instant::now());
    steps.push(StepRecord {
        step: 1,
        name: "GET /Get/ShieldToken (mock)",
        status: Some(200),
        duration_ms: Some(t.elapsed().as_millis() as u64),
        is_429: false,
        has_verify: false,
        outcome: "ok",
        notes: vec![format!("d={}", redact(&d))],
    });

    // 2. The caller follows to the shield form, which sets the antiforgery cookie.
    let started_step = Instant::now();
    let verify_url = mock.base.clone() + VERIFY_PATH;
    let form = http(
        "GET",
        &format!("{verify_url}?d={d}"),
        &[("accept", "text/html")],
        None,
    )
    .await?;
    let form_html = form.text()?;
    ensure!(
        form.status == 200,
        "step 2: the form answered {}",
        form.status
    );
    ensure!(
        form_html.contains("cf-turnstile") && form_html.contains("__RequestVerificationToken"),
        "step 2: the form page is not the site's"
    );
    let antiforgery_cookie = form
        .set_cookies()
        .into_iter()
        .find(|cookie| cookie.starts_with(".AspNetCore.Antiforgery"))
        .context("step 2: no antiforgery cookie")?;
    steps.push(record(
        2,
        "GET /shield/verify?d=… (mock)",
        &form,
        false,
        started_step,
    ));

    // 3. The widget on the form page, solved by the real service for the real sitekey.
    let started_step = Instant::now();
    let (token_body, token_reply) = solve(
        base_url,
        "/turnstile",
        &json!({
            "url": format!("{verify_url}?d={d}"),
            "page_source": "html",
            "html": form_html,
            "proxy": "direct",
            "profile": PROFILE,
        }),
    )
    .await
    .map_err(|error| anyhow!("step 3 (POST /turnstile, page_source=html): {error:#}"))?;
    let token = token_body["token"]
        .as_str()
        .context("step 3: no token")?
        .to_owned();
    exchanges.push(json!({"step": 3, "request": {"url": format!("{verify_url}?d={d}"), "page_source": "html", "html_bytes": form_html.len(), "proxy": "direct", "profile": PROFILE}, "status": token_reply.status, "duration_ms": token_reply.elapsed.as_millis() as u64, "response": redacted(&token_body)}));
    steps.push(record(
        3,
        "POST /turnstile (service, html)",
        &token_reply,
        false,
        started_step,
    ));

    // 4. The caller posts the form with the token. The mock answers the challenge page with 429.
    let started_step = Instant::now();
    let antiforgery = hidden_field(&form_html, "__RequestVerificationToken")
        .context("step 2: the form has no antiforgery field")?;
    let form_body = format!(
        "d={d}&localhost=false&cf-turnstile-response={token}&__RequestVerificationToken={antiforgery}"
    );
    let challenged = http(
        "POST",
        &format!("{verify_url}?d={d}"),
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("cookie", &antiforgery_cookie),
            ("origin", &mock.base),
            ("referer", &format!("{verify_url}?d={d}")),
        ],
        Some(&form_body),
    )
    .await?;
    ensure!(
        challenged.status == MOCK_STATUS,
        "step 4: the mock answered {}, not {MOCK_STATUS}",
        challenged.status
    );
    ensure!(
        challenged.header("cf-mitigated") == Some("challenge"),
        "step 4: no `cf-mitigated: challenge`"
    );
    steps.push(record(
        4,
        "POST /shield/verify with the token (mock)",
        &challenged,
        true,
        started_step,
    ));

    // 5. The 429 page goes to the service. The URL is the origin the page belongs to: the
    // page is Cloudflare's answer to `www.lionairthai.com`, and its challenge is bound to that
    // zone. The mock's own `Set-Cookie` lines go along, as the ticket requires.
    let set_cookies = [challenged.set_cookies(), vec![antiforgery_cookie]].concat();
    let (clearance_body, clearance_reply) = solve(
        base_url,
        "/clearance/from-response",
        &json!({
            "url": challenge.url,
            "html": challenge.html,
            "status": challenge.status,
            "set_cookies": set_cookies,
            "proxy": "direct",
            "profile": PROFILE,
        }),
    )
    .await
    .map_err(|error| anyhow!("step 5 (POST /clearance/from-response): {error:#}"))?;
    let page = &clearance_body["page"];
    let page_html = page["html"].as_str().unwrap_or_default();
    let has_verify = page_html.contains("?verify=");
    let step5 = Step5 {
        page_status: page["status"].as_u64().unwrap_or_default() as u16,
        page_url: page["url"].as_str().unwrap_or_default().to_owned(),
        has_verify,
        is_cleared_page: page_html.contains("Thai Lion Air") && page_html.len() < 10_000,
        html_bytes: page_html.len(),
    };
    exchanges.push(json!({"step": 5, "request": {"url": challenge.url, "html_bytes": challenge.html.len(), "status": challenge.status, "set_cookies": set_cookies.len(), "proxy": "direct", "profile": PROFILE}, "status": clearance_reply.status, "duration_ms": clearance_reply.elapsed.as_millis() as u64, "response": redacted(&clearance_body)}));
    steps.push(StepRecord {
        step: 5,
        name: "POST /clearance/from-response (service)",
        status: Some(clearance_reply.status),
        duration_ms: Some(clearance_reply.elapsed.as_millis() as u64),
        is_429: step5.page_status == 429,
        has_verify,
        outcome: "ok",
        notes: vec![
            format!(
                "page.status={} page.url={}",
                step5.page_status, step5.page_url
            ),
            format!("?verify= {}", if has_verify { "present" } else { "absent" }),
            format!(
                "cleared page: {}",
                if step5.is_cleared_page { "yes" } else { "no" }
            ),
        ],
    });
    fs::write(dir.join("step5-page.html"), page_html)?;
    let user_agent = clearance_body["user_agent"]
        .as_str()
        .context("step 5: no user_agent")?
        .to_owned();
    let cookie_header = clearance_body["cookie_header"]
        .as_str()
        .context("step 5: no cookie_header")?
        .to_owned();

    // 6. The observation of step 5, recorded above: not an assertion. There is no exchange.

    // 7. The clearance unlocks the protected page when read with the response's `user_agent`.
    let protected = read_protected(&cookie_header, &user_agent).await?;
    let protected_ok = protected.status == 200;
    steps.push(StepRecord {
        step: 7,
        name: "GET www.lionairthai.com/ with the clearance (harness)",
        status: Some(protected.status),
        duration_ms: Some(protected.elapsed.as_millis() as u64),
        is_429: false,
        has_verify: false,
        outcome: if protected_ok { "ok" } else { "FAILED" },
        notes: vec![format!("user_agent={user_agent}")],
    });

    // The mock saw one POST: step 4's, the harness's own. A second one would be the clearance
    // form, which the service would only send to the mock had it been given the mock's URL.
    let mock_served = mock.served().await;
    let mock_posts = mock_served
        .iter()
        .filter(|entry| entry["method"] == "POST")
        .count();
    let mock_saw_clearance_form = mock_posts > 1;
    let summary = Summary {
        started_at: steps.started_at,
        finished_at: now_ms(),
        steps: std::mem::take(&mut steps.steps),
        step5,
        mock_posts,
        mock_saw_clearance_form,
    };
    fs::write(
        dir.join("summary.json"),
        serde_json::to_vec_pretty(&summary)?,
    )?;
    fs::write(
        dir.join("exchanges.json"),
        serde_json::to_vec_pretty(&exchanges)?,
    )?;
    fs::write(
        dir.join("mock-served.json"),
        serde_json::to_vec_pretty(&mock_served)?,
    )?;
    fs::write(dir.join("challenge.html"), &challenge.html)?;
    println!("{}", serde_json::to_string_pretty(&summary)?);
    ensure!(
        protected_ok,
        "step 7: the protected page answered {} with the clearance",
        protected.status
    );
    Ok(())
}

/// The value of a hidden input, as a form would submit it.
fn hidden_field(html: &str, name: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r#"(?s)<input[^>]*name=["']{name}["'][^>]*>"#)).ok()?;
    let tag = re.find(html)?.as_str();
    let value = regex::Regex::new(r#"value=["']([^"']*)["']"#)
        .ok()?
        .captures(tag)?;
    Some(value.get(1)?.as_str().to_owned())
}

/// A step's record from a plain exchange.
fn record(
    step: u8,
    name: &'static str,
    reply: &Reply,
    is_429: bool,
    started: Instant,
) -> StepRecord {
    StepRecord {
        step,
        name,
        status: Some(reply.status),
        duration_ms: Some(started.elapsed().as_millis() as u64),
        is_429: is_429 || reply.status == 429,
        has_verify: false,
        outcome: "ok",
        notes: Vec::new(),
    }
}

/// A JSON value with its secrets cut: every value under a key naming a secret, and every
/// cookie value, is replaced by its first characters and its length.
fn redacted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, inner) in map {
                let secret = matches!(key.as_str(), "token" | "cf_clearance" | "cookie_header");
                let inner = if secret && let Some(text) = inner.as_str() {
                    Value::String(redact(text))
                } else {
                    redacted(inner)
                };
                out.insert(key.clone(), inner);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redacted).collect()),
        Value::String(text) => Value::String(text.clone()),
        other => other.clone(),
    }
}

/// Milliseconds since the Unix epoch.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

// ---------------------------------------------------------------------------------------
// canary
// ---------------------------------------------------------------------------------------

/// One canary solve's result, one JSON line.
#[derive(Serialize, Debug)]
struct CanaryLine {
    kind: &'static str,
    outcome: &'static str,
    duration_ms: u64,
    attempts: u8,
    /// The service's error code, `ok` on success.
    code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<String>,
}

/// Two solves against Cloudflare through the service: a blank-page widget and a GET
/// navigation challenge page. The two use different VM programs, so both are run.
async fn canary(base_url: &str) -> Result<()> {
    let sitekey = debug_sitekey().await.context("reading the test sitekey")?;
    let mut failures = 0;
    for kind in ["widget", "challenge_page"] {
        let (path, body): (&'static str, Value) = match kind {
            "widget" => (
                "/turnstile",
                json!({ "url": DEBUG_PAGE, "page_source": "blank", "sitekey": sitekey, "proxy": "direct", "profile": PROFILE }),
            ),
            _ => (
                "/clearance",
                json!({ "url": LIONAIR, "proxy": "direct", "profile": PROFILE, "include_response": false }),
            ),
        };
        let line = match solve(base_url, path, &body).await {
            Ok((value, reply)) => CanaryLine {
                kind,
                outcome: "ok",
                duration_ms: value["duration_ms"]
                    .as_u64()
                    .unwrap_or(reply.elapsed.as_millis() as u64),
                attempts: value["attempts"].as_u64().unwrap_or_default() as u8,
                code: "ok".to_owned(),
                stage: None,
            },
            Err(error) => {
                failures += 1;
                let Some(failure) = failure_in(&error) else {
                    return Err(error);
                };
                CanaryLine {
                    kind,
                    outcome: "failed",
                    duration_ms: 0,
                    attempts: 0,
                    code: failure.code.clone(),
                    stage: failure.details.stage.clone(),
                }
            }
        };
        println!("{}", serde_json::to_string(&line)?);
    }
    ensure!(failures == 0, "{failures} canary solve(s) failed");
    Ok(())
}

// ---------------------------------------------------------------------------------------
// curve
// ---------------------------------------------------------------------------------------

/// One concurrency level's measurements, one JSON line.
#[derive(Clone, Serialize, Debug)]
struct CurveLevel {
    concurrency: usize,
    rounds: usize,
    samples: usize,
    p50_ms: u64,
    p95_ms: u64,
    p50_queue_wait_ms: u64,
    /// How many solves failed, by the service's code.
    failures: BTreeMap<String, usize>,
    /// The server's peak resident set over the level, in MiB.
    peak_rss_mib: f64,
    /// The server's resident set after the last solve of the level settled, in MiB. Well
    /// below the peak, memory returns between solves; close to it, it is retained.
    rss_after_mib: f64,
    /// The server's resident set when the level started.
    rss_before_mib: f64,
    /// The server's peak before the level, so a level's own growth can be read.
    hwm_before_mib: f64,
    /// The solves' durations in milliseconds, in order.
    durations_ms: Vec<u64>,
}

/// Fires the rounds and measures the service's memory, one level at a time.
async fn curve(
    base_url: &str,
    levels: &[usize],
    rounds: usize,
    server: Option<PathBuf>,
    pid: Option<u32>,
    out: Option<PathBuf>,
) -> Result<()> {
    let sitekey = debug_sitekey().await.context("reading the test sitekey")?;
    let mut lines = Vec::new();
    for level in levels {
        // Each level gets its own server, so `VmHWM` is that level's and no other's.
        let (spawned, url, pid) = match (&server, pid) {
            (Some(path), None) => {
                let spawned = spawn_server(path, *level).await?;
                let url = spawned.url.clone();
                let pid = spawned.child.id();
                (Some(spawned), url, pid)
            }
            (None, Some(pid)) => (None, base_url.to_owned(), pid),
            (None, None) => unreachable!("refused above"),
            (Some(_), Some(_)) => unreachable!("refused above"),
        };
        // One proxy key per concurrent solve. The service runs one solve at a time per
        // `proxy`, and `direct` is one key, so concurrency needs as many keys as solves. Each
        // is a local pass-through that connects directly: same exit address, real proxy path.
        let proxies = PassThrough::start(*level).await?;
        let line = measure_level(&url, pid, *level, rounds, &sitekey, &proxies).await?;
        lines.push(line.clone());
        println!("{}", serde_json::to_string(&line)?);
        if let Some(spawned) = &spawned {
            println!(
                "server log: {} (stderr: {})",
                spawned.log.display(),
                spawned.log.with_extension("err").display()
            );
        }
        if line.peak_rss_mib > RSS_LIMIT_MIB {
            println!(
                "WARNING: peak RSS {:.0} MiB at concurrency {} exceeds the {:.0} MiB limit; revisit ticket 05's memory limit",
                line.peak_rss_mib, line.concurrency, RSS_LIMIT_MIB
            );
        }
        drop(spawned);
    }
    if let Some(out) = out {
        let mut text = String::new();
        for line in &lines {
            text.push_str(&serde_json::to_string(line)?);
            text.push('\n');
        }
        fs::write(out, text)?;
    }
    Ok(())
}

/// Local pass-through proxies, one listener per key, each connecting directly. `CONNECT`
/// tunnels are piped byte for byte, so the service's TLS to Cloudflare is unchanged.
struct PassThrough {
    /// `http://127.0.0.1:port`, one per key.
    keys: Vec<String>,
}

impl PassThrough {
    async fn start(count: usize) -> Result<Self> {
        let mut keys = Vec::with_capacity(count);
        for _ in 0..count {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            keys.push(format!("http://{}", listener.local_addr()?));
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let _ = tunnel(stream).await;
                    });
                }
            });
        }
        Ok(Self { keys })
    }

    /// The proxy for the `slot`th concurrent solve.
    fn key(&self, slot: usize) -> &str {
        &self.keys[slot % self.keys.len()]
    }
}

/// Serves one proxied connection: a `CONNECT host:port` is tunnelled; anything else is
/// refused, since the service only sends `CONNECT` to an `http://` proxy for `https://`.
async fn tunnel(mut client: TcpStream) -> Result<()> {
    let mut reader = BufReader::new(client);
    let mut head = String::new();
    loop {
        let line = read_line(&mut reader).await?;
        if line.is_empty() {
            break;
        }
        if head.is_empty() {
            head = line;
        }
    }
    let mut parts = head.split(' ');
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default().to_owned(),
    );
    if method != "CONNECT" {
        reader.get_mut().write_all(b"HTTP/1.1 405 Only CONNECT is supported\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await?;
        return Ok(());
    }
    let mut upstream = TcpStream::connect(&target)
        .await
        .with_context(|| format!("the proxy cannot reach {target}"))?;
    client = reader.into_inner();
    client
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;
    // Byte for byte in both directions until either side closes.
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

/// A server the harness started, killed when dropped.
struct Spawned {
    child: Child,
    url: String,
    log: PathBuf,
}

impl Drop for Spawned {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts the service on a free port with `MAX_CONCURRENCY` set to `level`, logging to a
/// file next to the binary's working directory.
async fn spawn_server(binary: &Path, level: usize) -> Result<Spawned> {
    let port = free_port().await?;
    let log = env::temp_dir().join(format!(
        "cfsolve-server-curve-c{level}-{}.log",
        random_hex(4)
    ));
    let child = std::process::Command::new(binary)
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("MAX_CONCURRENCY", level.to_string())
        .env("DEFAULT_PROFILE", PROFILE)
        .env("LOG_LEVEL", "info")
        .env_remove("CFSOLVE_SERVER_TOKEN")
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY")
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("all_proxy")
        .stdout(Stdio::from(fs::File::create(&log)?))
        .stderr(Stdio::from(fs::File::create(log.with_extension("err"))?))
        .spawn()
        .with_context(|| format!("starting {}", binary.display()))?;
    Ok(Spawned {
        child,
        url: format!("http://127.0.0.1:{port}"),
        log,
    })
}

/// A TCP port nobody is listening on: bound, read, and released.
async fn free_port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port())
}

/// `VmHWM` of `pid`, its peak resident set in KiB since it started.
fn peak_rss_kib(pid: u32) -> Result<u64> {
    proc_status(pid)?
        .get("VmHWM")
        .copied()
        .context("no VmHWM in /proc/<pid>/status")
}

/// `VmRSS` of `pid`, its resident set now, in KiB.
fn rss_kib(pid: u32) -> Result<u64> {
    proc_status(pid)?
        .get("VmRSS")
        .copied()
        .context("no VmRSS in /proc/<pid>/status")
}

/// The `Name: value kB` lines of `/proc/<pid>/status` as a map of KiB.
fn proc_status(pid: u32) -> Result<BTreeMap<String, u64>> {
    let text = fs::read_to_string(format!("/proc/{pid}/status"))
        .with_context(|| format!("reading /proc/{pid}/status"))?;
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let kib = value
            .trim()
            .strip_suffix("kB")
            .map(str::trim)
            .and_then(|value| value.parse().ok());
        if let Some(kib) = kib {
            fields.insert(name.to_owned(), kib);
        }
    }
    Ok(fields)
}

fn mib(kib: u64) -> f64 {
    kib as f64 / 1024.0
}

/// The nearest-rank percentile of `sorted`, which is in order.
fn percentile(sorted: &[u64], fraction: f64) -> u64 {
    sorted
        .get(((fraction * sorted.len() as f64).ceil() as usize).saturating_sub(1))
        .copied()
        .unwrap_or(0)
}

/// One solve's wall time, queue wait, and the service's error code when it failed.
struct Sample {
    elapsed_ms: u64,
    queue_wait_ms: u64,
    code: Option<String>,
}

/// One `POST /turnstile` for the curve, measured from the harness's side.
async fn sample(base_url: Arc<str>, body: Value) -> Result<Sample> {
    let reply = http(
        "POST",
        &format!("{base_url}/turnstile"),
        &[
            ("content-type", "application/json"),
            ("accept", "application/json"),
        ],
        Some(&serde_json::to_string(&body)?),
    )
    .await?;
    if reply.status != 200 {
        let error = error_of(&reply)?;
        return Ok(Sample {
            elapsed_ms: reply.elapsed.as_millis() as u64,
            queue_wait_ms: 0,
            code: Some(error.error.code.as_str().to_owned()),
        });
    }
    let value = reply.json()?;
    validate_value("TurnstileResponse", &value)?;
    Ok(Sample {
        elapsed_ms: reply.elapsed.as_millis() as u64,
        queue_wait_ms: value["queue_wait_ms"].as_u64().unwrap_or(0),
        code: None,
    })
}

/// Runs `rounds × concurrency` solves and reads the service's memory around them.
async fn measure_level(
    base_url: &str,
    pid: u32,
    level: usize,
    rounds: usize,
    sitekey: &str,
    proxies: &PassThrough,
) -> Result<CurveLevel> {
    wait_ready(base_url, Duration::from_secs(60)).await?;
    let hwm_before = peak_rss_kib(pid)?;
    let rss_before = rss_kib(pid)?;
    let mut durations = Vec::with_capacity(rounds * level);
    let mut waits = Vec::with_capacity(rounds * level);
    let mut failures: BTreeMap<String, usize> = BTreeMap::new();
    for _ in 0..rounds {
        let mut round = Vec::with_capacity(level);
        for slot in 0..level {
            let body = json!({ "url": DEBUG_PAGE, "page_source": "blank", "sitekey": sitekey, "proxy": proxies.key(slot), "profile": PROFILE });
            round.push(tokio::spawn(sample(Arc::from(base_url), body)));
        }
        for task in round {
            let sample = task.await??;
            durations.push(sample.elapsed_ms);
            waits.push(sample.queue_wait_ms);
            if let Some(code) = sample.code {
                *failures.entry(code).or_default() += 1;
            }
        }
    }
    let peak = peak_rss_kib(pid)?;
    // Give a cancelled solve's background work its grace, then read what stayed resident.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let after = rss_kib(pid)?;
    let mut sorted = durations.clone();
    sorted.sort_unstable();
    let mut waits_sorted = waits.clone();
    waits_sorted.sort_unstable();
    Ok(CurveLevel {
        concurrency: level,
        rounds,
        samples: durations.len(),
        p50_ms: percentile(&sorted, 0.5),
        p95_ms: percentile(&sorted, 0.95),
        p50_queue_wait_ms: percentile(&waits_sorted, 0.5),
        failures,
        peak_rss_mib: mib(peak),
        rss_after_mib: mib(after),
        rss_before_mib: mib(rss_before),
        hwm_before_mib: mib(hwm_before),
        durations_ms: durations,
    })
}
