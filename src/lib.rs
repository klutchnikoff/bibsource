//! Read-only bibliographic metadata acquisition and normalization.
//!
//! This crate exposes a typed, format-agnostic [`Metadata`] model populated from
//! Crossref, Cairn.info, zbMATH Open, and DOI content negotiation without
//! holding any library state or assuming a target bibliography format.

mod cairn;
mod client;
mod crossref;
mod csl_json;
mod http;
mod input;
mod model;
mod normalize;
mod zbmath;

pub use client::{Client, ClientConfig};
pub use input::{cairn_identifier, doi};
pub use model::*;

#[cfg(test)]
mod tests;
