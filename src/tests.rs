use super::*;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const CHAPTER: &str = include_str!("../tests/fixtures/doi-cairn-chapter.json");
const BOOK: &str = include_str!("../tests/fixtures/doi-cairn-book.json");
const REPORT: &str = include_str!("../tests/fixtures/doi-datacite-report.json");
const CAIRN: &str = include_str!("../tests/fixtures/cairn-chapter.xml");
const ZBMATH: &str = include_str!("../tests/fixtures/zbmath-wiles.json");

#[test]
fn doi_and_cairn_inputs_never_fetch_arbitrary_urls() {
    for q in [
        "10.3917/dbu.jorro.2022.01.0155",
        "https://doi.org/10.3917/dbu.jorro.2022.01.0155",
        "oai:cairn.info:DBU_JORRO_2022_01_0155",
        "https://shs.cairn.info/article/DBU_JORRO_2022_01_0155",
    ] {
        assert_eq!(
            cairn_identifier(q).as_deref(),
            Some("DBU_JORRO_2022_01_0155")
        );
    }
    for q in [
        "https://cairn.info.evil.invalid/article/DBU_TEST",
        "https://localhost/article/DBU_TEST",
        "https://user@shs.cairn.info/article/DBU_TEST",
        "https://shs.cairn.info:444/article/DBU_TEST",
        "../../test",
        "10.3917/",
        "10.xxx/no",
        "10.3917/x y",
    ] {
        assert!(cairn_identifier(q).is_none(), "{q}");
    }
}

#[test]
fn doi_redirects_only_reach_known_https_metadata_services() {
    for host in [
        "doi.org",
        "data.crosscite.org",
        "api.crossref.org",
        "data.medra.org",
    ] {
        assert!(http::doi_host(
            &reqwest::Url::parse(&format!("https://{host}/test")).unwrap()
        ));
    }
    for url in [
        "http://api.crossref.org/test",
        "https://user@api.crossref.org/test",
        "https://127.0.0.1/test",
        "https://data.crosscite.org:444/test",
        "https://data.crosscite.org.evil.invalid/test",
        "https://publisher.example/article",
    ] {
        assert!(!http::doi_host(&reqwest::Url::parse(url).unwrap()), "{url}");
    }
}

#[test]
fn csl_from_multiple_agencies_produces_typed_metadata() {
    let chapter = csl_json::parse(CHAPTER, "10.3917/dbu.jorro.2022.01.0155").unwrap();
    assert_eq!(chapter.provider, Provider::Doi);
    assert_eq!(chapter.metadata.entry_type, EntryType::Chapter);
    assert_eq!(
        chapter.metadata.identifiers.doi.as_deref(),
        Some("10.3917/dbu.jorro.2022.01.0155")
    );
    assert_eq!(
        chapter.metadata.authors,
        vec![Person {
            family: "Eneau".into(),
            given: Some("Jérôme".into()),
        }]
    );
    assert_eq!(
        chapter.metadata.date,
        Some(PartialDate::new(2022, Some(5), Some(1)))
    );
    assert_eq!(chapter.metadata.page_range.as_deref(), Some("155-159"));
    assert!(chapter.warnings.contains(&Warning::ChapterTitleMatchesBook));
    let container = chapter.metadata.container.as_ref().unwrap();
    assert_eq!(container.entry_type, EntryType::Book);
    assert_eq!(container.identifiers.isbn.as_deref(), Some("9782807340534"));

    let report = csl_json::parse(REPORT, "10.5284/1015681").unwrap();
    assert_eq!(report.metadata.entry_type, EntryType::Report);
    assert_eq!(
        report.metadata.authors,
        vec![Person {
            family: "Archaeological Project Services".into(),
            given: None,
        }]
    );
    assert_eq!(
        report.metadata.date,
        Some(PartialDate::new(1995, None, None))
    );
}

#[test]
fn csl_types_corporate_authors_and_numeric_fields_are_preserved() {
    let data = json!({
        "type": "article-journal",
        "DOI": "10.1000/native",
        "title": "Example",
        "author": [{"literal": "Example Institute"}],
        "volume": 12,
        "issue": 2,
        "container-title": "Journal",
        "issued": {"date-parts": [[2025]]}
    });
    let r = csl_json::parse(&data.to_string(), "10.1000/native").unwrap();
    assert_eq!(r.metadata.authors[0].display_name(), "Example Institute");
    let container = r.metadata.container.as_ref().unwrap();
    assert_eq!(container.entry_type, EntryType::Periodical);
    assert_eq!(container.volume.as_deref(), Some("12"));
    assert_eq!(container.issue.as_deref(), Some("2"));
    assert_eq!(r.metadata.date.map(|d| d.year), Some(2025));
}

#[test]
fn a_deposit_timestamp_does_not_become_a_publication_date() {
    let (metadata, _) = csl_json::entry(
        &json!({"type": "book", "title": "Undated", "created": {"date-parts": [[2026]]}}),
    );
    assert!(metadata.date.is_none());
    assert!(metadata.is_incomplete());
}

#[test]
fn malformed_csl_or_a_different_doi_cannot_become_a_notice() {
    for body in ["<html>unavailable</html>", "null", "{}", CHAPTER] {
        assert!(csl_json::parse(body, "10.1000/different").is_err());
    }
    assert!(csl_json::parse(&format!("[{REPORT},{REPORT}]"), "10.5284/1015681").is_err());
    assert!(zbmath::parse("{}").is_err());
}

#[test]
fn cairn_uses_only_explicit_page_metadata_and_rejects_conflicting_identifiers() {
    assert_eq!(
        cairn::page_doi(r#"<meta content='10.3917/dbu.jorro.2022.01.0155' name='citation_doi'>"#)
            .as_deref(),
        Some("10.3917/dbu.jorro.2022.01.0155")
    );
    assert!(cairn::page_doi("<p>See 10.3917/dbu.jorro.2022.01.0155</p>").is_none());
    assert!(
        cairn::page_doi(
            r#"<meta name="citation_doi" content="10.1000/first"><meta name="citation_doi" content="10.1000/second">"#
        )
        .is_none()
    );

    let notice = cairn::parse(CAIRN, "DBU_JORRO_2022_01_0155")
        .unwrap()
        .unwrap();
    assert_eq!(notice.metadata.title.as_deref(), Some("Émancipation"));
    assert_eq!(notice.metadata.page_range.as_deref(), Some("155-159"));
    assert_eq!(notice.metadata.language.as_deref(), Some("fr"));
    assert_eq!(
        notice.metadata.identifiers.cairn.as_deref(),
        Some("DBU_JORRO_2022_01_0155")
    );
    assert_eq!(
        notice.parent_doi.as_deref(),
        Some("10.3917/dbu.jorro.2022.01")
    );
    assert!(cairn::parse(CAIRN, "WRONG_ID").is_err());
}

#[test]
fn zbmath_record_extracts_identifier_and_container() {
    let records = zbmath::parse(ZBMATH).unwrap();
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!(r.provider, Provider::Zbmath);
    assert_eq!(r.metadata.entry_type, EntryType::Article);
    assert_eq!(r.metadata.identifiers.zbmath.as_deref(), Some("0823.11029"));
    assert_eq!(
        r.metadata.identifiers.doi.as_deref(),
        Some("10.2307/2118559")
    );
    assert_eq!(r.metadata.page_range.as_deref(), Some("443-551"));
    assert_eq!(
        r.metadata.authors,
        vec![Person {
            family: "Wiles".into(),
            given: Some("Andrew".into()),
        }]
    );
    let container = r.metadata.container.as_ref().unwrap();
    assert_eq!(container.entry_type, EntryType::Periodical);
    assert_eq!(
        container.title.as_deref(),
        Some("Annals of Mathematics. Second Series")
    );
    assert_eq!(container.volume.as_deref(), Some("141"));
    assert_eq!(container.issue.as_deref(), Some("3"));
    assert_eq!(container.identifiers.issn.as_deref(), Some("0003-486X"));
}

#[test]
fn zbmath_serial_article_in_book_uses_book_source_and_isbn() {
    let body = json!({
        "result": [{
            "identifier": "0864.11029",
            "title": {"title": "Modular forms, elliptic curves, and Fermat's Last Theorem"},
            "contributors": {"authors": [{"name": "Wiles, Andrew"}]},
            "year": "1995",
            "links": [],
            "source": {
                "book": [{
                    "isbn": [{"number": "3-7643-5153-5", "type": "hbk"}],
                    "publisher": "Basel: Birkhäuser",
                    "year": "1995"
                }],
                "pages": "243-245",
                "series": []
            },
            "document_type": {"code": "a", "description": "serial article"}
        }]
    })
    .to_string();
    let records = zbmath::parse(&body).unwrap();
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!(r.metadata.entry_type, EntryType::Article);
    assert!(!r.warnings.contains(&Warning::UnsupportedType));
    let container = r.metadata.container.as_ref().unwrap();
    assert_eq!(container.entry_type, EntryType::Book);
    assert_eq!(container.identifiers.isbn.as_deref(), Some("3-7643-5153-5"));
    assert_eq!(
        container.publisher.as_ref().map(|p| p.name.as_str()),
        Some("Basel: Birkhäuser")
    );
}

#[test]
fn crossref_query_prioritizes_matching_author_and_supports_mailto() {
    let q = crossref::Query::new("Andrew Wiles 1995");
    let url = q
        .url("https://api.crossref.org/works", 5, Some("dev@example.org"))
        .unwrap();
    let pairs: std::collections::BTreeMap<_, _> = url.query_pairs().collect();
    assert_eq!(
        pairs.get("mailto").map(|s| s.as_ref()),
        Some("dev@example.org")
    );
    assert_eq!(
        pairs.get("query.author").map(|s| s.as_ref()),
        Some("Andrew Wiles")
    );
    assert_eq!(
        pairs.get("filter").map(|s| s.as_ref()),
        Some("from-pub-date:1995-01-01,until-pub-date:1995-12-31")
    );
}

#[test]
fn partial_date_round_trips_and_candidate_serializes() {
    let date = PartialDate::parse("2022-05-01").unwrap();
    assert_eq!(date.to_string(), "2022-05-01");
    assert!(PartialDate::parse("2022-05-01-01").is_none());

    let candidate = csl_json::parse(CHAPTER, "10.3917/dbu.jorro.2022.01.0155").unwrap();
    let encoded = serde_json::to_string(&candidate).unwrap();
    let decoded: Candidate = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, candidate);
}

#[tokio::test]
async fn crossref_hit_is_enriched_from_cairn_over_local_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");

    let server = tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("/");
            let (status, content_type, body) = if path.starts_with("/crossref") {
                let item: serde_json::Value = serde_json::from_str(CHAPTER).unwrap();
                let body = json!({"message": {"items": [item]}}).to_string();
                ("200 OK", "application/json", body)
            } else if path.starts_with("/cairn") {
                ("200 OK", "application/xml", CAIRN.to_string())
            } else if path.contains("10.3917/dbu.jorro.2022.01") && !path.contains("0155") {
                ("200 OK", http::CSL, BOOK.to_string())
            } else {
                ("404 Not Found", "text/plain", String::new())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let client = Client::testing(&base);
    let results = client
        .search(Search {
            query: "emancipation".into(),
            sources: vec![Provider::Crossref, Provider::Cairn],
            limit: 5,
        })
        .await;
    server.abort();

    assert!(results.issues.is_empty(), "{:?}", results.issues);
    assert_eq!(results.candidates.len(), 1);
    let hit = &results.candidates[0];
    assert_eq!(hit.provider, Provider::Cairn);
    assert_eq!(hit.metadata.title.as_deref(), Some("Émancipation"));
    assert_eq!(hit.metadata.entry_type, EntryType::Chapter);
    assert_eq!(
        hit.metadata
            .container
            .as_ref()
            .and_then(|c| c.title.as_deref()),
        Some("Dictionnaire des concepts de la professionnalisation")
    );
}
