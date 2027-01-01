//! Explicit live qualification, never run by the offline test suite.

use bibsource::{Client, ClientConfig, Provider, Search};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let query = args
        .next()
        .expect("Usage: lookup QUERY [doi|zbmath|cairn|crossref|all]");
    let sources = match args.next().as_deref().unwrap_or("all") {
        "doi" => vec![Provider::Doi],
        "zbmath" => vec![Provider::Zbmath],
        "cairn" => vec![Provider::Cairn],
        "crossref" => vec![Provider::Crossref],
        "all" => vec![Provider::Zbmath, Provider::Cairn, Provider::Crossref],
        _ => panic!("Unknown provider"),
    };
    let config = ClientConfig {
        mailto: std::env::var("BIBSOURCE_MAILTO")
            .ok()
            .filter(|m| !m.trim().is_empty()),
        ..ClientConfig::default()
    };
    let result = Client::with_config(config)
        .expect("build client")
        .search(Search {
            query,
            sources,
            limit: 5,
        })
        .await;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).expect("serialize results")
    );
}
