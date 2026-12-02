//! Inventory discovery: what a source repo offers. The convention scan
//! ([`catalog`]), the optional `mind.toml` ([`mindfile`]), Claude plugin
//! manifests ([`plugin_manifest`]), and item frontmatter ([`frontmatter`]).

pub mod catalog;
pub mod frontmatter;
pub mod mindfile;
pub mod plugin_manifest;
