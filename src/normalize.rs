use crate::{
    Candidate, Error, ErrorCode, Metadata, PartialDate, Person, Provider, Result, Warning,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

pub(crate) fn build_candidate(
    provider: Provider,
    source_url: String,
    metadata: Metadata,
    mut warnings: Vec<Warning>,
) -> Result<Candidate> {
    let payload = serde_json::to_vec(&(&provider, &source_url, &metadata))
        .map_err(|_| Error::new(provider, ErrorCode::InvalidResponse))?;
    let digest = Sha256::digest(payload);
    let mut id = String::with_capacity("online-".len() + digest.len() * 2);
    id.push_str("online-");
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut id, "{byte:02x}");
    }
    if metadata.is_incomplete() {
        warnings.push(Warning::IncompleteMetadata);
    }
    warnings.sort();
    warnings.dedup();
    Ok(Candidate {
        id,
        provider,
        source_url,
        metadata,
        warnings,
    })
}

pub(crate) fn json_text(value: &Value) -> Option<String> {
    let s = match value {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => return a.first().and_then(json_text),
        _ => return None,
    };
    (!s.is_empty()).then_some(s)
}

pub(crate) fn csl_people(value: &Value) -> Vec<Person> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|person| {
            let family = json_text(&person["family"])
                .or_else(|| json_text(&person["literal"]))
                .or_else(|| json_text(&person["name"]))?;
            let given = json_text(&person["given"]);
            Person::new(family, given)
        })
        .collect()
}

pub(crate) fn comma_person(raw: &str) -> Option<Person> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((family, given)) = trimmed.split_once(',') {
        Person::new(family, Some(given.to_string()))
    } else {
        Person::new(trimmed, None)
    }
}

pub(crate) fn csl_date(record: &Value) -> Option<PartialDate> {
    for key in ["published-print", "published-online", "published", "issued"] {
        if let Some(parts) = record[key]["date-parts"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_array)
        {
            let year = i32::try_from(parts.first()?.as_i64()?).ok()?;
            let month = parts
                .get(1)
                .and_then(Value::as_u64)
                .and_then(|v| u8::try_from(v).ok());
            let day = parts
                .get(2)
                .and_then(Value::as_u64)
                .and_then(|v| u8::try_from(v).ok());
            return Some(PartialDate::new(year, month, day));
        }
    }
    None
}

/// Fold diacritics and normalize whitespace for case-insensitive matching.
pub(crate) fn normalize_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.nfd() {
        if unicode_normalization::char::is_combining_mark(ch) {
            continue;
        }
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}
