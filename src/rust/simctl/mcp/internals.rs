// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Maintainer-only repository/design/lowering/test/oracle tools (TOOL-09).
//! All tools are read-only, repo-confined, bounded, deterministic and evidence-linked.

use std::fs;
use std::path::Path;

use trace_view::{ErrorCode, EvidenceRef, PageInfo, TraceError};

use crate::json::Json;
use crate::mcp::{self, Server, ToolOutcome, arg_u64, confined_path, err, knowledge, parse_page};

type SearchPage = (Vec<Json>, Option<String>, Vec<Json>);

fn artifact_ref(path: &str) -> Json {
    let raw = EvidenceRef::Artifact {
        path: path.to_string(),
        offset: None,
        length: None,
    }
    .to_json();
    Json::parse(&raw).unwrap_or(Json::Null)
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

fn file_kind(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "md" | "txt" => "doc",
        "rs" | "c" | "h" | "S" | "s" | "sh" | "py" | "toml" | "json" | "yml" | "yaml" => "code",
        _ => "other",
    }
}

fn collect_files(root: &Path, prefix: &str) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, prefix: &str, out: &mut Vec<String>) {
        if out.len() >= 5000 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<_> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            if path.is_dir() {
                if matches!(
                    name.as_ref(),
                    ".git"
                        | "target"
                        | "node_modules"
                        | ".simir"
                        | "backups"
                        | "dist"
                        | ".stage"
                        | ".trae"
                        | ".pytest_cache"
                        | "evidence"
                        | "assets"
                        | "vendor"
                        | "toolchain"
                ) {
                    continue;
                }
                if dir == root
                    && !matches!(
                        name.as_ref(),
                        "docs" | "src" | "tests" | "tools" | "scripts"
                    )
                {
                    continue;
                }
                walk(root, &path, prefix, out);
            } else if path.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                let rel = rel.to_string_lossy().replace('\\', "/");
                if prefix.is_empty() || rel.starts_with(prefix) {
                    out.push(rel);
                }
            }
            if out.len() >= 5000 {
                return;
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, prefix, &mut out);
    out.sort();
    out
}

fn parse_internal_cursor(args: &Json, kind: &str) -> Result<usize, TraceError> {
    match args.get("cursor").and_then(Json::as_str) {
        None => Ok(0),
        Some(cursor) => cursor
            .strip_prefix(&format!("{kind}:"))
            .and_then(|rest| rest.parse::<usize>().ok())
            .ok_or_else(|| {
                err(
                    ErrorCode::StaleCursor,
                    "malformed internal cursor",
                    "restart the query without cursor",
                )
            }),
    }
}

fn search_lines(
    server: &Server,
    query: &str,
    kind_filter: Option<&str>,
    path_prefix: &str,
    offset: usize,
    limit: usize,
) -> Result<SearchPage, TraceError> {
    let terms = query_terms(query);
    if terms.is_empty() {
        return Err(err(
            ErrorCode::InvalidArgument,
            "query has no searchable terms",
            "pass terms with at least two alphanumeric characters",
        ));
    }
    let files = collect_files(&server.root, path_prefix);
    let mut items = Vec::new();
    let mut evidence = Vec::new();
    let mut has_more = false;
    let mut matched = 0usize;
    for rel in files {
        let file_kind = file_kind(&rel);
        if let Some(want) = kind_filter {
            if want == "comment" {
                if file_kind != "code" && file_kind != "doc" {
                    continue;
                }
            } else if file_kind != want {
                continue;
            }
        } else if file_kind == "other" {
            continue;
        }
        let full = server.root.join(&rel);
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
        if meta.len() > 1_000_000 {
            continue;
        }
        let Ok(text) = fs::read_to_string(&full) else {
            continue;
        };
        for (line_idx, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            let is_comment = {
                let t = line.trim_start();
                t.starts_with("//")
                    || t.starts_with("#")
                    || t.starts_with("/*")
                    || t.starts_with('*')
                    || t.starts_with("<!--")
            };
            if kind_filter == Some("comment") && !is_comment {
                continue;
            }
            if !terms.iter().any(|t| lower.contains(t.as_str())) {
                continue;
            }
            matched += 1;
            if matched <= offset {
                continue;
            }
            if items.len() == limit {
                has_more = true;
                break;
            }
            let snippet: String = line.trim().chars().take(200).collect();
            let column = terms
                .iter()
                .filter_map(|t| lower.find(t.as_str()))
                .min()
                .map(|b| lower[..b].chars().count() + 1)
                .unwrap_or(1);
            items.push(Json::object(vec![
                ("path", Json::String(rel.clone())),
                ("line", Json::Number((line_idx + 1).to_string())),
                ("column", Json::Number(column.to_string())),
                ("kind", Json::String(file_kind.into())),
                ("snippet", Json::String(snippet)),
            ]));
            if evidence.len() < 4 && !evidence.iter().any(|e| e == &artifact_ref(&rel)) {
                evidence.push(artifact_ref(&rel));
            }
        }
        if has_more {
            break;
        }
    }
    let next = has_more.then(|| format!("{kind_filter:?}:{}", offset + items.len()));
    Ok((items, next, evidence))
}

fn internal_search_tool(
    server: &Server,
    args: &Json,
    kind_key: &str,
    default_kind: Option<&str>,
) -> ToolOutcome {
    let Some(query) = args.get("query").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "tool requires query",
            "pass a natural-language query",
        ));
    };
    let page = match parse_page(args) {
        Ok(page) => page,
        Err(error) => return ToolOutcome::fail(error),
    };
    let offset = match parse_internal_cursor(args, kind_key) {
        Ok(offset) => offset,
        Err(error) => return ToolOutcome::fail(error),
    };
    let kind_filter = args.get("kind").and_then(Json::as_str).or(default_kind);
    if let Some(kind) = kind_filter
        && !matches!(kind, "code" | "doc" | "comment")
    {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            format!("unknown kind {kind}"),
            "kind must be code, doc, or comment",
        ));
    }
    let prefix = args.get("path_prefix").and_then(Json::as_str).unwrap_or("");
    let (items, next, evidence) =
        match search_lines(server, query, kind_filter, prefix, offset, page.limit) {
            Ok(value) => value,
            Err(error) => return ToolOutcome::fail(error),
        };
    let returned = items.len();
    let info = PageInfo {
        returned,
        next_cursor: next.clone(),
        truncated: next.is_some(),
        sampled: false,
        total: None,
    };
    let data = Json::object(vec![("items", Json::Array(items))]);
    ToolOutcome::ok(data.to_json(), format!("{kind_key} returned={returned}"))
        .with_page(&info)
        .with_evidence(Json::Array(evidence).to_json())
}

fn repo_search(server: &Server, args: &Json) -> ToolOutcome {
    internal_search_tool(server, args, "internals", None)
}

fn repo_read(server: &Server, args: &Json) -> ToolOutcome {
    let Some(path) = args.get("path").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "repo_read requires path",
            "use a repository-relative path from repo_search",
        ));
    };
    let full = match confined_path(&server.root, path) {
        Ok(full) => full,
        Err(error) => return ToolOutcome::fail(error),
    };
    let text = match fs::read_to_string(&full) {
        Ok(text) => text,
        Err(error) => {
            return ToolOutcome::fail(err(
                ErrorCode::NoEvidence,
                format!("source file not found: {path}: {error}"),
                "call simir.repo_search for valid repository paths",
            ));
        }
    };
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    let start = arg_u64(args, "start_line")
        .ok()
        .flatten()
        .unwrap_or(1)
        .max(1) as usize;
    let default_end = (start + 119).min(total_lines.max(1));
    let end = arg_u64(args, "end_line")
        .ok()
        .flatten()
        .map(|v| v as usize)
        .unwrap_or(default_end)
        .min(start + 199)
        .min(total_lines.max(1));
    if start > total_lines {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            format!("start_line {start} is beyond {total_lines} lines"),
            "request a line inside the file",
        ));
    }
    let mut out_lines = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    let mut end_actual = start;
    for line_no in start..=end {
        let line = lines.get(line_no - 1).copied().unwrap_or("");
        if bytes + line.len() > 16_000 {
            truncated = true;
            break;
        }
        bytes += line.len();
        end_actual = line_no;
        out_lines.push(Json::object(vec![
            ("line", Json::Number(line_no.to_string())),
            ("text", Json::String(line.to_string())),
        ]));
    }
    if end_actual < end || end < total_lines {
        truncated = true;
    }
    let joined = lines
        .iter()
        .skip(start - 1)
        .take(end_actual.saturating_sub(start) + 1)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let checksum = mcp::fnv1a64(joined.as_bytes(), path.as_bytes());
    let data = Json::object(vec![
        ("path", Json::String(path.to_string())),
        ("start_line", Json::Number(start.to_string())),
        ("end_line", Json::Number(end_actual.to_string())),
        ("total_lines", Json::Number(total_lines.to_string())),
        ("truncated", Json::Bool(truncated)),
        ("checksum", Json::String(checksum)),
        ("lines", Json::Array(out_lines)),
    ]);
    ToolOutcome::ok(
        data.to_json(),
        format!("repo_read {path} lines {start}-{end_actual}/{total_lines}"),
    )
    .with_evidence(Json::Array(vec![artifact_ref(path)]).to_json())
}

fn architecture_matches(server: &Server, query: &str, limit: usize) -> Vec<Json> {
    let terms = query_terms(query);
    let path = server.root.join("docs/dev/architecture.md");
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let lower = line.to_lowercase();
        if terms.iter().any(|t| lower.contains(t.as_str())) {
            items.push(Json::object(vec![
                ("path", Json::String("docs/dev/architecture.md".into())),
                ("line", Json::Number((idx + 1).to_string())),
                (
                    "snippet",
                    Json::String(line.trim().chars().take(200).collect()),
                ),
            ]));
            if items.len() >= limit {
                break;
            }
        }
    }
    items
}

fn design_context(server: &Server, args: &Json) -> ToolOutcome {
    let Some(query) = args.get("query").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "design_context requires query",
            "pass a feature, module, or contract name",
        ));
    };
    let limit = args
        .get("limit")
        .and_then(Json::as_usize)
        .unwrap_or(6)
        .clamp(1, 20);
    let mut warnings = Vec::new();
    let mut evidence = Vec::new();
    let docs = match knowledge::project_docs_search(server, query, 0, limit) {
        Ok((items, _next, ev)) => {
            evidence.extend(ev);
            items
        }
        Err(_) => {
            warnings.push("KB index unavailable; using local doc search".to_string());
            match search_lines(server, query, Some("doc"), "", 0, limit) {
                Ok((items, _, ev)) => {
                    evidence.extend(ev);
                    items
                }
                Err(error) => return ToolOutcome::fail(error),
            }
        }
    };
    let arch = architecture_matches(server, query, 5);
    if !arch.is_empty()
        && !evidence
            .iter()
            .any(|e| e == &artifact_ref("docs/dev/architecture.md"))
    {
        evidence.push(artifact_ref("docs/dev/architecture.md"));
    }
    let source = match search_lines(server, query, Some("code"), "", 0, 5) {
        Ok((items, _, _)) => items,
        Err(_) => Vec::new(),
    };
    let data = Json::object(vec![
        ("query", Json::String(query.into())),
        ("docs", Json::Array(docs)),
        ("architecture", Json::Array(arch)),
        ("source", Json::Array(source)),
        (
            "next_tools",
            Json::Array(vec![
                Json::String("simir.repo_read".into()),
                Json::String("simir.change_impact".into()),
                Json::String("simir.test_map".into()),
                Json::String("simir.lower_inspect".into()),
            ]),
        ),
    ]);
    ToolOutcome::ok(data.to_json(), format!("design_context {query}"))
        .with_warnings(warnings)
        .with_evidence(Json::Array(evidence).to_json())
}

fn change_impact(server: &Server, args: &Json) -> ToolOutcome {
    let Some(query) = args.get("query").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "change_impact requires query",
            "pass a module, file, contract, or feature name",
        ));
    };
    let limit = args
        .get("limit")
        .and_then(Json::as_usize)
        .unwrap_or(8)
        .clamp(1, 20);
    let mut warnings = Vec::new();
    let mut evidence = Vec::new();
    let docs = match knowledge::project_docs_search(server, query, 0, 5) {
        Ok((items, _next, ev)) => {
            evidence.extend(ev);
            items
        }
        Err(_) => {
            warnings.push("KB index unavailable; using local doc search".to_string());
            match search_lines(server, query, Some("doc"), "", 0, 5) {
                Ok((items, _, ev)) => {
                    evidence.extend(ev);
                    items
                }
                Err(_) => Vec::new(),
            }
        }
    };
    let code = match search_lines(server, query, Some("code"), "", 0, limit) {
        Ok((items, _, ev)) => {
            evidence.extend(ev);
            items
        }
        Err(_) => Vec::new(),
    };
    let tests = test_map_search(server, query, 0, 5)
        .map(|(items, _, ev)| {
            evidence.extend(ev);
            items
        })
        .unwrap_or_default();
    let gates = [
        "bash scripts/check-docs.sh",
        "bash scripts/check.sh",
        "python3 tools/kb/kb.py recipes validate",
    ];
    let data = Json::object(vec![
        ("query", Json::String(query.into())),
        ("docs", Json::Array(docs)),
        ("code", Json::Array(code)),
        ("tests", Json::Array(tests)),
        (
            "gates",
            Json::Array(gates.iter().map(|g| Json::String((*g).into())).collect()),
        ),
        (
            "notes",
            Json::String(
                "Read hits with simir.repo_read; update linked docs/tests/gates before closing."
                    .to_string(),
            ),
        ),
    ]);
    ToolOutcome::ok(data.to_json(), format!("change_impact {query}"))
        .with_warnings(warnings)
        .with_evidence(Json::Array(evidence).to_json())
}

fn lower_inspect(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    let path = session.dir.join("dialect.json");
    if !path.is_file() {
        return ToolOutcome::fail(err(
            ErrorCode::NoEvidence,
            "session has no static dialect.json snapshot",
            "export the typed dialect snapshot beside manifest.json",
        ));
    }
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) => {
            return ToolOutcome::fail(err(
                ErrorCode::Unavailable,
                format!("cannot read dialect.json: {error}"),
                "check session permissions",
            ));
        }
    };
    let parsed = Json::parse(&raw);
    let (bounded, truncated) = if raw.chars().count() > 16_000 {
        let mut s: String = raw.chars().take(16_000).collect();
        s.push_str("\n[truncated]");
        (s, true)
    } else {
        (raw.clone(), false)
    };
    let mut items = vec![
        ("session", Json::String(session.id)),
        ("artifact", Json::String("dialect.json".into())),
        ("bytes", Json::Number(raw.len().to_string())),
        ("truncated", Json::Bool(truncated)),
    ];
    if !truncated {
        if let Ok(value) = parsed {
            items.push(("snapshot", value));
        } else {
            return ToolOutcome::fail(err(
                ErrorCode::InvalidArgument,
                "dialect.json is not valid JSON",
                "re-export a typed dialect snapshot",
            ));
        }
    } else {
        items.push(("text", Json::String(bounded)));
    }
    ToolOutcome::ok(
        Json::Object(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect()).to_json(),
        "lower_inspect static snapshot",
    )
    .with_evidence(Json::Array(vec![artifact_ref("dialect.json")]).to_json())
}

fn test_map_search(
    server: &Server,
    query: &str,
    offset: usize,
    limit: usize,
) -> Result<SearchPage, TraceError> {
    let terms = query_terms(query);
    if terms.is_empty() {
        return Err(err(
            ErrorCode::InvalidArgument,
            "query has no searchable terms",
            "pass terms with at least two alphanumeric characters",
        ));
    }
    let files = collect_files(&server.root, "");
    let mut items = Vec::new();
    let mut evidence = Vec::new();
    let mut has_more = false;
    let mut matched = 0usize;
    for rel in files {
        let is_test_path = rel.starts_with("tests/")
            || rel.contains("/tests/")
            || rel.ends_with("_tests.rs")
            || rel.ends_with("_test.rs")
            || rel == "docs/dev/cli-config-testing.md";
        if !is_test_path || file_kind(&rel) != "code" && file_kind(&rel) != "doc" {
            continue;
        }
        let full = server.root.join(&rel);
        let Ok(text) = fs::read_to_string(&full) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            if !terms.iter().any(|t| lower.contains(t.as_str())) {
                continue;
            }
            matched += 1;
            if matched <= offset {
                continue;
            }
            if items.len() == limit {
                has_more = true;
                break;
            }
            items.push(Json::object(vec![
                ("path", Json::String(rel.clone())),
                ("line", Json::Number((idx + 1).to_string())),
                (
                    "snippet",
                    Json::String(line.trim().chars().take(200).collect()),
                ),
            ]));
            if evidence.len() < 4 && !evidence.iter().any(|e| e == &artifact_ref(&rel)) {
                evidence.push(artifact_ref(&rel));
            }
        }
        if has_more {
            break;
        }
    }
    let next = has_more.then(|| format!("test_map:{}", offset + items.len()));
    Ok((items, next, evidence))
}

fn test_map(server: &Server, args: &Json) -> ToolOutcome {
    let Some(query) = args.get("query").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "test_map requires query",
            "pass a feature, symbol, or test name",
        ));
    };
    let page = match parse_page(args) {
        Ok(page) => page,
        Err(error) => return ToolOutcome::fail(error),
    };
    let offset = match parse_internal_cursor(args, "test_map") {
        Ok(offset) => offset,
        Err(error) => return ToolOutcome::fail(error),
    };
    let (items, next, evidence) = match test_map_search(server, query, offset, page.limit) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::fail(error),
    };
    let returned = items.len();
    let info = PageInfo {
        returned,
        next_cursor: next.clone(),
        truncated: next.is_some(),
        sampled: false,
        total: None,
    };
    let data = Json::object(vec![("items", Json::Array(items))]);
    ToolOutcome::ok(data.to_json(), format!("test_map returned={returned}"))
        .with_page(&info)
        .with_evidence(Json::Array(evidence).to_json())
}

fn oracle_inspect(server: &Server, args: &Json) -> ToolOutcome {
    let refs = match knowledge::load_external_refs(server) {
        Ok(refs) => refs,
        Err(error) => return ToolOutcome::fail(error),
    };
    let id_filter = args.get("id").and_then(Json::as_str);
    let query = args.get("query").and_then(Json::as_str).unwrap_or("");
    let terms = query_terms(query);
    let limit = args
        .get("limit")
        .and_then(Json::as_usize)
        .unwrap_or(10)
        .clamp(1, 50);
    let mut items = Vec::new();
    for reference in refs {
        let id = reference.get("id").and_then(Json::as_str).unwrap_or("");
        if let Some(want) = id_filter
            && id != want
        {
            continue;
        }
        if !terms.is_empty() {
            let lower = reference.to_json().to_lowercase();
            if !terms.iter().any(|t| lower.contains(t.as_str())) {
                continue;
            }
        }
        if items.len() == limit {
            break;
        }
        items.push(Json::object(vec![
            ("id", Json::String(id.into())),
            (
                "title",
                reference.get("title").cloned().unwrap_or(Json::Null),
            ),
            (
                "domain",
                reference.get("domain").cloned().unwrap_or(Json::Null),
            ),
            (
                "version",
                reference.get("version").cloned().unwrap_or(Json::Null),
            ),
            (
                "license",
                reference.get("license").cloned().unwrap_or(Json::Null),
            ),
            (
                "source",
                reference.get("source").cloned().unwrap_or(Json::Null),
            ),
            ("url", reference.get("url").cloned().unwrap_or(Json::Null)),
            (
                "notes",
                reference.get("notes").cloned().unwrap_or(Json::Null),
            ),
        ]));
    }
    if items.is_empty() {
        return ToolOutcome::fail(err(
            ErrorCode::NoEvidence,
            format!("no oracle reference matched {}", id_filter.unwrap_or(query)),
            "call simir.oracle_inspect without filters or check tools/kb/external_refs.json",
        ));
    }
    let data = Json::object(vec![("items", Json::Array(items))]);
    ToolOutcome::ok(
        data.to_json(),
        format!(
            "oracle_inspect returned={}",
            data.get("items")
                .and_then(Json::as_array)
                .map(<[Json]>::len)
                .unwrap_or(0)
        ),
    )
    .with_evidence(Json::Array(vec![artifact_ref("tools/kb/external_refs.json")]).to_json())
}

pub(crate) fn call(server: &Server, cap: trace_view::Capability, args: &Json) -> ToolOutcome {
    match cap {
        trace_view::Capability::RepoSearch => repo_search(server, args),
        trace_view::Capability::RepoRead => repo_read(server, args),
        trace_view::Capability::DesignContext => design_context(server, args),
        trace_view::Capability::ChangeImpact => change_impact(server, args),
        trace_view::Capability::LowerInspect => lower_inspect(server, args),
        trace_view::Capability::TestMap => test_map(server, args),
        trace_view::Capability::OracleInspect => oracle_inspect(server, args),
        _ => ToolOutcome::fail(err(
            ErrorCode::Internal,
            "internal dispatcher received a non-internal capability",
            "call simir.capabilities",
        )),
    }
}
