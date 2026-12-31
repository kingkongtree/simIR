// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Tool descriptors and dispatch for the local MCP server.

use trace_view::{Capability, ErrorCode, SCHEMA_ID, TOOL_RESULT_SCHEMA_ID};

use crate::json::Json;
use crate::mcp::{self, Server, ToolOutcome, err, internals, knowledge, live, session, trace};

fn schema(raw: &str) -> Json {
    Json::parse(raw).unwrap_or(Json::Object(Vec::new()))
}

fn object_schema(properties: &str) -> String {
    if properties.is_empty() {
        "{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}".to_string()
    } else {
        format!(
            "{{\"type\":\"object\",\"properties\":{{{properties}}},\"additionalProperties\":false}}"
        )
    }
}

fn describe(cap: Capability) -> (&'static str, &'static str, bool, bool) {
    // (description, input schema, read_only, destructive)
    match cap {
        Capability::Capabilities => (
            "Profile-filtered capability catalog, schema versions, bounds and allowed actions.",
            "",
            true,
            false,
        ),
        Capability::SessionStatus => (
            "Offline session state, progress counters, config summary and active artifacts.",
            "\"session\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::SessionLog => (
            "Bounded structured session log pages with level/source filters and cursor.",
            "\"session\":{\"type\":\"string\"},\"level\":{\"type\":\"string\"},\"source\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::SessionSummary => (
            "Bounded session/evidence summary with resource and evidence references.",
            "\"session\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::ConfigSchema => (
            "Typed flat config schema: board/profile enums, harts, max_steps, stop_marker, append.",
            "",
            true,
            false,
        ),
        Capability::ConfigValidate => (
            "Validate flat key=value config text with fail-closed line diagnostics.",
            "\"text\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::SessionStart => (
            "Start a live session; requires the live session daemon.",
            "\"session\":{\"type\":\"string\"}",
            false,
            true,
        ),
        Capability::SessionControl => (
            "Control actions serialized by the session state machine (live daemon required).",
            "\"session\":{\"type\":\"string\"},\"action\":{\"type\":\"string\"},\"request_id\":{\"type\":\"string\"}",
            false,
            true,
        ),
        Capability::TraceSummary => (
            "Exact counts, seq range and kind breakdown of the recorded offline trace.",
            "\"session\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::EventsQuery => (
            "Bounded typed event query with seq/kind filters, cursor and raw evidence refs.",
            "\"session\":{\"type\":\"string\"},\"seq_from\":{\"type\":\"integer\"},\"seq_to\":{\"type\":\"integer\"},\"kind\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::EventDetail => (
            "One typed event record plus deterministic rendered text and evidence ref.",
            "\"session\":{\"type\":\"string\"},\"seq\":{\"type\":\"integer\"}",
            true,
            false,
        ),
        Capability::RenderView => (
            "Server-side rendered bounded view (session.status, trace.summary, session.log, event.detail).",
            "\"session\":{\"type\":\"string\"},\"view\":{\"type\":\"string\"},\"seq\":{\"type\":\"integer\"},\"limit\":{\"type\":\"integer\"}",
            true,
            false,
        ),
        Capability::ViewSpec => (
            "Structured ViewSpec/SelectionSpec for GUI or agent handoff.",
            "\"session\":{\"type\":\"string\"},\"view\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::ArtifactsList => (
            "List session artifacts with sizes and names.",
            "\"session\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::ArtifactRead => (
            "Bounded artifact text read with offset/limit and truncation metadata.",
            "\"session\":{\"type\":\"string\"},\"name\":{\"type\":\"string\"},\"offset\":{\"type\":\"integer\"},\"limit\":{\"type\":\"integer\"}",
            true,
            false,
        ),
        Capability::CheckpointVerify => (
            "Verify a checkpoint artifact; offline reader reports unavailable until checkpoint artifacts are indexed.",
            "\"session\":{\"type\":\"string\"},\"name\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::CheckpointRestore => (
            "Restore a checkpoint; requires the live session daemon.",
            "\"session\":{\"type\":\"string\"},\"name\":{\"type\":\"string\"}",
            false,
            true,
        ),
        Capability::DialectSnapshot => (
            "Static typed dialect snapshot from session dialect.json.",
            "\"session\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::RawQuery => (
            "Developer raw bounded event query over recorded traces (same bounds, no kind whitelist).",
            "\"session\":{\"type\":\"string\"},\"seq_from\":{\"type\":\"integer\"},\"seq_to\":{\"type\":\"integer\"},\"kind\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::GdbControl => (
            "Developer GDB attach/detach/status control; requires the live session daemon.",
            "\"action\":{\"type\":\"string\"}",
            false,
            true,
        ),
        Capability::KnowledgeSearch => (
            "Bounded search over project docs, pinned external references, or recipes with citations.",
            "\"query\":{\"type\":\"string\"},\"scope\":{\"type\":\"string\"},\"audience\":{\"type\":\"string\"},\"version_pin\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::KnowledgeGet => (
            "Get one stable document section or reference by locator and anchor with provenance.",
            "\"locator\":{\"type\":\"string\"},\"anchor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::RecipesList => (
            "List executable recipe summaries filtered by audience, bounded with cursor.",
            "\"audience\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::RecipeGet => (
            "Get one executable recipe with prerequisites, steps, evidence and validation commands.",
            "\"id\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::ExplainError => (
            "Explain an error or symptom using cited project KB hits and next validation tools.",
            "\"error\":{\"type\":\"string\"},\"context\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"}",
            true,
            false,
        ),
        Capability::RepoSearch => (
            "Maintainer-only repo-confined code/doc/comment search with line citations.",
            "\"query\":{\"type\":\"string\"},\"kind\":{\"type\":\"string\"},\"path_prefix\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::RepoRead => (
            "Maintainer-only bounded source/comment read by path and line range.",
            "\"path\":{\"type\":\"string\"},\"start_line\":{\"type\":\"integer\"},\"end_line\":{\"type\":\"integer\"}",
            true,
            false,
        ),
        Capability::DesignContext => (
            "Maintainer-only design context: docs/ADRs/feature-map/source/test hints for a feature or module.",
            "\"query\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::ChangeImpact => (
            "Maintainer-only change impact: related docs, code, tests and quality gates.",
            "\"query\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"}",
            true,
            false,
        ),
        Capability::LowerInspect => (
            "Maintainer-only static typed lowering/dialect snapshot inspection.",
            "\"session\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::TestMap => (
            "Maintainer-only test map search over test sources and test inventory.",
            "\"query\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"string\"}",
            true,
            false,
        ),
        Capability::OracleInspect => (
            "Maintainer-only pinned oracle/external reference metadata inspection.",
            "\"id\":{\"type\":\"string\"},\"query\":{\"type\":\"string\"},\"limit\":{\"type\":\"integer\"}",
            true,
            false,
        ),
    }
}

pub(crate) fn tool_descriptors(server: &Server) -> Vec<Json> {
    server
        .allowed_capabilities()
        .into_iter()
        .map(|cap| {
            let (description, properties, read_only, destructive) = describe(cap);
            Json::object(vec![
                ("name", Json::String(cap.name().into())),
                ("description", Json::String(description.into())),
                ("inputSchema", schema(&object_schema(properties))),
                (
                    "annotations",
                    Json::object(vec![
                        ("readOnlyHint", Json::Bool(read_only)),
                        ("destructiveHint", Json::Bool(destructive)),
                        ("idempotentHint", Json::Bool(read_only)),
                        ("openWorldHint", Json::Bool(false)),
                    ]),
                ),
            ])
        })
        .collect()
}

pub(crate) fn call_tool(server: &Server, cap: Capability, args: &Json) -> ToolOutcome {
    match cap {
        Capability::Capabilities => capabilities(server),
        Capability::SessionStatus => session::status(server, args),
        Capability::SessionLog => session::log(server, args),
        Capability::SessionSummary => session::summary(server, args),
        Capability::ConfigSchema => config_schema(),
        Capability::ConfigValidate => config_validate(args),
        Capability::TraceSummary => trace::summary(server, args),
        Capability::EventsQuery | Capability::RawQuery => trace::events_query(server, args, cap),
        Capability::EventDetail => trace::event_detail(server, args),
        Capability::RenderView => trace::render_view(server, args),
        Capability::ViewSpec => trace::view_spec(server, args),
        Capability::ArtifactsList => session::artifacts_list(server, args),
        Capability::ArtifactRead => session::artifact_read(server, args),
        Capability::DialectSnapshot => session::dialect_snapshot(server, args),
        Capability::KnowledgeSearch
        | Capability::KnowledgeGet
        | Capability::RecipesList
        | Capability::RecipeGet
        | Capability::ExplainError => knowledge::call(server, cap, args),
        Capability::RepoSearch
        | Capability::RepoRead
        | Capability::DesignContext
        | Capability::ChangeImpact
        | Capability::LowerInspect
        | Capability::TestMap
        | Capability::OracleInspect => internals::call(server, cap, args),
        Capability::SessionStart => live::start(server, args),
        Capability::SessionControl => live::control(server, args),
        Capability::CheckpointRestore => live::restore_tool(server, args),
        Capability::GdbControl => ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            format!("{} requires an external GDB client", cap.name()),
            "use simir debug gdb on the ELF in a separate process",
        )),
        Capability::CheckpointVerify => session::checkpoint_verify(server, args),
    }
}

fn capabilities(server: &Server) -> ToolOutcome {
    let tools: Vec<Json> = server
        .allowed_capabilities()
        .into_iter()
        .map(|c| Json::String(c.name().into()))
        .collect();
    let actions: Vec<Json> = server
        .allowed_actions()
        .into_iter()
        .map(|a| Json::String(a.name().into()))
        .collect();
    let sessions: Vec<Json> = server
        .sessions()
        .into_iter()
        .map(|s| Json::String(s.id))
        .collect();
    let profile = server.profile.name();
    let data = Json::object(vec![
        ("profile", Json::String(profile.into())),
        ("version", Json::String(server.version.clone())),
        ("tools", Json::Array(tools)),
        ("allowed_actions", Json::Array(actions)),
        ("sessions", Json::Array(sessions)),
        (
            "schemas",
            Json::object(vec![
                ("result", Json::String(TOOL_RESULT_SCHEMA_ID.into())),
                ("trace_view", Json::String(SCHEMA_ID.into())),
                ("session", Json::String(mcp::SESSION_SCHEMA_ID.into())),
                ("knowledge", Json::String("simir.knowledge/0.1".into())),
            ]),
        ),
        (
            "bounds",
            Json::object(vec![
                (
                    "default_page_rows",
                    Json::Number(trace_view::DEFAULT_PAGE_ROWS.to_string()),
                ),
                (
                    "max_page_rows",
                    Json::Number(trace_view::MAX_PAGE_ROWS.to_string()),
                ),
                (
                    "max_artifact_bytes",
                    Json::Number(mcp::MAX_ARTIFACT_BYTES.to_string()),
                ),
            ]),
        ),
        ("result_schema", Json::String(TOOL_RESULT_SCHEMA_ID.into())),
    ]);
    let text = format!(
        "profile={profile} version={} tools={} actions={} sessions={}",
        server.version,
        server.allowed_capabilities().len(),
        server.allowed_actions().len(),
        server.sessions().len()
    );
    ToolOutcome::ok(data.to_json(), text)
}

fn config_schema() -> ToolOutcome {
    let boards = [
        "virt",
        "virt-256m",
        "virt-1g",
        "virt-full",
        "virt-aia",
        "virt-aia-1g",
        "virt-aia-pcie",
        "virt-aia-pcie-1g",
        "virt-aia-pcie-iommu",
        "virt-hypervisor-aia",
        "virt-hypervisor-aia-1g",
        "virt-hypervisor-aia-geilen7",
        "virt-hypervisor-aia-geilen7-1g",
        "virt-accel",
        "virt-simt",
        "virt-simt-1g",
        "bare",
    ];
    let profiles = [
        "base",
        "sstc",
        "svadu",
        "aia",
        "hypervisor",
        "hypervisor-aia",
        "rvv",
        "rvv-fp",
        "rvv-fp-ame",
        "crypto",
        "unpriv",
        "sv",
        "cmo",
        "debug",
        "ame",
    ];
    let data = Json::object(vec![
        ("schema", Json::String("simir.config.schema/0.1".into())),
        (
            "fields",
            Json::object(vec![
                (
                    "board",
                    Json::object(vec![
                        ("type", Json::String("string".into())),
                        (
                            "enum",
                            Json::Array(boards.iter().map(|s| Json::String((*s).into())).collect()),
                        ),
                    ]),
                ),
                (
                    "profile",
                    Json::object(vec![
                        ("type", Json::String("string".into())),
                        (
                            "enum",
                            Json::Array(
                                profiles.iter().map(|s| Json::String((*s).into())).collect(),
                            ),
                        ),
                    ]),
                ),
                (
                    "harts",
                    Json::object(vec![
                        ("type", Json::String("integer".into())),
                        ("minimum", Json::Number("1".into())),
                    ]),
                ),
                (
                    "max_steps",
                    Json::object(vec![
                        ("type", Json::String("integer".into())),
                        ("minimum", Json::Number("0".into())),
                    ]),
                ),
                (
                    "stop_marker",
                    Json::object(vec![("type", Json::String("string".into()))]),
                ),
                (
                    "append",
                    Json::object(vec![("type", Json::String("string".into()))]),
                ),
            ]),
        ),
        (
            "format",
            Json::String(
                "flat key=value lines; blank lines and full-line # comments ignored".into(),
            ),
        ),
    ]);
    ToolOutcome::ok(
        data.to_json(),
        "config schema: board/profile enums + harts/max_steps/stop_marker/append",
    )
}

fn config_validate(args: &Json) -> ToolOutcome {
    let Some(text) = args.get("text").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "config_validate requires text",
            "pass the flat key=value config text",
        ));
    };
    match crate::frontend::cli::parse_config(text) {
        Ok(config) => {
            let data = Json::object(vec![
                ("valid", Json::Bool(true)),
                (
                    "board",
                    match config.board {
                        Some(board) => Json::String(board.name.to_string()),
                        None => Json::Null,
                    },
                ),
                ("profile_set", Json::Bool(config.profile.is_some())),
                (
                    "harts",
                    match config.harts {
                        Some(v) => Json::Number(v.to_string()),
                        None => Json::Null,
                    },
                ),
                (
                    "max_steps",
                    match config.max_steps {
                        Some(v) => Json::Number(v.to_string()),
                        None => Json::Null,
                    },
                ),
                (
                    "stop_marker",
                    match config.stop_marker {
                        Some(v) => Json::String(v),
                        None => Json::Null,
                    },
                ),
                (
                    "append",
                    match config.append {
                        Some(v) => Json::String(v),
                        None => Json::Null,
                    },
                ),
            ]);
            ToolOutcome::ok(data.to_json(), "config valid")
        }
        Err(error) => ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            error,
            "call simir.config_schema for allowed fields/values and pass key=value lines",
        )),
    }
}

/// Read an MCP resource URI (`simir://session/{id}/...`).
pub(crate) fn read_resource(
    server: &Server,
    uri: &str,
) -> Result<(String, &'static str), trace_view::TraceError> {
    let rest = uri.strip_prefix("simir://session/").ok_or_else(|| {
        err(
            ErrorCode::InvalidArgument,
            format!("unsupported resource URI {uri}"),
            "use simir://session/{id}/...",
        )
    })?;
    let (id, suffix) = rest.split_once('/').ok_or_else(|| {
        err(
            ErrorCode::InvalidArgument,
            format!("resource URI missing suffix: {uri}"),
            "use simir://session/{id}/status or manifest",
        )
    })?;
    if id.is_empty() || suffix.is_empty() {
        return Err(err(
            ErrorCode::InvalidArgument,
            format!("malformed resource URI {uri}"),
            "use simir://session/{id}/...",
        ));
    }
    let sessions = server.sessions();
    let session = sessions.iter().find(|s| s.id == id).ok_or_else(|| {
        err(
            ErrorCode::UnknownSession,
            format!("unknown session {id}"),
            "call resources/list for available sessions",
        )
    })?;
    match suffix {
        "status" => Ok((session::status_json(session)?.to_json(), "application/json")),
        "manifest" => Ok((session.manifest.to_json(), "application/json")),
        "trace/summary" => {
            let data = trace::summary_json(session)?;
            Ok((data.to_json(), "application/json"))
        }
        _ if suffix.starts_with("evidence/event/") => {
            let seq: u64 = suffix
                .trim_start_matches("evidence/event/")
                .parse()
                .map_err(|_| {
                    err(
                        ErrorCode::InvalidArgument,
                        format!("bad event seq in {uri}"),
                        "use evidence/event/<u64>",
                    )
                })?;
            let data = trace::event_detail_json(session, seq)?;
            Ok((data.to_json(), "application/json"))
        }
        _ if suffix.starts_with("views/") => {
            let name = suffix.trim_start_matches("views/");
            let data = trace::view_spec_for(Some(id), name, &Json::Object(Vec::new()))?;
            Ok((data.to_json(), "application/json"))
        }
        _ if suffix.starts_with("artifacts/") => {
            let name = suffix.trim_start_matches("artifacts/");
            let data = session::artifact_data(session, name, 0, mcp::MAX_ARTIFACT_BYTES as u64)?;
            Ok((data.to_json(), "application/json"))
        }
        _ => Err(err(
            ErrorCode::InvalidArgument,
            format!("unsupported resource URI {uri}"),
            "see resources/templates/list",
        )),
    }
}
