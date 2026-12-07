//! Minimal MCP (Model Context Protocol) stdio server for dibibest.
//!
//! Implements the JSON-RPC 2.0 surface AI agents need: initialize,
//! ping, tools/list, tools/call, resources/list, resources/read,
//! prompts/list, prompts/get. No external MCP SDK dependency — the protocol
//! surface used here is small and stability matters more than features.

use dibibest_core::diagram::{render_source, RenderOptions, Theme};
use dibibest_core::{detect_format, FormatId, Registry};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// Protocol versions the server speaks, latest first (mirrors
/// `PROTOCOL_VERSIONS` in `apps/web/server/mcp.ts`).
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// Version returned when the client requests nothing the server supports.
const FALLBACK_PROTOCOL_VERSION: &str = "2025-06-18";

/// Format documentation shipped with the repo, embedded at compile time
/// (no runtime I/O).
const DOC_DBML_GAPS: &str = include_str!("../../../docs/dbml-gaps.md");
const DOC_SQL_DIALECTS: &str = include_str!("../../../docs/sql-dialects.md");
const DOC_ERDJSON_SCHEMA: &str = include_str!("../../../docs/erdjson-schema.md");

const SAMPLE_DBML: &str = "Table users {\n  id integer [pk, increment]\n  email varchar(255) [not null, unique]\n  created_at timestamp [default: `now()`]\n}\n\nTable posts {\n  id integer [pk, increment]\n  user_id integer [not null]\n  title varchar(200) [not null]\n}\n\nRef: posts.user_id > users.id\n";

const SAMPLE_SQL: &str = "CREATE TABLE users (\n  id serial PRIMARY KEY,\n  email varchar(255) NOT NULL UNIQUE,\n  created_at timestamp NOT NULL DEFAULT now()\n);\n\nCREATE TABLE posts (\n  id serial PRIMARY KEY,\n  user_id integer NOT NULL REFERENCES users(id),\n  title varchar(200) NOT NULL\n);\n";

const SAMPLE_PRISMA: &str = "datasource db {\n  provider = \"postgresql\"\n  url      = env(\"DATABASE_URL\")\n}\n\nmodel User {\n  id        Int      @id @default(autoincrement())\n  email     String   @unique\n  createdAt DateTime @default(now())\n  posts     Post[]\n}\n\nmodel Post {\n  id     Int    @id @default(autoincrement())\n  userId Int\n  title  String\n  user   User   @relation(fields: [userId], references: [id])\n}\n";

const SAMPLE_ERDJSON: &str = "{\n  \"version\": 1,\n  \"nodes\": [\n    { \"id\": \"users\", \"name\": \"users\", \"position\": null,\n      \"columns\": [\n        { \"name\": \"id\", \"type\": \"int\", \"isPk\": true, \"isFk\": false, \"isUnique\": false, \"isNullable\": false },\n        { \"name\": \"email\", \"type\": \"varchar\", \"isPk\": false, \"isFk\": false, \"isUnique\": true, \"isNullable\": false }\n      ] },\n    { \"id\": \"posts\", \"name\": \"posts\", \"position\": null,\n      \"columns\": [\n        { \"name\": \"id\", \"type\": \"int\", \"isPk\": true, \"isFk\": false, \"isUnique\": false, \"isNullable\": false },\n        { \"name\": \"user_id\", \"type\": \"int\", \"isPk\": false, \"isFk\": true, \"isUnique\": false, \"isNullable\": false }\n      ] }\n  ],\n  \"edges\": [\n    { \"id\": \"posts.user_id->users.id\",\n      \"from\": { \"table\": \"posts\", \"columns\": [\"user_id\"] },\n      \"to\": { \"table\": \"users\", \"columns\": [\"id\"] },\n      \"kind\": \"many-to-one\" }\n  ]\n}\n";

/// One entry of the static `resources/list` catalog.
struct Resource {
    uri: &'static str,
    name: &'static str,
    description: &'static str,
    mime: &'static str,
    text: &'static str,
}

/// Static catalog: format documentation + one small sample schema per
/// format, all compile-time constants.
const RESOURCES: [Resource; 7] = [
    Resource {
        uri: "dibibest://docs/dbml-gaps",
        name: "DBML gaps",
        description: "What the dibibest DBML subset does not model: unsupported, preserved-as-comment and canonicalized constructs.",
        mime: "text/markdown",
        text: DOC_DBML_GAPS,
    },
    Resource {
        uri: "dibibest://docs/sql-dialects",
        name: "SQL dialects",
        description: "How the sql, sql:mysql and sql:sqlite format ids differ in what they parse and emit.",
        mime: "text/markdown",
        text: DOC_SQL_DIALECTS,
    },
    Resource {
        uri: "dibibest://docs/erdjson-schema",
        name: "ERD-JSON contract",
        description: "The ERD-JSON v1 contract: nodes, columns, edges, enums and the machine-readable JSON Schema.",
        mime: "text/markdown",
        text: DOC_ERDJSON_SCHEMA,
    },
    Resource {
        uri: "dibibest://samples/dbml",
        name: "DBML sample",
        description: "Small DBML schema (users/posts with a ref) usable as convert_schema input.",
        mime: "text/plain",
        text: SAMPLE_DBML,
    },
    Resource {
        uri: "dibibest://samples/sql",
        name: "SQL sample",
        description: "Small PostgreSQL DDL schema (users/posts) usable as convert_schema input.",
        mime: "text/plain",
        text: SAMPLE_SQL,
    },
    Resource {
        uri: "dibibest://samples/prisma",
        name: "Prisma sample",
        description: "Small Prisma schema (User/Post with a relation) usable as convert_schema input.",
        mime: "text/plain",
        text: SAMPLE_PRISMA,
    },
    Resource {
        uri: "dibibest://samples/erdjson",
        name: "ERD-JSON sample",
        description: "Small ERD-JSON v1 document (users/posts with an edge) usable as convert_schema input.",
        mime: "application/json",
        text: SAMPLE_ERDJSON,
    },
];

/// A prompt template: metadata plus the message text with `{name}`
/// placeholders.
struct PromptSpec {
    name: &'static str,
    description: &'static str,
    /// (argument name, description, required)
    args: &'static [(&'static str, &'static str, bool)],
    template: &'static str,
}

const TPL_CONVERT_WITH_FIDELITY: &str = "Convert the following database schema to {to} with the dibibest convert_schema tool.\n\nThen read the fidelity report that follows the converted output and explain it in plain language:\n- how many tables, columns, refs and indexes were kept vs dropped;\n- whether the round-trip is lossless;\n- which dropped constructs the user should verify or add back manually.\n\n<source>\n{source}\n</source>";

const TPL_DOCUMENT_SCHEMA: &str = "Document the following database schema in Markdown: one sentence on each table's purpose, then a bullet per column with its type and flags (primary key, unique, not null, default, note). Finish with a short paragraph describing the relationships.\n\n<source>\n{source}\n</source>";

const TPL_CHOOSE_TARGET_FORMAT: &str = "The schema below needs a target format. Candidates (see the dibibest list_formats tool): dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson.\n\nRun dibibest convert_schema from this source to each plausible candidate, compare the fidelity reports (what survives in each), then recommend exactly one target format with a short justification grounded in the reports.\n\n<source>\n{source}\n</source>";

const PROMPTS: [PromptSpec; 3] = [
    PromptSpec {
        name: "convert-with-fidelity",
        description: "Convert a schema to a target format and explain the fidelity report in plain language: what survived, what was dropped, what to check by hand.",
        args: &[
            ("source", "Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)", true),
            ("to", "Target format id (dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson)", true),
        ],
        template: TPL_CONVERT_WITH_FIDELITY,
    },
    PromptSpec {
        name: "document-schema",
        description: "Produce table/column documentation from a schema as Markdown.",
        args: &[("source", "Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)", true)],
        template: TPL_DOCUMENT_SCHEMA,
    },
    PromptSpec {
        name: "choose-target-format",
        description: "Compare what survives in each target format for this source (list_formats knowledge + fidelity reports) and recommend one.",
        args: &[("source", "Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)", true)],
        template: TPL_CHOOSE_TARGET_FORMAT,
    },
];

fn main() -> std::io::Result<()> {
    // `--version` / `-V`: print the crate version and exit before the stdio
    // loop (issue #133); any other argument is refused, the server reads stdin.
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("dibibest-mcp {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => {
                eprintln!("dibibest-mcp: unknown argument `{other}`; the server reads JSON-RPC from stdin (--version for the version)");
                std::process::exit(2);
            }
        }
    }
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let registry = Registry::with_defaults();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(req) => {
                let Some(id) = req.get("id").cloned() else {
                    continue; // notification (e.g. notifications/initialized): no reply
                };
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                match handle(method, req.get("params"), &registry) {
                    Ok(Some(result)) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                    Ok(None) => rpc_error(id, -32601, format!("method not found: {method}")),
                    Err(message) => rpc_error(id, -32602, message),
                }
            }
            Err(e) => rpc_error(Value::Null, -32700, format!("parse error: {e}")),
        };
        let mut out = stdout.lock();
        serde_json::to_writer(&mut out, &reply)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }
    Ok(())
}

fn rpc_error(id: Value, code: i32, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// `Ok(None)` = method not found (JSON-RPC -32601); `Err` = invalid params
/// (JSON-RPC -32602), e.g. unknown resource uri or prompt name.
fn handle(
    method: &str,
    params: Option<&Value>,
    registry: &Registry,
) -> Result<Option<Value>, String> {
    Ok(Some(match method {
        "ping" => json!({}),
        "initialize" => {
            let requested = params
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let negotiated = if PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                FALLBACK_PROTOCOL_VERSION
            };
            json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": {},
                "resources": { "list": {} },
                "prompts": { "list": {} }
            },
            "serverInfo": {
                "name": "dibibest",
                "title": "dibibest — bidirectional schema conversion",
                "version": env!("CARGO_PKG_VERSION"),
            }
            })
        }
        "tools/list" => json!({
            "tools": [{
                "name": "convert_schema",
                "title": "Convert schema (round-trip)",
                "description": "Convert a database schema between formats (dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson; plain sql = PostgreSQL). \
                                Returns the converted \
                                output plus a fidelity report of what survived.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "source": { "type": "string", "description": "Schema source text (DBML, SQL DDL or Prisma schema)" },
                        "from": { "type": "string", "description": "Source format id; auto-detected when omitted", "enum": ["dbml", "sql", "sql:mysql", "sql:sqlite", "prisma", "erdjson"] },
                        "to": { "type": "string", "description": "Target format id", "enum": ["dbml", "sql", "sql:mysql", "sql:sqlite", "prisma", "erdjson"] },
                        "fidelity_detail": { "type": "string", "description": "Fidelity granularity: summary (default, one line per category) or full (also lists every dropped item)", "enum": ["summary", "full"] }
                    },
                    "required": ["source", "to"]
                },
                "outputSchema": {
                    "type": "object",
                    "properties": {
                        "output": { "type": "string" },
                        "fidelity": { "type": "object" }
                    },
                    "required": ["output", "fidelity"]
                }
            },
            {
                "name": "render_diagram",
                "title": "Render the ERD as SVG",
                "description": "Draw the entity-relationship diagram of a schema as a standalone SVG image (tables, columns with PK/FK, relations). Returns the SVG markup plus an image content block; save it as a .svg file or embed it.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "source": { "type": "string", "description": "Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)" },
                        "from": { "type": "string", "description": "Source format id; auto-detected when omitted", "enum": ["dbml", "sql", "sql:mysql", "sql:sqlite", "prisma", "erdjson"] },
                        "theme": { "type": "string", "description": "Colour scheme (default dark)", "enum": ["dark", "light"] }
                    },
                    "required": ["source"]
                },
                "outputSchema": {
                    "type": "object",
                    "properties": {
                        "svg": { "type": "string" },
                        "width": { "type": "number" },
                        "height": { "type": "number" }
                    },
                    "required": ["svg", "width", "height"]
                }
            },
            {
                "name": "detect_format",
                "title": "Detect the format of a schema",
                "description": "Ask which format a schema is written in (dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson) without converting. 'certain' = structural match; 'heuristic' = best guess. Undetectable input is a tool error with a hint to pass an explicit `from`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "source": { "type": "string", "description": "Schema source text to identify" }
                    },
                    "required": ["source"]
                }
            },
            {
                "name": "list_formats",
                "title": "List supported formats",
                "description": "List format ids the server can convert between, including SQL dialects (sql = PostgreSQL, sql:mysql, sql:sqlite).",
                "inputSchema": { "type": "object", "properties": {} }
            }]
        }),
        "tools/call" => {
            let p = params.cloned().unwrap_or(Value::Null);
            let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = p.get("arguments").cloned().unwrap_or(json!({}));
            tool_call(name, &args, registry)
        }
        "resources/list" => json!({
            "resources": RESOURCES.iter().map(|r| json!({
                "uri": r.uri,
                "name": r.name,
                "description": r.description,
                "mimeType": r.mime,
            })).collect::<Vec<_>>()
        }),
        "resources/read" => {
            let uri = params
                .and_then(|p| p.get("uri"))
                .and_then(|u| u.as_str())
                .unwrap_or("");
            match RESOURCES.iter().find(|r| r.uri == uri) {
                Some(r) => json!({
                    "contents": [{
                        "uri": r.uri,
                        "mimeType": r.mime,
                        "text": r.text,
                    }]
                }),
                None => return Err(format!("unknown resource uri: {uri}")),
            }
        }
        "prompts/list" => json!({
            "prompts": PROMPTS.iter().map(|p| json!({
                "name": p.name,
                "description": p.description,
                "arguments": p.args.iter().map(|(arg, desc, required)| json!({
                    "name": arg,
                    "description": desc,
                    "required": required,
                })).collect::<Vec<_>>()
            })).collect::<Vec<_>>()
        }),
        "prompts/get" => {
            let p = params.cloned().unwrap_or(Value::Null);
            let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = p.get("arguments").cloned().unwrap_or(json!({}));
            match PROMPTS.iter().find(|spec| spec.name == name) {
                Some(spec) => {
                    let text = interpolate(spec.template, spec.args, &args);
                    json!({
                        "messages": [{
                            "role": "user",
                            "content": { "type": "text", "text": text }
                        }]
                    })
                }
                None => return Err(format!("unknown prompt: {name}")),
            }
        }
        _ => return Ok(None),
    }))
}

/// Replace each `{arg}` placeholder in one left-to-right pass; replacement
/// text is never rescanned, so an argument value containing `{other}` (or
/// `{arg}` itself) cannot be re-substituted by a later placeholder.
fn interpolate(template: &str, args: &[(&str, &str, bool)], values: &Value) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let (before, after) = rest.split_at(open);
        out.push_str(before);
        let after = &after[1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                let value = args
                    .iter()
                    .find(|(arg, _, _)| *arg == name)
                    .map(|(arg, _, _)| values.get(*arg).and_then(|v| v.as_str()).unwrap_or(""));
                match value {
                    Some(v) => out.push_str(v),
                    None => {
                        // Not a template placeholder (e.g. JSON examples): keep verbatim.
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn tool_call(name: &str, args: &Value, registry: &Registry) -> Value {
    match name {
        "list_formats" => {
            json!({ "content": [{ "type": "text", "text": registry.ids().join("\n") }] })
        }
        "detect_format" => {
            let src = args.get("source").and_then(|s| s.as_str()).unwrap_or("");
            match detect_format(src) {
                Some(id) => {
                    // Structural markers (Project/Table/Ref keywords, CREATE
                    // TABLE, model+datasource, nodes+edges) are certain; the
                    // fallback branches of the heuristics are best guesses.
                    let confidence = if is_structural_match(id, src) {
                        "certain"
                    } else {
                        "heuristic"
                    };
                    let text = format!("{id} ({confidence})");
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": { "format": id, "confidence": confidence },
                        "isError": false
                    })
                }
                None => json!({
                    "content": [{ "type": "text", "text": "error[undetectable]: could not detect source format from the input; pass an explicit `from` (one of: dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson) or `to` with `list_formats`" }],
                    "isError": true
                }),
            }
        }
        "render_diagram" => {
            let src = args.get("source").and_then(|s| s.as_str()).unwrap_or("");
            let from = args.get("from").and_then(|s| s.as_str());
            let theme = match args.get("theme").and_then(|s| s.as_str()) {
                None => Some(Theme::Dark),
                Some(t) => Theme::parse(t),
            };
            let Some(theme) = theme else {
                return json!({ "content": [{ "type": "text", "text": "error: `theme` must be dark or light" }], "isError": true });
            };
            let opts = RenderOptions {
                theme,
                ..Default::default()
            };
            match render_source(src, from, &opts) {
                Ok(svg) => {
                    let structured = serde_json::to_value(&svg).unwrap_or(Value::Null);
                    let image = svg_to_image_content(&svg.svg);
                    json!({
                        "content": [
                            { "type": "text", "text": svg.svg },
                            image,
                        ],
                        "structuredContent": structured,
                        "isError": false
                    })
                }
                Err(e) => json!({
                    "content": [{ "type": "text", "text": format!("error[{}]: {e}", e.code()) }],
                    "isError": true
                }),
            }
        }
        "convert_schema" => {
            let src = args.get("source").and_then(|s| s.as_str()).unwrap_or("");
            if let Err(message) = validate_format_args(args, registry) {
                return tool_error(&message);
            }
            let to = args.get("to").and_then(|s| s.as_str()).unwrap_or("");
            let to_id = FormatId::new(to);
            let detail = match args.get("fidelity_detail").and_then(|s| s.as_str()) {
                None | Some("summary") => FidelityDetail::Summary,
                Some("full") => FidelityDetail::Full,
                Some(other) => {
                    return tool_error(&format!(
                        "error[invalid-argument]: fidelity_detail must be \"summary\" or \"full\" (got {other:?})"
                    ));
                }
            };
            let result = match args.get("from").and_then(|s| s.as_str()) {
                Some(from) => registry.convert_explicit(src, &FormatId::new(from), &to_id),
                None => match detect_format(src) {
                    Some(from) => registry.convert_explicit(src, &FormatId::new(from), &to_id),
                    None => Err(dibibest_core::CoreError::UnknownFormat(
                        "could not detect source format; pass `from`".into(),
                    )),
                },
            };
            match result {
                Ok(c) => {
                    let mut text = format!(
                        "{}\n\n-- fidelity --\ntables {}/{}  columns {}/{}  refs {}/{}  indexes {}/{}  round-trip: {}",
                        c.output,
                        c.fidelity.tables.kept, c.fidelity.tables.total,
                        c.fidelity.columns.kept, c.fidelity.columns.total,
                        c.fidelity.refs.kept, c.fidelity.refs.total,
                        c.fidelity.indexes.kept, c.fidelity.indexes.total,
                        if c.fidelity.idempotent { "lossless" } else { "NOT idempotent" }
                    );
                    if detail == FidelityDetail::Full && !c.fidelity.dropped.is_empty() {
                        text.push_str("\n\n-- dropped --");
                        for item in &c.fidelity.dropped {
                            text.push('\n');
                            text.push_str(item);
                        }
                    }
                    let mut resp = json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    });
                    if let Some(obj) = resp.as_object_mut() {
                        obj.insert(
                            "structuredContent".into(),
                            serde_json::to_value(&c).unwrap_or(Value::Null),
                        );
                    }
                    resp
                }
                Err(e) => tool_error(&format!("error[{}]: {e}", e.code())),
            }
        }
        other => {
            json!({ "content": [{ "type": "text", "text": format!("unknown tool: {other}") }], "isError": true })
        }
    }
}

/// Granularity of the fidelity rendering in `convert_schema` results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FidelityDetail {
    /// One line per category: tables/columns/refs/indexes kept/total.
    Summary,
    /// Additionally lists every dropped item recorded by the fidelity report.
    Full,
}

/// Tool-level failure: an `isError: true` result with a stable error code
/// prefix (see `docs/mcp-errors.md`), not a JSON-RPC error.
fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

/// Validate `from` / `to` arguments against the registry; `error[unknown-format]`
/// with the valid ids and the nearest known id on a typo.
fn validate_format_args(args: &Value, registry: &Registry) -> Result<(), String> {
    for key in ["from", "to"] {
        if let Some(id) = args.get(key).and_then(|v| v.as_str()) {
            if !id.is_empty() && registry.codec(&FormatId::new(id)).is_err() {
                return Err(unknown_format_error(id, registry));
            }
        }
    }
    Ok(())
}

/// Stable `error[unknown-format]` message: the invalid id, the valid ids and
/// the nearest known id (typo hint), or an actionable absence note.
fn unknown_format_error(id: &str, registry: &Registry) -> String {
    let ids = registry.ids();
    let nearest = ids
        .iter()
        .map(|known| (edit_distance(id, known), known.as_str()))
        .min()
        .filter(|(distance, _)| *distance <= (id.len() / 2).max(1));
    let hint = match nearest {
        Some((distance, known)) => format!("did you mean `{known}`? (edit distance {distance})"),
        None => "no similar format id; pick one from the list".to_string(),
    };
    format!(
        "error[unknown-format]: unknown format id `{id}`; valid ids: {} ; {hint}",
        ids.join(", ")
    )
}

/// Plain Levenshtein distance, capped loop-free — format ids are short
/// (< 12 chars), so the O(m·n) table is fine.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1)
                .min(cur[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// `true` when `detect_format`'s match rests on a structural marker of the
/// returned format id rather than a weaker substring heuristic.
fn is_structural_match(id: &str, src: &str) -> bool {
    let t = src.trim_start();
    let head: String = t.chars().take(4096).collect();
    let head = head.to_ascii_uppercase();
    match id {
        // A JSON object carrying nodes+edges keys is the ERD-JSON contract itself.
        "erdjson" => t.starts_with('{') && t.contains("\"nodes\"") && t.contains("\"edges\""),
        "dbml" => t.starts_with("Project ") || t.starts_with("Table ") || t.starts_with("Enum "),
        "sql" => head.contains("CREATE TABLE") || head.contains("CREATE INDEX"),
        "prisma" => t.contains("model ") && t.contains('{') && t.contains("datasource"),
        _ => false,
    }
}

/// Minimal standard-base64 encoder (no external dependency): 3 bytes -> 4
/// chars, `=` padding.
fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// MCP image content block for an SVG document: the bytes base64-encoded.
fn svg_to_image_content(svg: &str) -> Value {
    json!({
        "type": "image",
        "data": base64_encode(svg.as_bytes()),
        "mimeType": "image/svg+xml",
    })
}
