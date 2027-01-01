# bibsource

Standalone Rust crate for read-only bibliographic metadata acquisition and normalization across:

- **DOI** content negotiation (CSL-JSON)
- **Crossref**
- **Cairn.info** (OAI-PMH `oai_dc`)
- **zbMATH Open**

## Design

- Typed, format-agnostic `Metadata` model (no coupling to Hayagriva or BibTeX).
- Bounded HTTP transport: HTTPS-only redirect allowlists, 2 MiB body cap, concurrency semaphore, and polite pacing for Crossref and DOI.
- Explicit metadata policy: no publication date synthesized from deposit timestamps, no arbitrary URL fetching, strict identifier verification.
- Optional `schemars` feature for JSON Schema generation.

## Verification

```sh
cargo test
cargo test --features schemars
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --check
```
