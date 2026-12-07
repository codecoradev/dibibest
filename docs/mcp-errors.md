# MCP error catalog

How the stdio MCP server (`crates/dibibest-mcp`) reports failures. Codes are
**stable**: they never change meaning, new failure classes get new codes.
Tool failures are MCP tool results with `isError: true` and a text block that
starts with `error[<code>]:` — they are **not** JSON-RPC protocol errors.
Protocol-level failures use standard JSON-RPC codes.

## Tool error codes (`error[<code>]: …`, `isError: true`)

| Code | Raised by | Meaning |
|---|---|---|
| `error[unknown-format]` | `convert_schema` | `from`/`to` id is not a registered format. The message lists the valid ids and the nearest known id (edit-distance typo hint): `unknown format id \`sgl\`; valid ids: dbml, sql, … ; did you mean \`sql\`? (edit distance 1)` |
| `error[undetectable]` | `detect_format` | `dibibest_core::detect_format` found no format for the input. The message suggests passing an explicit `from` (one of the registered ids). |
| `error[invalid-argument]` | `convert_schema` | An argument value is out of range, e.g. `fidelity_detail` is neither `"summary"` nor `"full"`. |
| `error[<core code>]` | `convert_schema`, `render_diagram` | Conversion/rendering failed; the code comes from `dibibest_core::CoreError::code()` and is cataloged in [`errors.md`](errors.md) (`unclosed-block`, `bad-ref-line`, `parse-error`, `detect-failed`, `emit-error`, `unknown-format`, `internal`, …). |
| `error: \`theme\` must be dark or light` | `render_diagram` | Legacy text (no bracketed code yet); kept stable for compatibility. |
| `unknown tool: <name>` | `tools/call` | Tool name is not registered. |

## JSON-RPC protocol errors

| Code | Meaning |
|---|---|
| `-32700` | Parse error: the line is not valid JSON (`id` is `null`). |
| `-32601` | Method not found: the method is not one of `initialize`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`, `prompts/list`, `prompts/get`. |
| `-32602` | Invalid params: unknown resource `uri` (`unknown resource uri: …`) or unknown prompt `name` (`unknown prompt: …`). |

## Where codes are pinned

- Core codes: `CoreError::code()` asserted in
  `crates/dibibest-core/src/lib.rs` (`error_codes_are_stable`).
- MCP surfaces (undetectable, unknown-format with typo hint, invalid
  argument, image/protocol shapes): `crates/dibibest-mcp/tests/conformance.rs`.
- The `error[code]:` prefix convention itself: `docs/errors.md` and this file.
