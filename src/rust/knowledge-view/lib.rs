// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed knowledge/recipe MCP contract leaf.
//!
//! This zero-dependency presentation contract owns audience levels, knowledge scopes,
//! citations, query specs, and recipe summaries shared by MCP knowledge/recipe tools and
//! clients. It performs no retrieval, no host I/O, and no model inference; retrieval stays
//! in `tools/kb` and execution/evidence stays in the simulator backends. Canonical JSON
//! output is deterministic and is never parsed back into data.
#![forbid(unsafe_code)]

pub mod gateway;

use std::fmt::Write as _;

use trace_view::PageSpec;

/// Versioned contract namespace for knowledge/recipe payloads.
pub const KNOWLEDGE_SCHEMA_ID: &str = "simir.knowledge/0.1";

/// Audience level for explanation depth; orthogonal to capability profile and entitlement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudienceLevel {
    Novice,
    Customizer,
    Developer,
}

impl AudienceLevel {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Novice => "novice",
            Self::Customizer => "customizer",
            Self::Developer => "developer",
        }
    }
}

/// Knowledge layer queried by a knowledge tool; layers never masquerade as one another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnowledgeScope {
    ProjectDocs,
    ExternalPinned,
    Recipes,
}

impl KnowledgeScope {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ProjectDocs => "project_docs",
            Self::ExternalPinned => "external_pinned",
            Self::Recipes => "recipes",
        }
    }
}

/// Provenance class for a citation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CitationSource {
    ProjectDoc,
    ExternalPinned,
    Recipe,
}

impl CitationSource {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ProjectDoc => "project_doc",
            Self::ExternalPinned => "external_pinned",
            Self::Recipe => "recipe",
        }
    }
}

fn write_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn write_string_array(out: &mut String, values: &[String]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_json_string(out, value);
    }
    out.push(']');
}

fn write_optional_string(out: &mut String, value: &Option<String>) {
    match value {
        Some(value) => write_json_string(out, value),
        None => out.push_str("null"),
    }
}

/// Version-pinned citation to a document section, external reference, or recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeCitation {
    pub locator: String,
    pub anchor: Option<String>,
    pub version: Option<String>,
    pub source: CitationSource,
    pub license: Option<String>,
}

impl KnowledgeCitation {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"locator\":");
        write_json_string(&mut out, &self.locator);
        out.push_str(",\"anchor\":");
        write_optional_string(&mut out, &self.anchor);
        out.push_str(",\"version\":");
        write_optional_string(&mut out, &self.version);
        out.push_str(",\"source\":\"");
        out.push_str(self.source.name());
        out.push_str("\",\"license\":");
        write_optional_string(&mut out, &self.license);
        out.push('}');
        out
    }
}

/// Bounded query request for knowledge search/get tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeQuerySpec {
    pub query: String,
    pub scope: KnowledgeScope,
    pub audience: AudienceLevel,
    pub version_pin: Option<String>,
    pub page: PageSpec,
}

impl KnowledgeQuerySpec {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(KNOWLEDGE_SCHEMA_ID);
        out.push_str("\",\"query\":");
        write_json_string(&mut out, &self.query);
        out.push_str(",\"scope\":\"");
        out.push_str(self.scope.name());
        out.push_str("\",\"audience\":\"");
        out.push_str(self.audience.name());
        out.push_str("\",\"version_pin\":");
        write_optional_string(&mut out, &self.version_pin);
        out.push_str(",\"page\":");
        out.push_str(&self.page.to_json());
        out.push('}');
        out
    }
}

/// Procedural recipe summary returned by list/get tools; executable steps live in the
/// recipe document and are validated by backend/tool tests rather than parsed from prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeSummary {
    pub id: String,
    pub title: String,
    pub audience: AudienceLevel,
    pub prerequisites: Vec<String>,
    pub validation: Vec<String>,
    pub path: String,
}

impl RecipeSummary {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(KNOWLEDGE_SCHEMA_ID);
        out.push_str("\",\"id\":");
        write_json_string(&mut out, &self.id);
        out.push_str(",\"title\":");
        write_json_string(&mut out, &self.title);
        out.push_str(",\"audience\":\"");
        out.push_str(self.audience.name());
        out.push_str("\",\"prerequisites\":");
        write_string_array(&mut out, &self.prerequisites);
        out.push_str(",\"validation\":");
        write_string_array(&mut out, &self.validation);
        out.push_str(",\"path\":");
        write_json_string(&mut out, &self.path);
        out.push('}');
        out
    }
}

/// Convenience: schema identifiers used by knowledge tool result envelopes.
pub fn schema_id() -> &'static str {
    KNOWLEDGE_SCHEMA_ID
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_view::{ErrorCode, SCHEMA_ID, TraceError};

    #[test]
    fn audience_scope_and_citation_json_are_stable() {
        assert_eq!(AudienceLevel::Novice.name(), "novice");
        assert_eq!(AudienceLevel::Customizer.name(), "customizer");
        assert_eq!(AudienceLevel::Developer.name(), "developer");
        assert_eq!(KnowledgeScope::ExternalPinned.name(), "external_pinned");
        assert_eq!(CitationSource::ExternalPinned.name(), "external_pinned");
        let citation = KnowledgeCitation {
            locator: "docs/dev/interfaces.md".to_string(),
            anchor: Some("4.7".to_string()),
            version: Some("v0.6.0".to_string()),
            source: CitationSource::ProjectDoc,
            license: Some("Apache-2.0".to_string()),
        };
        assert_eq!(
            citation.to_json(),
            "{\"locator\":\"docs/dev/interfaces.md\",\"anchor\":\"4.7\",\"version\":\"v0.6.0\",\"source\":\"project_doc\",\"license\":\"Apache-2.0\"}"
        );
    }

    #[test]
    fn knowledge_query_spec_uses_bounded_page_and_optional_version_pin() {
        let spec = KnowledgeQuerySpec {
            query: "add a board".to_string(),
            scope: KnowledgeScope::Recipes,
            audience: AudienceLevel::Customizer,
            version_pin: Some("v0.6.0".to_string()),
            page: PageSpec::bounded(32, Some("c1".to_string())),
        };
        assert_eq!(
            spec.to_json(),
            "{\"schema\":\"simir.knowledge/0.1\",\"query\":\"add a board\",\"scope\":\"recipes\",\"audience\":\"customizer\",\"version_pin\":\"v0.6.0\",\"page\":{\"limit\":32,\"cursor\":\"c1\"}}"
        );
        let no_pin = KnowledgeQuerySpec {
            query: "q".to_string(),
            scope: KnowledgeScope::ProjectDocs,
            audience: AudienceLevel::Novice,
            version_pin: None,
            page: PageSpec::bounded(256, None),
        };
        assert!(no_pin.to_json().contains("\"version_pin\":null"));
    }

    #[test]
    fn recipe_summary_json_is_stable() {
        let recipe = RecipeSummary {
            id: "add-board".to_string(),
            title: "Add a board".to_string(),
            audience: AudienceLevel::Developer,
            prerequisites: vec!["doctor green".to_string()],
            validation: vec!["board integration test".to_string()],
            path: "docs/dev/recipe-add-board.md".to_string(),
        };
        assert_eq!(
            recipe.to_json(),
            "{\"schema\":\"simir.knowledge/0.1\",\"id\":\"add-board\",\"title\":\"Add a board\",\"audience\":\"developer\",\"prerequisites\":[\"doctor green\"],\"validation\":[\"board integration test\"],\"path\":\"docs/dev/recipe-add-board.md\"}"
        );
    }

    #[test]
    fn shared_page_and_error_contracts_are_reused() {
        let error = TraceError::new(ErrorCode::NoEvidence, "no supporting citation")
            .with_hint("narrow the query or inspect raw evidence");
        assert!(error.to_json().contains("\"code\":\"no_evidence\""));
        assert_eq!(schema_id(), "simir.knowledge/0.1");
        assert_eq!(SCHEMA_ID, "simir.trace.view/0.1");
    }
}
