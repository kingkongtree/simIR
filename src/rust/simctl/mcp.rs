// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Local stdio MCP server (`simir mcp`): profile-filtered tool catalog, bounded
//! tools/resources, canonical result envelopes, and stable error hints over offline
//! session artifacts. JSON-RPC 2.0 is newline-delimited on stdin/stdout; logs go to stderr.
//!
//! The server is a thin contract client over typed `trace-view`/`knowledge-view` structs
//! and offline session files (`manifest.json`, `session.log.jsonl`, `events.jsonl`,
//! `artifacts/`). Live control/session daemon is outside this offline read-only server and
//! returns typed `unavailable` errors with hints.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use trace_view::{
    ActionKind, Capability, CapabilityProfile, ErrorCode, PageSpec, TOOL_RESULT_SCHEMA_ID,
    TraceError,
};

use crate::json::Json;

pub(crate) mod internals;
pub(crate) mod knowledge;
pub(crate) mod live;
mod session;
pub(crate) mod tools;
mod trace;

/// Session manifest schema accepted by the offline MCP session reader.
pub const SESSION_SCHEMA_ID: &str = "simir.session/0.1";
/// Hard byte budget for one inline artifact/resource read.
pub const MAX_ARTIFACT_BYTES: usize = 65_536;
/// Maximum prompts returned by `prompts/list` (workflow prompts are Batch D).
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Stable tool outcome before envelope serialization.
pub(crate) struct ToolOutcome {
    pub ok: bool,
    pub data_json: String,
    pub page_json: Option<String>,
    pub evidence_json: String,
    pub warnings: Vec<String>,
    pub error: Option<TraceError>,
    pub text: String,
}

impl ToolOutcome {
    pub(crate) fn ok(data_json: String, text: impl Into<String>) -> Self {
        Self {
            ok: true,
            data_json,
            page_json: None,
            evidence_json: "[]".to_string(),
            warnings: Vec::new(),
            error: None,
            text: text.into(),
        }
    }

    pub(crate) fn with_page(mut self, page: &trace_view::PageInfo) -> Self {
        self.page_json = Some(page.to_json());
        self
    }

    pub(crate) fn with_evidence(mut self, evidence_json: String) -> Self {
        self.evidence_json = evidence_json;
        self
    }

    pub(crate) fn with_warnings(mut self, warnings: Vec<String>) -> Self {
        self.warnings = warnings;
        self
    }

    pub(crate) fn fail(error: TraceError) -> Self {
        Self {
            ok: false,
            data_json: String::new(),
            page_json: None,
            evidence_json: "[]".to_string(),
            warnings: Vec::new(),
            text: format_error_text(&error),
            error: Some(error),
        }
    }
}

pub(crate) fn format_error_text(error: &TraceError) -> String {
    match &error.hint {
        Some(hint) => format!(
            "error [{}]: {} (hint: {hint})",
            error.code.name(),
            error.message
        ),
        None => format!("error [{}]: {}", error.code.name(), error.message),
    }
}

pub(crate) fn err(
    code: ErrorCode,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> TraceError {
    TraceError::new(code, message).with_hint(hint)
}

/// One discovered offline session directory.
#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub dir: PathBuf,
    pub manifest: Json,
    pub revision: String,
}

/// Local MCP server state.
#[derive(Clone)]
pub struct Server {
    pub profile: CapabilityProfile,
    pub workspace: PathBuf,
    pub root: PathBuf,
    pub version: String,
    pub(crate) live: Arc<Mutex<HashMap<String, Arc<live::LiveHandle>>>>,
}

impl Server {
    pub fn new(profile: CapabilityProfile, workspace: PathBuf, root: PathBuf) -> Self {
        Self {
            profile,
            workspace,
            root,
            version: env!("CARGO_PKG_VERSION").to_string(),
            live: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn for_tests(profile: CapabilityProfile, workspace: PathBuf, root: PathBuf) -> Self {
        Self::new(profile, workspace, root)
    }

    pub fn allowed_capabilities(&self) -> Vec<Capability> {
        Capability::ALL
            .iter()
            .copied()
            .filter(|c| self.profile.allows(*c))
            .collect()
    }

    pub fn allowed_actions(&self) -> Vec<ActionKind> {
        ActionKind::ALL
            .iter()
            .copied()
            .filter(|a| self.profile.allows_action(*a))
            .collect()
    }

    /// Handle one newline-delimited JSON-RPC message; returns the response line if needed.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let request = match Json::parse(trimmed) {
            Ok(value) => value,
            Err(error) => {
                return Some(jsonrpc_error(
                    Json::Null,
                    -32700,
                    &format!("parse error: {error}"),
                ));
            }
        };
        let response = self.handle_request(&request);
        response.map(|value| value.to_json())
    }

    pub fn handle_request(&self, request: &Json) -> Option<Json> {
        if request.as_object().is_none() {
            return Some(parse_error_obj(Json::Null, -32600, "invalid request"));
        }
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(Json::as_str);
        let Some(method) = method else {
            return id.map(|id| parse_error_obj(id, -32600, "missing method"));
        };
        let is_notification = id.is_none();
        let params = request
            .get("params")
            .cloned()
            .unwrap_or(Json::Object(Vec::new()));
        let result = match method {
            "initialize" => self.initialize(&params),
            "ping" => Some(Ok(Json::Object(Vec::new()))),
            "tools/list" => Some(Ok(self.tools_list())),
            "tools/call" => Some(self.tools_call(&params)),
            "resources/list" => Some(Ok(self.resources_list())),
            "resources/templates/list" => Some(Ok(resources_templates())),
            "resources/read" => Some(self.resources_read(&params)),
            "prompts/list" => Some(Ok(self.prompts_list())),
            "prompts/get" => Some(self.prompt_get(&params)),
            _ if is_notification => None,
            other => Some(Err((-32601, format!("method not found: {other}")))),
        };
        let result = result?;
        let id = id.unwrap_or(Json::Null);
        match result {
            Ok(value) => Some(Json::object(vec![
                ("jsonrpc", Json::String("2.0".into())),
                ("id", id),
                ("result", value),
            ])),
            Err((code, message)) => Some(parse_error_obj(id, code, &message)),
        }
    }

    fn initialize(&self, params: &Json) -> Option<Result<Json, (i64, String)>> {
        let requested = params
            .get("protocolVersion")
            .and_then(Json::as_str)
            .unwrap_or("2025-06-18");
        let version = if PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            PROTOCOL_VERSIONS[0]
        };
        let mut capabilities = vec![
            (
                "tools",
                Json::object(vec![("listChanged", Json::Bool(false))]),
            ),
            (
                "resources",
                Json::object(vec![
                    ("subscribe", Json::Bool(false)),
                    ("listChanged", Json::Bool(false)),
                ]),
            ),
            (
                "prompts",
                Json::object(vec![("listChanged", Json::Bool(false))]),
            ),
        ];
        let _ = &mut capabilities;
        Some(Ok(Json::object(vec![
            ("protocolVersion", Json::String(version.into())),
            ("capabilities", Json::object(capabilities)),
            (
                "serverInfo",
                Json::object(vec![
                    ("name", Json::String("simir".into())),
                    ("version", Json::String(self.version.clone())),
                ]),
            ),
        ])))
    }

    fn tools_list(&self) -> Json {
        let tools = tools::tool_descriptors(self);
        Json::object(vec![("tools", Json::Array(tools))])
    }

    fn tools_call(&self, params: &Json) -> Result<Json, (i64, String)> {
        let name = match params.get("name").and_then(Json::as_str) {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => return Err((-32602, "tools/call requires a tool name".into())),
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or(Json::Object(Vec::new()));
        if arguments.as_object().is_none() {
            return Err((-32602, "arguments must be an object".into()));
        }
        let Some(capability) = Capability::ALL.iter().copied().find(|c| c.name() == name) else {
            let outcome = ToolOutcome::fail(err(
                ErrorCode::InvalidArgument,
                format!("unknown tool {name}"),
                "call simir.capabilities for the profile-filtered tool catalog",
            ));
            return Ok(self.tool_result_json(outcome));
        };
        if !self.profile.allows(capability) {
            let outcome = ToolOutcome::fail(err(
                ErrorCode::NotAllowed,
                format!("profile {:?} cannot call {name}", self.profile),
                "use the developer profile or a profile-allowed tool",
            ));
            return Ok(self.tool_result_json(outcome));
        }
        let outcome = tools::call_tool(self, capability, &arguments);
        Ok(self.tool_result_json(outcome))
    }

    pub(crate) fn tool_result_json(&self, outcome: ToolOutcome) -> Json {
        let mut envelope = String::from("{\"schema\":\"");
        envelope.push_str(TOOL_RESULT_SCHEMA_ID);
        envelope.push_str("\",\"ok\":");
        envelope.push_str(if outcome.ok { "true" } else { "false" });
        if outcome.ok {
            envelope.push_str(",\"data\":");
            envelope.push_str(if outcome.data_json.is_empty() {
                "null"
            } else {
                &outcome.data_json
            });
        }
        if let Some(page) = &outcome.page_json {
            envelope.push_str(",\"page\":");
            envelope.push_str(page);
        }
        envelope.push_str(",\"evidence\":");
        envelope.push_str(&outcome.evidence_json);
        envelope.push_str(",\"warnings\":[");
        for (i, warning) in outcome.warnings.iter().enumerate() {
            if i > 0 {
                envelope.push(',');
            }
            crate::json::write_json_string(&mut envelope, warning);
        }
        envelope.push(']');
        if let Some(error) = &outcome.error {
            envelope.push_str(",\"error\":");
            envelope.push_str(&error.to_json());
        }
        envelope.push('}');
        let mut result = vec![(
            "content",
            Json::Array(vec![Json::object(vec![
                ("type", Json::String("text".into())),
                ("text", Json::String(outcome.text.clone())),
            ])]),
        )];
        if let Ok(value) = Json::parse(&envelope) {
            result.push(("structuredContent", value));
        }
        result.push(("isError", Json::Bool(!outcome.ok)));
        Json::object(result)
    }

    /// Discover offline session directories under the workspace.
    pub fn sessions(&self) -> Vec<Session> {
        let mut out = Vec::new();
        let candidate = vec![self.workspace.clone()];
        for dir in candidate {
            if let Some(session) = load_session_dir(&dir, &self.workspace) {
                out.push(session);
            }
        }
        let sessions_dir = self.workspace.join(".simir").join("sessions");
        if let Ok(entries) = fs::read_dir(&sessions_dir) {
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            for dir in dirs {
                if let Some(session) = load_session_dir(&dir, &self.workspace)
                    && !out.iter().any(|s| s.dir == session.dir)
                {
                    out.push(session);
                }
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn resolve_session(&self, args: &Json) -> Result<Session, TraceError> {
        let sessions = self.sessions();
        let requested = args.get("session").and_then(Json::as_str);
        if let Some(id) = requested {
            if let Some(found) = sessions.iter().find(|s| s.id == id) {
                return Ok(found.clone());
            }
            return Err(err(
                ErrorCode::UnknownSession,
                format!("unknown session {id}"),
                "call simir.session_status or check --workspace session directories",
            ));
        }
        match sessions.len() {
            1 => Ok(sessions[0].clone()),
            0 => Err(err(
                ErrorCode::UnknownSession,
                "no offline session found",
                "pass --workspace with manifest.json or .simir/sessions/<id>/manifest.json",
            )),
            _ => {
                let hint = format!(
                    "available sessions: {}; pass session=<id>",
                    sessions
                        .iter()
                        .map(|s| s.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                Err(err(
                    ErrorCode::InvalidArgument,
                    "multiple sessions exist",
                    hint,
                ))
            }
        }
    }

    fn prompts_list(&self) -> Json {
        let prompts: Vec<Json> = [
            (
                "diagnose_failure",
                "Diagnose a guest failure from session state, logs, event evidence and cited docs.",
                vec![
                    ("session", "Live or offline session id (optional)", false),
                    (
                        "symptom",
                        "Observed failure or symptom text (optional)",
                        false,
                    ),
                ],
            ),
            (
                "inspect_trace",
                "Inspect a bounded trace range and drill from summaries to raw event evidence.",
                vec![
                    ("session", "Live or offline session id (optional)", false),
                    ("range", "Optional seq range such as 10..20", false),
                ],
            ),
            (
                "tune_profile",
                "Collect before/after performance evidence and verify tuning changes with gates.",
                vec![("session", "Live or offline session id (optional)", false)],
            ),
        ]
        .into_iter()
        .map(|(name, description, args)| {
            let arguments: Vec<Json> = args
                .into_iter()
                .map(|(name, desc, required)| {
                    Json::object(vec![
                        ("name", Json::String(name.into())),
                        ("description", Json::String(desc.into())),
                        ("required", Json::Bool(required)),
                    ])
                })
                .collect();
            Json::object(vec![
                ("name", Json::String(name.into())),
                ("description", Json::String(description.into())),
                ("arguments", Json::Array(arguments)),
            ])
        })
        .collect();
        Json::object(vec![("prompts", Json::Array(prompts))])
    }

    fn prompt_get(&self, params: &Json) -> Result<Json, (i64, String)> {
        let Some(name) = params.get("name").and_then(Json::as_str) else {
            return Err((-32602, "prompts/get requires name".into()));
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or(Json::Object(Vec::new()));
        let session = args.get("session").and_then(Json::as_str).unwrap_or("");
        let context = if session.is_empty() {
            "No session was supplied: call simir.capabilities and ask the user for a session id before guessing; typed fallback is to return a bounded error with a hint.".to_string()
        } else {
            format!("Target session: {session}.")
        };
        let (description, text) = match name {
            "diagnose_failure" => {
                let symptom = args.get("symptom").and_then(Json::as_str).unwrap_or("");
                (
                    "Diagnose a guest failure from bounded evidence and citations.",
                    format!(
                        "Diagnose the failure using bounded MCP tools only. {context}\n\
                         Symptom: {symptom}.\n\
                         1. Call simir.capabilities and simir.session_status.\n\
                         2. Read simir.session_log with level/source filters and pagination.\n\
                         3. Query simir.events_query around traps/accesses with seq/kind filters; call simir.event_detail for raw records.\n\
                         4. Call simir.explain_error or simir.knowledge_search for cited next steps.\n\
                         Preserve evidence refs, sampled/truncated flags and error hints; do not replace raw evidence with a summary. If required arguments are missing, ask the user or return the typed clarification instead of inventing values."
                    ),
                )
            }
            "inspect_trace" => {
                let range = args.get("range").and_then(Json::as_str).unwrap_or("");
                (
                    "Inspect a bounded trace range with raw drill-down.",
                    format!(
                        "Inspect trace evidence for the requested scope. {context} Range: {range}.\n\
                         Start with simir.trace_summary, then simir.events_query with explicit seq/kind filters and a bounded limit.\n\
                         Use simir.event_detail and simir.render_view for detail; keep evidence refs and raw record links.\n\
                         Report truncation/sampling explicitly and continue with the returned cursor instead of requesting unbounded data. If the session is missing, ask for it or return the typed clarification."
                    ),
                )
            }
            "tune_profile" => (
                "Collect before/after profile evidence and verify a tuning change.",
                format!(
                    "Collect reproducible tuning evidence. {context}\n\
                     Validate config with simir.config_schema/simir.config_validate, inspect simir.session_status/log, and capture bounded summaries with simir.trace_summary or simir.render_view.\n\
                     Compare before/after evidence, keep raw evidence refs, and require quality gates before claiming a speedup. If comparison inputs are missing, ask for them or return the typed clarification rather than inventing numbers."
                ),
            ),
            other => return Err((-32602, format!("prompt not found: {other}"))),
        };
        Ok(Json::object(vec![
            ("description", Json::String(description.into())),
            (
                "messages",
                Json::Array(vec![Json::object(vec![
                    ("role", Json::String("user".into())),
                    (
                        "content",
                        Json::object(vec![
                            ("type", Json::String("text".into())),
                            ("text", Json::String(text)),
                        ]),
                    ),
                ])]),
            ),
        ]))
    }

    fn resources_list(&self) -> Json {
        let mut resources = Vec::new();
        for session in self.sessions() {
            for (suffix, name, desc) in [
                ("status", "session status", "Bounded session status JSON"),
                ("manifest", "session manifest", "Session manifest JSON"),
                (
                    "trace/summary",
                    "trace summary",
                    "Bounded event summary JSON",
                ),
            ] {
                let uri = format!("simir://session/{}/{suffix}", session.id);
                resources.push(Json::object(vec![
                    ("uri", Json::String(uri)),
                    ("name", Json::String(format!("{} {name}", session.id))),
                    ("description", Json::String(desc.into())),
                    ("mimeType", Json::String("application/json".into())),
                ]));
            }
            for view in [
                "status",
                "timeline",
                "events",
                "call_stack",
                "thread_lanes",
                "wait_causal",
                "state_transitions",
                "relationship_graph",
                "evidence",
            ] {
                resources.push(Json::object(vec![
                    (
                        "uri",
                        Json::String(format!("simir://session/{}/views/{view}", session.id)),
                    ),
                    ("name", Json::String(format!("{} view {view}", session.id))),
                    (
                        "description",
                        Json::String(
                            "Bounded ViewSpec with SelectionSpec; raw_required=true".into(),
                        ),
                    ),
                    ("mimeType", Json::String("application/json".into())),
                ]));
            }
        }
        Json::object(vec![("resources", Json::Array(resources))])
    }

    fn resources_read(&self, params: &Json) -> Result<Json, (i64, String)> {
        let Some(uri) = params.get("uri").and_then(Json::as_str) else {
            return Err((-32602, "resources/read requires uri".into()));
        };
        match tools::read_resource(self, uri) {
            Ok((text, mime)) => Ok(Json::object(vec![(
                "contents",
                Json::Array(vec![Json::object(vec![
                    ("uri", Json::String(uri.into())),
                    ("mimeType", Json::String(mime.into())),
                    ("text", Json::String(text)),
                ])]),
            )])),
            Err(error) => Err((-32002, format_error_text(&error))),
        }
    }
}

fn resources_templates() -> Json {
    let templates: Vec<Json> = [
        (
            "status",
            "simir://session/{session}/status",
            "Bounded session status",
        ),
        (
            "manifest",
            "simir://session/{session}/manifest",
            "Session manifest",
        ),
        (
            "trace/summary",
            "simir://session/{session}/trace/summary",
            "Trace summary",
        ),
        (
            "evidence/event/{seq}",
            "simir://session/{session}/evidence/event/{seq}",
            "Raw event evidence",
        ),
        (
            "artifacts/{name}",
            "simir://session/{session}/artifacts/{name}",
            "Artifact content (bounded)",
        ),
        (
            "views/{view}",
            "simir://session/{session}/views/{view}",
            "ViewSpec/SelectionSpec for a view kind",
        ),
    ]
    .into_iter()
    .map(|(name, uri, desc)| {
        Json::object(vec![
            ("name", Json::String(name.into())),
            ("uriTemplate", Json::String(uri.into())),
            ("description", Json::String(desc.into())),
            ("mimeType", Json::String("application/json".into())),
        ])
    })
    .collect();
    Json::object(vec![("resourceTemplates", Json::Array(templates))])
}

fn load_session_dir(dir: &Path, workspace: &Path) -> Option<Session> {
    let manifest_path = dir.join("manifest.json");
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let manifest = Json::parse(&raw).ok()?;
    let id = manifest
        .get("id")
        .and_then(Json::as_str)
        .map(str::to_string)
        .or_else(|| {
            if dir == workspace {
                dir.file_name().map(|n| n.to_string_lossy().into_owned())
            } else {
                dir.file_name().map(|n| n.to_string_lossy().into_owned())
            }
        })
        .unwrap_or_else(|| "local".into());
    let revision = fnv1a64(
        raw.as_bytes(),
        manifest_path.as_os_str().to_string_lossy().as_bytes(),
    );
    Some(Session {
        id,
        dir: dir.to_path_buf(),
        manifest,
        revision,
    })
}

pub(crate) fn fnv1a64(a: &[u8], b: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in a.iter().chain(b.iter()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn parse_error_obj(id: Json, code: i64, message: &str) -> Json {
    Json::object(vec![
        ("jsonrpc", Json::String("2.0".into())),
        ("id", id),
        (
            "error",
            Json::object(vec![
                ("code", Json::Number(code.to_string())),
                ("message", Json::String(message.into())),
            ]),
        ),
    ])
}

fn jsonrpc_error(id: Json, code: i64, message: &str) -> String {
    parse_error_obj(id, code, message).to_json()
}

/// Entry point for `simir mcp [--profile user|developer|maintainer] [--workspace DIR]`.
pub fn run(args: &[String]) -> ExitCode {
    let mut profile = CapabilityProfile::User;
    let mut workspace = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("simir mcp: cannot determine current directory: {error}");
            return ExitCode::from(2);
        }
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profile" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("simir mcp: --profile requires user or developer");
                    return ExitCode::from(2);
                };
                profile = match value.as_str() {
                    "user" => CapabilityProfile::User,
                    "developer" => CapabilityProfile::Developer,
                    "maintainer" => CapabilityProfile::Maintainer,
                    other => {
                        eprintln!(
                            "simir mcp: expected --profile user|developer|maintainer, got '{other}'"
                        );
                        return ExitCode::from(2);
                    }
                };
                i += 2;
            }
            "--workspace" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("simir mcp: --workspace requires a directory");
                    return ExitCode::from(2);
                };
                workspace = PathBuf::from(value);
                i += 2;
            }
            "--help" | "-h" => {
                print_mcp_help();
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("simir mcp: unknown argument '{other}'");
                eprintln!("Try: simir mcp --help");
                return ExitCode::from(2);
            }
        }
    }
    let workspace = match fs::canonicalize(&workspace) {
        Ok(path) => path,
        Err(error) => {
            eprintln!(
                "simir mcp: cannot resolve workspace {}: {error}",
                workspace.display()
            );
            return ExitCode::from(2);
        }
    };
    let root = find_knowledge_root(&workspace);
    let server = Server::new(profile, workspace, root);
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("simir mcp: stdin error: {error}");
                return ExitCode::from(2);
            }
        };
        if let Some(response) = server.handle_line(&line)
            && (writeln!(stdout, "{response}").is_err() || stdout.flush().is_err())
        {
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

fn find_knowledge_root(workspace: &Path) -> PathBuf {
    let mut current = Some(workspace);
    while let Some(dir) = current {
        if dir.join("tools/kb/kb.py").is_file() {
            return dir.to_path_buf();
        }
        current = dir.parent();
    }
    workspace.to_path_buf()
}

fn print_mcp_help() {
    println!(
        "Usage: simir mcp [--profile user|developer|maintainer] [--workspace DIR]\n\
         Local stdio MCP (JSON-RPC 2.0, newline-delimited) over offline session artifacts.\n\
         Tools/resources are filtered by profile; envelopes use {TOOL_RESULT_SCHEMA_ID}.\n\
         Default workspace: current directory; sessions are discovered in DIR or DIR/.simir/sessions/*.\n\
         Default profile: user. Use --profile developer for raw queries/GDB tools; --profile maintainer is the local open-source internal role."
    );
}

/// Parse a bounded page request from tool arguments.
pub(crate) fn parse_page(args: &Json) -> Result<PageSpec, TraceError> {
    let limit = match args.get("limit") {
        Some(value) => match value.as_u64() {
            Some(n) => usize::try_from(n).unwrap_or(usize::MAX),
            None => {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "limit must be a non-negative integer",
                    "pass a bounded limit (default 256, max 4096)",
                ));
            }
        },
        None => trace_view::DEFAULT_PAGE_ROWS,
    };
    let cursor = args
        .get("cursor")
        .and_then(Json::as_str)
        .map(str::to_string);
    Ok(PageSpec::bounded(limit, cursor))
}

/// Parse a `seq` argument as u64.
pub(crate) fn arg_u64(args: &Json, key: &str) -> Result<Option<u64>, TraceError> {
    match args.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| {
            err(
                ErrorCode::InvalidArgument,
                format!("{key} must be a non-negative integer"),
                format!("pass {key} as a JSON number"),
            )
        }),
    }
}

/// Parse cursor `v{rev}:{kind}:{n}` and verify revision; returns offset.
pub(crate) fn parse_cursor(
    cursor: &str,
    session: &Session,
    kind: &str,
) -> Result<usize, TraceError> {
    let prefix = format!("v{}:", session.revision);
    let Some(rest) = cursor.strip_prefix(&prefix) else {
        return Err(err(
            ErrorCode::StaleCursor,
            "cursor revision does not match the current offline session",
            "restart the query without cursor",
        ));
    };
    if !rest.starts_with(&format!("{kind}:")) {
        return Err(err(
            ErrorCode::StaleCursor,
            "cursor kind does not match the query",
            "restart the query without cursor",
        ));
    }
    rest[kind.len() + 1..].parse::<usize>().map_err(|_| {
        err(
            ErrorCode::StaleCursor,
            "malformed cursor",
            "restart the query without cursor",
        )
    })
}

pub(crate) fn make_cursor(session: &Session, kind: &str, offset: usize) -> String {
    format!("v{}:{kind}:{offset}", session.revision)
}

/// Build a path inside the session directory, rejecting traversal.
pub(crate) fn session_file(session: &Session, relative: &str) -> Result<PathBuf, TraceError> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains("..")
        || relative.contains('\\')
    {
        return Err(err(
            ErrorCode::NotAllowed,
            format!("path not allowed: {relative}"),
            "use a relative artifact name inside the session",
        ));
    }
    Ok(session.dir.join(relative))
}

/// Resolve a path argument relative to the workspace/root, confined to root.
pub(crate) fn confined_path(root: &Path, path: &str) -> Result<PathBuf, TraceError> {
    if path.is_empty() || path.starts_with('/') || path.contains("..") || path.contains('\\') {
        return Err(err(
            ErrorCode::NotAllowed,
            format!("path must be relative inside the knowledge root: {path}"),
            "use a repository-relative locator from knowledge_search",
        ));
    }
    let joined = root.join(path);
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let canonical = fs::canonicalize(&joined).unwrap_or(joined);
    if !canonical.starts_with(&canonical_root) {
        return Err(err(
            ErrorCode::NotAllowed,
            format!("path escapes knowledge root: {path}"),
            "use a repository-relative locator",
        ));
    }
    Ok(canonical)
}
