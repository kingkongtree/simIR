// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Golden contract tests for the local stdio MCP server (`simir mcp`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use trace_view::{CapabilityProfile, TOOL_RESULT_SCHEMA_ID};

use crate::json::Json;
use crate::mcp::Server;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    workspace: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let workspace =
            std::env::temp_dir().join(format!("simir-mcp-test-{}-{id}", std::process::id()));
        let session = workspace.join(".simir/sessions/demo");
        fs::create_dir_all(session.join("artifacts")).unwrap();
        fs::write(
            session.join("manifest.json"),
            r#"{
  "schema": "simir.session/0.1",
  "id": "demo",
  "state": "paused",
  "profile": "user",
  "config": {"board": "virt", "profile": "base", "harts": 1, "max_steps": 1000},
  "progress": {"steps": 5, "traps": 1, "pc": 4096},
  "artifacts": ["timing.txt"]
}"#,
        )
        .unwrap();
        fs::write(
            session.join("session.log.jsonl"),
            "{\"seq\":1,\"level\":\"info\",\"source\":\"session\",\"message\":\"started\"}\n\
             {\"seq\":2,\"level\":\"warn\",\"source\":\"control\",\"message\":\"paused\"}\n\
             {\"seq\":3,\"level\":\"error\",\"source\":\"device\",\"message\":\"uart timeout\"}\n",
        )
        .unwrap();
        fs::write(
            session.join("events.jsonl"),
            "{\"schema\":\"simir.trace.view/0.1\",\"seq\":0,\"pc\":4096,\"domain\":{\"kind\":\"hart\",\"privilege\":\"machine\",\"hart\":0},\"kind\":\"commit\",\"insn\":\"0x13\",\"insn_text\":\"addi x1, x0, 1\",\"next_pc\":4100,\"effects\":{\"reads\":\"\",\"writes\":\"x1=0x1\"},\"regs\":{\"rs1\":0,\"rs2\":0,\"rs3\":0,\"rd\":1}}\n\
             {\"schema\":\"simir.trace.view/0.1\",\"seq\":0,\"pc\":4096,\"domain\":{\"kind\":\"hart\",\"privilege\":\"machine\",\"hart\":0},\"kind\":\"access\",\"access\":\"fetch\",\"addr\":4096,\"width\":4,\"value\":19,\"attrs\":{\"device\":false}}\n\
             {\"schema\":\"simir.trace.view/0.1\",\"seq\":1,\"pc\":4100,\"domain\":{\"kind\":\"hart\",\"privilege\":\"machine\",\"hart\":0},\"kind\":\"commit\",\"insn\":\"0x17\",\"insn_text\":\"auipc x2, 0\",\"next_pc\":4104,\"effects\":{\"reads\":\"\",\"writes\":\"x2=0x1000\"},\"regs\":{\"rs1\":0,\"rs2\":0,\"rs3\":0,\"rd\":2}}\n\
             {\"schema\":\"simir.trace.view/0.1\",\"seq\":2,\"pc\":4104,\"domain\":{\"kind\":\"hart\",\"privilege\":\"machine\",\"hart\":0},\"kind\":\"access\",\"access\":\"load\",\"addr\":8192,\"width\":8,\"value\":42,\"attrs\":{\"device\":true}}\n\
             {\"schema\":\"simir.trace.view/0.1\",\"seq\":5,\"pc\":4108,\"domain\":{\"kind\":\"hart\",\"privilege\":\"machine\",\"hart\":0},\"kind\":\"trap\",\"cause\":2,\"tval\":0,\"epc\":4108,\"next_pc\":8192,\"insn\":null}\n",
        )
        .unwrap();
        fs::write(session.join("artifacts/timing.txt"), "cycles=10\nsteps=5\n").unwrap();
        fs::write(
            session.join("dialect.json"),
            "{\"dialects\":[\"device-ir\",\"platform-ir\"]}",
        )
        .unwrap();
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .expect("repo root")
            .to_path_buf();
        Self { workspace, root }
    }

    fn server(&self, profile: CapabilityProfile) -> Server {
        Server::for_tests(profile, self.workspace.clone(), self.root.clone())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.workspace);
    }
}

fn request(method: &str, id: u64, params: Json) -> Json {
    Json::object(vec![
        ("jsonrpc", Json::String("2.0".into())),
        ("id", Json::Number(id.to_string())),
        ("method", Json::String(method.into())),
        ("params", params),
    ])
}

fn call_tool(server: &Server, id: u64, name: &str, args: Json) -> Json {
    let response = server
        .handle_request(&request(
            "tools/call",
            id,
            Json::object(vec![
                ("name", Json::String(name.into())),
                ("arguments", args),
            ]),
        ))
        .expect("response");
    response.get("result").cloned().expect("result")
}

fn structured(result: &Json) -> Json {
    result
        .get("structuredContent")
        .cloned()
        .expect("structuredContent")
}

fn data(envelope: &Json) -> Json {
    envelope.get("data").cloned().unwrap_or(Json::Null)
}

fn error_code(envelope: &Json) -> String {
    envelope
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

fn tool_names(server: &Server) -> Vec<String> {
    let response = server
        .handle_request(&request("tools/list", 1, Json::Object(Vec::new())))
        .unwrap();
    response
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(Json::as_array)
        .unwrap()
        .iter()
        .filter_map(|t| t.get("name").and_then(Json::as_str).map(str::to_string))
        .collect()
}

#[test]
fn initialize_and_profile_filtered_tool_catalog() {
    let fixture = Fixture::new();
    let user = fixture.server(CapabilityProfile::User);
    let init = user
        .handle_request(&request(
            "initialize",
            1,
            Json::object(vec![("protocolVersion", Json::String("2025-06-18".into()))]),
        ))
        .unwrap();
    let result = init.get("result").unwrap();
    assert_eq!(
        result.get("protocolVersion").and_then(Json::as_str),
        Some("2025-06-18")
    );
    let names = tool_names(&user);
    assert_eq!(names.len(), 23);
    assert!(names.contains(&"simir.capabilities".to_string()));
    assert!(names.contains(&"simir.knowledge_search".to_string()));
    assert!(!names.contains(&"simir.trace_raw_query".to_string()));
    assert!(!names.contains(&"simir.gdb_control".to_string()));
    let response = user
        .handle_request(&request("tools/list", 2, Json::Object(Vec::new())))
        .unwrap();
    let tools = response
        .get("result")
        .unwrap()
        .get("tools")
        .unwrap()
        .as_array()
        .unwrap();
    for tool in tools {
        assert_eq!(
            tool.get("inputSchema")
                .unwrap()
                .get("type")
                .and_then(Json::as_str),
            Some("object")
        );
        assert_eq!(
            tool.get("annotations")
                .unwrap()
                .get("openWorldHint")
                .and_then(Json::as_bool),
            Some(false)
        );
    }
    let developer = fixture.server(CapabilityProfile::Developer);
    let dev_names = tool_names(&developer);
    assert_eq!(dev_names.len(), 25);
    assert!(dev_names.contains(&"simir.trace_raw_query".to_string()));
    assert!(dev_names.contains(&"simir.gdb_control".to_string()));
    assert!(!dev_names.contains(&"simir.repo_search".to_string()));
    let maintainer = fixture.server(CapabilityProfile::Maintainer);
    let maintainer_names = tool_names(&maintainer);
    assert_eq!(maintainer_names.len(), 32);
    for internal in [
        "simir.repo_search",
        "simir.repo_read",
        "simir.design_context",
        "simir.change_impact",
        "simir.lower_inspect",
        "simir.test_map",
        "simir.oracle_inspect",
    ] {
        assert!(maintainer_names.contains(&internal.to_string()));
    }
}

#[test]
fn capabilities_bounds_profile_and_action_gating() {
    let fixture = Fixture::new();
    let developer = fixture.server(CapabilityProfile::Developer);
    let result = call_tool(
        &developer,
        1,
        "simir.capabilities",
        Json::Object(Vec::new()),
    );
    let envelope = structured(&result);
    assert_eq!(
        envelope.get("schema").and_then(Json::as_str),
        Some(TOOL_RESULT_SCHEMA_ID)
    );
    assert_eq!(envelope.get("ok").and_then(Json::as_bool), Some(true));
    let payload = data(&envelope);
    assert_eq!(
        payload.get("tools").and_then(Json::as_array).unwrap().len(),
        25
    );
    assert_eq!(
        payload
            .get("allowed_actions")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        10
    );
    assert_eq!(
        payload
            .get("bounds")
            .unwrap()
            .get("max_page_rows")
            .and_then(Json::as_u64),
        Some(4096)
    );
    assert_eq!(
        payload
            .get("bounds")
            .unwrap()
            .get("default_page_rows")
            .and_then(Json::as_u64),
        Some(256)
    );
    let user = fixture.server(CapabilityProfile::User);
    let denied = structured(&call_tool(
        &user,
        2,
        "simir.gdb_control",
        Json::object(vec![("action", Json::String("status".into()))]),
    ));
    assert_eq!(denied.get("ok").and_then(Json::as_bool), Some(false));
    assert_eq!(error_code(&denied), "not_allowed");
    let action_denied = structured(&call_tool(
        &user,
        3,
        "simir.session_control",
        Json::object(vec![("action", Json::String("gdb_attach".into()))]),
    ));
    assert_eq!(error_code(&action_denied), "not_allowed");
    let dev_control = structured(&call_tool(
        &developer,
        4,
        "simir.session_control",
        Json::object(vec![("action", Json::String("gdb_attach".into()))]),
    ));
    assert_eq!(error_code(&dev_control), "unavailable");
    let bad_action = structured(&call_tool(
        &user,
        5,
        "simir.session_control",
        Json::object(vec![("action", Json::String("bogus".into()))]),
    ));
    assert_eq!(error_code(&bad_action), "invalid_argument");
}

#[test]
fn session_status_log_pagination_and_resources() {
    let fixture = Fixture::new();
    let user = fixture.server(CapabilityProfile::User);
    let status = structured(&call_tool(
        &user,
        1,
        "simir.session_status",
        Json::Object(Vec::new()),
    ));
    assert_eq!(status.get("ok").and_then(Json::as_bool), Some(true));
    let payload = data(&status);
    assert_eq!(payload.get("session").and_then(Json::as_str), Some("demo"));
    assert_eq!(payload.get("state").and_then(Json::as_str), Some("paused"));
    assert_eq!(
        payload.get("artifact_count").and_then(Json::as_u64),
        Some(1)
    );
    assert!(
        !status
            .get("evidence")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty()
    );

    let page1 = structured(&call_tool(
        &user,
        2,
        "simir.session_log",
        Json::object(vec![("limit", Json::Number("2".into()))]),
    ));
    let p1 = data(&page1);
    assert_eq!(p1.get("items").and_then(Json::as_array).unwrap().len(), 2);
    let next = page1
        .get("page")
        .unwrap()
        .get("next_cursor")
        .and_then(Json::as_str)
        .unwrap()
        .to_string();
    assert!(
        page1
            .get("page")
            .unwrap()
            .get("truncated")
            .and_then(Json::as_bool)
            .unwrap()
    );
    let page2 = structured(&call_tool(
        &user,
        3,
        "simir.session_log",
        Json::object(vec![
            ("limit", Json::Number("2".into())),
            ("cursor", Json::String(next)),
        ]),
    ));
    assert_eq!(
        data(&page2)
            .get("items")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        1
    );
    let bad_cursor = structured(&call_tool(
        &user,
        4,
        "simir.session_log",
        Json::object(vec![("cursor", Json::String("vdeadbeef:log:0".into()))]),
    ));
    assert_eq!(error_code(&bad_cursor), "stale_cursor");
    let warn = structured(&call_tool(
        &user,
        5,
        "simir.session_log",
        Json::object(vec![("level", Json::String("warn".into()))]),
    ));
    let warn_data = data(&warn);
    let warn_items = warn_data.get("items").and_then(Json::as_array).unwrap();
    assert_eq!(warn_items.len(), 1);
    assert_eq!(
        warn_items[0].get("source").and_then(Json::as_str),
        Some("control")
    );

    let resource = user
        .handle_request(&request(
            "resources/read",
            6,
            Json::object(vec![(
                "uri",
                Json::String("simir://session/demo/status".into()),
            )]),
        ))
        .unwrap();
    let text = resource
        .get("result")
        .and_then(|r| r.get("contents"))
        .and_then(Json::as_array)
        .unwrap()[0]
        .get("text")
        .and_then(Json::as_str)
        .unwrap();
    let parsed = Json::parse(text).unwrap();
    assert_eq!(parsed.get("session").and_then(Json::as_str), Some("demo"));
    let templates = user
        .handle_request(&request(
            "resources/templates/list",
            7,
            Json::Object(Vec::new()),
        ))
        .unwrap();
    assert_eq!(
        templates
            .get("result")
            .and_then(|r| r.get("resourceTemplates"))
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        6
    );
    let view_resource = user
        .handle_request(&request(
            "resources/read",
            8,
            Json::object(vec![(
                "uri",
                Json::String("simir://session/demo/views/timeline".into()),
            )]),
        ))
        .unwrap();
    let view_text = view_resource
        .get("result")
        .and_then(|r| r.get("contents"))
        .and_then(Json::as_array)
        .unwrap()[0]
        .get("text")
        .and_then(Json::as_str)
        .unwrap();
    let view_spec = Json::parse(view_text).unwrap();
    assert_eq!(
        view_spec.get("view").and_then(Json::as_str),
        Some("timeline")
    );
    assert_eq!(
        view_spec
            .get("selection")
            .and_then(|s| s.get("raw_required"))
            .and_then(Json::as_bool),
        Some(true)
    );
}

#[test]
fn artifacts_trace_query_detail_render_and_raw_profile() {
    let fixture = Fixture::new();
    let user = fixture.server(CapabilityProfile::User);
    let summary = structured(&call_tool(
        &user,
        1,
        "simir.trace_summary",
        Json::Object(Vec::new()),
    ));
    assert_eq!(summary.get("ok").and_then(Json::as_bool), Some(true));
    let payload = data(&summary);
    assert_eq!(payload.get("records").and_then(Json::as_u64), Some(5));
    assert_eq!(payload.get("seq_min").and_then(Json::as_u64), Some(0));
    assert_eq!(payload.get("seq_max").and_then(Json::as_u64), Some(5));
    assert_eq!(
        payload
            .get("by_kind")
            .unwrap()
            .get("commit")
            .and_then(Json::as_u64),
        Some(2)
    );

    let first = structured(&call_tool(
        &user,
        2,
        "simir.events_query",
        Json::object(vec![
            ("kind", Json::String("commit".into())),
            ("limit", Json::Number("1".into())),
        ]),
    ));
    let first_data = data(&first);
    let items = first_data.get("items").and_then(Json::as_array).unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].get("schema").is_none());
    assert_eq!(items[0].get("kind").and_then(Json::as_str), Some("commit"));
    let next = first
        .get("page")
        .unwrap()
        .get("next_cursor")
        .and_then(Json::as_str)
        .unwrap()
        .to_string();
    let second = structured(&call_tool(
        &user,
        3,
        "simir.events_query",
        Json::object(vec![
            ("kind", Json::String("commit".into())),
            ("limit", Json::Number("1".into())),
            ("cursor", Json::String(next)),
        ]),
    ));
    let second_data = data(&second);
    let second_items = second_data.get("items").and_then(Json::as_array).unwrap();
    assert_eq!(second_items.len(), 1);
    assert_eq!(second_items[0].get("seq").and_then(Json::as_u64), Some(1));

    let detail = structured(&call_tool(
        &user,
        4,
        "simir.event_detail",
        Json::object(vec![("seq", Json::Number("2".into()))]),
    ));
    assert_eq!(detail.get("ok").and_then(Json::as_bool), Some(true));
    let detail_data = data(&detail);
    let render_text = detail_data
        .get("render_text")
        .and_then(Json::as_str)
        .unwrap();
    assert!(render_text.contains("access=load"));
    assert!(render_text.contains("device=true"));
    let missing = structured(&call_tool(
        &user,
        5,
        "simir.event_detail",
        Json::object(vec![("seq", Json::Number("99".into()))]),
    ));
    assert_eq!(error_code(&missing), "no_evidence");
    assert!(missing.get("error").unwrap().get("hint").is_some());

    let raw_denied = structured(&call_tool(
        &user,
        6,
        "simir.trace_raw_query",
        Json::object(vec![("limit", Json::Number("1".into()))]),
    ));
    assert_eq!(error_code(&raw_denied), "not_allowed");
    let developer = fixture.server(CapabilityProfile::Developer);
    let raw_ok = structured(&call_tool(
        &developer,
        7,
        "simir.trace_raw_query",
        Json::object(vec![("kind", Json::String("trap".into()))]),
    ));
    assert_eq!(raw_ok.get("ok").and_then(Json::as_bool), Some(true));

    let rendered = structured(&call_tool(
        &user,
        8,
        "simir.render_view",
        Json::object(vec![("view", Json::String("session.status".into()))]),
    ));
    assert!(
        data(&rendered)
            .get("markdown")
            .and_then(Json::as_str)
            .unwrap()
            .contains("state: \"paused\"")
    );
    let event_view = structured(&call_tool(
        &user,
        9,
        "simir.render_view",
        Json::object(vec![
            ("view", Json::String("event.detail".into())),
            ("seq", Json::Number("5".into())),
        ]),
    ));
    assert!(
        data(&event_view)
            .get("markdown")
            .and_then(Json::as_str)
            .unwrap()
            .contains("trap cause=2")
    );
    let bad_view = structured(&call_tool(
        &user,
        10,
        "simir.render_view",
        Json::object(vec![("view", Json::String("nope".into()))]),
    ));
    assert_eq!(error_code(&bad_view), "invalid_argument");
    let spec = structured(&call_tool(
        &user,
        11,
        "simir.view_spec",
        Json::object(vec![
            ("view", Json::String("events".into())),
            ("seq", Json::Number("5".into())),
        ]),
    ));
    assert_eq!(
        data(&spec).get("view").and_then(Json::as_str),
        Some("events")
    );
    assert_eq!(
        data(&spec)
            .get("selection")
            .unwrap()
            .get("raw_required")
            .and_then(Json::as_bool),
        Some(true)
    );

    let artifacts = structured(&call_tool(
        &user,
        12,
        "simir.artifacts_list",
        Json::Object(Vec::new()),
    ));
    assert!(
        !data(&artifacts)
            .get("items")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty()
    );
    let artifact = structured(&call_tool(
        &user,
        13,
        "simir.artifact_read",
        Json::object(vec![
            ("name", Json::String("timing.txt".into())),
            ("limit", Json::Number("6".into())),
        ]),
    ));
    assert_eq!(
        data(&artifact).get("text").and_then(Json::as_str),
        Some("cycles")
    );
    assert_eq!(
        data(&artifact).get("truncated").and_then(Json::as_bool),
        Some(true)
    );
    let traversal = structured(&call_tool(
        &user,
        14,
        "simir.artifact_read",
        Json::object(vec![("name", Json::String("../manifest.json".into()))]),
    ));
    assert_eq!(error_code(&traversal), "not_allowed");
    let dialect = structured(&call_tool(
        &user,
        15,
        "simir.dialect_snapshot",
        Json::Object(Vec::new()),
    ));
    assert_eq!(
        data(&dialect)
            .get("dialects")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        2
    );

    let resource = user
        .handle_request(&request(
            "resources/read",
            16,
            Json::object(vec![(
                "uri",
                Json::String("simir://session/demo/evidence/event/2".into()),
            )]),
        ))
        .unwrap();
    let body = resource
        .get("result")
        .and_then(|r| r.get("contents"))
        .and_then(Json::as_array)
        .unwrap()[0]
        .get("text")
        .and_then(Json::as_str)
        .unwrap();
    assert!(Json::parse(body).unwrap().get("render_text").is_some());
}

#[test]
fn config_schema_validate_and_protocol_errors() {
    let fixture = Fixture::new();
    let user = fixture.server(CapabilityProfile::User);
    let schema = structured(&call_tool(
        &user,
        1,
        "simir.config_schema",
        Json::Object(Vec::new()),
    ));
    let payload = data(&schema);
    assert_eq!(
        payload
            .get("fields")
            .unwrap()
            .get("board")
            .unwrap()
            .get("enum")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        17
    );
    let ok = structured(&call_tool(
        &user,
        2,
        "simir.config_validate",
        Json::object(vec![(
            "text",
            Json::String("board=virt\nprofile=base\nharts=2\n".into()),
        )]),
    ));
    assert_eq!(data(&ok).get("valid").and_then(Json::as_bool), Some(true));
    assert_eq!(data(&ok).get("board").and_then(Json::as_str), Some("virt"));
    let bad = structured(&call_tool(
        &user,
        3,
        "simir.config_validate",
        Json::object(vec![("text", Json::String("board=nope\n".into()))]),
    ));
    assert_eq!(error_code(&bad), "invalid_argument");
    assert!(bad.get("error").unwrap().get("hint").is_some());

    let parse_err = Json::parse(&user.handle_line("{bad json").unwrap()).unwrap();
    assert_eq!(
        parse_err
            .get("error")
            .unwrap()
            .get("code")
            .map(Json::to_json)
            .as_deref(),
        Some("-32700")
    );
    let unknown = Json::parse(
        &user
            .handle_line(
                &Json::object(vec![
                    ("jsonrpc", Json::String("2.0".into())),
                    ("id", Json::Number("9".into())),
                    ("method", Json::String("nope".into())),
                ])
                .to_json(),
            )
            .unwrap(),
    )
    .unwrap();
    assert!(unknown.get("error").is_some());
    assert!(
        user.handle_line(
            &Json::object(vec![
                ("jsonrpc", Json::String("2.0".into())),
                ("method", Json::String("notifications/initialized".into()))
            ])
            .to_json()
        )
        .is_none()
    );
    let unknown_tool = structured(&call_tool(
        &user,
        10,
        "simir.nope",
        Json::Object(Vec::new()),
    ));
    assert_eq!(error_code(&unknown_tool), "invalid_argument");
}

#[test]
fn knowledge_recipes_external_get_and_version_pin() {
    let fixture = Fixture::new();
    // Use the real repository root for knowledge/recipe registries.
    let server = Server::for_tests(
        CapabilityProfile::User,
        fixture.workspace.clone(),
        fixture.root.clone(),
    );
    let recipes = structured(&call_tool(
        &server,
        1,
        "simir.recipes_list",
        Json::Object(Vec::new()),
    ));
    assert_eq!(recipes.get("ok").and_then(Json::as_bool), Some(true));
    let recipes_data = data(&recipes);
    let items = recipes_data.get("items").and_then(Json::as_array).unwrap();
    assert!(items.len() >= 4);
    let recipe = structured(&call_tool(
        &server,
        2,
        "simir.recipe_get",
        Json::object(vec![("id", Json::String("add-guest-test".into()))]),
    ));
    assert_eq!(
        data(&recipe)
            .get("recipe")
            .unwrap()
            .get("id")
            .and_then(Json::as_str),
        Some("add-guest-test")
    );
    let missing = structured(&call_tool(
        &server,
        3,
        "simir.recipe_get",
        Json::object(vec![("id", Json::String("nope".into()))]),
    ));
    assert_eq!(error_code(&missing), "no_evidence");

    let external = structured(&call_tool(
        &server,
        4,
        "simir.knowledge_search",
        Json::object(vec![
            ("query", Json::String("QEMU oracle".into())),
            ("scope", Json::String("external_pinned".into())),
        ]),
    ));
    let external_data = data(&external);
    let ext_items = external_data.get("items").and_then(Json::as_array).unwrap();
    assert!(!ext_items.is_empty());
    let citation = ext_items[0].get("citation").unwrap();
    assert_eq!(
        citation.get("source").and_then(Json::as_str),
        Some("external_pinned")
    );
    assert!(citation.get("version").and_then(Json::as_str).is_some());
    assert!(citation.get("license").and_then(Json::as_str).is_some());

    let recipe_search = structured(&call_tool(
        &server,
        5,
        "simir.knowledge_search",
        Json::object(vec![
            ("query", Json::String("board device".into())),
            ("scope", Json::String("recipes".into())),
        ]),
    ));
    assert!(
        !data(&recipe_search)
            .get("items")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty()
    );
    let mismatch = structured(&call_tool(
        &server,
        6,
        "simir.knowledge_search",
        Json::object(vec![
            ("query", Json::String("MCP".into())),
            ("version_pin", Json::String("99.0.0".into())),
        ]),
    ));
    assert_eq!(error_code(&mismatch), "version_mismatch");

    let got = structured(&call_tool(
        &server,
        7,
        "simir.knowledge_get",
        Json::object(vec![
            ("locator", Json::String("docs/dev/interfaces.md".into())),
            ("anchor", Json::String("4-6-mcp-client-boundary".into())),
        ]),
    ));
    assert_eq!(got.get("ok").and_then(Json::as_bool), Some(true));
    assert!(
        data(&got)
            .get("text")
            .and_then(Json::as_str)
            .unwrap()
            .contains("MCP")
    );
    let missing_anchor = structured(&call_tool(
        &server,
        8,
        "simir.knowledge_get",
        Json::object(vec![
            ("locator", Json::String("docs/dev/interfaces.md".into())),
            ("anchor", Json::String("no-such-anchor".into())),
        ]),
    ));
    assert_eq!(error_code(&missing_anchor), "no_evidence");
    let escape = structured(&call_tool(
        &server,
        9,
        "simir.knowledge_get",
        Json::object(vec![("locator", Json::String("../etc/passwd".into()))]),
    ));
    assert_eq!(error_code(&escape), "not_allowed");
}

#[test]
fn workflow_prompts_and_typed_fallback() {
    let fixture = Fixture::new();
    let user = fixture.server(CapabilityProfile::User);
    let list = user
        .handle_request(&request("prompts/list", 1, Json::Object(Vec::new())))
        .unwrap();
    let prompts = list
        .get("result")
        .and_then(|r| r.get("prompts"))
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(prompts.len(), 3);
    let names: Vec<&str> = prompts
        .iter()
        .filter_map(|p| p.get("name").and_then(Json::as_str))
        .collect();
    for required in ["diagnose_failure", "inspect_trace", "tune_profile"] {
        assert!(names.contains(&required));
    }
    let got = user
        .handle_request(&request(
            "prompts/get",
            2,
            Json::object(vec![
                ("name", Json::String("diagnose_failure".into())),
                (
                    "arguments",
                    Json::object(vec![("symptom", Json::String("trap at boot".into()))]),
                ),
            ]),
        ))
        .unwrap();
    let text = got
        .get("result")
        .and_then(|r| r.get("messages"))
        .and_then(Json::as_array)
        .unwrap()[0]
        .get("content")
        .and_then(|c| c.get("text"))
        .and_then(Json::as_str)
        .unwrap();
    assert!(text.contains("simir.session_status"));
    assert!(text.contains("typed"));
    let with_session = user
        .handle_request(&request(
            "prompts/get",
            3,
            Json::object(vec![
                ("name", Json::String("inspect_trace".into())),
                (
                    "arguments",
                    Json::object(vec![("session", Json::String("demo".into()))]),
                ),
            ]),
        ))
        .unwrap();
    let text2 = with_session
        .get("result")
        .and_then(|r| r.get("messages"))
        .and_then(Json::as_array)
        .unwrap()[0]
        .get("content")
        .and_then(|c| c.get("text"))
        .and_then(Json::as_str)
        .unwrap();
    assert!(text2.contains("Target session: demo"));
    assert!(with_session.get("error").is_none());
    let unknown = user
        .handle_request(&request(
            "prompts/get",
            4,
            Json::object(vec![("name", Json::String("nope".into()))]),
        ))
        .unwrap();
    assert!(unknown.get("error").is_some());
}

#[test]
fn maintainer_internal_tools_are_gated_and_bounded() {
    let fixture = Fixture::new();
    let developer = fixture.server(CapabilityProfile::Developer);
    let denied = structured(&call_tool(
        &developer,
        1,
        "simir.repo_read",
        Json::object(vec![("path", Json::String("README.md".into()))]),
    ));
    assert_eq!(error_code(&denied), "not_allowed");
    let maintainer = fixture.server(CapabilityProfile::Maintainer);
    let caps = structured(&call_tool(
        &maintainer,
        2,
        "simir.capabilities",
        Json::Object(Vec::new()),
    ));
    assert_eq!(
        data(&caps)
            .get("tools")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        32
    );
    assert_eq!(
        data(&caps).get("profile").and_then(Json::as_str),
        Some("maintainer")
    );

    let found = structured(&call_tool(
        &maintainer,
        3,
        "simir.repo_search",
        Json::object(vec![
            ("query", Json::String("typed trace".into())),
            ("kind", Json::String("doc".into())),
            ("limit", Json::Number("3".into())),
        ]),
    ));
    assert_eq!(found.get("ok").and_then(Json::as_bool), Some(true));
    let found_data = data(&found);
    let found_items = found_data.get("items").and_then(Json::as_array).unwrap();
    assert!(!found_items.is_empty());
    assert!(found_items.len() <= 3);
    assert!(found_items[0].get("line").and_then(Json::as_u64).unwrap() >= 1);

    let read = structured(&call_tool(
        &maintainer,
        4,
        "simir.repo_read",
        Json::object(vec![
            ("path", Json::String("README.md".into())),
            ("start_line", Json::Number("1".into())),
            ("end_line", Json::Number("3".into())),
        ]),
    ));
    assert_eq!(read.get("ok").and_then(Json::as_bool), Some(true));
    assert_eq!(
        data(&read)
            .get("lines")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        3
    );
    assert!(data(&read).get("checksum").and_then(Json::as_str).is_some());
    let escape = structured(&call_tool(
        &maintainer,
        5,
        "simir.repo_read",
        Json::object(vec![("path", Json::String("../etc/passwd".into()))]),
    ));
    assert_eq!(error_code(&escape), "not_allowed");
    let missing = structured(&call_tool(
        &maintainer,
        6,
        "simir.repo_read",
        Json::object(vec![("path", Json::String("no/such/file.rs".into()))]),
    ));
    assert_eq!(error_code(&missing), "no_evidence");

    let design = structured(&call_tool(
        &maintainer,
        7,
        "simir.design_context",
        Json::object(vec![
            ("query", Json::String("MCP result envelope".into())),
            ("limit", Json::Number("2".into())),
        ]),
    ));
    assert_eq!(design.get("ok").and_then(Json::as_bool), Some(true));
    let design_data = data(&design);
    assert!(design_data.get("docs").and_then(Json::as_array).is_some());
    assert!(
        !design_data
            .get("next_tools")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty()
    );

    let impact = structured(&call_tool(
        &maintainer,
        8,
        "simir.change_impact",
        Json::object(vec![("query", Json::String("MCP".into()))]),
    ));
    assert_eq!(impact.get("ok").and_then(Json::as_bool), Some(true));
    assert!(
        !data(&impact)
            .get("gates")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty()
    );

    let tests = structured(&call_tool(
        &maintainer,
        9,
        "simir.test_map",
        Json::object(vec![
            ("query", Json::String("mcp".into())),
            ("limit", Json::Number("3".into())),
        ]),
    ));
    assert_eq!(tests.get("ok").and_then(Json::as_bool), Some(true));
    assert!(
        !data(&tests)
            .get("items")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty()
    );

    let oracle = structured(&call_tool(
        &maintainer,
        10,
        "simir.oracle_inspect",
        Json::object(vec![("id", Json::String("qemu".into()))]),
    ));
    assert_eq!(oracle.get("ok").and_then(Json::as_bool), Some(true));
    let oracle_data = data(&oracle);
    let oracle_items = oracle_data.get("items").and_then(Json::as_array).unwrap();
    assert_eq!(oracle_items.len(), 1);
    assert_eq!(
        oracle_items[0]
            .get("version")
            .and_then(Json::as_str)
            .map(|v| v.contains("11.2.0")),
        Some(true)
    );
    assert_eq!(
        oracle_items[0].get("license").and_then(Json::as_str),
        Some("GPL-2.0-only")
    );

    let lower = structured(&call_tool(
        &maintainer,
        11,
        "simir.lower_inspect",
        Json::object(vec![("session", Json::String("demo".into()))]),
    ));
    assert_eq!(lower.get("ok").and_then(Json::as_bool), Some(true));
    assert_eq!(
        data(&lower)
            .get("snapshot")
            .unwrap()
            .get("dialects")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        2
    );

    let gdb = structured(&call_tool(
        &maintainer,
        12,
        "simir.session_control",
        Json::object(vec![("action", Json::String("gdb_attach".into()))]),
    ));
    assert_eq!(error_code(&gdb), "unavailable");
}
