// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Knowledge/recipe/external-reference tools for the local MCP server.
//!
//! Project-document retrieval delegates to the structured `tools/kb/kb.py query --json`
//! backend (Python stdlib SQLite KB); recipes and pinned external references are read from
//! their committed registries. Large payloads stay bounded; all results carry citation
//! provenance and version pins.

use std::fs;
use std::process::Command;

use knowledge_view::{AudienceLevel, CitationSource, KnowledgeCitation, RecipeSummary};
use trace_view::{ErrorCode, EvidenceRef, PageInfo, TraceError};

use crate::json::Json;
use crate::mcp::{Server, ToolOutcome, confined_path, err, parse_page};

pub(crate) type SearchPage = (Vec<Json>, Option<String>, Vec<Json>);

pub(crate) fn call(server: &Server, cap: trace_view::Capability, args: &Json) -> ToolOutcome {
    match cap {
        trace_view::Capability::KnowledgeSearch => knowledge_search(server, args),
        trace_view::Capability::KnowledgeGet => knowledge_get(server, args),
        trace_view::Capability::RecipesList => recipes_list(server, args),
        trace_view::Capability::RecipeGet => recipe_get(server, args),
        trace_view::Capability::ExplainError => explain_error(server, args),
        _ => ToolOutcome::fail(err(
            ErrorCode::Internal,
            "knowledge dispatcher received a non-knowledge capability",
            "call simir.capabilities",
        )),
    }
}

fn audience_from_arg(args: &Json, default: AudienceLevel) -> Result<AudienceLevel, TraceError> {
    match args.get("audience").and_then(Json::as_str) {
        None => Ok(default),
        Some("novice") => Ok(AudienceLevel::Novice),
        Some("customizer") => Ok(AudienceLevel::Customizer),
        Some("developer") => Ok(AudienceLevel::Developer),
        Some(other) => Err(err(
            ErrorCode::InvalidArgument,
            format!("unknown audience {other}"),
            "audience must be novice, customizer, or developer",
        )),
    }
}

fn scope_name(args: &Json) -> &str {
    args.get("scope")
        .and_then(Json::as_str)
        .unwrap_or("project_docs")
}

fn citation_json(citation: &KnowledgeCitation) -> Json {
    Json::parse(&citation.to_json()).unwrap_or(Json::Null)
}

fn artifact_ref(path: &str) -> Json {
    let raw = EvidenceRef::Artifact {
        path: path.to_string(),
        offset: None,
        length: None,
    }
    .to_json();
    Json::parse(&raw).unwrap_or(Json::Null)
}

fn check_version_pin(server: &Server, args: &Json) -> Result<Option<String>, TraceError> {
    let pin = args.get("version_pin").and_then(Json::as_str);
    if let Some(pin) = pin
        && !pin.is_empty()
        && pin != server.version
    {
        return Err(err(
            ErrorCode::VersionMismatch,
            format!(
                "knowledge version pin {pin} does not match current docs version {}",
                server.version
            ),
            format!("omit version_pin or pin {}", server.version),
        ));
    }
    Ok(pin.map(str::to_string))
}

fn parse_knowledge_cursor(args: &Json, kind: &str) -> Result<usize, TraceError> {
    match args.get("cursor").and_then(Json::as_str) {
        None => Ok(0),
        Some(cursor) => cursor
            .strip_prefix(&format!("{kind}:"))
            .and_then(|rest| rest.parse::<usize>().ok())
            .ok_or_else(|| {
                err(
                    ErrorCode::StaleCursor,
                    "malformed knowledge cursor",
                    "restart the query without cursor",
                )
            }),
    }
}

fn knowledge_search(server: &Server, args: &Json) -> ToolOutcome {
    let Some(query) = args.get("query").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "knowledge_search requires query",
            "pass a natural-language query and optional scope/audience/version_pin",
        ));
    };
    if query.trim().is_empty() {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "knowledge_search query must not be empty",
            "pass a non-empty query",
        ));
    }
    let audience = match audience_from_arg(args, AudienceLevel::Customizer) {
        Ok(a) => a,
        Err(e) => return ToolOutcome::fail(e),
    };
    let pin = match check_version_pin(server, args) {
        Ok(p) => p,
        Err(e) => return ToolOutcome::fail(e),
    };
    let page = match parse_page(args) {
        Ok(p) => p,
        Err(e) => return ToolOutcome::fail(e),
    };
    let scope = scope_name(args);
    let offset = match parse_knowledge_cursor(args, "knowledge") {
        Ok(v) => v,
        Err(e) => return ToolOutcome::fail(e),
    };
    let result = match scope {
        "project_docs" => project_docs_search(server, query, offset, page.limit),
        "recipes" => local_search(server, query, offset, page.limit, SearchKind::Recipes),
        "external_pinned" => local_search(server, query, offset, page.limit, SearchKind::External),
        other => Err(err(
            ErrorCode::InvalidArgument,
            format!("unknown scope {other}"),
            "scope must be project_docs, external_pinned, or recipes",
        )),
    };
    let (items, next_cursor, evidence) = match result {
        Ok(v) => v,
        Err(error) => return ToolOutcome::fail(error),
    };
    let returned = items.len();
    let info = PageInfo {
        returned,
        next_cursor: next_cursor.clone(),
        truncated: next_cursor.is_some(),
        sampled: false,
        total: None,
    };
    let data = Json::object(vec![
        ("scope", Json::String(scope.into())),
        ("audience", Json::String(audience.name().into())),
        ("version_pin", pin.map_or(Json::Null, Json::String)),
        ("items", Json::Array(items)),
    ]);
    ToolOutcome::ok(
        data.to_json(),
        format!("knowledge_search scope={scope} returned={returned}"),
    )
    .with_page(&info)
    .with_evidence(Json::Array(evidence).to_json())
}

pub(crate) fn project_docs_search(
    server: &Server,
    query: &str,
    offset: usize,
    limit: usize,
) -> Result<SearchPage, TraceError> {
    let kb = server.root.join("tools/kb/kb.py");
    if !kb.is_file() {
        return Err(err(
            ErrorCode::Unavailable,
            "tools/kb/kb.py is not available under the knowledge root",
            "run simir mcp from the repository root or pass --workspace inside it",
        ));
    }
    let fetch = ((offset + limit) * 2).min(trace_view::MAX_PAGE_ROWS);
    let output = Command::new("python3")
        .arg(&kb)
        .args(["query", query, "--json", "--limit", &fetch.to_string()])
        .current_dir(&server.root)
        .output()
        .map_err(|error| {
            err(
                ErrorCode::Unavailable,
                format!("cannot execute python3 tools/kb/kb.py: {error}"),
                "knowledge retrieval needs python3 and tools/kb",
            )
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(err(
            ErrorCode::Unavailable,
            format!(
                "kb query failed: {}",
                stderr.lines().next().unwrap_or("unknown error")
            ),
            "check tools/kb/kb.py and run kb ingest",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let hits = Json::parse(stdout.trim()).map_err(|error| {
        err(
            ErrorCode::Internal,
            format!("kb query returned invalid JSON: {error}"),
            "check tools/kb/kb.py query --json output",
        )
    })?;
    let hits = hits.as_array().unwrap_or(&[]);
    let mut filtered = Vec::new();
    for hit in hits {
        let Some(path) = hit.get("path").and_then(Json::as_str) else {
            continue;
        };
        if !path.ends_with(".md") && path != "README.md" && path != "TODO.md" {
            continue;
        }
        filtered.push(hit);
    }
    let total = filtered.len();
    let selected: Vec<&Json> = filtered.into_iter().skip(offset).take(limit).collect();
    let has_more = total > offset + selected.len();
    let mut items = Vec::new();
    let mut evidence = Vec::new();
    for (idx, hit) in selected.iter().enumerate() {
        let locator = hit
            .get("path")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        let anchor = hit.get("anchor").and_then(Json::as_str).map(str::to_string);
        let citation = KnowledgeCitation {
            locator: locator.clone(),
            anchor: anchor.clone(),
            version: Some(server.version.clone()),
            source: CitationSource::ProjectDoc,
            license: Some("Apache-2.0".into()),
        };
        let title = hit
            .get("title")
            .and_then(Json::as_str)
            .unwrap_or(&locator)
            .to_string();
        let snippet = hit
            .get("snippet")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        items.push(Json::object(vec![
            ("citation", citation_json(&citation)),
            ("title", Json::String(title)),
            ("snippet", Json::String(snippet)),
            ("kind", hit.get("kind").cloned().unwrap_or(Json::Null)),
        ]));
        if idx < 4 {
            evidence.push(artifact_ref(&locator));
        }
    }
    let next = has_more.then(|| format!("knowledge:{}", offset + selected.len()));
    Ok((items, next, evidence))
}

#[derive(Clone, Copy)]
enum SearchKind {
    Recipes,
    External,
}

fn local_search(
    server: &Server,
    query: &str,
    offset: usize,
    limit: usize,
    kind: SearchKind,
) -> Result<SearchPage, TraceError> {
    let terms = query_terms(query);
    match kind {
        SearchKind::Recipes => {
            let recipes = load_recipes(server)?;
            let mut scored: Vec<(usize, Json)> = Vec::new();
            for (path, recipe) in recipes {
                let haystack = recipe.to_json().to_lowercase();
                let score = terms
                    .iter()
                    .filter(|t| haystack.contains(t.as_str()))
                    .count();
                if score == 0 {
                    continue;
                }
                let summary = recipe_summary_json(&path, &recipe)?;
                scored.push((score, summary));
            }
            scored.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.to_json().cmp(&b.1.to_json()))
            });
            Ok(paginate_scored(scored, offset, limit, |item| {
                item.get("path").and_then(Json::as_str).map(artifact_ref)
            }))
        }
        SearchKind::External => {
            let refs = load_external_refs(server)?;
            let mut scored: Vec<(usize, Json)> = Vec::new();
            for reference in refs {
                let haystack = reference.to_json().to_lowercase();
                let score = terms
                    .iter()
                    .filter(|t| haystack.contains(t.as_str()))
                    .count();
                if score == 0 {
                    continue;
                }
                let citation = KnowledgeCitation {
                    locator: str_field(&reference, "url"),
                    anchor: None,
                    version: Some(str_field(&reference, "version")),
                    source: CitationSource::ExternalPinned,
                    license: Some(str_field(&reference, "license")),
                };
                scored.push((
                    score,
                    Json::object(vec![
                        ("citation", citation_json(&citation)),
                        ("id", Json::String(str_field(&reference, "id"))),
                        ("title", Json::String(str_field(&reference, "title"))),
                        ("domain", Json::String(str_field(&reference, "domain"))),
                        ("notes", Json::String(str_field(&reference, "notes"))),
                    ]),
                ));
            }
            scored.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.to_json().cmp(&b.1.to_json()))
            });
            Ok(paginate_scored(scored, offset, limit, |_| None))
        }
    }
}

fn paginate_scored<F>(
    scored: Vec<(usize, Json)>,
    offset: usize,
    limit: usize,
    evidence_of: F,
) -> (Vec<Json>, Option<String>, Vec<Json>)
where
    F: Fn(&Json) -> Option<Json>,
{
    let total = scored.len();
    let selected: Vec<Json> = scored
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(_, v)| v)
        .collect();
    let has_more = total > offset + selected.len();
    let next = has_more.then(|| format!("knowledge:{}", offset + selected.len()));
    let mut evidence = Vec::new();
    for item in selected.iter().take(4) {
        if let Some(value) = evidence_of(item) {
            evidence.push(value);
        }
    }
    (selected, next, evidence)
}

fn query_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = query
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .map(|s| s.to_lowercase())
        .filter(|s| s.len() >= 2)
        .collect();
    terms.sort();
    terms.dedup();
    terms
}

fn str_field(value: &Json, key: &str) -> String {
    value
        .get(key)
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

pub(crate) fn load_recipes(server: &Server) -> Result<Vec<(String, Json)>, TraceError> {
    let dir = server.root.join("tools/kb/recipes");
    if !dir.is_dir() {
        return Err(err(
            ErrorCode::Unavailable,
            "tools/kb/recipes registry not found",
            "run simir mcp from the repository root or pass --workspace inside it",
        ));
    }
    let mut files: Vec<std::path::PathBuf> = fs::read_dir(&dir)
        .map_err(|error| {
            err(
                ErrorCode::Unavailable,
                format!("cannot read recipes directory: {error}"),
                "check tools/kb/recipes permissions",
            )
        })?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(&server.root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let text = fs::read_to_string(&path).map_err(|error| {
            err(
                ErrorCode::Unavailable,
                format!("cannot read recipe {rel}: {error}"),
                "check the recipe registry file",
            )
        })?;
        let parsed = Json::parse(&text).map_err(|error| {
            err(
                ErrorCode::InvalidArgument,
                format!("recipe {rel} is not valid JSON: {error}"),
                "call simir.recipes_list after fixing the registry",
            )
        })?;
        out.push((rel, parsed));
    }
    Ok(out)
}

fn recipe_summary_json(path: &str, recipe: &Json) -> Result<Json, TraceError> {
    let audience = match recipe.get("audience").and_then(Json::as_str) {
        Some("novice") => AudienceLevel::Novice,
        Some("customizer") => AudienceLevel::Customizer,
        Some("developer") => AudienceLevel::Developer,
        other => {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("recipe {path} has invalid audience {other:?}"),
                "audience must be novice, customizer, or developer",
            ));
        }
    };
    let strings = |key: &str| -> Vec<String> {
        recipe
            .get(key)
            .and_then(Json::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Json::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let summary = RecipeSummary {
        id: str_field(recipe, "id"),
        title: str_field(recipe, "title"),
        audience,
        prerequisites: strings("prerequisites"),
        validation: strings("validation"),
        path: path.to_string(),
    };
    Json::parse(&summary.to_json()).map_err(|_| {
        err(
            ErrorCode::Internal,
            "recipe summary serialization failed",
            "check knowledge-view contracts",
        )
    })
}

pub(crate) fn load_external_refs(server: &Server) -> Result<Vec<Json>, TraceError> {
    let path = server.root.join("tools/kb/external_refs.json");
    if !path.is_file() {
        return Err(err(
            ErrorCode::Unavailable,
            "tools/kb/external_refs.json not found",
            "run simir mcp from the repository root or pass --workspace inside it",
        ));
    }
    let text = fs::read_to_string(&path).map_err(|error| {
        err(
            ErrorCode::Unavailable,
            format!("cannot read external_refs.json: {error}"),
            "check the registry permissions",
        )
    })?;
    let value = Json::parse(&text).map_err(|error| {
        err(
            ErrorCode::InvalidArgument,
            format!("external_refs.json is not valid JSON: {error}"),
            "fix the committed registry",
        )
    })?;
    let refs = match &value {
        Json::Array(items) => items.clone(),
        _ => value
            .get("refs")
            .and_then(Json::as_array)
            .map(<[Json]>::to_vec)
            .unwrap_or_default(),
    };
    Ok(refs)
}

fn knowledge_get(server: &Server, args: &Json) -> ToolOutcome {
    let Some(locator) = args.get("locator").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "knowledge_get requires locator",
            "use a path or external URL from knowledge_search",
        ));
    };
    let anchor = args.get("anchor").and_then(Json::as_str);
    if locator.starts_with("http://") || locator.starts_with("https://") {
        let refs = match load_external_refs(server) {
            Ok(refs) => refs,
            Err(error) => return ToolOutcome::fail(error),
        };
        let Some(reference) = refs.iter().find(|r| str_field(r, "url") == locator) else {
            return ToolOutcome::fail(err(
                ErrorCode::NoEvidence,
                format!("external reference not found: {locator}"),
                "call simir.knowledge_search with scope=external_pinned",
            ));
        };
        let citation = KnowledgeCitation {
            locator: locator.to_string(),
            anchor: None,
            version: Some(str_field(reference, "version")),
            source: CitationSource::ExternalPinned,
            license: Some(str_field(reference, "license")),
        };
        let data = Json::object(vec![
            ("citation", citation_json(&citation)),
            ("title", Json::String(str_field(reference, "title"))),
            ("notes", Json::String(str_field(reference, "notes"))),
            ("truncated", Json::Bool(false)),
        ]);
        return ToolOutcome::ok(data.to_json(), format!("external reference {locator}"));
    }
    let path = match confined_path(&server.root, locator) {
        Ok(path) => path,
        Err(error) => return ToolOutcome::fail(error),
    };
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            return ToolOutcome::fail(err(
                ErrorCode::NoEvidence,
                format!("locator not found: {locator}: {error}"),
                "call simir.knowledge_search for valid locators",
            ));
        }
    };
    let is_recipe = locator.starts_with("tools/kb/recipes/");
    let source = if is_recipe {
        CitationSource::Recipe
    } else {
        CitationSource::ProjectDoc
    };
    let body = if let Some(anchor) = anchor {
        match extract_section(&text, anchor) {
            Some(section) => section,
            None => {
                return ToolOutcome::fail(err(
                    ErrorCode::NoEvidence,
                    format!("anchor {anchor} not found in {locator}"),
                    "omit anchor to read an excerpt or use knowledge_search for anchor hits",
                ));
            }
        }
    } else {
        text
    };
    let (bounded, truncated) = truncate_chars(&body, 8000);
    let citation = KnowledgeCitation {
        locator: locator.to_string(),
        anchor: anchor.map(str::to_string),
        version: Some(server.version.clone()),
        source,
        license: Some("Apache-2.0".into()),
    };
    let data = Json::object(vec![
        ("citation", citation_json(&citation)),
        ("text", Json::String(bounded)),
        ("truncated", Json::Bool(truncated)),
    ]);
    let evidence = artifact_ref(locator);
    ToolOutcome::ok(
        data.to_json(),
        format!("knowledge {locator} text_len={}", body.len()),
    )
    .with_evidence(Json::Array(vec![evidence]).to_json())
}

fn recipes_list(server: &Server, args: &Json) -> ToolOutcome {
    let audience = match args.get("audience").and_then(Json::as_str) {
        None => None,
        Some("novice") => Some(AudienceLevel::Novice),
        Some("customizer") => Some(AudienceLevel::Customizer),
        Some("developer") => Some(AudienceLevel::Developer),
        Some(other) => {
            return ToolOutcome::fail(err(
                ErrorCode::InvalidArgument,
                format!("unknown audience {other}"),
                "audience must be novice, customizer, or developer",
            ));
        }
    };
    let page = match parse_page(args) {
        Ok(page) => page,
        Err(error) => return ToolOutcome::fail(error),
    };
    let offset = match parse_knowledge_cursor(args, "recipes") {
        Ok(v) => v,
        Err(e) => return ToolOutcome::fail(e),
    };
    let recipes = match load_recipes(server) {
        Ok(v) => v,
        Err(e) => return ToolOutcome::fail(e),
    };
    let mut summaries = Vec::new();
    for (path, recipe) in recipes {
        let summary = match recipe_summary_json(&path, &recipe) {
            Ok(v) => v,
            Err(e) => return ToolOutcome::fail(e),
        };
        if let Some(want) = audience
            && summary.get("audience").and_then(Json::as_str) != Some(want.name())
        {
            continue;
        }
        summaries.push(summary);
    }
    let total = summaries.len();
    let selected: Vec<Json> = summaries
        .into_iter()
        .skip(offset)
        .take(page.limit)
        .collect();
    let has_more = total > offset + selected.len();
    let next_cursor = has_more.then(|| format!("recipes:{}", offset + selected.len()));
    let returned = selected.len();
    let info = PageInfo {
        returned,
        next_cursor: next_cursor.clone(),
        truncated: next_cursor.is_some(),
        sampled: false,
        total: Some(total as u64),
    };
    let evidence: Vec<Json> = selected
        .iter()
        .take(4)
        .filter_map(|s| s.get("path").and_then(Json::as_str).map(artifact_ref))
        .collect();
    let data = Json::object(vec![("items", Json::Array(selected))]);
    ToolOutcome::ok(
        data.to_json(),
        format!("recipes_list returned={returned} total={total}"),
    )
    .with_page(&info)
    .with_evidence(Json::Array(evidence).to_json())
}

fn recipe_get(server: &Server, args: &Json) -> ToolOutcome {
    let Some(id) = args.get("id").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "recipe_get requires id",
            "call simir.recipes_list for recipe ids",
        ));
    };
    let recipes = match load_recipes(server) {
        Ok(v) => v,
        Err(e) => return ToolOutcome::fail(e),
    };
    let Some((path, recipe)) = recipes.into_iter().find(|(_, r)| str_field(r, "id") == id) else {
        return ToolOutcome::fail(err(
            ErrorCode::NoEvidence,
            format!("recipe not found: {id}"),
            "call simir.recipes_list for available recipe ids",
        ));
    };
    let data = Json::object(vec![
        ("path", Json::String(path.clone())),
        ("recipe", recipe),
    ]);
    ToolOutcome::ok(data.to_json(), format!("recipe {id}"))
        .with_evidence(Json::Array(vec![artifact_ref(&path)]).to_json())
}

fn explain_error(server: &Server, args: &Json) -> ToolOutcome {
    let query = args
        .get("error")
        .or_else(|| args.get("symptom"))
        .or_else(|| args.get("query"))
        .and_then(Json::as_str);
    let Some(query) = query else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "explain_error requires error text",
            "pass the error message or symptom",
        ));
    };
    if query.trim().is_empty() {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "explain_error text must not be empty",
            "pass the error message or symptom",
        ));
    }
    let limit = args
        .get("limit")
        .and_then(Json::as_usize)
        .unwrap_or(5)
        .clamp(1, 20);
    let (items, _, evidence) = match project_docs_search(server, query, 0, limit) {
        Ok(v) => v,
        Err(error) => return ToolOutcome::fail(error),
    };
    if items.is_empty() {
        return ToolOutcome::fail(err(
            ErrorCode::NoEvidence,
            format!("no cited knowledge for: {query}"),
            "check simir.session_log/simir.events_query or broaden the description",
        ));
    }
    let data = Json::object(vec![
        ("query", Json::String(query.into())),
        ("candidates", Json::Array(items)),
        (
            "next_tools",
            Json::Array(vec![
                Json::String("simir.session_log".into()),
                Json::String("simir.events_query".into()),
                Json::String("simir.knowledge_search".into()),
            ]),
        ),
    ]);
    ToolOutcome::ok(
        data.to_json(),
        format!(
            "explain_error candidates={}",
            data.get("candidates")
                .and_then(Json::as_array)
                .map(<[Json]>::len)
                .unwrap_or(0)
        ),
    )
    .with_evidence(Json::Array(evidence).to_json())
}

fn extract_section(text: &str, anchor: &str) -> Option<String> {
    let mut in_fence = false;
    let mut fence = "";
    let mut headings: Vec<(usize, String, usize)> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let token = &trimmed[..3];
            if !in_fence {
                in_fence = true;
                fence = token;
            } else if token == fence {
                in_fence = false;
            }
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(hash_len) = trimmed.find(|c: char| c != '#')
            && hash_len > 0
            && hash_len <= 6
            && trimmed[hash_len..].starts_with(' ')
        {
            let heading = trimmed[hash_len + 1..].trim();
            if let Some(slug) = heading_slug(heading) {
                headings.push((hash_len, slug, index));
            }
        }
    }
    let wanted = anchor.trim_end_matches(|c: char| c == '-' || c.is_ascii_digit());
    let pos = headings.iter().position(|(_, slug, _)| {
        slug == anchor
            || slug == wanted
            || slug.trim_end_matches(|c: char| c == '-' || c.is_ascii_digit()) == wanted
    })?;
    let (level, _, start) = headings[pos];
    let end = headings
        .iter()
        .skip(pos + 1)
        .find(|(l, _, _)| *l <= level)
        .map(|(_, _, idx)| *idx)
        .unwrap_or(lines.len());
    Some(lines[start..end].join("\n"))
}

fn heading_slug(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in text.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(64).collect())
    }
}

fn truncate_chars(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() <= max {
        (text.to_string(), false)
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push_str("\n[truncated]");
        (out, true)
    }
}
