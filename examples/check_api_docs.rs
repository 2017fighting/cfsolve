//! Generates `docs/api/openapi.yaml` from the contract types and checks the API documents
//! against them. Run with `--check` to compare the committed file instead of writing it.
//!
//! Three checks, from `docs/api/endpoints.md` §9.2:
//!
//! 1. `openapi.yaml` matches what the types generate.
//! 2. Every `<!-- schema: X -->` example in `docs/api/*.md` parses as the contract type `X`.
//! 3. Every `code` in the error table of `errors-and-backpressure.md` is an `ErrorCode`, and
//!    every `ErrorCode` is in the table.

use std::path::{Path, PathBuf};
use std::{env, fs};

use cfsolve::contract::{ErrorCode, openapi};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Writes `docs/api/openapi.yaml`, or with `--check` fails if it differs.
fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let check = env::args().any(|argument| argument == "--check");
    let yaml = json_to_yaml(&openapi());
    let path = root.join("docs/api/openapi.yaml");
    if check {
        let committed = fs::read_to_string(&path).unwrap_or_default();
        if committed != yaml {
            eprintln!(
                "{} is out of date; run `cargo run --example check_api_docs --features contract`",
                path.display()
            );
            std::process::exit(1);
        }
    } else {
        fs::write(&path, &yaml)
            .unwrap_or_else(|error| panic!("writing {}: {error}", path.display()));
        println!("wrote {} ({} bytes)", path.display(), yaml.len());
    }
    let mut failures = Vec::new();
    check_examples(root.join("docs/api"), &mut failures);
    check_codes(
        root.join("docs/api/errors-and-backpressure.md"),
        &mut failures,
    );
    check_codes(root.join("docs/api/API.md"), &mut failures);
    if !failures.is_empty() {
        for failure in &failures {
            eprintln!("{failure}");
        }
        std::process::exit(1);
    }
    println!("API documents match the contract");
}

/// Each documented example, checked against its named type.
fn check_examples(directory: impl AsRef<Path>, failures: &mut Vec<String>) {
    let directory = directory.as_ref();
    let mut paths: Vec<PathBuf> = fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("reading {}: {error}", directory.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .collect();
    paths.sort();
    for path in paths {
        let text =
            fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let mut checked = 0;
        for (name, example, line) in examples(&text) {
            let failure = check_example(&name, &example)
                .map_err(|failure| format!("{}:{line}: schema {name}: {failure}", path.display()));
            match failure {
                Ok(()) => checked += 1,
                Err(failure) => failures.push(failure),
            }
        }
        println!("{}: {checked} example(s) checked", path.display());
    }
}

/// The `<!-- schema: X -->` markers with the first JSON block after each.
fn examples(text: &str) -> Vec<(String, String, usize)> {
    let mut found = Vec::new();
    let mut lines = text.lines().enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        let Some(name) = line.trim().strip_prefix("<!-- schema: ") else {
            continue;
        };
        let name = name.strip_suffix(" -->").unwrap_or(name).trim().to_owned();
        // The next line opens the block; the block ends at the next fence.
        let mut block = String::new();
        for (_, body) in lines.by_ref() {
            if body.trim_start().starts_with("```json") {
                continue;
            }
            if body.trim_start().starts_with("```") {
                break;
            }
            block.push_str(body);
            block.push('\n');
        }
        found.push((name, block, index + 1));
    }
    found
}

/// Parses `example` as the contract type `name`.
fn check_example(name: &str, example: &str) -> Result<(), String> {
    let value: Value =
        serde_json::from_str(example).map_err(|error| format!("not JSON: {error}"))?;
    match name {
        "IndexResponse" => parse::<cfsolve::contract::IndexResponse>(value),
        "HealthResponse" => parse::<cfsolve::contract::HealthResponse>(value),
        "ReadyResponse" => parse::<cfsolve::contract::ReadyResponse>(value),
        "TurnstileRequest" => parse::<cfsolve::contract::TurnstileRequest>(value),
        "TurnstileResponse" => parse::<cfsolve::contract::TurnstileResponse>(value),
        "ClearanceRequest" => parse::<cfsolve::contract::ClearanceRequest>(value),
        "ClearanceResponse" => parse::<cfsolve::contract::ClearanceResponse>(value),
        "FromResponseRequest" => parse::<cfsolve::contract::FromResponseRequest>(value),
        "FromResponseResponse" => parse::<cfsolve::contract::FromResponseResponse>(value),
        "Cookie" => parse::<cfsolve::contract::Cookie>(value),
        "Page" => parse::<cfsolve::contract::Page>(value),
        "Profile" => parse::<cfsolve::contract::Profile>(value),
        "ErrorResponse" => parse::<cfsolve::contract::ErrorResponse>(value),
        "ErrorBody" => parse::<cfsolve::contract::ErrorBody>(value),
        _ => Err(format!("no contract type named {name}")),
    }
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<(), String> {
    serde_json::from_value::<T>(value)
        .map(|_| ())
        .map_err(|error| format!("does not parse as the type: {error}"))
}

/// The `code` column of §2's error table, both ways against the enum. Only that table's
/// rows count: the document's other tables list other snake_case values.
fn check_codes(path: impl AsRef<Path>, failures: &mut Vec<String>) {
    let text = fs::read_to_string(path.as_ref())
        .unwrap_or_else(|error| panic!("{}: {error}", path.as_ref().display()));
    // The table is §2 of the backpressure document and §10 of the merged one; both titles
    // name it.
    let table = section(&text, "错误码表");
    // Rows of the table: each starts with a backticked code. The header's `code` is one too,
    // which makes the check complete for a renamed column.
    let documented: Vec<&str> = table
        .lines()
        .filter(|line| line.starts_with("| `"))
        .filter_map(|line| {
            line.split('|')
                .nth(1)?
                .trim()
                .strip_prefix('`')?
                .strip_suffix('`')
        })
        .filter(|code| *code != "code")
        .collect();
    for code in ErrorCode::ALL {
        if !documented.contains(&code.as_str()) {
            failures.push(format!(
                "{}: `{}` is an ErrorCode missing from the table",
                path.as_ref().display(),
                code.as_str()
            ));
        }
    }
    for code in &documented {
        if !ErrorCode::ALL.iter().any(|known| known.as_str() == *code) {
            failures.push(format!(
                "{}: `{code}` is in the table but not an ErrorCode",
                path.as_ref().display()
            ));
        }
    }
    println!(
        "{}: {} code(s) checked",
        path.as_ref().display(),
        documented.len()
    );
}

/// The text of the section whose heading contains `title`, up to the next heading of any
/// level, so a sub-section's table is not read as part of it.
fn section<'a>(text: &'a str, title: &str) -> &'a str {
    let heading = text
        .lines()
        .position(|line| line.starts_with("## ") && line.contains(title));
    let start = heading.map_or(0, |lines| lines::start_of(text, lines));
    let rest = &text[start..];
    let end = rest
        .lines()
        .enumerate()
        .skip(1)
        .find_map(|(index, line)| line.starts_with('#').then_some(index))
        .map_or(rest.len(), |lines| lines::start_of(rest, lines));
    &rest[..end]
}

mod lines {
    /// The byte offset of the start of the `nth` line of `text`, counting from 0.
    pub fn start_of(text: &str, nth: usize) -> usize {
        text.lines().take(nth).map(|line| line.len() + 1).sum()
    }
}

/// Writes the document as YAML by hand, from the JSON: scalars quoted as JSON writes them,
/// mappings and sequences in block style. The subset is enough for a schema document, which
/// holds only strings, numbers, booleans, nulls, arrays, and objects.
fn json_to_yaml(value: &Value) -> String {
    let mut out = String::new();
    write_node(value, 0, &mut out, false);
    out
}

/// Writes `value` at `indent`. As a sequence item it starts on the current line, after the
/// `- `; otherwise each line starts at the indent.
fn write_node(value: &Value, indent: usize, out: &mut String, item: bool) {
    let pad = "  ".repeat(indent);
    match value {
        Value::Object(map) if !map.is_empty() => {
            let mut first = true;
            for (key, inner) in map {
                if !(first && item) {
                    out.push_str(&pad);
                }
                out.push_str(key);
                out.push(':');
                match inner {
                    Value::Object(map) if !map.is_empty() => {
                        out.push('\n');
                        write_node(inner, indent + 1, out, false);
                    }
                    Value::Array(items) if !items.is_empty() => {
                        out.push('\n');
                        write_node(inner, indent + 1, out, false);
                    }
                    _ => {
                        out.push(' ');
                        write_scalar(inner, out);
                        out.push('\n');
                    }
                }
                first = false;
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for inner in items {
                out.push_str(&pad);
                out.push_str("- ");
                write_node(inner, indent + 1, out, true);
            }
        }
        _ => {
            if !item {
                out.push_str(&pad);
            }
            write_scalar(value, out);
            out.push('\n');
        }
    }
}

fn write_scalar(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(boolean) => out.push_str(if *boolean { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&serde_json::to_string(text).expect("a string")),
        Value::Object(_) => out.push_str("{}"),
        Value::Array(_) => out.push_str("[]"),
    }
}
