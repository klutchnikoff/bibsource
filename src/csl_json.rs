use crate::normalize::{build_candidate, csl_date, csl_people, json_text};
use crate::{
    Candidate, Container, EntryType, Error, ErrorCode, Identifiers, Metadata, Provider, Publisher,
    Result, Warning,
};
use serde_json::Value;

/// Convert a single CSL-JSON object into typed metadata without synthesizing
/// publication dates from deposit timestamps or search scores.
pub(crate) fn entry(record: &Value) -> (Metadata, Vec<Warning>) {
    let mut warnings = Vec::new();
    let kind = json_text(&record["type"]).unwrap_or_default();
    let (child, parent) = match kind.as_str() {
        "article-journal" | "journal-article" | "article-magazine" | "article-newspaper" => {
            (EntryType::Article, Some(EntryType::Periodical))
        }
        "chapter" | "entry-dictionary" | "entry-encyclopedia" | "book-chapter"
        | "reference-entry" | "book-section" => (EntryType::Chapter, Some(EntryType::Book)),
        "paper-conference" | "proceedings-article" => {
            (EntryType::Article, Some(EntryType::Proceedings))
        }
        "book" | "monograph" | "edited-book" | "reference-book" => (EntryType::Book, None),
        "thesis" | "dissertation" => (EntryType::Thesis, None),
        "report" => (EntryType::Report, None),
        "periodical" | "journal" | "journal-issue" => (EntryType::Periodical, None),
        "webpage" | "post-weblog" => (EntryType::Web, None),
        "article" | "posted-content" => (EntryType::Article, None),
        "dataset" | "software" => (EntryType::Repository, None),
        _ => {
            warnings.push(Warning::UnsupportedType);
            (EntryType::Misc, None)
        }
    };

    let mut metadata = Metadata::new(child);
    let title = json_text(&record["title"]);
    let container_title = json_text(&record["container-title"]);
    if child == EntryType::Chapter
        && let (Some(t), Some(c)) = (&title, &container_title)
        && t == c
    {
        warnings.push(Warning::ChapterTitleMatchesBook);
    }

    metadata.title = title;
    metadata.authors = csl_people(&record["author"]);
    metadata.identifiers.doi = json_text(&record["DOI"]);
    metadata.page_range = json_text(&record["page"]).map(|p| p.replace('–', "-"));
    metadata.date = csl_date(record);
    metadata.url = json_text(&record["URL"]);
    metadata.language = json_text(&record["language"]);
    metadata.edition = json_text(&record["edition"]);
    metadata.version = json_text(&record["version"]);

    if let Some(parent_kind) = parent {
        let (publisher, volume, issue, editors, identifiers) = publication_fields(record);
        metadata.container = Some(Container {
            entry_type: parent_kind,
            title: container_title,
            volume,
            issue,
            date: metadata.date,
            publisher,
            editors,
            identifiers,
        });
    } else {
        let (publisher, volume, issue, editors, identifiers) = publication_fields(record);
        metadata.publisher = publisher;
        metadata.volume = volume;
        metadata.issue = issue;
        metadata.editors = editors;
        metadata.identifiers.isbn = identifiers.isbn;
        metadata.identifiers.issn = identifiers.issn;
    }

    (metadata, warnings)
}

fn publication_fields(
    record: &Value,
) -> (
    Option<Publisher>,
    Option<String>,
    Option<String>,
    Vec<crate::Person>,
    Identifiers,
) {
    let publisher = json_text(&record["publisher"]).map(|name| Publisher {
        name,
        location: json_text(&record["publisher-place"]),
    });
    let volume = json_text(&record["volume"]);
    let issue = json_text(&record["issue"]);
    let editors = csl_people(&record["editor"]);
    let identifiers = Identifiers {
        isbn: json_text(&record["ISBN"]),
        issn: json_text(&record["ISSN"]),
        ..Identifiers::default()
    };
    (publisher, volume, issue, editors, identifiers)
}

/// Read the single CSL-JSON item returned by the DOI content-negotiation service.
pub(crate) fn parse(body: &str, expected: &str) -> Result<Candidate> {
    let data: Value = serde_json::from_str(body).map_err(|e| {
        Error::with_detail(Provider::Doi, ErrorCode::InvalidResponse, e.to_string())
    })?;
    let record = if let Some(items) = data.as_array() {
        if items.len() != 1 {
            return Err(Error::new(Provider::Doi, ErrorCode::InvalidResponse));
        }
        &items[0]
    } else {
        &data
    };
    let doi = json_text(&record["DOI"])
        .and_then(|v| crate::doi(&v))
        .or_else(|| json_text(&record["id"]).and_then(|v| crate::doi(&v)))
        .filter(|doi| doi.eq_ignore_ascii_case(expected))
        .ok_or_else(|| Error::new(Provider::Doi, ErrorCode::InvalidResponse))?;
    if !record["type"].is_string() {
        return Err(Error::new(Provider::Doi, ErrorCode::InvalidResponse));
    }
    let (mut metadata, warnings) = entry(record);
    metadata.identifiers.doi = Some(doi.clone());
    build_candidate(
        Provider::Doi,
        format!("https://doi.org/{doi}"),
        metadata,
        warnings,
    )
}
