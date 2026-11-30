# Usability verification — 2026-11-30

A one-off snapshot: does this checkout of cfsolve build, pass its own tests, and
actually solve a live widget and a live challenge page? Numbers below are from a
single session on one host; a new Cloudflare build or an expired profile will
move them.

## Verdict

Usable. All offline checks pass, a Turnstile widget returns a token, and a
managed-challenge page yields a `cf_clearance` that a plain HTTP client can use
to read the protected page.

One real defect surfaced: ~1 in 3 CLI runs against
`challenges.cloudflare.com` aborted during connect with `unexpected EOF`. It is
the retryable `Error::Network` case, and a retry always succeeded.

## Environment

| Item | Value |
| --- | --- |
| Commit | `3d2f67e` (fix for new build) |
| Toolchain declared | `rust-toolchain.toml` → 1.98.0 |
| Toolchain used | rustc 1.100.0 (0ef1bc386 2026-11-09), cargo 1.100.0 |
| Registry | `rsproxy.cn` sparse mirror (reachable, HTTP 200) |
| Host | 12 cores, 9 GiB RAM, Linux |
| Profile | `profiles/safari-26-ios.json` + `profiles/safari-26-ios/` |
| Profile identity | Safari 26.6.3, iPhone, iOS 18.7 |
| Cloudflare `api.js` build | `b9d4778be3d9` (identical in both scenarios) |
| Network | direct, no proxy env vars |

## A. Offline health — all green

| Check | Command | Result |
| --- | --- | --- |
| Release build | `cargo build --release --locked --bin challenge` | exit 0, up to date (0.57 s) |
| Unit + doc tests | `cargo test --all-features --locked` | **286 passed, 0 failed**, 1 m 08 s |
| Lint | `cargo clippy --all-targets --all-features --locked -- -D warnings` | clean, 14 s |
| CLI surface | `./target/release/challenge --help` | prints all three call forms and every option |

Test breakdown: 279 in the library, 3 in the `capture-proxy` binary, 3 in the
`challenge` binary, 1 doctest.

The only compiler warnings come from the vendored `btls-sys` (a `realloc`
signature that does not match the target, `suspicious_runtime_symbol_definitions`).
CI's `-D warnings` scopes to the workspace, so those do not fail the build —
consistent with the comment in `.github/workflows/`.

Note: `rust-toolchain.toml` pins 1.98.0 but rustup did not manage this host, so
1.100.0 was used. The build is fine on the newer compiler; the pin is simply not
being honoured here.

## B. Turnstile widget — tokens obtained

Target: `https://debug.challenges.cloudflare.com/` ("Turnstile Troubleshooter").
The page builds its widget from script (`turnstile.render('#turnstile-container', {sitekey: …})`),
so it has no `.cf-turnstile` container in the HTML.

```sh
./target/release/challenge --page 'https://debug.challenges.cloudflare.com/' DIR \
  --solve --blank-page --sitekey '<page sitekey>' \
  --fingerprint profiles/safari-26-ios.json
```

| Invocation | Outcome |
| --- | --- |
| `--solve` (no sitekey) | exit 1 — `page has no .cf-turnstile container` (0.8 s) |
| `--solve --sitekey` (navigate) | 2 of 3 runs returned a token |
| `--solve --blank-page --sitekey` | 3 of 3 returned a token |
| `--sitekey` (no `--solve`) | reached "Built a 46-field payload", then stops as documented |

The `page has no .cf-turnstile container` failure is documented behaviour, not a
bug: the default picks the page's first container, and this page renders its
widget from JavaScript. The navigation itself succeeded — the error comes after
the page is fetched.

Successful runs took 8.07 / 8.13 / 8.66 s and printed only the token on stdout
(795 bytes, `1.` + base64url), progress on stderr, as the README promises.
Cloudflare's own final response read `Third response: complete, token 1.…`,
which is the strongest available signal without the site's secret key.

Internals observed in a successful run:

- 640,727 B of HTML, 605,412 B of JavaScript deobfuscated
- 25 embedding-page parameters merged, **0 options left unset**
- 46-field payload; 38–39 ordered probes recovered, **all with native collectors**
- 3 POSTs (2,080,128 B → 276,840 B → 8,392 B); response 2 required interaction
  ("checkbox and proof worker returned")
- 31 debug artefacts, 7.0 MB

## C. Challenge page — `cf_clearance` obtained and proven valid

Target: `https://www.lionairthai.com/`, which is a genuine managed challenge:

```
HTTP/1.1 403
cf-mitigated: challenge
server: cloudflare
server-timing: chlray;desc="a626412f0f736803"
```

```sh
./target/release/challenge --page 'https://www.lionairthai.com/' DIR \
  --solve --fingerprint profiles/safari-26-ios.json
```

3 of 3 runs cleared it, in 11.68 / 11.37 / 11.35 s, each minting a distinct
454-character cookie.

Observed flow: orchestrator 638,768 B → POST 200 (234,952 B) → embedding page
renders widget `pqeop` for sitekey `0x4AAAAAAADnPIDROrmt1Wwj` → 635,987 B HTML
and 600,672 B JS deobfuscated → 25 parameters merged, 0 unset → 49-field payload
→ POST 200 (2,129,116 B) → 39 probes, all native → POST 200 (276,844 B) →
interaction required → POST (10,216 B) → complete → POST (12,608 B) → cleared
page fetched. 46 debug artefacts, ~9 MB.

Cross-check that the cookie is real, using the profile's user agent from the
same egress IP:

| Request | Result |
| --- | --- |
| No cookie | `403`, 5,676 B challenge page |
| `cf_clearance` + profile UA | `200`, 3,557 B, `<title>Thai Lion Air \| Flight Search</title>` |

3,557 B is the site's own small SPA shell, byte-identical to the `cleared.html`
the tool saved, so the clearance unlocked the actual content. This also confirms
the README's warning that the cookie must be sent with the profile's IP and user
agent.

## The one defect: transient connect failures

Every failure seen in this session had the same shape:

```
Error: navigating to the page
Caused by:
    0: error sending request for uri (…): client error (Connect)
    1: client error (Connect)
    2: unexpected EOF
```

It fails after a fixed 5.0 s, at connect, against `challenges.cloudflare.com`
(the page fetch, or the `turnstile/v0/api.js` fetch). It is not a parsing, VM or
protocol error.

| Scenario | Runs | Connect EOF |
| --- | --- | --- |
| `debug.challenges.cloudflare.com` (all invocations) | 15 | 5 (33%) |
| `www.lionairthai.com` | 3 | 0 |

Evidence that this is environmental rather than a cfsolve bug:

- `curl` to the same URL returned 200 on every attempt
- plain navigation with the same profile (`--solve` absent, or no sitekey) also
  hit it, then succeeded on retry
- retries always succeeded, sometimes on the very next attempt
- it never occurred against `lionairthai.com`

Hypothesis (unconfirmed): Cloudflare declining the impersonated Safari TLS
fingerprint for that origin intermittently, or per-IP throttling. Either way it
maps to `Error::Network` in the README's error table, which is marked retryable
— so callers must implement their own retry. Neither the CLI nor `Browser` retries
internally.

## Findings to keep in mind

1. **No integration tests exist.** `Cargo.toml` sets `autotests = false` and
   there is no `tests/` directory. All 286 tests are unit/doc tests, so the
   end-to-end paths verified above have no regression coverage: a Cloudflare
   rebuild or a stale profile is only detectable by running the CLI by hand.
2. **No built-in retry.** Combined with the 33% transient rate on one origin,
   every caller needs a retry loop around `Network`.
3. **Profile staleness is the main expiry risk.** Both scenarios used api.js
   build `b9d4778be3d9`, so `safari-26-ios.json` was current on this date. When
   Cloudflare ships a new build, the symptom should be `Error::Unsupported`.
4. **Toolchain drift.** Pinned 1.98.0, built on 1.100.0 without issue.

## Not covered

- `Browser` used as a library: `default-features = false`, path dependency plus
  the copied `[patch.crates-io]` section (the usage the README documents and the
  most likely thing to rot)
- `--proxy` (http/https/socks5/socks5h)
- `--action` / `--cdata` overrides
- `capture-proxy` and the profile-authoring path
- Windows and macOS hosts

## Reproduction

```sh
cargo build --release --locked --bin challenge
cargo test --all-features --locked
cargo clippy --all-targets --all-features --locked -- -D warnings

# widget
./target/release/challenge --page 'https://debug.challenges.cloudflare.com/' DIR \
  --solve --blank-page --sitekey '<page sitekey>' \
  --fingerprint profiles/safari-26-ios.json

# challenge page
./target/release/challenge --page 'https://www.lionairthai.com/' DIR \
  --solve --fingerprint profiles/safari-26-ios.json
```

`DIR` must be new or empty. Retry on `Error::Network` / `unexpected EOF`.
Tokens, `cf_clearance` values and capture directories from this session were
deleted rather than committed; the tokens live ~5 minutes and clearances are
bound to one IP and user agent, so they are worthless as fixtures.
