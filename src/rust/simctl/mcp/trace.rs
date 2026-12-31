// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Bounded trace/event query, detail, summary, server-side render, and view-spec tools.

use std::collections::BTreeMap;
use std::fs;

use trace_view::{
    ErrorCode, EvidenceRef, PageInfo, SelectionSpec, SeqRange, TraceError, ViewKind, ViewSpec,
};

use crate::json::Json;
use crate::mcp::{
    Server, Session, ToolOutcome, arg_u64, err, make_cursor, parse_cursor, parse_page, session,
};

const MAX_RENDER_CHARS: usize = 8192;

struct EventLine {
    index: usize,
    value: Json,
    seq: u64,
    kind: String,
}

fn load_events(session: &Session) -> Result<(Vec<EventLine>, Vec<String>), TraceError> {
    session::validate_manifest(session)?;
    let path = session.dir.join("events.jsonl");
    if !path.is_file() {
        return Err(err(
            ErrorCode::NoEvidence,
            "session has no events.jsonl",
            "record a typed trace and place events.jsonl in the session directory",
        ));
    }
    let text = fs::read_to_string(&path).map_err(|error| {
        err(
            ErrorCode::Unavailable,
            format!("cannot read events.jsonl: {error}"),
            "check workspace permissions",
        )
    })?;
    let mut events = Vec::new();
    let mut warnings = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let value = match Json::parse(line) {
            Ok(value) if value.as_object().is_some() => value,
            _ => {
                if warnings.len() < 4 {
                    warnings.push(format!("malformed event line {}", index + 1));
                }
                continue;
            }
        };
        let seq = match value.get("seq").and_then(Json::as_u64) {
            Some(seq) => seq,
            None => {
                if warnings.len() < 4 {
                    warnings.push(format!("event line {} missing seq", index + 1));
                }
                continue;
            }
        };
        let kind = value
            .get("kind")
            .and_then(Json::as_str)
            .unwrap_or("unknown")
            .to_string();
        events.push(EventLine {
            index,
            value,
            seq,
            kind,
        });
    }
    Ok((events, warnings))
}

pub(crate) fn summary_json(session: &Session) -> Result<Json, TraceError> {
    summary_data(session).map(|(data, _)| data)
}

fn summary_data(session: &Session) -> Result<(Json, Vec<String>), TraceError> {
    let (events, warnings) = load_events(session)?;
    let mut commit = 0u64;
    let mut access = 0u64;
    let mut trap = 0u64;
    let mut min_seq: Option<u64> = None;
    let mut max_seq: Option<u64> = None;
    for event in &events {
        match event.kind.as_str() {
            "commit" => commit += 1,
            "access" => access += 1,
            "trap" => trap += 1,
            _ => {}
        }
        min_seq = Some(min_seq.map_or(event.seq, |m| m.min(event.seq)));
        max_seq = Some(max_seq.map_or(event.seq, |m| m.max(event.seq)));
    }
    let data = Json::object(vec![
        ("schema", Json::String("simir.trace.summary/0.1".into())),
        ("session", Json::String(session.id.clone())),
        ("records", Json::Number(events.len().to_string())),
        (
            "by_kind",
            Json::object(vec![
                ("commit", Json::Number(commit.to_string())),
                ("access", Json::Number(access.to_string())),
                ("trap", Json::Number(trap.to_string())),
            ]),
        ),
        (
            "seq_min",
            min_seq.map_or(Json::Null, |v| Json::Number(v.to_string())),
        ),
        (
            "seq_max",
            max_seq.map_or(Json::Null, |v| Json::Number(v.to_string())),
        ),
        ("sampled", Json::Bool(false)),
        ("malformed_lines", Json::Number(warnings.len().to_string())),
    ]);
    Ok((data, warnings))
}

pub(crate) fn summary(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    match summary_data(&session) {
        Ok((data, warnings)) => {
            let records = data.get("records").and_then(Json::as_u64).unwrap_or(0);
            ToolOutcome::ok(data.to_json(), format!("trace_summary records={records}"))
                .with_warnings(warnings)
                .with_evidence(session::evidence_array(vec![session::manifest_evidence(
                    "events.jsonl",
                )]))
        }
        Err(error) => ToolOutcome::fail(error),
    }
}

pub(crate) fn events_query(
    server: &Server,
    args: &Json,
    cap: trace_view::Capability,
) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    if let Err(error) = session::validate_manifest(&session) {
        return ToolOutcome::fail(error);
    }
    let page = match parse_page(args) {
        Ok(page) => page,
        Err(error) => return ToolOutcome::fail(error),
    };
    let offset = match page.cursor.as_deref() {
        Some(cursor) => match parse_cursor(cursor, &session, "events") {
            Ok(v) => v,
            Err(e) => return ToolOutcome::fail(e),
        },
        None => 0,
    };
    let seq_from = match arg_u64(args, "seq_from") {
        Ok(v) => v,
        Err(e) => return ToolOutcome::fail(e),
    };
    let seq_to = match arg_u64(args, "seq_to") {
        Ok(v) => v,
        Err(e) => return ToolOutcome::fail(e),
    };
    let kind_filter = args.get("kind").and_then(Json::as_str);
    if let Some(kind) = kind_filter
        && !matches!(kind, "commit" | "access" | "trap")
    {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            format!("unknown event kind {kind}"),
            "kind must be commit, access, or trap",
        ));
    }
    let (events, warnings) = match load_events(&session) {
        Ok(v) => v,
        Err(error) => return ToolOutcome::fail(error),
    };
    let mut items = Vec::new();
    let mut evidence = Vec::new();
    let mut next_cursor = None;
    for event in events.iter().filter(|e| e.index >= offset) {
        if let Some(from) = seq_from
            && event.seq < from
        {
            continue;
        }
        if let Some(to) = seq_to
            && event.seq > to
        {
            continue;
        }
        if let Some(kind) = kind_filter
            && event.kind != kind
        {
            continue;
        }
        if items.len() == page.limit {
            next_cursor = Some(make_cursor(&session, "events", event.index));
            break;
        }
        if evidence.len() < 4 || items.is_empty() {
            let raw = EvidenceRef::Event { seq: event.seq }.to_json();
            if let Ok(value) = Json::parse(&raw) {
                evidence.push(value);
            }
        }
        items.push(event.value.without_key("schema"));
    }
    let returned = items.len();
    let info = PageInfo {
        returned,
        next_cursor: next_cursor.clone(),
        truncated: next_cursor.is_some(),
        sampled: false,
        total: None,
    };
    let data = Json::object(vec![("items", Json::Array(items))]);
    let label = if cap == trace_view::Capability::RawQuery {
        "raw_query"
    } else {
        "events_query"
    };
    ToolOutcome::ok(
        data.to_json(),
        format!("{label} returned={returned} truncated={}", info.truncated),
    )
    .with_page(&info)
    .with_evidence(session::evidence_array(evidence))
    .with_warnings(warnings)
}

pub(crate) fn event_detail_json(session: &Session, seq: u64) -> Result<Json, TraceError> {
    let (events, _) = load_events(session)?;
    let Some(event) = events.iter().find(|e| e.seq == seq) else {
        return Err(err(
            ErrorCode::NoEvidence,
            format!("no event with seq {seq}"),
            "call simir.trace_summary or simir.events_query for available seq ranges",
        ));
    };
    let render_text = render_event_text(&event.value);
    let data = Json::object(vec![
        ("record", event.value.clone()),
        ("render_text", Json::String(render_text)),
    ]);
    Ok(data)
}

pub(crate) fn event_detail(server: &Server, args: &Json) -> ToolOutcome {
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    let seq = match arg_u64(args, "seq") {
        Ok(Some(seq)) => seq,
        Ok(None) => {
            return ToolOutcome::fail(err(
                ErrorCode::InvalidArgument,
                "event_detail requires seq",
                "call simir.trace_summary or simir.events_query first",
            ));
        }
        Err(error) => return ToolOutcome::fail(error),
    };
    match event_detail_json(&session, seq) {
        Ok(data) => {
            let text = data
                .get("render_text")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string();
            let evidence = Json::parse(&EvidenceRef::Event { seq }.to_json()).unwrap_or(Json::Null);
            ToolOutcome::ok(data.to_json(), text)
                .with_evidence(session::evidence_array(vec![evidence]))
        }
        Err(error) => ToolOutcome::fail(error),
    }
}

fn render_event_text(record: &Json) -> String {
    let seq = record.get("seq").and_then(Json::as_u64).unwrap_or(0);
    let pc = record.get("pc").and_then(Json::as_u64).unwrap_or(0);
    let kind = record
        .get("kind")
        .and_then(Json::as_str)
        .unwrap_or("unknown");
    match kind {
        "commit" => {
            let insn_text = record
                .get("insn_text")
                .and_then(Json::as_str)
                .unwrap_or("?");
            let insn = record.get("insn").and_then(Json::as_str).unwrap_or("?");
            let next_pc = record.get("next_pc").and_then(Json::as_u64).unwrap_or(0);
            let reads = record
                .get("effects")
                .and_then(|e| e.get("reads"))
                .and_then(Json::as_str)
                .unwrap_or("");
            let writes = record
                .get("effects")
                .and_then(|e| e.get("writes"))
                .and_then(Json::as_str)
                .unwrap_or("");
            format!(
                "seq={seq} pc=0x{pc:x} commit \"{insn_text}\" ({insn}) next_pc=0x{next_pc:x} reads=[{reads}] writes=[{writes}]"
            )
        }
        "access" => {
            let access = record.get("access").and_then(Json::as_str).unwrap_or("?");
            let addr = record.get("addr").and_then(Json::as_u64).unwrap_or(0);
            let width = record.get("width").and_then(Json::as_u64).unwrap_or(0);
            let value = record
                .get("value")
                .and_then(Json::as_u64)
                .map(|v| format!("0x{v:x}"))
                .unwrap_or_else(|| "none".into());
            let device = record
                .get("attrs")
                .and_then(|a| a.get("device"))
                .and_then(Json::as_bool)
                .unwrap_or(false);
            format!(
                "seq={seq} pc=0x{pc:x} access={access} addr=0x{addr:x} width={width} value={value} device={device}"
            )
        }
        "trap" => {
            let cause = record.get("cause").and_then(Json::as_u64).unwrap_or(0);
            let tval = record.get("tval").and_then(Json::as_u64).unwrap_or(0);
            let epc = record.get("epc").and_then(Json::as_u64).unwrap_or(0);
            let next_pc = record.get("next_pc").and_then(Json::as_u64).unwrap_or(0);
            format!(
                "seq={seq} pc=0x{pc:x} trap cause={cause} tval=0x{tval:x} epc=0x{epc:x} next_pc=0x{next_pc:x}"
            )
        }
        other => format!("seq={seq} pc=0x{pc:x} {other} {}", record.to_json()),
    }
}

pub(crate) fn render_view(server: &Server, args: &Json) -> ToolOutcome {
    let Some(view) = args.get("view").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "render_view requires view",
            "supported views: session.status, trace.summary, session.log, event.detail",
        ));
    };
    let session = match server.resolve_session(args) {
        Ok(session) => session,
        Err(error) => return ToolOutcome::fail(error),
    };
    let (markdown, evidence) = match view {
        "session.status" => match session::status_json(&session) {
            Ok(status) => {
                let state = status
                    .get("state")
                    .map(Json::to_json)
                    .unwrap_or_else(|| "null".into());
                let progress = status
                    .get("progress")
                    .map(Json::to_json)
                    .unwrap_or_else(|| "null".into());
                let md = format!(
                    "# Session {}\n\n- state: {}\n- progress: {}\n- manifest: simir://session/{}/manifest\n",
                    session.id, state, progress, session.id
                );
                (md, vec![session::manifest_evidence("manifest.json")])
            }
            Err(error) => return ToolOutcome::fail(error),
        },
        "trace.summary" => match summary_json(&session) {
            Ok(summary) => {
                let records = summary.get("records").and_then(Json::as_u64).unwrap_or(0);
                let by_kind = summary
                    .get("by_kind")
                    .map(Json::to_json)
                    .unwrap_or_else(|| "{}".into());
                let md = format!(
                    "# Trace summary\n\n- records: {records}\n- by_kind: {by_kind}\n- session: {}\n",
                    session.id
                );
                (md, vec![session::manifest_evidence("events.jsonl")])
            }
            Err(error) => return ToolOutcome::fail(error),
        },
        "session.log" => {
            let mut log_args = Json::Object(vec![
                ("session".into(), Json::String(session.id.clone())),
                (
                    "limit".into(),
                    Json::Number(
                        args.get("limit")
                            .and_then(Json::as_u64)
                            .unwrap_or(20)
                            .min(100)
                            .to_string(),
                    ),
                ),
            ]);
            if let Some(level) = args.get("level") {
                log_args = match log_args {
                    Json::Object(mut items) => {
                        items.push(("level".into(), level.clone()));
                        Json::Object(items)
                    }
                    other => other,
                };
            }
            let outcome = session::log(server, &log_args);
            if !outcome.ok {
                return outcome;
            }
            let data = Json::parse(&outcome.data_json).unwrap_or(Json::Null);
            let mut md = format!("# Session log: {}\n\n", session.id);
            if let Some(items) = data.get("items").and_then(Json::as_array) {
                for item in items {
                    let level = item.get("level").and_then(Json::as_str).unwrap_or("info");
                    let source = item
                        .get("source")
                        .and_then(Json::as_str)
                        .unwrap_or("session");
                    let message = item
                        .get("message")
                        .and_then(Json::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| item.to_json());
                    md.push_str(&format!("- [{level}] {source}: {message}\n"));
                }
            }
            (md, vec![session::session_log_evidence(None)])
        }
        "event.detail" => {
            let seq = match arg_u64(args, "seq") {
                Ok(Some(seq)) => seq,
                Ok(None) => {
                    return ToolOutcome::fail(err(
                        ErrorCode::InvalidArgument,
                        "view event.detail requires seq",
                        "pass seq from simir.events_query or simir.trace_summary",
                    ));
                }
                Err(error) => return ToolOutcome::fail(error),
            };
            match event_detail_json(&session, seq) {
                Ok(data) => {
                    let text = data
                        .get("render_text")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    let md = format!(
                        "# Event seq={seq}\n\n```text\n{text}\n```\n\n- raw: simir://session/{}/evidence/event/{seq}\n",
                        session.id
                    );
                    let evidence =
                        Json::parse(&EvidenceRef::Event { seq }.to_json()).unwrap_or(Json::Null);
                    (md, vec![evidence])
                }
                Err(error) => return ToolOutcome::fail(error),
            }
        }
        other => {
            return ToolOutcome::fail(err(
                ErrorCode::InvalidArgument,
                format!("unknown view {other}"),
                "supported views: session.status, trace.summary, session.log, event.detail",
            ));
        }
    };
    let truncated = markdown.chars().count() > MAX_RENDER_CHARS;
    let bounded: String = if truncated {
        let mut s: String = markdown.chars().take(MAX_RENDER_CHARS).collect();
        s.push_str("\n[truncated]");
        s
    } else {
        markdown
    };
    let data = Json::object(vec![
        ("view", Json::String(view.into())),
        ("markdown", Json::String(bounded.clone())),
        ("truncated", Json::Bool(truncated)),
    ]);
    ToolOutcome::ok(data.to_json(), bounded).with_evidence(session::evidence_array(evidence))
}

pub(crate) fn view_kind(name: &str) -> Option<ViewKind> {
    match name {
        "status" | "session.status" => Some(ViewKind::Status),
        "timeline" => Some(ViewKind::Timeline),
        "events" => Some(ViewKind::Events),
        "call_stack" => Some(ViewKind::CallStack),
        "thread_lanes" => Some(ViewKind::ThreadLanes),
        "wait_causal" => Some(ViewKind::WaitCausal),
        "state_transitions" => Some(ViewKind::StateTransitions),
        "relationship_graph" => Some(ViewKind::RelationshipGraph),
        "evidence" => Some(ViewKind::Evidence),
        _ => None,
    }
}

pub(crate) fn view_spec_for(
    session_id: Option<&str>,
    name: &str,
    args: &Json,
) -> Result<Json, TraceError> {
    let Some(view) = view_kind(name) else {
        return Err(err(
            ErrorCode::InvalidArgument,
            format!("unknown view kind {name}"),
            "use a ViewKind name such as status, timeline, events, call_stack, thread_lanes, wait_causal, state_transitions, relationship_graph, evidence",
        ));
    };
    let mut params = BTreeMap::new();
    let mut selection = SelectionSpec {
        raw_required: true,
        ..SelectionSpec::default()
    };
    if let Some(session) = session_id {
        params.insert("session".to_string(), session.to_string());
    }
    if let Ok(Some(seq)) = arg_u64(args, "seq") {
        selection.seq = Some(SeqRange {
            from: Some(seq),
            to: Some(seq),
        });
        selection.event_seqs.push(seq);
        params.insert("seq".to_string(), seq.to_string());
    }
    let seq_from = arg_u64(args, "seq_from").ok().flatten();
    let seq_to = arg_u64(args, "seq_to").ok().flatten();
    if seq_from.is_some() || seq_to.is_some() {
        selection.seq = Some(SeqRange {
            from: seq_from,
            to: seq_to,
        });
    }
    if let Some(from) = seq_from {
        params.insert("seq_from".to_string(), from.to_string());
    }
    if let Some(to) = seq_to {
        params.insert("seq_to".to_string(), to.to_string());
    }
    let spec = ViewSpec {
        view,
        title: format!("{} view", view.name().replace('_', " ")),
        selection,
        params,
    };
    Ok(Json::parse(&spec.to_json()).unwrap_or(Json::Null))
}

pub(crate) fn view_spec(server: &Server, args: &Json) -> ToolOutcome {
    let Some(name) = args.get("view").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "view_spec requires view",
            "use a ViewKind name such as status, timeline, events, call_stack, thread_lanes, wait_causal, state_transitions, relationship_graph, evidence",
        ));
    };
    let session_id = server.resolve_session(args).ok().map(|s| s.id);
    match view_spec_for(session_id.as_deref(), name, args) {
        Ok(spec) => ToolOutcome::ok(
            spec.to_json(),
            format!("view_spec {}", view_kind(name).map_or(name, |v| v.name())),
        ),
        Err(error) => ToolOutcome::fail(error),
    }
}
