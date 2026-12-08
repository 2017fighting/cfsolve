//! Rebase stored answers from an older reference build onto the embedded one.
//! Usage: migrate_answers <old reference.json> <answers.json> <old reference.rs> <new reference.rs>
//!
//! Infers the name mapping between the old reference and the embedded reference with the same
//! vocabulary the solver uses, then renames every stored field, its string values, and the
//! recorded global definitions. Names `reference.rs` declares are paired by declaration, which
//! also covers probes whose strings changed too much to align.

use std::fs;

use anyhow::{Context, Result};
use cfsolve::stage2::vocabulary::Vocabulary;
use serde_json::{Map, Value, json};

/// A randomized name: an underscore and 24 lowercase hex digits.
fn is_hex_name(text: &str) -> bool {
    text.len() == 25
        && text.starts_with('_')
        && text[1..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The hex names `source` declares, by constant name.
fn declarations(source: &str) -> Map<String, Value> {
    let mut declared = Map::new();
    for line in source.lines() {
        let Some(rest) = line.trim().strip_prefix("pub(crate) const ") else {
            continue;
        };
        let Some((name, value)) = rest.split_once(": &str = ") else {
            continue;
        };
        let value = value.trim().trim_end_matches(';');
        let value = value.trim_matches('"');
        if is_hex_name(value) {
            declared.insert(name.to_owned(), json!(value));
        }
    }
    declared
}

/// Renames a string: the whole string when it names a reference name, else each embedded name.
fn rename_text(text: &str, rename: &impl Fn(&str) -> Option<String>) -> Option<String> {
    if let Some(name) = rename(text) {
        return Some(name);
    }
    if !text.contains('_') {
        return None;
    }
    let mut renamed = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.match_indices('_') {
        let Some(candidate) = text.get(at..at + 25).filter(|name| is_hex_name(name)) else {
            continue;
        };
        if at < copied {
            continue;
        }
        if let Some(name) = rename(candidate) {
            renamed.push_str(&text[copied..at]);
            renamed.push_str(&name);
            copied = at + 25;
        }
    }
    (copied > 0).then(|| {
        renamed.push_str(&text[copied..]);
        renamed
    })
}

/// Renames names in every key and string value.
fn rewrite(value: &mut Value, rename: &impl Fn(&str) -> Option<String>) {
    match value {
        Value::String(text) => {
            if let Some(renamed) = rename_text(text, rename) {
                *text = renamed;
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite(item, rename);
            }
        }
        Value::Object(object) => {
            let mut rewritten = Map::new();
            for (key, mut item) in std::mem::take(object) {
                let key = rename(&key).unwrap_or(key);
                rewrite(&mut item, rename);
                rewritten.insert(key, item);
            }
            *object = rewritten;
        }
        _ => {}
    }
}

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [old, answers, old_declarations, new_declarations] = arguments.as_slice() else {
        anyhow::bail!(
            "supply the old reference.json, answers.json, and the old and new reference.rs"
        );
    };
    let old: Value = serde_json::from_str(&fs::read_to_string(old)?)?;
    let probes: Vec<Vec<String>> = old["probes"]
        .as_array()
        .context("no reference probes")?
        .iter()
        .map(|probe| {
            probe
                .as_array()
                .context("a reference probe is not an array")?
                .iter()
                .map(|text| {
                    text.as_str()
                        .map(str::to_owned)
                        .context("a reference string is not a string")
                })
                .collect()
        })
        .collect::<Result<_>>()?;
    let vocabulary = Vocabulary::infer(&probes);
    // Names the declarations pair authoritatively, by constant name.
    let before = declarations(&fs::read_to_string(old_declarations)?);
    let after = declarations(&fs::read_to_string(new_declarations)?);
    let mut pinned = std::collections::HashMap::new();
    for (name, value) in &before {
        if let (Some(value), Some(new)) = (value.as_str(), after.get(name).and_then(Value::as_str))
            && value != new
        {
            pinned.insert(value.to_owned(), new.to_owned());
        }
    }
    let mut answers: Value = serde_json::from_str(&fs::read_to_string(answers)?)?;
    let rename_at = |position: usize, name: &str| -> Option<String> {
        if let Some(new) = pinned.get(name) {
            return Some(new.clone());
        }
        let renamed = vocabulary.to_reference(position, name);
        (renamed != name).then(|| renamed.to_owned())
    };
    if let Some(stored) = answers["probes"].as_object_mut() {
        for (number, stored) in stored.iter_mut() {
            let position = number.parse::<usize>()? - 1;
            if let Some(fields) = stored.get_mut("fields") {
                rewrite(fields, &|name| rename_at(position, name));
            }
            if let Some(late) = stored.get_mut("late").and_then(Value::as_array_mut) {
                for name in late {
                    if let Some(text) = name.as_str()
                        && let Some(renamed) = rename_at(position, text)
                    {
                        *name = json!(renamed);
                    }
                }
            }
        }
    }
    if let Some(globals) = answers.get_mut("globals").and_then(Value::as_object_mut) {
        let recorded: Vec<String> = globals.keys().cloned().collect();
        for name in recorded {
            let Some(value) = globals.remove(&name) else {
                continue;
            };
            let renamed = (0..probes.len())
                .find_map(|position| rename_at(position, &name))
                .unwrap_or(name);
            globals.insert(renamed, value);
        }
    }
    let digest = {
        use sha2::Digest;
        let text = fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/stage2/reference.json"),
        )?;
        format!("{:x}", sha2::Sha256::digest(text))[..16].to_owned()
    };
    answers["reference"] = json!(digest);
    println!("{}", serde_json::to_string_pretty(&answers)?);
    Ok(())
}
