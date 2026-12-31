// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Session status/log/summary/artifact/dialect tools over offline session directories.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use trace_view::{DEFAULT_PAGE_ROWS, ErrorCode, EvidenceRef, PageInfo, PageSpec, TraceError};

use crate::json::Json;
use crate::mcp::{
    self, SESSION_SCHEMA_ID, Server, Session, ToolOutcome, arg_u64, err, make_cursor, parse_cursor,
    parse_page, session_file,
};

pub(crate) fn validate_manifest(session: &Session) -> Result<(), TraceError> {
    if let Some(schema) = session.manifest.get("schema").and_then(Json::as_str)
        && schema != SESSION_SCHEMA_ID
    {
        return Err(err(
            ErrorCode::VersionMismatch,
            format!("session manifest schema {schema} is not {SESSION_SCHEMA_ID}"),
            "re-export the offline session manifest with the current schema",
        ));
    }
    Ok(())
}

pub(crate) fn status_json(session: &Session) -> Result<Json, TraceError> {
    validate_manifest(session)?;
    let artifacts = artifact_names(session);
    let state = session
        .manifest
        .get("state")
        .cloned()
        .unwrap_or(Json::String("unknown".into()));
    let progress = session
        .manifest
        .get("progress")
        .cloned()
        .unwrap_or(Json::Null);
    let config = session
        .manifest
        .get("config")
        .cloned()
        .unwrap_or(Json::Null);
    let session_profile = session
        .manifest
        .get("profile")
        .cloned()
        .unwrap_or(Json::Null);
    Ok(Json::object(vec![
        ("schema", Json::String("simir.session.status/0.1".into())),
        ("session", Json::String(session.id.clone())),
        ("revision", Json::String(session.revision.clone())),
        ("state", state),
        ("profile", session_profile),
        ("progress", progress),
        ("config", config),
        ("artifact_count", Json::Number(artifacts.len().to_string())),
        (
            "log_present",
            Json::Bool(session.dir.join("session.log.jsonl").is_file()),
        ),
        (
            "events_present",
            Json::Bool(session.dir.join("events.jsonl").is_file()),
        ),
        (
            "evidence",
            Json::Array(vec![manifest_evidence("manifest.json")]),
        ),
    ]))
}

pub(crate) fn status(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    match status_json(&session) {
        Ok(data) => {
            let state = session
                .manifest
                .get("state")
                .map(Json::to_json)
                .unwrap_or_else(|| "unknown".into());
            ToolOutcome::ok(
                data.to_json(),
                format!("session {} state={state}", session.id),
            )
            .with_evidence(evidence_array(vec![manifest_evidence("manifest.json")]))
        }
        Err(error) => ToolOutcome::fail(error),
    }
}

pub(crate) fn log(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    if let Err(error) = validate_manifest(&session) {
        return ToolOutcome::fail(error);
    }
    let page = match parse_page(args) {
        Ok(page) => page,
        Err(error) => return ToolOutcome::fail(error),
    };
    let offset = match page.cursor.as_deref() {
        Some(cursor) => match parse_cursor(cursor, &session, "log") {
            Ok(offset) => offset,
            Err(error) => return ToolOutcome::fail(error),
        },
        None => 0,
    };
    let path = session.dir.join("session.log.jsonl");
    let mut warnings = Vec::new();
    let lines = if path.is_file() {
        match fs::read_to_string(&path) {
            Ok(text) => text.lines().map(str::to_string).collect::<Vec<_>>(),
            Err(error) => {
                return ToolOutcome::fail(err(
                    ErrorCode::Unavailable,
                    format!("cannot read session log: {error}"),
                    "check workspace permissions and session.log.jsonl",
                ));
            }
        }
    } else {
        warnings.push("session.log.jsonl missing".to_string());
        Vec::new()
    };
    let level_filter = args.get("level").and_then(Json::as_str);
    let source_filter = args.get("source").and_then(Json::as_str);
    let mut items = Vec::new();
    let mut next_cursor = None;
    for (index, line) in lines.iter().enumerate().skip(offset) {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = Json::parse(line) else {
            if warnings.len() < 4 {
                warnings.push(format!("malformed log line {}", index + 1));
            }
            continue;
        };
        let level = value.get("level").and_then(Json::as_str);
        let source = value.get("source").and_then(Json::as_str);
        if let Some(want) = level_filter
            && level != Some(want)
        {
            continue;
        }
        if let Some(want) = source_filter
            && source != Some(want)
        {
            continue;
        }
        if items.len() == page.limit {
            next_cursor = Some(make_cursor(&session, "log", index));
            break;
        }
        items.push(value);
    }
    let returned = items.len();
    let truncated = next_cursor.is_some();
    let info = PageInfo {
        returned,
        next_cursor: next_cursor.clone(),
        truncated,
        sampled: false,
        total: None,
    };
    let data = Json::object(vec![("items", Json::Array(items))]);
    ToolOutcome::ok(
        data.to_json(),
        format!("session_log returned={returned} truncated={truncated}"),
    )
    .with_page(&info)
    .with_evidence(evidence_array(vec![session_log_evidence(None)]))
    .with_warnings(warnings)
}

pub(crate) fn summary(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    if let Err(error) = validate_manifest(&session) {
        return ToolOutcome::fail(error);
    }
    let artifacts = artifact_names(&session);
    let log_lines = count_lines(&session.dir.join("session.log.jsonl"));
    let event_lines = count_lines(&session.dir.join("events.jsonl"));
    let data = Json::object(vec![
        ("schema", Json::String("simir.session.summary/0.1".into())),
        ("session", Json::String(session.id.clone())),
        ("revision", Json::String(session.revision.clone())),
        (
            "state",
            session
                .manifest
                .get("state")
                .cloned()
                .unwrap_or(Json::String("unknown".into())),
        ),
        (
            "progress",
            session
                .manifest
                .get("progress")
                .cloned()
                .unwrap_or(Json::Null),
        ),
        (
            "artifacts",
            Json::Array(artifacts.iter().map(|n| Json::String(n.clone())).collect()),
        ),
        ("log_lines", Json::Number(log_lines.to_string())),
        ("event_lines", Json::Number(event_lines.to_string())),
        (
            "evidence",
            Json::Array(vec![
                manifest_evidence("manifest.json"),
                session_log_evidence(None),
            ]),
        ),
    ]);
    let text = format!(
        "session {} state={} artifacts={} log_lines={} events={}",
        session.id,
        session
            .manifest
            .get("state")
            .map(Json::to_json)
            .unwrap_or_else(|| "unknown".into()),
        artifacts.len(),
        log_lines,
        event_lines
    );
    ToolOutcome::ok(data.to_json(), text).with_evidence(evidence_array(vec![
        manifest_evidence("manifest.json"),
        session_log_evidence(None),
    ]))
}

fn count_lines(path: &Path) -> usize {
    fs::read_to_string(path)
        .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

pub(crate) fn artifact_names(session: &Session) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(items) = session.manifest.get("artifacts").and_then(Json::as_array) {
        for item in items {
            if let Some(name) = item.as_str() {
                names.push(name.to_string());
            }
        }
    }
    let dir = session.dir.join("artifacts");
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut files: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .map(|e| format!("artifacts/{}", e.file_name().to_string_lossy()))
            .collect();
        files.sort();
        for name in files {
            if !names
                .iter()
                .any(|n| n == &name || format!("artifacts/{n}") == name)
            {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

pub(crate) fn artifacts_list(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    if let Err(error) = validate_manifest(&session) {
        return ToolOutcome::fail(error);
    }
    let page = match parse_page(args) {
        Ok(page) => page,
        Err(error) => return ToolOutcome::fail(error),
    };
    let offset = match page.cursor.as_deref() {
        Some(cursor) => match parse_cursor(cursor, &session, "artifacts") {
            Ok(v) => v,
            Err(e) => return ToolOutcome::fail(e),
        },
        None => 0,
    };
    let names = artifact_names(&session);
    let mut items = Vec::new();
    let mut next_cursor = None;
    for (index, name) in names.iter().enumerate().skip(offset) {
        if items.len() == page.limit {
            next_cursor = Some(make_cursor(&session, "artifacts", index));
            break;
        }
        let bytes = resolve_artifact_path(&session, name)
            .ok()
            .and_then(|p| fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0);
        items.push(Json::object(vec![
            ("name", Json::String(name.clone())),
            ("bytes", Json::Number(bytes.to_string())),
        ]));
    }
    let returned = items.len();
    let info = PageInfo {
        returned,
        next_cursor: next_cursor.clone(),
        truncated: next_cursor.is_some(),
        sampled: false,
        total: Some(names.len() as u64),
    };
    let data = Json::object(vec![("items", Json::Array(items))]);
    ToolOutcome::ok(data.to_json(), format!("artifacts returned={returned}")).with_page(&info)
}

pub(crate) fn artifact_read(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    if let Err(error) = validate_manifest(&session) {
        return ToolOutcome::fail(error);
    }
    let Some(name) = args.get("name").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "artifact_read requires name",
            "call simir.artifacts_list first",
        ));
    };
    let offset = match arg_u64(args, "offset") {
        Ok(v) => v.unwrap_or(0),
        Err(e) => return ToolOutcome::fail(e),
    };
    let limit = match arg_u64(args, "limit") {
        Ok(v) => v.unwrap_or(4096).min(mcp::MAX_ARTIFACT_BYTES as u64),
        Err(e) => return ToolOutcome::fail(e),
    };
    match artifact_data(&session, name, offset, limit) {
        Ok(data) => {
            let read = data.get("length").and_then(Json::as_u64).unwrap_or(0);
            let total = data.get("total").and_then(Json::as_u64).unwrap_or(0);
            ToolOutcome::ok(
                data.to_json(),
                format!("artifact {name} offset={offset} read={read} total={total}"),
            )
            .with_evidence(evidence_array(vec![artifact_evidence(
                name,
                Some(offset),
                Some(read),
            )]))
        }
        Err(error) => ToolOutcome::fail(error),
    }
}

pub(crate) fn artifact_data(
    session: &Session,
    name: &str,
    offset: u64,
    limit: u64,
) -> Result<Json, TraceError> {
    let path = resolve_artifact_path(session, name)?;
    let mut file = fs::File::open(&path).map_err(|error| {
        err(
            ErrorCode::NoEvidence,
            format!("artifact not found: {name}: {error}"),
            "call simir.artifacts_list for available names",
        )
    })?;
    let total = file.metadata().map(|m| m.len()).unwrap_or(0);
    if offset > total {
        return Err(err(
            ErrorCode::InvalidArgument,
            format!("offset {offset} is beyond artifact length {total}"),
            "request a smaller offset or read from 0",
        ));
    }
    let max = (mcp::MAX_ARTIFACT_BYTES as u64).min(limit.max(1));
    file.seek(SeekFrom::Start(offset)).map_err(|error| {
        err(
            ErrorCode::Unavailable,
            format!("seek failed: {error}"),
            "retry artifact read",
        )
    })?;
    let mut buf = vec![0u8; max as usize];
    let read = file.read(&mut buf).map_err(|error| {
        err(
            ErrorCode::Unavailable,
            format!("read failed: {error}"),
            "retry artifact read",
        )
    })?;
    buf.truncate(read);
    let valid_utf8 = std::str::from_utf8(&buf).is_ok();
    let text = String::from_utf8_lossy(&buf).into_owned();
    Ok(Json::object(vec![
        ("name", Json::String(name.to_string())),
        ("offset", Json::Number(offset.to_string())),
        ("length", Json::Number((read as u64).to_string())),
        ("total", Json::Number(total.to_string())),
        ("truncated", Json::Bool((offset + read as u64) < total)),
        ("utf8", Json::Bool(valid_utf8)),
        ("text", Json::String(text)),
    ]))
}

fn resolve_artifact_path(session: &Session, name: &str) -> Result<std::path::PathBuf, TraceError> {
    let candidate = if name.starts_with("artifacts/") {
        name.to_string()
    } else {
        format!("artifacts/{name}")
    };
    let joined = session_file(session, &candidate).or_else(|_| session_file(session, name))?;
    let canonical_dir = fs::canonicalize(&session.dir).unwrap_or_else(|_| session.dir.clone());
    let canonical = fs::canonicalize(&joined).unwrap_or(joined.clone());
    if !canonical.starts_with(&canonical_dir) {
        return Err(err(
            ErrorCode::NotAllowed,
            format!("artifact path escapes session: {name}"),
            "use an artifact name listed by simir.artifacts_list",
        ));
    }
    if !canonical.is_file() {
        return Err(err(
            ErrorCode::NoEvidence,
            format!("artifact not found: {name}"),
            "call simir.artifacts_list for available names",
        ));
    }
    Ok(canonical)
}

pub(crate) fn dialect_snapshot(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    let path = session.dir.join("dialect.json");
    if !path.is_file() {
        return ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            "session has no dialect.json snapshot",
            "export the static dialect snapshot beside manifest.json",
        ));
    }
    match fs::read_to_string(&path)
        .ok()
        .and_then(|t| Json::parse(&t).ok())
    {
        Some(data) => ToolOutcome::ok(data.to_json(), "dialect snapshot")
            .with_evidence(evidence_array(vec![manifest_evidence("dialect.json")])),
        None => ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            "dialect.json is not valid JSON",
            "re-export a typed dialect snapshot",
        )),
    }
}

pub(crate) fn checkpoint_verify(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    let Some(name) = args.get("name").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            format!("checkpoint_verify requires name for session {}", session.id),
            "pass a checkpoint artifact name from artifacts_list",
        ));
    };
    let path = match resolve_artifact_path(&session, name) {
        Ok(path) => path,
        Err(error) => return ToolOutcome::fail(error),
    };
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return ToolOutcome::fail(err(
                ErrorCode::NoEvidence,
                format!("checkpoint artifact not found: {name}: {error}"),
                "call simir.artifacts_list for available checkpoint artifacts",
            ));
        }
    };
    match machine::verify_checkpoint(&bytes) {
        Ok(_) => {
            let data = Json::object(vec![
                ("session", Json::String(session.id)),
                ("name", Json::String(name.to_string())),
                ("verified", Json::Bool(true)),
                ("bytes", Json::Number(bytes.len().to_string())),
            ]);
            ToolOutcome::ok(
                data.to_json(),
                format!("checkpoint {name} verified ({} bytes)", bytes.len()),
            )
            .with_evidence(evidence_array(vec![artifact_evidence(
                name,
                Some(0),
                Some(bytes.len() as u64),
            )]))
        }
        Err(error) => ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            format!("checkpoint verify failed for {name}: {error}"),
            "re-save the checkpoint and retry; confirm the profile/board identity matches",
        )),
    }
}

pub(crate) fn artifact_evidence(path: &str, offset: Option<u64>, length: Option<u64>) -> Json {
    let raw = EvidenceRef::Artifact {
        path: path.to_string(),
        offset,
        length,
    }
    .to_json();
    Json::parse(&raw).unwrap_or(Json::Null)
}

pub(crate) fn manifest_evidence(path: &str) -> Json {
    artifact_evidence(path, None, None)
}

pub(crate) fn session_log_evidence(cursor: Option<String>) -> Json {
    let raw = EvidenceRef::SessionLog { cursor }.to_json();
    Json::parse(&raw).unwrap_or(Json::Null)
}

pub(crate) fn evidence_array(items: Vec<Json>) -> String {
    Json::Array(items).to_json()
}

#[allow(dead_code)]
pub(crate) fn default_page() -> PageSpec {
    PageSpec::bounded(DEFAULT_PAGE_ROWS, None)
}
