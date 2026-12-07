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
    assert_eq!(
        names,
        [
            "convert_schema",
            "render_diagram",
            "detect_format",
            "list_formats"
        ]
    );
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
fn tools_list_output_schema_for_structured_tools() {
    let r = one("tools/list", json!({}));
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "convert_schema",
            "render_diagram",
            "detect_format",
            "list_formats"
        ]
    );
    let convert = &tools[0];
    let render = &tools[1];
    // outputSchema declarations (issue #126)
    assert_eq!(convert["outputSchema"]["type"], "object");
    assert_eq!(
        convert["outputSchema"]["properties"]["output"]["type"],
        "string"
    );
    assert_eq!(
        convert["outputSchema"]["properties"]["fidelity"]["type"],
        "object"
    );
    assert_eq!(
        convert["outputSchema"]["required"],
        json!(["output", "fidelity"])
    );
    assert_eq!(
        render["outputSchema"]["properties"]["svg"]["type"],
        "string"
    );
    assert_eq!(
        render["outputSchema"]["properties"]["width"]["type"],
        "number"
    );
    assert_eq!(
        render["outputSchema"]["properties"]["height"]["type"],
        "number"
    );
    assert_eq!(
        render["outputSchema"]["required"],
        json!(["svg", "width", "height"])
    );
    // list_formats has no outputSchema (plain string list result)
    assert!(tools[3].get("outputSchema").is_none());
    // convert_schema declares the fidelity_detail argument (issue #128)
    assert_eq!(
        convert["inputSchema"]["properties"]["fidelity_detail"]["enum"],
        json!(["summary", "full"])
    );
}

#[test]
fn structured_content_validates_against_declared_output_schema() {
    let convert = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": "Table a { id integer [pk] }", "to": "sql" } }),
    );
    let sc = &convert["result"]["structuredContent"];
    assert!(sc["output"].is_string());
    assert!(sc["fidelity"].is_object());
    let render = one(
        "tools/call",
        json!({ "name": "render_diagram", "arguments": { "source": "Table a { id integer [pk] }" } }),
    );
    let sc = &render["result"]["structuredContent"];
    assert!(sc["svg"].is_string());
    assert!(sc["width"].is_number());
    assert!(sc["height"].is_number());
}

#[test]
fn detect_format_identifies_each_format() {
    for (source, expected) in [
        ("Table users {\n  id integer [pk]\n}\n", "dbml"),
        ("CREATE TABLE users (\n  id serial PRIMARY KEY\n);\n", "sql"),
        (
            "datasource db {\n  provider = \"postgresql\"\n}\n\nmodel User {\n  id Int @id\n}\n",
            "prisma",
        ),
        (
            "{\n  \"version\": 1,\n  \"nodes\": [{ \"id\": \"a\", \"name\": \"a\", \"position\": null, \"columns\": [] }],\n  \"edges\": []\n}",
            "erdjson",
        ),
    ] {
        let r = one(
            "tools/call",
            json!({ "name": "detect_format", "arguments": { "source": source } }),
        );
        let res = &r["result"];
        assert_eq!(res["isError"], false, "{source}");
        assert_eq!(res["structuredContent"]["format"], expected, "{source}");
        let confidence = res["structuredContent"]["confidence"]
            .as_str()
            .unwrap();
        assert!(
            confidence == "certain" || confidence == "heuristic",
            "{confidence}"
        );
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn detect_format_sql_dialect_ids_collapse_to_sql() {
    let r = one(
        "tools/call",
        json!({ "name": "detect_format",
                "arguments": { "source": "CREATE TABLE t (a int);\n" } }),
    );
    assert_eq!(r["result"]["structuredContent"]["format"], "sql");
}

#[test]
fn detect_format_undetectable_is_actionable_tool_error() {
    let r = one(
        "tools/call",
        json!({ "name": "detect_format", "arguments": { "source": "hello world" } }),
    );
    assert_eq!(r["result"]["isError"], true);
    assert!(r.get("error").is_none(), "tool failures are not RPC errors");
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("error[undetectable]"), "{text}");
    assert!(text.contains("from"), "suggests explicit from: {text}");
}

#[test]
fn fidelity_detail_full_lists_dropped_items() {
    let src = "Table a { id int [pk] }\nTable b { a_id int }\nRef: b.a_id >? a.id\n";
    let full = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": src, "from": "dbml", "to": "sql", "fidelity_detail": "full" } }),
    );
    assert_eq!(full["result"]["isError"], false);
    let text = full["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("-- dropped --"), "{text}");
    assert!(text.contains("optional relationship"), "{text}");
    // structuredContent always carries the dropped list, detail only changes the text
    assert!(!full["result"]["structuredContent"]["fidelity"]["dropped"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn fidelity_detail_default_is_summary_and_byte_identical_to_legacy() {
    let src = "Table a { id int [pk] }\nTable b { a_id int }\nRef: b.a_id >? a.id\n";
    let implicit = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": src, "from": "dbml", "to": "sql" } }),
    );
    let explicit = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": src, "from": "dbml", "to": "sql", "fidelity_detail": "summary" } }),
    );
    let implicit_text = implicit["result"]["content"][0]["text"].as_str().unwrap();
    let explicit_text = explicit["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(implicit_text, explicit_text);
    assert!(!implicit_text.contains("-- dropped --"), "{implicit_text}");
    // the summary shape is unchanged (backward compatible)
    assert!(implicit_text.contains("round-trip: "));
}

#[test]
fn fidelity_detail_invalid_value_is_tool_error() {
    let r = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": "Table a { id int [pk] }", "to": "sql", "fidelity_detail": "verbose" } }),
    );
    assert_eq!(r["result"]["isError"], true);
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("error[invalid-argument]"), "{text}");
}

#[test]
fn render_diagram_returns_image_block_that_decodes_to_the_svg() {
    let r = one(
        "tools/call",
        json!({ "name": "render_diagram", "arguments": { "source": "Table a {\n  id integer [pk]\n}\nTable b {\n  a_id integer\n}\nRef: b.a_id > a.id\n" } }),
    );
    let res = &r["result"];
    assert_eq!(res["isError"], false);
    let content = res["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "text + image blocks");
    assert_eq!(content[0]["type"], "text");
    let svg = content[0]["text"].as_str().unwrap();
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/svg+xml");
    let data = content[1]["data"].as_str().unwrap();
    assert!(!data.is_empty());
    assert!(
        data.len().is_multiple_of(4),
        "base64 length is a multiple of 4 (padding included)"
    );
    // decode the hand-rolled base64 (strict alphabet, `=` padding)
    let decoded = base64_decode(data).expect("valid base64");
    assert_eq!(
        decoded,
        svg.as_bytes(),
        "image decodes to the same SVG bytes"
    );
    assert_eq!(
        res["structuredContent"]["svg"], svg,
        "structuredContent unchanged"
    );
}

/// Test-side decoder mirroring the server's standard base64 (RFC 4648).
fn base64_decode(encoded: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut values = Vec::with_capacity(encoded.len());
    for (i, c) in encoded.bytes().enumerate() {
        if c == b'=' {
            let rest = &encoded[i..];
            if rest.len() > 2 || rest.chars().any(|b| b != '=') || !encoded.len().is_multiple_of(4)
            {
                return None;
            }
            break;
        }
        let v = ALPHABET.iter().position(|a| *a == c)? as u32;
        values.push(v);
    }
    let mut out = Vec::with_capacity(values.len() * 3 / 4);
    for chunk in values.chunks(4) {
        let mut n = 0u32;
        for (i, v) in chunk.iter().enumerate() {
            n |= v << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[test]
fn unknown_format_id_in_any_tool_gets_catalog_error_with_nearest_match() {
    // convert_schema `to`
    let r = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": "Table a { id int [pk] }", "to": "sgl" } }),
    );
    assert_eq!(r["result"]["isError"], true);
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("error[unknown-format]"), "{text}");
    assert!(
        text.contains("dbml") && text.contains("erdjson"),
        "lists valid ids: {text}"
    );
    assert!(text.contains("did you mean `sql`?"), "typo hint: {text}");

    // convert_schema `from`
    let r = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": "x", "from": "dbmls", "to": "sql" } }),
    );
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("error[unknown-format]"), "{text}");
    assert!(text.contains("did you mean `dbml`?"), "{text}");
}

#[test]
fn unknown_format_hint_absent_for_unrelated_id() {
    let r = one(
        "tools/call",
        json!({ "name": "convert_schema",
                "arguments": { "source": "Table a { id int [pk] }", "to": "zzzzzzzzzzz" } }),
    );
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("error[unknown-format]"), "{text}");
    assert!(text.contains("no similar format id"), "{text}");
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

#[test]
fn version_flag_prints_version_and_exits() {
    let out = Command::new(env!("CARGO_BIN_EXE_dibibest-mcp"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout,
        format!("dibibest-mcp {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_argument_is_refused_with_exit_code_2() {
    let out = Command::new(env!("CARGO_BIN_EXE_dibibest-mcp"))
        .arg("--nope")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8(out.stderr).unwrap().is_empty());
}
