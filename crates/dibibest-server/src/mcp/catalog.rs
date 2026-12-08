//! The `resources` and `prompts` capabilities of the remote MCP, at parity with the stdio server
//! (`dibibest-mcp`). Static catalogs, compile-time only (no runtime I/O): the format docs are
//! embedded with `include_str!`, the samples and prompt templates are constants copied from the
//! stdio server so both surfaces read alike to a client.

use serde_json::{json, Value};

const DOC_DBML_GAPS: &str = include_str!("../../../../docs/dbml-gaps.md");
const DOC_SQL_DIALECTS: &str = include_str!("../../../../docs/sql-dialects.md");
const DOC_ERDJSON_SCHEMA: &str = include_str!("../../../../docs/erdjson-schema.md");

const SAMPLE_DBML: &str = "Table users {\n  id integer [pk, increment]\n  email varchar(255) [not null, unique]\n  created_at timestamp [default: `now()`]\n}\n\nTable posts {\n  id integer [pk, increment]\n  user_id integer [not null]\n  title varchar(200) [not null]\n}\n\nRef: posts.user_id > users.id\n";

const SAMPLE_SQL: &str = "CREATE TABLE users (\n  id serial PRIMARY KEY,\n  email varchar(255) NOT NULL UNIQUE,\n  created_at timestamp NOT NULL DEFAULT now()\n);\n\nCREATE TABLE posts (\n  id serial PRIMARY KEY,\n  user_id integer NOT NULL REFERENCES users(id),\n  title varchar(200) NOT NULL\n);\n";

const SAMPLE_PRISMA: &str = "datasource db {\n  provider = \"postgresql\"\n  url      = env(\"DATABASE_URL\")\n}\n\nmodel User {\n  id        Int      @id @default(autoincrement())\n  email     String   @unique\n  createdAt DateTime @default(now())\n  posts     Post[]\n}\n\nmodel Post {\n  id     Int    @id @default(autoincrement())\n  userId Int\n  title  String\n  user   User   @relation(fields: [userId], references: [id])\n}\n";

const SAMPLE_ERDJSON: &str = "{\n  \"version\": 1,\n  \"nodes\": [\n    { \"id\": \"users\", \"name\": \"users\", \"position\": null,\n      \"columns\": [\n        { \"name\": \"id\", \"type\": \"int\", \"isPk\": true, \"isFk\": false, \"isUnique\": false, \"isNullable\": false },\n        { \"name\": \"email\", \"type\": \"varchar\", \"isPk\": false, \"isFk\": false, \"isUnique\": true, \"isNullable\": false }\n      ] },\n    { \"id\": \"posts\", \"name\": \"posts\", \"position\": null,\n      \"columns\": [\n        { \"name\": \"id\", \"type\": \"int\", \"isPk\": true, \"isFk\": false, \"isUnique\": false, \"isNullable\": false },\n        { \"name\": \"email\", \"type\": \"varchar\", \"isPk\": false, \"isFk\": false, \"isUnique\": true, \"isNullable\": false }\n      ] }\n  ],\n  \"edges\": [\n    { \"id\": \"posts.user_id->users.id\",\n      \"from\": { \"table\": \"posts\", \"columns\": [\"user_id\"] },\n      \"to\": { \"table\": \"users\", \"columns\": [\"id\"] },\n      \"kind\": \"many-to-one\" }\n  ]\n}\n";

const TPL_CONVERT_WITH_FIDELITY: &str = "Convert the following database schema to {to} with the dibibest convert_schema tool.\n\nThen read the fidelity report that follows the converted output and explain it in plain language:\n- how many tables, columns, refs and indexes were kept vs dropped;\n- whether the round-trip is lossless;\n- which dropped constructs the user should verify or add back manually.\n\n<source>\n{source}\n</source>";

const TPL_DOCUMENT_SCHEMA: &str = "Document the following database schema in Markdown: one sentence on each table's purpose, then a bullet per column with its type and flags (primary key, unique, not null, default, note). Finish with a short paragraph describing the relationships.\n\n<source>\n{source}\n</source>";

const TPL_CHOOSE_TARGET_FORMAT: &str = "The schema below needs a target format. Candidates (see the dibibest list_formats tool): dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson.\n\nRun dibibest convert_schema from this source to each plausible candidate, compare the fidelity reports (what survives in each), then recommend exactly one target format with a short justification grounded in the reports.\n\n<source>\n{source}\n</source>";

/// One entry of the static `resources/list` catalog.
struct Resource {
    uri: &'static str,
    name: &'static str,
    description: &'static str,
    mime: &'static str,
    text: &'static str,
}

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
        description: "Minimal ERD-JSON document (two nodes, one edge) usable as convert_schema input.",
        mime: "application/json",
        text: SAMPLE_ERDJSON,
    },
];

/// One prompt template: metadata plus the message text with `{name}` placeholders.
struct PromptSpec {
    name: &'static str,
    description: &'static str,
    args: &'static [(&'static str, &'static str, bool)],
    template: &'static str,
}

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

/// `resources/list`: the static catalog.
pub fn resources_list() -> Value {
    json!({ "resources": RESOURCES.iter().map(|r| json!({
        "uri": r.uri,
        "name": r.name,
        "description": r.description,
        "mimeType": r.mime,
    })).collect::<Vec<_>>() })
}

/// `resources/read`: the text of one catalog entry; `Err` is the JSON-RPC error message.
pub fn resources_read(uri: Option<&str>) -> Result<Value, String> {
    let Some(uri) = uri else {
        return Err("params.uri must be a string".into());
    };
    let r = RESOURCES
        .iter()
        .find(|r| r.uri == uri)
        .ok_or_else(|| format!("unknown resource uri: {uri}"))?;
    Ok(json!({
        "contents": [{ "uri": r.uri, "mimeType": r.mime, "text": r.text }]
    }))
}

/// `prompts/list`: the template catalog.
pub fn prompts_list() -> Value {
    json!({ "prompts": PROMPTS.iter().map(|p| json!({
        "name": p.name,
        "description": p.description,
        "arguments": p.args.iter().map(|(name, description, required)| json!({
            "name": name,
            "description": description,
            "required": required,
        })).collect::<Vec<_>>(),
    })).collect::<Vec<_>>() })
}

/// `prompts/get`: the first user message with the arguments interpolated; `Err` is the
/// JSON-RPC error message.
pub fn prompts_get(params: &Value) -> Result<Value, String> {
    let name = params.get("name").and_then(Value::as_str);
    let p = PROMPTS
        .iter()
        .find(|p| Some(p.name) == name)
        .ok_or_else(|| format!("unknown prompt: {}", name.unwrap_or("(none)")))?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut text = p.template.to_string();
    for (arg, _, _) in p.args {
        let value = args.get(arg).and_then(Value::as_str).unwrap_or("");
        text = text.replace(&format!("{{{arg}}}"), value);
    }
    Ok(json!({
        "description": p.description,
        "messages": [{ "role": "user", "content": { "type": "text", "text": text } }]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_resource_is_readable_and_non_empty() {
        let list = resources_list();
        for uri in list["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["uri"].as_str().unwrap())
        {
            let read = resources_read(Some(uri)).unwrap();
            let text = read["contents"][0]["text"].as_str().unwrap();
            assert!(!text.is_empty(), "{uri} has empty text");
        }
    }

    #[test]
    fn an_unknown_resource_uri_is_named_in_the_error() {
        let err = resources_read(Some("dibibest://nope")).unwrap_err();
        assert!(err.contains("dibibest://nope"));
    }

    #[test]
    fn a_prompt_interpolates_both_arguments() {
        let got = prompts_get(&json!({
            "name": "convert-with-fidelity",
            "arguments": { "source": "Table a {}", "to": "sql" }
        }))
        .unwrap();
        let text = got["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("to sql"));
        assert!(text.contains("Table a {}"));
        assert!(!text.contains("{source}"), "placeholder left behind");
    }

    #[test]
    fn an_unknown_prompt_is_named_in_the_error() {
        let err = prompts_get(&json!({ "name": "nope" })).unwrap_err();
        assert!(err.contains("nope"));
    }
}
