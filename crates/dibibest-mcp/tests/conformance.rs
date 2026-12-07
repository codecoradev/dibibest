//! MCP protocol conformance: drives the real binary over stdio.

use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

/// Send newline-delimited requests, return one parsed reply per line.
fn session(reqs: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dibibest-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn dibibest-mcp");
    let mut stdin = child.stdin.take().unwrap();
    for r in reqs {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin); // EOF ends the server loop
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("reply is JSON"))
        .collect()
}

fn call(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn one(method: &str, params: Value) -> Value {
    session(&[call(1, method, params)]).remove(0)
}

#[test]
fn initialize_handshake() {
    let r = one("initialize", json!({}));
    assert_eq!(r["jsonrpc"], "2.0");
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r["result"]["serverInfo"]["name"], "dibibest");
    assert_eq!(
        r["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(r["result"]["capabilities"]["tools"].is_object());
}

#[test]
fn ping_with_id_returns_empty_result() {
    let r = one("ping", json!({}));
    assert_eq!(r["jsonrpc"], "2.0");
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"], json!({}));
    assert!(r.get("error").is_none(), "ping must not error (-32601)");
}

#[test]
fn ping_notification_gets_no_reply() {
    let replies = session(&[
        json!({ "jsonrpc": "2.0", "method": "ping" }),
        call(2, "tools/list", json!({})),
    ]);
    assert_eq!(replies.len(), 1, "ping notification must produce no reply");
    assert_eq!(replies[0]["id"], 2);
}

#[test]
fn initialize_echoes_each_supported_protocol_version() {
    for requested in ["2025-11-25", "2025-06-18", "2025-03-26"] {
        let r = one("initialize", json!({ "protocolVersion": requested }));
        assert_eq!(
            r["result"]["protocolVersion"], requested,
            "supported version must be echoed"
        );
    }
}

#[test]
fn initialize_falls_back_to_2025_06_18_for_unknown_or_absent_version() {
    for requested in ["1999-01-01", "", "not-a-date", "{}", "42"] {
        let r = one("initialize", json!({ "protocolVersion": requested }));
        assert_eq!(
            r["result"]["protocolVersion"], "2025-06-18",
            "unknown version ({requested}) must fall back"
        );
    }
    let r = one("initialize", json!({}));
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
}

#[test]
fn tools_list_shape() {
    let r = one("tools/list", json!({}));
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["convert_schema", "render_diagram", "list_formats"]);
    for t in tools {
        assert!(t["description"].is_string());
        assert_eq!(t["inputSchema"]["type"], "object");
        assert!(t["inputSchema"]["properties"].is_object());
    }
    assert_eq!(
        tools[0]["inputSchema"]["required"],
        json!(["source", "to"]),
        "convert_schema requires source + to"
    );
}

#[test]
fn convert_schema_happy_path() {
    let r = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": "Table a { id integer [pk] }", "to": "sql" } }),
    );
    let res = &r["result"];
    assert_eq!(res["isError"], false);
    assert_eq!(res["content"][0]["type"], "text");
    let text = res["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("CREATE TABLE"), "{text}");
    assert!(text.contains("round-trip: lossless"), "{text}");
    assert!(res["structuredContent"]["fidelity"].is_object());
}

#[test]
fn convert_schema_error_is_tool_error_with_code() {
    let r = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": "Table a {\n id int", "from": "dbml", "to": "sql" } }),
    );
    assert!(r.get("error").is_none(), "tool failures are not RPC errors");
    assert_eq!(r["result"]["isError"], true);
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("error[unclosed-block]"), "{text}");
}

#[test]
fn unknown_tool_is_tool_error() {
    let r = one("tools/call", json!({ "name": "nope", "arguments": {} }));
    assert_eq!(r["result"]["isError"], true);
}

#[test]
fn unknown_method_is_jsonrpc_error() {
    let r = one("does/not/exist", json!({}));
    assert!(r.get("result").is_none());
    assert_eq!(r["id"], 1);
    assert_eq!(r["error"]["code"], -32601);
    assert!(r["error"]["message"].is_string());
}

#[test]
fn malformed_json_is_parse_error_and_server_survives() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dibibest-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{{not json").unwrap();
    writeln!(stdin, "{}", call(7, "tools/list", json!({}))).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["error"]["code"], -32700);
    assert_eq!(lines[0]["id"], Value::Null);
    assert_eq!(lines[1]["id"], 7);
}

#[test]
fn notifications_get_no_reply() {
    let replies = session(&[
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        call(2, "tools/list", json!({})),
    ]);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["id"], 2);
}

#[test]
fn render_diagram_returns_svg() {
    let r = one(
        "tools/call",
        json!({"name": "render_diagram", "arguments": {
            "source": "Table a {\n  id integer [pk]\n}\nTable b {\n  a_id integer\n}\nRef: b.a_id > a.id\n",
            "theme": "light"
        }}),
    );
    let res = &r["result"];
    assert_eq!(res["isError"], false);
    let svg = res["content"][0]["text"].as_str().unwrap();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(svg.contains(">a_id<") && svg.contains("marker-end"));
    assert_eq!(res["structuredContent"]["svg"], svg);
    assert!(res["structuredContent"]["width"].as_u64().unwrap() > 0);
}

#[test]
fn render_diagram_errors_are_tool_errors() {
    for args in [
        json!({"source": "hello"}),
        json!({"source": "Table a { id int }", "theme": "pink"}),
    ] {
        let r = one(
            "tools/call",
            json!({"name": "render_diagram", "arguments": args}),
        );
        assert_eq!(r["result"]["isError"], true, "{args}");
    }
}

#[test]
fn initialize_declares_resources_and_prompts_capabilities() {
    let r = one("initialize", json!({}));
    assert_eq!(
        r["result"]["capabilities"]["resources"],
        json!({ "list": {} })
    );
    assert_eq!(
        r["result"]["capabilities"]["prompts"],
        json!({ "list": {} })
    );
}

#[test]
fn resources_list_returns_static_catalog() {
    let r = one("resources/list", json!({}));
    let resources = r["result"]["resources"].as_array().unwrap();
    let uris: Vec<_> = resources
        .iter()
        .map(|x| x["uri"].as_str().unwrap())
        .collect();
    assert_eq!(
        uris,
        [
            "dibibest://docs/dbml-gaps",
            "dibibest://docs/sql-dialects",
            "dibibest://docs/erdjson-schema",
            "dibibest://samples/dbml",
            "dibibest://samples/sql",
            "dibibest://samples/prisma",
            "dibibest://samples/erdjson",
        ]
    );
    for res in resources {
        assert!(res["name"].is_string());
        assert!(res["description"].is_string());
        assert!(res["mimeType"].is_string());
    }
}

#[test]
fn resources_read_returns_every_listed_uri_with_content() {
    let list = one("resources/list", json!({}));
    let uris: Vec<String> = list["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["uri"].as_str().unwrap().to_string())
        .collect();
    for uri in uris {
        let r = one("resources/read", json!({ "uri": uri }));
        let contents = &r["result"]["contents"];
        let entry = contents.as_array().unwrap();
        assert_eq!(entry.len(), 1, "{uri}");
        assert_eq!(entry[0]["uri"], uri.as_str(), "{uri}");
        let text = entry[0]["text"].as_str().unwrap_or("");
        assert!(!text.is_empty(), "non-empty text for {uri}");
        assert!(entry[0]["mimeType"].is_string(), "{uri}");
    }
}

#[test]
fn resources_read_mime_types_match_content_kind() {
    for (uri, mime) in [
        ("dibibest://docs/dbml-gaps", "text/markdown"),
        ("dibibest://docs/sql-dialects", "text/markdown"),
        ("dibibest://docs/erdjson-schema", "text/markdown"),
        ("dibibest://samples/dbml", "text/plain"),
        ("dibibest://samples/sql", "text/plain"),
        ("dibibest://samples/prisma", "text/plain"),
        ("dibibest://samples/erdjson", "application/json"),
    ] {
        let r = one("resources/read", json!({ "uri": uri }));
        assert_eq!(r["result"]["contents"][0]["mimeType"], mime, "{uri}");
    }
    let sample: Value = serde_json::from_str(&sample_text("dibibest://samples/erdjson")).unwrap();
    assert_eq!(sample["version"], 1);
    assert!(sample["nodes"].is_array() && sample["edges"].is_array());
}

fn sample_text(uri: &str) -> String {
    let r = one("resources/read", json!({ "uri": uri }));
    r["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn resources_read_unknown_uri_is_invalid_params_and_server_survives() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dibibest-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        call(1, "resources/read", json!({ "uri": "dibibest://nope" }))
    )
    .unwrap();
    writeln!(stdin, "{}", call(2, "tools/list", json!({}))).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["error"]["code"], -32602);
    assert!(lines[0]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("dibibest://nope"));
    assert_eq!(lines[1]["id"], 2, "server survives the error");
}

#[test]
fn prompts_list_matches_spec_shape() {
    let r = one("prompts/list", json!({}));
    let prompts = r["result"]["prompts"].as_array().unwrap();
    let names: Vec<_> = prompts
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "convert-with-fidelity",
            "document-schema",
            "choose-target-format"
        ]
    );
    for p in prompts {
        assert!(p["description"].is_string());
        for arg in p["arguments"].as_array().unwrap() {
            assert!(arg["name"].is_string());
            assert_eq!(arg["required"], true, "all template args are required");
        }
    }
    let convert = &prompts[0];
    let arg_names: Vec<_> = convert["arguments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert_eq!(arg_names, ["source", "to"]);
}

#[test]
fn prompts_get_interpolates_arguments_into_user_message() {
    let r = one(
        "prompts/get",
        json!({ "name": "convert-with-fidelity",
                "arguments": { "source": "Table a { id int [pk] }", "to": "sql" } }),
    );
    let messages = r["result"]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"]["type"], "text");
    let text = messages[0]["content"]["text"].as_str().unwrap();
    assert!(text.contains("Table a { id int [pk] }"), "{text}");
    assert!(text.contains("sql"), "{text}");
    assert!(
        !text.contains("{source}"),
        "placeholder must be replaced: {text}"
    );
    assert!(!text.contains("{to}"), "{text}");
}

#[test]
fn prompts_get_missing_arguments_leave_empty_spots() {
    let r = one(
        "prompts/get",
        json!({ "name": "convert-with-fidelity", "arguments": { "source": "Table a { id int [pk] }" } }),
    );
    let text = r["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("Table a { id int [pk] }"), "{text}");
}

#[test]
fn prompts_get_source_containing_placeholder_text_is_not_resubstituted() {
    // A source value containing `{to}` must survive verbatim: substitution is
    // single-pass, values are never rescanned as placeholders.
    let r = one(
        "prompts/get",
        json!({ "name": "convert-with-fidelity",
                "arguments": { "source": "Note: 'see {to} docs'", "to": "sql" } }),
    );
    let text = r["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("see {to} docs"), "{text}");
    assert!(!text.contains("see sql docs"), "{text}");
}

#[test]
fn prompts_get_unknown_name_is_invalid_params_and_server_survives() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dibibest-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        call(1, "prompts/get", json!({ "name": "nope", "arguments": {} }))
    )
    .unwrap();
    writeln!(stdin, "{}", call(2, "prompts/list", json!({}))).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["error"]["code"], -32602);
    assert!(lines[0]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("nope"));
    assert_eq!(lines[1]["id"], 2, "server survives the error");
}
