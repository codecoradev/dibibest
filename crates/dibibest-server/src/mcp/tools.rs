//! The three MCP tools, as thin wrappers over `dibibest-core`. The text of every answer is the one the TypeScript
//! server gave (and the stdio server in `dibibest-mcp` is close to), so a client sees no difference.

use dibibest_core::diagram::{render_source, RenderOptions, Theme};
use dibibest_core::registry::Fidelity;
use dibibest_core::{default_registry, detect_format, FormatId};
use dibibest_store::{OpInput, Store, StoreError};
use serde_json::{json, Value};

const FORMATS: [&str; 6] = [
    "dbml",
    "sql",
    "sql:mysql",
    "sql:sqlite",
    "prisma",
    "erdjson",
];

fn annotations() -> Value {
    json!({ "readOnlyHint": true, "openWorldHint": false })
}

pub fn definitions() -> Value {
    json!([
        {
            "name": "convert_schema",
            "title": "Convert schema (round-trip)",
            "description": "Convert a database schema between formats (dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson; plain sql = PostgreSQL). Returns the converted output plus a fidelity report of what survived.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Schema source text (DBML, SQL DDL or Prisma schema)" },
                    "from": { "type": "string", "description": "Source format id; auto-detected when omitted", "enum": FORMATS },
                    "to": { "type": "string", "description": "Target format id", "enum": FORMATS },
                    "fidelity_detail": { "type": "string", "description": "Fidelity granularity: summary (default, one line per category) or full (also lists every dropped item)", "enum": ["summary", "full"] }
                },
                "required": ["source", "to"]
            },
            "outputSchema": {
                "type": "object",
                "properties": { "output": { "type": "string" }, "fidelity": { "type": "object" } },
                "required": ["output", "fidelity"]
            },
            "annotations": annotations()
        },
        {
            "name": "render_diagram",
            "title": "Render the ERD as SVG",
            "description": "Draw the entity-relationship diagram of a schema as a standalone SVG image (tables, columns with PK/FK, relations). Returns the SVG markup plus an image content block; save it as a .svg file or embed it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)" },
                    "from": { "type": "string", "description": "Source format id; auto-detected when omitted", "enum": FORMATS },
                    "theme": { "type": "string", "description": "Colour scheme (default dark)", "enum": ["dark", "light"] }
                },
                "required": ["source"]
            },
            "outputSchema": {
                "type": "object",
                "properties": {
                    "svg": { "type": "string" }, "width": { "type": "number" }, "height": { "type": "number" }
                },
                "required": ["svg", "width", "height"]
            },
            "annotations": annotations()
        },
        {
            "name": "detect_format",
            "title": "Detect the schema format",
            "description": "Ask which format a schema is written in (dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson) without converting. 'certain' = structural match; 'heuristic' = best guess. Undetectable input is a tool error with a hint to pass an explicit `from`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Schema source text in any supported format" }
                },
                "required": ["source"]
            },
            "outputSchema": {
                "type": "object",
                "properties": {
                    "format": { "type": "string", "enum": FORMATS },
                    "confidence": { "type": "string", "enum": ["certain", "heuristic"] }
                },
                "required": ["format", "confidence"]
            },
            "annotations": annotations()
        },
        {
            "name": "list_formats",
            "title": "List supported formats",
            "description": "List format ids the server can convert between, including SQL dialects (sql = PostgreSQL, sql:mysql, sql:sqlite).",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": annotations()
        },
        {
            "name": "list_projects",
            "title": "List your projects on this server",
            "description": "List the caller's own projects stored on this server (id, op-log length, schema version, creation time). Writes elsewhere stay invisible.",
            "inputSchema": { "type": "object", "properties": {} },
            "outputSchema": {
                "type": "object",
                "properties": { "projects": { "type": "array", "items": { "type": "object" } } },
                "required": ["projects"]
            },
            "annotations": annotations()
        },
        {
            "name": "open_project",
            "title": "Open one of your projects",
            "description": "Open a project by id: its latest snapshot (the resolved schema state as JSON) and the ops after it. Page with `after`/`limit` when the log is long.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The project id, as `list_projects` returned it" },
                    "after": { "type": "number", "description": "Ops with a sequence number above this (default: the snapshot's seq)" },
                    "limit": { "type": "number", "description": "Ops per page while walking back to `seq` (default 200, cap 500); the answer carries `hasMore` when the log continues past it" },
                    "seq": { "type": "number", "description": "Read the state at this op number instead of the head (version history)" }
                },
                "required": ["id"]
            },
            "annotations": annotations()
        },
        {
            "name": "save_project",
            "title": "Save a project (create or append an edit)",
            "description": "Create a project owned by you, or append one edit op to it. `payload` is the op itself, opaque to the store but by convention a JSON document action (e.g. {\"replaceState\": <ERD-JSON>}). Pass `snapshotState` with `snapshotSeq` to also keep a snapshot for fast loads.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The project id (created on first save)" },
                    "key": { "type": "string", "description": "Idempotency key, unique per project: the same key with the same payload is not written twice" },
                    "payload": { "type": "string", "description": "The op, as JSON text" },
                    "schemaVersion": { "type": "number", "description": "The payload shape's version (default 1)" },
                    "snapshotSeq": { "type": "number", "description": "Keep a snapshot at this op number" },
                    "snapshotState": { "type": "string", "description": "The resolved state at `snapshotSeq` (required when `snapshotSeq` is given)" }
                },
                "required": ["id", "key", "payload"]
            },
            "outputSchema": {
                "type": "object",
                "properties": { "seq": { "type": "number" }, "duplicate": { "type": "boolean" }, "created": { "type": "boolean" } },
                "required": ["seq", "duplicate", "created"]
            },
            "annotations": { "readOnlyHint": false, "openWorldHint": false }
        },
        {
            "name": "delete_project",
            "title": "Delete one of your projects",
            "description": "Delete your own project with its whole log. This cannot be undone.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": "The project id" } },
                "required": ["id"]
            },
            "annotations": { "readOnlyHint": false, "openWorldHint": false }
        }
    ])
}

fn tool_error(text: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": text.into() }], "isError": true })
}

/// Stable `error[unknown-format]` message: the invalid id, the valid ids and the nearest valid id by edit
/// distance (the error catalog, `docs/mcp-errors.md`; the text matches the stdio server).
fn unknown_format(id: &str) -> String {
    let ids = FORMATS.to_vec();
    let mut best: Option<(&str, usize)> = None;
    for candidate in ids.iter() {
        let d = edit_distance(id, candidate);
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((candidate, d));
        }
    }
    let hint = match best {
        Some((name, _)) if name != id => format!("did you mean `{name}`?"),
        _ => "pass `from` when the input is not one of them".to_string(),
    };
    format!(
        "error[unknown-format]: unknown format id `{id}`; valid ids: {} ; {hint}",
        ids.join(", ")
    )
}

/// Levenshtein edit distance, small inputs only (format ids).
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(if ca == cb {
                prev[j]
            } else {
                1 + prev[j].min(prev[j + 1]).min(cur[j])
            });
        }
        prev = cur;
    }
    prev[b.len()]
}

/// `true` when `detect_format`'s match rests on a structural marker of the format, not just a guess.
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

/// MCP image content block for an SVG document: the bytes base64-encoded. Minimal standard-base64
/// encoder (no external dependency), same as the stdio server's.
fn svg_image_content(svg: &str) -> Value {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let data = svg.as_bytes();
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            chunk.get(1).copied().unwrap_or(0) as u32,
            chunk.get(2).copied().unwrap_or(0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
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
    json!({ "type": "image", "data": out, "mimeType": "image/svg+xml" })
}

/// What a tool call answers. It does CPU work, so the caller runs it off the async threads.
pub fn call(store: &dyn Store, identity: &str, name: Option<&Value>, args: &Value) -> Value {
    match name.and_then(Value::as_str) {
        Some("list_formats") => json!({
            "content": [{ "type": "text", "text": default_registry().ids().join("\n") }],
            "isError": false
        }),
        Some("render_diagram") => render_diagram(args),
        Some("convert_schema") => convert_schema(args),
        Some("detect_format") => detect_format_tool(args),
        Some("list_projects") => {
            let _ = (store, identity);
            list_projects(store, identity)
        }
        Some("open_project") => open_project(store, identity, args),
        Some("save_project") => save_project(store, identity, args),
        Some("delete_project") => delete_project_tool(store, identity, args),
        Some(other) => tool_error(format!("unknown tool: {other}")),
        None => tool_error(format!(
            "unknown tool: {}",
            name.map_or_else(|| "undefined".to_string(), Value::to_string)
        )),
    }
}

/// The optional string argument `key`: `Ok(None)` if absent, an error if present and not a string.
fn optional_text<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, ()> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(()),
    }
}

fn render_diagram(args: &Value) -> Value {
    let bad = || {
        tool_error("error: `source` must be a string, `from` a format id and `theme` dark or light")
    };
    let Some(source) = args.get("source").and_then(Value::as_str) else {
        return bad();
    };
    let Ok(from) = optional_text(args, "from") else {
        return bad();
    };
    if let Some(f) = args.get("from").and_then(Value::as_str) {
        if !f.is_empty() && f != "auto" && !FORMATS.contains(&f) {
            return tool_error(unknown_format(f));
        }
    }
    let theme = match args.get("theme") {
        None => Theme::Dark,
        Some(Value::String(t)) if t == "dark" || t == "light" => {
            Theme::parse(t).unwrap_or(Theme::Dark)
        }
        Some(_) => return bad(),
    };
    let from = from.filter(|f| !f.is_empty() && *f != "auto");
    let opts = RenderOptions {
        theme,
        ..Default::default()
    };
    match render_source(source, from, &opts) {
        Ok(svg) => json!({
            "content": [
                { "type": "text", "text": svg.svg },
                svg_image_content(&svg.svg)
            ],
            "structuredContent": { "svg": svg.svg, "width": svg.width, "height": svg.height },
            "isError": false
        }),
        Err(e) => tool_error(format!("error: {e}")),
    }
}

fn convert_schema(args: &Value) -> Value {
    let bad = || tool_error("error: `source` and `to` must be strings (and `from`, when given)");
    let (Some(source), Some(to)) = (
        args.get("source").and_then(Value::as_str),
        args.get("to").and_then(Value::as_str),
    ) else {
        return bad();
    };
    if !FORMATS.contains(&to) {
        return tool_error(unknown_format(to));
    }
    let detail = match args.get("fidelity_detail").and_then(Value::as_str) {
        None => "summary",
        Some(d @ ("summary" | "full")) => d,
        Some(other) => {
            return tool_error(format!(
                "error[invalid-argument]: fidelity_detail must be \"summary\" or \"full\" (got {other:?})"
            ))
        }
    };
    let Ok(from) = optional_text(args, "from") else {
        return bad();
    };
    if let Some(f) = args.get("from").and_then(Value::as_str) {
        if !f.is_empty() && f != "auto" && !FORMATS.contains(&f) {
            return tool_error(unknown_format(f));
        }
    }
    let from = match from.filter(|f| *f != "auto") {
        Some(f) => f.to_string(),
        None => match detect_format(source) {
            Some(f) => f.to_string(),
            None => {
                return tool_error("error[undetectable]: could not detect the source format from the input; pass an explicit `from` (one of: dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson) or `to` with `list_formats`");
            }
        },
    };
    match default_registry().convert_explicit(source, &FormatId::new(from), &FormatId::new(to)) {
        Ok(c) => {
            let mut text = format!(
                "{}\n\n-- fidelity --\n{}",
                c.output,
                fidelity_text(&c.fidelity)
            );
            if detail == "full" {
                text.push_str("\n\n-- dropped --\n");
                text.push_str(
                    &c.fidelity
                        .dropped
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": { "output": c.output, "fidelity": c.fidelity },
                "isError": false
            })
        }
        Err(e) => tool_error(format!("error: {e}")),
    }
}

/// The `detect_format` tool: the core's heuristic plus a structural check for the confidence.
fn detect_format_tool(args: &Value) -> Value {
    let Some(source) = args.get("source").and_then(Value::as_str) else {
        return tool_error("error: `source` must be a string");
    };
    match detect_format(source) {
        Some(id) => {
            let confidence = if is_structural_match(id, source) {
                "certain"
            } else {
                "heuristic"
            };
            json!({
                "content": [{ "type": "text", "text": format!("{id} ({confidence})") }],
                "structuredContent": { "format": id, "confidence": confidence },
                "isError": false
            })
        }
        None => tool_error("error[undetectable]: could not detect the source format from the input; pass an explicit `from` (one of: dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson) or `to` with `list_formats`"),
    }
}

/// The project tools: storage on this server, owned by the caller's identity. Every path answers
/// 404-shaped tool errors for a foreign or unknown project — existence is never disclosed across
/// owners, and there is no admin view.
fn list_projects(store: &dyn Store, identity: &str) -> Value {
    match store.projects_of(identity) {
        Ok(rows) => json!({
            "content": [{ "type": "text", "text": if rows.is_empty() {
                "no projects yet; create one with save_project".to_string()
            } else {
                rows.iter().map(|p| format!("{}  ({} ops, schema v{})", p.id, p.seq, p.schema_version)).collect::<Vec<_>>().join("\n")
            } }],
            "structuredContent": { "projects": rows.iter().map(|p| json!({
                "id": p.id, "seq": p.seq, "schemaVersion": p.schema_version, "createdAt": p.created_at_ms,
            })).collect::<Vec<_>>() },
            "isError": false
        }),
        Err(e) => tool_error(format!("error[store-unavailable]: {e}")),
    }
}

fn open_project(store: &dyn Store, identity: &str, args: &Value) -> Value {
    let Some(id) = args.get("id").and_then(Value::as_str) else {
        return tool_error("error[invalid-argument]: `id` must be a string");
    };
    if !store.owner_is(identity, id) {
        return tool_error("error[not-found]: no project with this id is yours");
    }
    let head = match store.latest_seq(identity, id) {
        Ok(s) => s,
        Err(e) => return tool_error(format!("error[store-unavailable]: {e}")),
    };
    // version history (#158): an optional `seq` reads a past state (the newest snapshot at or
    // before it + the ops up to it); without it, the head
    let seq_want = args.get("seq").and_then(Value::as_u64);
    if let Some(want) = seq_want {
        if want > head {
            return tool_error(format!(
                "error[invalid-argument]: `seq` {want} is ahead of the log (the project is at {head})"
            ));
        }
    }
    let at = seq_want.unwrap_or(head);
    let snapshot = match seq_want {
        Some(_) => match store.latest_snapshot_at(identity, id, at) {
            Ok(s) => s,
            Err(e) => return tool_error(format!("error[store-unavailable]: {e}")),
        },
        None => match store.latest_snapshot(identity, id) {
            Ok(s) => s,
            Err(e) => return tool_error(format!("error[store-unavailable]: {e}")),
        },
    };
    let after_default = snapshot.as_ref().map(|s| s.seq);
    let after = args
        .get("after")
        .and_then(Value::as_u64)
        .or(after_default)
        .unwrap_or(0);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|l| l.min(500) as usize)
        .unwrap_or(200);
    // page through the window to `at` (like the REST state route): a long window must not be
    // truncated, or a replay would produce the wrong state. `limit` is the PAGE size here, not
    // a cap on the answer; the result carries `hasMore` so the caller knows it can continue.
    let mut ops: Vec<Value> = Vec::new();
    let mut cursor = after;
    let mut has_more = false;
    loop {
        let page = match store.ops_after(identity, id, cursor, limit) {
            Ok(o) => o,
            Err(e) => return tool_error(format!("error[store-unavailable]: {e}")),
        };
        if page.is_empty() {
            break;
        }
        cursor = page.last().map(|o| o.seq).unwrap_or(cursor);
        ops.extend(page.into_iter().map(|o| {
            json!({
                "seq": o.seq, "key": o.key, "actor": o.actor,
                "payload": o.payload, "schemaVersion": o.schema_version,
            })
        }));
        if cursor >= at {
            break;
        }
        has_more = true;
        // a very long window is not loaded in one call: 50 pages (25k ops) is the cap, the
        // caller continues with `after` = the last seq it got
        if ops.len() >= limit * 50 {
            break;
        }
    }
    // the log continues past the last page when the head is still ahead of it
    let has_more = has_more && cursor < head;
    // cut at the requested seq so a replay yields the state AT it, not the head
    let ops: Vec<_> = ops
        .into_iter()
        .filter(|o| o["seq"].as_u64().is_some_and(|s| s <= at))
        .collect();
    let mut text = format!("project {id} at seq {at} of {head} ops");
    if let Some(s) = &snapshot {
        text.push_str(&format!(
            ", snapshot at {} ({} bytes)",
            s.seq,
            s.state.len()
        ));
    }
    text.push_str(&format!("; {} ops after seq {after}", ops.len()));
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": {
            "id": id,
            "seq": at,
            "snapshot": snapshot.map(|s| json!({ "seq": s.seq, "state": s.state, "schemaVersion": s.schema_version })),
            "ops": ops,
            "hasMore": has_more,
        },
        "isError": false
    })
}

fn save_project(store: &dyn Store, identity: &str, args: &Value) -> Value {
    let bad = || {
        tool_error(
            "error[invalid-argument]: `id`, `key` and `payload` must be strings; `schemaVersion`, `snapshotSeq` numbers; `snapshotState` a string",
        )
    };
    let (Some(id), Some(key), Some(payload)) = (
        args.get("id").and_then(Value::as_str),
        args.get("key").and_then(Value::as_str),
        args.get("payload").and_then(Value::as_str),
    ) else {
        return bad();
    };
    if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_graphic() && c != '/') {
        return tool_error(
            "error[invalid-argument]: `id` must be 1-128 printable characters without `/`",
        );
    }
    let schema_version = args
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32;
    let existed = store.owner_is(identity, id);
    if !existed {
        if let Err(e) = store.create_project_for(id, id, schema_version, identity) {
            return tool_error(format!("error[store-refused]: {e}"));
        }
    }
    let input = OpInput {
        key: key.to_string(),
        actor: identity.to_string(),
        payload: payload.to_string(),
        schema_version,
    };
    let appended = match store.append(identity, id, input) {
        Ok(a) => a,
        Err(e) => return tool_error(format!("error[store-refused]: {e}")),
    };
    // optional snapshot in the same save
    if let (Some(snap_seq), Some(snap_state)) = (
        args.get("snapshotSeq").and_then(Value::as_u64),
        args.get("snapshotState").and_then(Value::as_str),
    ) {
        if let Err(e) = store.save_snapshot(identity, id, snap_seq, snap_state, schema_version) {
            return tool_error(format!("error[store-refused]: {e}"));
        }
    }
    let verb = if existed { "appended" } else { "created" };
    json!({
        "content": [{ "type": "text", "text": format!("{verb} {id}: op {} ({} seq{}), project now at {} ops",
            appended.seq, if appended.duplicate { "duplicate, kept its original" } else { "new" }, appended.seq, ""
        ) }],
        "structuredContent": { "seq": appended.seq, "duplicate": appended.duplicate, "created": !existed },
        "isError": false
    })
}

fn delete_project_tool(store: &dyn Store, identity: &str, args: &Value) -> Value {
    let Some(id) = args.get("id").and_then(Value::as_str) else {
        return tool_error("error[invalid-argument]: `id` must be a string");
    };
    match store.delete_project(identity, id) {
        Ok(()) => json!({
            "content": [{ "type": "text", "text": format!("deleted {id}") }],
            "structuredContent": { "deleted": id },
            "isError": false
        }),
        Err(StoreError::NotFound) => {
            tool_error("error[not-found]: no project with this id is yours")
        }
        Err(e) => tool_error(format!("error[store-refused]: {e}")),
    }
}

/// The same line as the stdio server and the TypeScript server wrote, so every transport reads alike.
fn fidelity_text(f: &Fidelity) -> String {
    format!(
        "tables {}/{}  columns {}/{}  refs {}/{}  indexes {}/{}  round-trip: {}",
        f.tables.kept,
        f.tables.total,
        f.columns.kept,
        f.columns.total,
        f.refs.kept,
        f.refs.total,
        f.indexes.kept,
        f.indexes.total,
        if f.idempotent {
            "lossless"
        } else {
            "NOT idempotent"
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dibibest_core::registry::Outcome;

    fn fidelity(idempotent: bool) -> Fidelity {
        Fidelity {
            tables: Outcome { kept: 1, total: 2 },
            columns: Outcome { kept: 3, total: 4 },
            refs: Outcome { kept: 5, total: 6 },
            indexes: Outcome { kept: 7, total: 8 },
            idempotent,
            ..Default::default()
        }
    }

    #[test]
    fn the_fidelity_line_names_every_count_in_order() {
        assert_eq!(
            fidelity_text(&fidelity(true)),
            "tables 1/2  columns 3/4  refs 5/6  indexes 7/8  round-trip: lossless"
        );
    }

    #[test]
    fn a_round_trip_that_is_not_idempotent_says_so() {
        assert!(fidelity_text(&fidelity(false)).ends_with("round-trip: NOT idempotent"));
    }
}
