use crate::normalize::comma_person;
use crate::{EntryType, Error, ErrorCode, Metadata, PartialDate, Provider, Result};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

static PAGES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"p\.\s*(\d+)\s*[-–]\s*(\d+)").ok());
static META_TAG_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?is)<meta\s+[^>]{0,8192}>").ok());
static META_ATTR_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).ok());

pub(crate) struct Notice {
    pub metadata: Metadata,
    pub parent_doi: Option<String>,
    pub source_url: String,
}

pub(crate) fn parse(body: &str, identifier: &str) -> Result<Option<Notice>> {
    let xml = roxmltree::Document::parse_with_options(
        body,
        roxmltree::ParsingOptions {
            nodes_limit: 20_000,
            ..Default::default()
        },
    )
    .map_err(|e| Error::with_detail(Provider::Cairn, ErrorCode::InvalidResponse, e.to_string()))?;

    let oai = "http://www.openarchives.org/OAI/2.0/";
    if let Some(error) = xml.descendants().find(|n| n.has_tag_name((oai, "error"))) {
        return if error.attribute("code") == Some("idDoesNotExist") {
            Ok(None)
        } else {
            Err(Error::new(Provider::Cairn, ErrorCode::InvalidResponse))
        };
    }

    let record = xml
        .descendants()
        .find(|n| n.has_tag_name((oai, "record")))
        .ok_or_else(|| Error::new(Provider::Cairn, ErrorCode::InvalidResponse))?;

    let expected = format!("oai:cairn.info:{identifier}");
    if !record
        .descendants()
        .any(|n| n.has_tag_name((oai, "identifier")) && n.text() == Some(&expected))
    {
        return Err(Error::new(Provider::Cairn, ErrorCode::InvalidResponse));
    }
    if record
        .descendants()
        .any(|n| n.has_tag_name((oai, "header")) && n.attribute("status") == Some("deleted"))
    {
        return Ok(None);
    }

    let values = |tag| {
        record
            .descendants()
            .filter(move |n| n.has_tag_name(("http://purl.org/dc/elements/1.1/", tag)))
            .filter_map(|n| n.text())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
    };

    let identifiers = values("identifier");
    let doi = identifiers.iter().find_map(|v| crate::doi(v));
    let source_url = identifiers
        .iter()
        .find(|v| v.starts_with("https://") && !v.contains("doi.org"))
        .map(|v| (*v).to_string())
        .unwrap_or_else(|| {
            format!(
                "https://oai.cairn.info/oai.php?verb=GetRecord&metadataPrefix=oai_dc&identifier={identifier}"
            )
        });

    let mut metadata = Metadata::new(EntryType::Misc);
    metadata.title = values("title").first().map(|s| (*s).to_string());
    metadata.authors = values("creator")
        .iter()
        .filter_map(|v| comma_person(v))
        .collect();
    metadata.identifiers.doi = doi;
    metadata.identifiers.cairn = Some(identifier.to_string());
    metadata.date = values("date").first().and_then(|d| PartialDate::parse(d));
    metadata.language = values("language").first().map(|lang| match *lang {
        "fre" | "fra" => "fr".to_string(),
        "eng" => "en".to_string(),
        other => other.to_string(),
    });

    let source = values("source").join(" ");
    if let Some(re) = PAGES_RE.as_ref()
        && let Some(parts) = re.captures(&source)
    {
        metadata.page_range = Some(format!("{}-{}", &parts[1], &parts[2]));
    }

    let parent_doi = record
        .descendants()
        .filter(|n| {
            n.has_tag_name(("http://purl.org/dc/terms/", "isPartOf"))
                || n.has_tag_name(("http://purl.org/dc/elements/1.1/", "isPartOf"))
        })
        .filter_map(|n| n.text())
        .find_map(crate::doi);

    Ok(Some(Notice {
        metadata,
        parent_doi,
        source_url,
    }))
}

/// Only explicit bibliographic meta tags identify an article; never guess from page text.
pub(crate) fn page_doi(html: &str) -> Option<String> {
    let tags = META_TAG_RE.as_ref()?;
    let attrs = META_ATTR_RE.as_ref()?;
    let mut dois = BTreeSet::new();
    for tag in tags.find_iter(html) {
        let values: BTreeMap<_, _> = attrs
            .captures_iter(tag.as_str())
            .filter_map(|a| {
                let value = a.get(2).or_else(|| a.get(3))?.as_str().to_string();
                Some((a[1].to_ascii_lowercase(), value))
            })
            .collect();
        let name = values.get("name").or_else(|| values.get("property"));
        if name.is_some_and(|n| {
            n.eq_ignore_ascii_case("citation_doi") || n.eq_ignore_ascii_case("dc.identifier")
        }) && let Some(doi) = values.get("content").and_then(|v| crate::doi(v))
        {
            dois.insert(doi.to_ascii_lowercase());
        }
    }
    if dois.len() == 1 {
        dois.into_iter().next()
    } else {
        None
    }
}
