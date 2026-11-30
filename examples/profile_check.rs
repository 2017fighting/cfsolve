//! Loads each named profile the way the solver does and prints whether it is usable.
//!
//! `Browser::read` parses the profile and checks both stored answer files before any network
//! access, so a profile that loads here is one a solve can start from. Whether Cloudflare still
//! accepts its answers is a live question this example does not touch.
//!
//! `cargo run --example profile_check -- profiles/safari-26-ios.json profiles/chrome-158-windows.json`

use std::path::Path;
use std::{env, fs};

use anyhow::Result;
use cfsolve::Browser;
use serde_json::Value;

fn main() -> Result<()> {
    let paths: Vec<String> = env::args().skip(1).collect();
    if paths.is_empty() {
        anyhow::bail!("name at least one profile, as in profiles/safari-26-ios.json");
    }
    let mut failed = 0;
    for path in &paths {
        println!("{}", path);
        let profile: Value = match read_profile(path) {
            Ok(profile) => profile,
            Err(error) => {
                failed += 1;
                println!("  FAIL {error:#}");
                continue;
            }
        };
        println!("  user-agent: {}", user_agent(&profile));
        println!(
            "  challenge-page answers: {}",
            challenge_page_answers(&profile)
        );
        match Browser::read(path) {
            Ok(_) => println!("  PASS"),
            Err(error) => {
                failed += 1;
                println!("  FAIL {error:#}");
            }
        }
    }
    anyhow::ensure!(failed == 0, "{failed} of {} profiles failed", paths.len());
    Ok(())
}

/// Reads the profile's JSON, for the fields a `Browser` keeps private.
fn read_profile(path: &str) -> Result<Value> {
    let bytes = fs::read(Path::new(path))?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn user_agent(profile: &Value) -> &str {
    profile
        .pointer("/transport/headers/User-Agent")
        .and_then(Value::as_str)
        .unwrap_or("<profile has no transport.headers.User-Agent>")
}

/// Whether a profile names its own answers for challenge pages, or falls back to `answers`.
fn challenge_page_answers(profile: &Value) -> String {
    match profile.get("challenge_page_answers") {
        Some(Value::String(path)) => format!("own file ({path})"),
        Some(_) => "`challenge_page_answers` is not a path".to_owned(),
        None => "falls back to `answers` (no `challenge_page_answers` key)".to_owned(),
    }
}
