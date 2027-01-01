use crate::http::{CSL, Http};
use crate::normalize::build_candidate;
use crate::{
    Candidate, Container, EntryType, Error, ErrorCode, Provider, Result, Results, Search, Warning,
};
use futures_util::{StreamExt, stream};
use reqwest::Url;
use std::collections::BTreeSet;
use std::time::Duration;

/// Configuration for [`Client`].
#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub user_agent: String,
    /// Optional contact email passed to Crossref's polite pool (`mailto`).
    pub mailto: Option<String>,
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    pub provider_timeout: Duration,
    pub cairn_enrich_timeout: Duration,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            user_agent: format!("bibsource/{}", env!("CARGO_PKG_VERSION")),
            mailto: None,
            request_timeout: Duration::from_secs(12),
            connect_timeout: Duration::from_secs(5),
            provider_timeout: Duration::from_secs(30),
            cairn_enrich_timeout: Duration::from_secs(3),
        }
    }
}

/// Text discovery and targeted resolution across bibliographic providers.
pub struct Client {
    http: Http,
    config: ClientConfig,
    doi: String,
    zbmath: String,
    cairn: String,
    crossref: String,
}

impl Client {
    pub fn new() -> Result<Self> {
        Self::with_config(ClientConfig::default())
    }

    pub fn with_config(config: ClientConfig) -> Result<Self> {
        let http = Http::new(
            &config.user_agent,
            config.request_timeout,
            config.connect_timeout,
        )?;
        Ok(Self {
            http,
            config,
            doi: "https://doi.org/".into(),
            zbmath: "https://api.zbmath.org/v1/document/_search".into(),
            cairn: "https://oai.cairn.info/oai.php".into(),
            crossref: "https://api.crossref.org/works".into(),
        })
    }

    #[cfg(test)]
    pub(crate) fn testing(base: &str) -> Self {
        Self {
            http: Http::testing(base),
            config: ClientConfig::default(),
            doi: format!("{base}/doi/"),
            zbmath: format!("{base}/zbmath"),
            cairn: format!("{base}/cairn"),
            crossref: format!("{base}/crossref"),
        }
    }

    /// Resolve a single DOI via content negotiation (CSL-JSON).
    pub async fn resolve_doi(&self, raw_doi: &str) -> Result<Option<Candidate>> {
        let doi = crate::doi(raw_doi)
            .ok_or_else(|| Error::new(Provider::Doi, ErrorCode::InvalidQuery))?;
        self.bounded(Provider::Doi, self.fetch_doi(&doi)).await
    }

    /// Search across the requested providers, deduplicating by DOI and optionally
    /// enriching Crossref hits with Cairn OAI-PMH records.
    pub async fn search(&self, request: Search) -> Results {
        let mut query = request.query.trim().to_owned();
        if query.is_empty()
            || query.len() > 512
            || query.chars().any(char::is_control)
            || request.sources.is_empty()
            || request.sources.len() > 4
            || !(1..=20).contains(&request.limit)
        {
            return Results {
                candidates: Vec::new(),
                issues: vec![Error::new(
                    request.sources.first().copied().unwrap_or(Provider::Doi),
                    ErrorCode::InvalidQuery,
                )],
            };
        }

        let sources: BTreeSet<_> = request.sources.into_iter().collect();
        let cairn_url = Url::parse(&query).ok().filter(crate::input::cairn_host);
        if let Some(mut url) = cairn_url
            && crate::cairn_identifier(&query).is_none()
        {
            if !sources.contains(&Provider::Cairn) {
                return Results {
                    candidates: Vec::new(),
                    issues: vec![Error::new(Provider::Cairn, ErrorCode::IdentifierRequired)],
                };
            }
            match self
                .bounded(Provider::Cairn, async {
                    if url.set_scheme("https").is_err() {
                        return Err(Error::new(Provider::Cairn, ErrorCode::InvalidQuery));
                    }
                    url.set_fragment(None);
                    let html = self
                        .http
                        .get(Provider::Cairn, url, "text/html")
                        .await?
                        .ok_or_else(|| {
                            Error::new(Provider::Cairn, ErrorCode::IdentifierRequired)
                        })?;
                    crate::cairn::page_doi(&html)
                        .ok_or_else(|| Error::new(Provider::Cairn, ErrorCode::IdentifierRequired))
                })
                .await
            {
                Ok(doi) => query = doi,
                Err(e) => {
                    return Results {
                        candidates: Vec::new(),
                        issues: vec![e],
                    };
                }
            }
        }

        let exact = crate::doi(&query);
        let targeted = crate::cairn_identifier(&query).is_some();
        let run = async |provider| {
            if !sources.contains(&provider)
                || (provider == Provider::Cairn && !targeted)
                || (provider == Provider::Zbmath && targeted && exact.is_none())
            {
                return (Vec::new(), None);
            }
            let result = self
                .bounded(provider, self.lookup(provider, &query, request.limit))
                .await;
            match result {
                Ok(mut candidates) => {
                    candidates.truncate(request.limit);
                    (candidates, None)
                }
                Err(error) => (Vec::new(), Some(error)),
            }
        };

        let discover = async {
            if exact.is_none() && !targeted && sources.contains(&Provider::Crossref) {
                let provider = Provider::Crossref;
                let crossref_query = crate::crossref::Query::new(&query);
                self.bounded(provider, async {
                    let url = crossref_query.url(
                        &self.crossref,
                        request.limit,
                        self.config.mailto.as_deref(),
                    )?;
                    match self.http.get(provider, url, "application/json").await? {
                        Some(body) => crossref_query.parse(&body),
                        None => Ok(Vec::new()),
                    }
                })
                .await
            } else {
                Ok(Vec::new())
            }
        };

        let (zbmath, cairn, crossref) =
            tokio::join!(run(Provider::Zbmath), run(Provider::Cairn), discover);
        let mut result = Results::default();
        let mut seen = BTreeSet::new();
        for (candidates, issue) in [zbmath, cairn] {
            let candidates = candidates
                .into_iter()
                .filter(|candidate| unique_doi(&mut seen, candidate));
            result.candidates.extend(candidates);
            result.issues.extend(issue);
        }

        match crossref {
            Ok(candidates) => {
                let candidates = candidates
                    .into_iter()
                    .filter(|candidate| unique_doi(&mut seen, candidate))
                    .take(request.limit.saturating_sub(result.candidates.len()));
                if sources.contains(&Provider::Cairn) {
                    let mut enriched = stream::iter(candidates)
                        .map(|candidate| self.prefer_cairn(candidate))
                        .buffered(3);
                    while let Some((candidate, issue)) = enriched.next().await {
                        result.candidates.push(candidate);
                        if let Some(issue) = issue
                            && !result.issues.contains(&issue)
                        {
                            result.issues.push(issue);
                        }
                    }
                } else {
                    result.candidates.extend(candidates);
                }
            }
            Err(error) => result.issues.push(error),
        }

        result.candidates.truncate(request.limit);
        if result.candidates.is_empty() {
            if let Some(doi) = exact {
                match self.bounded(Provider::Doi, self.fetch_doi(&doi)).await {
                    Ok(candidate) => result.candidates.extend(candidate),
                    Err(e) => result.issues.push(e),
                }
            } else if !targeted
                && !sources.contains(&Provider::Zbmath)
                && !sources.contains(&Provider::Crossref)
            {
                result
                    .issues
                    .push(Error::new(Provider::Cairn, ErrorCode::UnsupportedQuery));
            }
        }
        result
    }

    async fn bounded<T>(
        &self,
        provider: Provider,
        task: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::time::timeout(self.config.provider_timeout, task)
            .await
            .unwrap_or_else(|_| Err(Error::new(provider, ErrorCode::Timeout)))
    }

    async fn lookup(
        &self,
        provider: Provider,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Candidate>> {
        match provider {
            Provider::Zbmath => {
                let mut url = Url::parse(&self.zbmath)
                    .map_err(|_| Error::new(provider, ErrorCode::InvalidQuery))?;
                let exact = crate::doi(query);
                let query = exact
                    .as_ref()
                    .map(|d| format!("doi:{d}"))
                    .unwrap_or_else(|| query.to_string());
                url.query_pairs_mut()
                    .append_pair("search_string", &query)
                    .append_pair("results_per_page", &limit.to_string())
                    .append_pair("page", "0");
                let Some(body) = self.http.get(provider, url, "application/json").await? else {
                    return Ok(Vec::new());
                };
                let records = crate::zbmath::parse(&body)?;
                if let Some(expected) = exact
                    && records.iter().any(|r| {
                        r.metadata
                            .identifiers
                            .doi
                            .as_deref()
                            .is_none_or(|d| !d.eq_ignore_ascii_case(&expected))
                    })
                {
                    return Err(Error::new(provider, ErrorCode::InvalidResponse));
                }
                Ok(records)
            }
            Provider::Cairn => self.cairn(query, None).await,
            Provider::Doi | Provider::Crossref => {
                unreachable!("only specialised providers use targeted lookup")
            }
        }
    }

    async fn prefer_cairn(&self, fallback: Candidate) -> (Candidate, Option<Error>) {
        let Some(doi) = fallback
            .metadata
            .identifiers
            .doi
            .as_deref()
            .filter(|doi| crate::cairn_identifier(doi).is_some())
        else {
            return (fallback, None);
        };
        let provider = Provider::Cairn;
        let hint = (
            fallback.metadata.entry_type,
            fallback.metadata.container.as_ref(),
        );
        // Keep interactive discovery responsive if the optional enrichment stalls.
        let notice = tokio::time::timeout(
            self.config.cairn_enrich_timeout,
            self.cairn(doi, Some(hint)),
        )
        .await
        .unwrap_or_else(|_| Err(Error::new(provider, ErrorCode::Timeout)));
        match notice {
            Ok(candidates) => (candidates.into_iter().next().unwrap_or(fallback), None),
            Err(error) => (fallback, Some(error)),
        }
    }

    async fn fetch_doi(&self, doi: &str) -> Result<Option<Candidate>> {
        let mut url = Url::parse(&self.doi)
            .map_err(|_| Error::new(Provider::Doi, ErrorCode::InvalidQuery))?;
        url.path_segments_mut()
            .map_err(|_| Error::new(Provider::Doi, ErrorCode::InvalidQuery))?
            .pop_if_empty()
            .extend(doi.split('/'));
        let Some(body) = self.http.get(Provider::Doi, url, CSL).await? else {
            return Ok(None);
        };
        crate::csl_json::parse(&body, doi).map(Some)
    }

    async fn cairn(
        &self,
        query: &str,
        publication_hint: Option<(EntryType, Option<&Container>)>,
    ) -> Result<Vec<Candidate>> {
        let id = crate::cairn_identifier(query)
            .ok_or_else(|| Error::new(Provider::Cairn, ErrorCode::UnsupportedQuery))?;
        let mut url = Url::parse(&self.cairn)
            .map_err(|_| Error::new(Provider::Cairn, ErrorCode::InvalidQuery))?;
        url.query_pairs_mut()
            .append_pair("verb", "GetRecord")
            .append_pair("metadataPrefix", "oai_dc")
            .append_pair("identifier", &id);
        let Some(body) = self
            .http
            .get(Provider::Cairn, url, "application/xml")
            .await?
        else {
            return Ok(Vec::new());
        };
        let Some(mut notice) = crate::cairn::parse(&body, &id)? else {
            return Ok(Vec::new());
        };
        if let Some(expected) = crate::doi(query)
            && notice
                .metadata
                .identifiers
                .doi
                .as_deref()
                .is_none_or(|d| !d.eq_ignore_ascii_case(&expected))
        {
            return Err(Error::new(Provider::Cairn, ErrorCode::InvalidResponse));
        }

        let mut warnings = Vec::new();
        // Parent metadata is auxiliary. It never overwrites the OAI record's own fields.
        if let Some((hint_type, hint_container)) = publication_hint {
            notice.metadata.entry_type = hint_type;
            notice.metadata.container = hint_container.cloned();
        } else if let Some(parent_doi) = &notice.parent_doi
            && let Ok(Some(publication)) = self.fetch_doi(parent_doi).await
        {
            let p = publication.metadata;
            let child = match p.entry_type {
                EntryType::Book => Some(EntryType::Chapter),
                EntryType::Periodical | EntryType::Proceedings => Some(EntryType::Article),
                _ => None,
            };
            if let Some(child) = child {
                notice.metadata.entry_type = child;
                notice.metadata.container = Some(Container {
                    entry_type: p.entry_type,
                    title: p.title,
                    volume: p.volume,
                    issue: p.issue,
                    date: p.date,
                    publisher: p.publisher,
                    editors: p.editors,
                    identifiers: p.identifiers,
                });
            }
        }
        if notice.metadata.container.is_none()
            && publication_hint.is_none()
            && let Some(doi) = notice.metadata.identifiers.doi.as_deref()
            && let Ok(Some(publication)) = self.fetch_doi(doi).await
            && publication.metadata.container.is_some()
        {
            notice.metadata.entry_type = publication.metadata.entry_type;
            notice.metadata.container = publication.metadata.container;
        }
        if notice.metadata.container.is_none()
            && matches!(
                notice.metadata.entry_type,
                EntryType::Article | EntryType::Chapter | EntryType::Misc
            )
        {
            warnings.push(Warning::ParentUnavailable);
        }
        notice.metadata.url = Some(notice.source_url.clone());

        Ok(vec![build_candidate(
            Provider::Cairn,
            notice.source_url,
            notice.metadata,
            warnings,
        )?])
    }
}

fn unique_doi(seen: &mut BTreeSet<String>, candidate: &Candidate) -> bool {
    candidate
        .metadata
        .identifiers
        .doi
        .as_deref()
        .and_then(crate::doi)
        .is_none_or(|doi| seen.insert(doi.to_ascii_lowercase()))
}
