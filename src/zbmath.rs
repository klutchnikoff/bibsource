use crate::normalize::{build_candidate, comma_person, json_text};
use crate::{
    Candidate, Container, EntryType, Error, ErrorCode, Identifiers, Metadata, PartialDate,
    Provider, Publisher, Result, Warning,
};
use serde_json::Value;

pub(crate) fn parse(body: &str) -> Result<Vec<Candidate>> {
    let data: Value = serde_json::from_str(body).map_err(|e| {
        Error::with_detail(Provider::Zbmath, ErrorCode::InvalidResponse, e.to_string())
    })?;
    let records = data["result"]
        .as_array()
        .ok_or_else(|| Error::new(Provider::Zbmath, ErrorCode::InvalidResponse))?;

    records
        .iter()
        .map(|record| {
            let identifier = json_text(&record["identifier"]);
            let url = match &identifier {
                Some(zbl) => format!("https://zbmath.org/{zbl}"),
                None => {
                    let id = record["id"]
                        .as_u64()
                        .filter(|id| *id > 0)
                        .ok_or_else(|| Error::new(Provider::Zbmath, ErrorCode::InvalidResponse))?;
                    format!("https://api.zbmath.org/v1/document/{id}")
                }
            };

            let kind = json_text(&record["document_type"]["description"])
                .unwrap_or_default()
                .to_lowercase();
            let (child, parent) = match kind.as_str() {
                "journal article" => (EntryType::Article, Some(EntryType::Periodical)),
                "serial article" => (
                    EntryType::Article,
                    Some(if has_series(record) {
                        EntryType::Periodical
                    } else {
                        EntryType::Book
                    }),
                ),
                "book" => (EntryType::Book, None),
                "collection article" | "book article" => {
                    (EntryType::Chapter, Some(EntryType::Book))
                }
                "proceedings paper" => (EntryType::Article, Some(EntryType::Proceedings)),
                "thesis" => (EntryType::Thesis, None),
                _ => (EntryType::Misc, None),
            };

            let mut metadata = Metadata::new(child);
            metadata.title = json_text(&record["title"]["title"]);
            metadata.date = json_text(&record["year"]).and_then(|y| PartialDate::parse(&y));
            metadata.page_range = json_text(&record["source"]["pages"]);
            metadata.authors = record["contributors"]["authors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| json_text(&a["name"]).and_then(|n| comma_person(&n)))
                .collect();
            metadata.identifiers.zbmath = identifier;
            if let Some(links) = record["links"].as_array() {
                for link in links {
                    if link["type"] == "doi" {
                        metadata.identifiers.doi = json_text(&link["identifier"]);
                    }
                }
            }
            metadata.url = Some(url.clone());

            if let Some(parent_kind) = parent {
                let source = if has_series(record) {
                    &record["source"]["series"][0]
                } else {
                    &record["source"]["book"][0]
                };
                let publisher = json_text(&source["publisher"]).map(|name| Publisher {
                    name,
                    location: None,
                });
                let issn = source["issn"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|entry| json_text(&entry["number"]));
                let isbn = source["isbn"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|entry| json_text(&entry["number"]));
                metadata.container = Some(Container {
                    entry_type: parent_kind,
                    title: json_text(&source["title"]),
                    volume: json_text(&source["volume"]),
                    issue: json_text(&source["issue"]),
                    date: metadata.date,
                    publisher,
                    editors: Vec::new(),
                    identifiers: Identifiers {
                        isbn,
                        issn,
                        ..Identifiers::default()
                    },
                });
            }

            let warnings = if child == EntryType::Misc {
                vec![Warning::UnsupportedType]
            } else {
                Vec::new()
            };
            build_candidate(Provider::Zbmath, url, metadata, warnings)
        })
        .collect()
}

fn has_series(record: &Value) -> bool {
    record["source"]["series"]
        .as_array()
        .is_some_and(|s| !s.is_empty())
}
