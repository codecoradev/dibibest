// The `resources` and `prompts` catalogs of the remote MCP, at parity with the stdio server
// (`dibibest-mcp`): the same docs, samples and prompt templates, so a client sees one server.
// Static, compile-time content only - no runtime I/O, no database (epic #52).
// NOTE: the doc/sample/template constants are copied from crates/dibibest-server/src/mcp/catalog.rs;
// change both together (the sync test in server/catalog.test.ts keeps them identical).

const DOC_DBML_GAPS = "# DBML gaps\n\nWhat the dibibest DBML subset does **not** model. Status:\n\n- **unsupported** \u2014 the parser returns an error (fails loudly, never silently drops).\n- **preserved-as-comment** \u2014 parsed into the IR passthrough store (`unknown`) and\n  re-emitted as `// unknown: <original>`; round-trips losslessly, but other\n  formats (SQL) do not see it.\n- **canonicalized** \u2014 round-trips (IR-equal, emit-stable) but the text changes.\n\nCorpus: `crates/dibibest-core/tests/corpus/*.dbml`, gate \u226595% in\n`tests/corpus_roundtrip.rs`.\n\n## Preserved as comment\n\n| Construct | Example | Notes |\n|---|---|---|\n| Unknown column settings | `salary numeric [color: red]` | Emitted on the line above the column. |\n| Table header settings | `Table t [headercolor: #3498DB] {` | Emitted at the end of the table body. |\n| Unknown index settings | `(a) [type: hash]` | Attached to the **table**, not the index; includes `pk` on composite-PK indexes. |\n| Ref settings other than `delete` / `update` | `Ref: a.b > c.d [color: #f00]` | Collected in schema-level `unknown`, emitted after the refs (association with the specific Ref is lost). `delete:` / `update:` are modeled as referential actions and map to SQL `ON DELETE` / `ON UPDATE`, Prisma `onDelete` / `onUpdate` and ERD-JSON `onDelete` / `onUpdate`. |\n| Explicit `null` | `col int [null]` | Treated as an unknown setting. |\n| Project body | `database_type: 'PostgreSQL'`, `Note { \u2026 }` | Kept verbatim line-by-line (comments inside are dropped). |\n| Enum value settings | `created [note: 'x']` | The whole line is kept as the value text. |\n\n## Canonicalized\n\n| Construct | Example | Becomes |\n|---|---|---|\n| Setting order | `[note: 'x', pk]` | `[pk, \u2026, note: 'x']` |\n| Inline refs | `owner_id int [ref: > users.id]` | Hoisted to a top-level `Ref:` line. |\n| Ref blocks | `Ref { a.b > c.d }` | One `Ref:` line per relation. |\n| Composite PK | `(a, b) [pk]` in `indexes` | Kept as a normal index plus the `pk` unknown on the table. |\n| Comments | `// text` | Dropped (except `// unknown:` lines). |\n| Index of one bare column | `name` in `indexes` | `(name)` |\n| Index key with expressions / ordering | `` (`lower(email)`) ``, `` (`id DESC`) ``, `` (a, `b DESC`) `` | Stored as a SQL key list (`(lower(email))`, `id DESC`, `a, b DESC`); emitted back in the same DBML form. A backticked bare column (`` (`a`) ``) becomes `(a)`. |\n| Partial index | `` (`fired_at WHERE resolved = false`) `` | DBML has no `WHERE` syntax, so the predicate rides in the last backtick element; stored as key + `predicate`, emitted to SQL as `ON t (fired_at) WHERE resolved = false`. A predicate-only index (`` (`WHERE \u2026`) ``) has no SQL form and is reported dropped. |\n\n## Unsupported (parse error)\n\n| Construct | Example |\n|---|---|\n| `TableGroup` | `TableGroup shop { users orders }` |\n| Table alias | `Table users as U {` |\n| Multi-line notes | `Note: '''line 1`<br>`line 2'''` |\n| Table `Note { \u2026 }` block | `Note { 'text' }` inside a table |\n| Top-level sticky notes | `Note my_note { 'text' }` |\n| Many-to-many ref | `Ref: a.id <> b.id`, also with `?` (`?<>?`): \"many-to-many `<>` relationships are not supported\" |\n| Checks blocks | `checks { `price > 0` }` |\n| `TablePartial` / `~partial` injection | `TablePartial base { id int }` |\n| Top-level `Records` / data blocks | `Records users(id) { 1 }` |\n| Quoted identifiers containing `.` or `\"` | `Table \"a.b\" {` is read as schema `a`, table `b` |\n\n## Optional relationships (`?`)\n\ndbdiagram's optional relationships ([Aug 2026](https://docs.dbdiagram.io/release-notes/2026-08-optional-relationships/)):\na `?` next to the operator marks that side optional, e.g. `posts.user_id ?> users.id`,\n`users.id <? follows.user_id`, `a.b ?-? c.d`, inline `[ref: ?> t.id]`.\n\n- Modeled in the IR (`Ref.optional_from` / `optional_to`) and round-trip losslessly\n  in DBML and ERD-JSON (`fromOptional` / `toOptional`); the canvas and the\n  diagram image draw them dashed.\n- SQL and Prisma have no equivalent (optionality there only follows from a\n  nullable column): the refs convert, and the fidelity report lists the\n  dropped `?` markers by ref.\n\n## Fidelity caveats to know\n\n- Index and Ref unknowns (other than referential actions) lose their exact owner (see above); they stay stable\n  across round-trips, which is what the corpus gate measures.\n- Columns with an unknown setting gain a `// unknown:` line on emit; that line,\n  not the original `[\u2026]` entry, is what a second parse reads.\n";

const DOC_SQL_DIALECTS = "# SQL dialects (issue #7)\n\n## Decision\n\nOne `SqlCodec` implementation, registered three times with a `Dialect` parameter:\n\n| Format id | Dialect |\n|---|---|\n| `sql` | PostgreSQL (default \u2014 existing id is unchanged) |\n| `sql:mysql` | MySQL |\n| `sql:sqlite` | SQLite |\n\nRegistered instances (not suffix-parsing in `Registry::codec`) keep the registry seam\nuntouched: ids stay plain strings, `ids()` / `dibibest formats` / MCP `list_formats`\nlist the dialects for free, and no codec imports another.\n\n**Parse** uses sqlparser's `GenericDialect` for all three (it accepts every construct\nbelow). Types are kept as raw strings \u2014 `TINYINT(1)` is *not* rewritten to `BOOLEAN`;\nfidelity over cleverness. **Emit** is dialect-specific.\n\n## What survives, per dialect\n\n| Feature | `sql` (PG) | `sql:mysql` | `sql:sqlite` |\n|---|---|---|---|\n| Tables / columns / PK / NOT NULL / UNIQUE / DEFAULT | \u2705 | \u2705 | \u2705 |\n| Foreign keys (inline + table-level) | \u2705 | \u2705 | \u2705 |\n| Identifier quoting | bare when plain; `\"\u2026\"` for spaces, dots, reserved words (`user`, `order`), inner `\"` doubled | `` `backticks` `` always | same as PostgreSQL |\n| Auto-increment (`Column.autoincrement`) | \u274c not emitted (known gap) | \u2705 `AUTO_INCREMENT` | \u2705 `PRIMARY KEY AUTOINCREMENT` |\n| Enums (`CREATE TYPE \u2026 AS ENUM`) | \u2705 parse + emit | \u274c dropped, reported | \u274c dropped, reported |\n| Plain indexes | \u2705 | \u2705 | \u2705 |\n| Partial / expression indexes | `caps` \u2705 \u00b9 | \u274c reported dropped | `caps` \u2705 \u00b9 |\n| Notes / comments | \u274c reported dropped | \u274c reported dropped | \u274c reported dropped |\n| ENGINE / charset / collation | n/a | omitted (minimal subset) | n/a |\n\n\u00b9 Pre-existing emitter limitation: a partial index's `WHERE` predicate is not yet\nre-emitted by any dialect (tracked with the COMMENT/CHECK corpus work).\n\nAuto-increment on parse: `AUTO_INCREMENT` (MySQL) and `AUTOINCREMENT` (SQLite) both set\n`Column.autoincrement`, whichever codec parses them. SQLite requires the column to be an\ninline `INTEGER PRIMARY KEY`; composite PKs with autoincrement are not valid SQLite and\nare not special-cased.\n\n## Fidelity honesty\n\n`Caps` is per dialect (`dialects`, `enums`, `expr_indexes`). Converting a schema with\nenums to `sql:mysql` / `sql:sqlite` emits no `CREATE TYPE` and the `Fidelity.dropped`\nlist says `enums have no equivalent in target format`. MySQL's inline `ENUM('a','b')`\ncolumn type is a different construct (per-column, unnamed) and is deliberately not\nsynthesised from named IR enums.\n\nTests: `crates/dibibest-core/tests/sql_dialects.rs`.\n";

const DOC_ERDJSON_SCHEMA = "# ERD-JSON contract (v1)\n\nERD-JSON is the render contract between the core IR and the canvas: the canvas\nnever parses DBML/SQL/Prisma, it consumes this. Machine-readable schema:\n[`schemas/erdjson.schema.json`](../schemas/erdjson.schema.json) (JSON Schema 2020-12).\n\n```jsonc\n{\n  \"version\": 1,\n  \"nodes\": [{\n    \"id\": \"users\",                 // stable slug of the table name\n    \"name\": \"users\",\n    \"position\": null,              // {\"x\":0,\"y\":0} once a layout ran\n    \"columns\": [{ \"name\": \"id\", \"type\": \"int\", \"isPk\": true, \"isFk\": false,\n                  \"isUnique\": false, \"isNullable\": false }],\n    \"note\": \"optional\"\n  }],\n  \"edges\": [{\n    \"id\": \"posts.user_id->users.id\",\n    \"from\": { \"table\": \"posts\", \"columns\": [\"user_id\"] },   // node ids\n    \"to\":   { \"table\": \"users\", \"columns\": [\"id\"] },\n    \"kind\": \"many-to-one\",         // | one-to-one | one-to-many\n    \"label\": \"optional\",\n    \"onDelete\": \"cascade\",         // optional: cascade | set null | set default | restrict | no action\n    \"onUpdate\": \"no action\"        // optional, same values\n  }],\n  \"meta\": { \"layout\": null }       // null | \"grid\" | \"elk\" | \"dagre\" | \"manual\"\n}\n```\n\n## Rules\n\n- **Determinism.** Same IR \u2192 byte-identical output. No timestamps (`generatedAt`\n  is deliberately absent), no random ids. Nodes sorted by `name`, edges by\n  `(from, to)`, enums by name; column order is preserved (it is semantic).\n  Pretty-printed, 2-space indent, trailing newline.\n- **Ids.** Node `id` = lowercase ASCII slug (`[^a-z0-9]` \u2192 `_`); collisions get\n  `-2`, `-3`, \u2026 in name order. Edge `id` = `<from>.<cols joined by +>-><to>.<cols>`,\n  collisions suffixed likewise. Edge endpoints reference node **ids**.\n- **Flags.** `isFk` is derived from edges (the FK side: `from` for\n  many-to-one/one-to-one, `to` for one-to-many) and ignored on parse.\n  `isNullable` is `!not_null` as stored in the IR.\n- **Extras beyond the minimal contract** (all optional, omitted when empty):\n  column `autoincrement`/`default`/`note`, node `indexes[]`, top-level `enums[]`.\n  An index holds its key either as `columns` (plain columns) or as `expr` (SQL\n  key list with parenthesised expressions, e.g. `\"(lower(email))\"`,\n  `\"account_id, id DESC\"`), plus an optional partial-index `predicate`\n  (`\"resolved = false\"`).\n  They keep the IR lossless through ERD-JSON; a canvas may ignore them.\n- **`default`** is SQL expression text, the same in every format: string\n  literals keep their single quotes (`\"'user'\"`, inner quotes doubled), numbers,\n  booleans and `NULL` are bare (`\"0\"`, `\"true\"`), functions and other\n  expressions are verbatim (`\"now()\"`, `\"'{}'::jsonb\"`).\n- **`meta.sourceFormat`** is only present when carried through from a parsed\n  ERD-JSON document; `emit(ir)` has no knowledge of the original format.\n- **`meta.layout`** `grid` is an addition to the original `null|elk|dagre|manual`.\n\n## Layout hook\n\n`erdjson::apply_layout(&mut Value, LayoutStrategy)` fills `position` and\n`meta.layout` on an emitted document. `Grid` places node *i* at\n`col = i % ceil(sqrt(n))`, `row = i / ceil(sqrt(n))`, `x = col*320`, `y = row*360`\n(integers, fixed cell). `elk`/`dagre` join the same enum in R4.\n\nPositions have no IR equivalent: `parse` stores them in the IR `unknown`\npassthrough (`erdjson:position {...}` per table, `erdjson:layout <name>` per\nschema) and `emit` restores them, so ERD-JSON \u2192 IR \u2192 ERD-JSON is idempotent.\nThese `erdjson:*` lines also appear in other codecs' `unknown` passthrough.\n";

const SAMPLE_DBML = "Table users {\n  id integer [pk, increment]\n  email varchar(255) [not null, unique]\n  created_at timestamp [default: `now()`]\n}\n\nTable posts {\n  id integer [pk, increment]\n  user_id integer [not null]\n  title varchar(200) [not null]\n}\n\nRef: posts.user_id > users.id\n";

const SAMPLE_SQL = "CREATE TABLE users (\n  id serial PRIMARY KEY,\n  email varchar(255) NOT NULL UNIQUE,\n  created_at timestamp NOT NULL DEFAULT now()\n);\n\nCREATE TABLE posts (\n  id serial PRIMARY KEY,\n  user_id integer NOT NULL REFERENCES users(id),\n  title varchar(200) NOT NULL\n);\n";

const SAMPLE_PRISMA = "datasource db {\n  provider = \"postgresql\"\n  url      = env(\"DATABASE_URL\")\n}\n\nmodel User {\n  id        Int      @id @default(autoincrement())\n  email     String   @unique\n  createdAt DateTime @default(now())\n  posts     Post[]\n}\n\nmodel Post {\n  id     Int    @id @default(autoincrement())\n  userId Int\n  title  String\n  user   User   @relation(fields: [userId], references: [id])\n}\n";

const SAMPLE_ERDJSON = "{\n  \"version\": 1,\n  \"nodes\": [\n    { \"id\": \"users\", \"name\": \"users\", \"position\": null,\n      \"columns\": [\n        { \"name\": \"id\", \"type\": \"int\", \"isPk\": true, \"isFk\": false, \"isUnique\": false, \"isNullable\": false },\n        { \"name\": \"email\", \"type\": \"varchar\", \"isPk\": false, \"isFk\": false, \"isUnique\": true, \"isNullable\": false }\n      ] },\n    { \"id\": \"posts\", \"name\": \"posts\", \"position\": null,\n      \"columns\": [\n        { \"name\": \"id\", \"type\": \"int\", \"isPk\": true, \"isFk\": false, \"isUnique\": false, \"isNullable\": false },\n        { \"name\": \"email\", \"type\": \"varchar\", \"isPk\": false, \"isFk\": false, \"isUnique\": true, \"isNullable\": false }\n      ] }\n  ],\n  \"edges\": [\n    { \"id\": \"posts.user_id->users.id\",\n      \"from\": { \"table\": \"posts\", \"columns\": [\"user_id\"] },\n      \"to\": { \"table\": \"users\", \"columns\": [\"id\"] },\n      \"kind\": \"many-to-one\" }\n  ]\n}\n";

type Resource = { uri: string; name: string; description: string; mime: string; text: string };

const RESOURCES: Resource[] = [
	{ uri: 'dibibest://docs/dbml-gaps', name: 'DBML gaps', description: 'What the dibibest DBML subset does not model: unsupported, preserved-as-comment and canonicalized constructs.', mime: 'text/markdown', text: DOC_DBML_GAPS },
	{ uri: 'dibibest://docs/sql-dialects', name: 'SQL dialects', description: 'How the sql, sql:mysql and sql:sqlite format ids differ in what they parse and emit.', mime: 'text/markdown', text: DOC_SQL_DIALECTS },
	{ uri: 'dibibest://docs/erdjson-schema', name: 'ERD-JSON contract', description: 'The ERD-JSON v1 contract: nodes, columns, edges, enums and the machine-readable JSON Schema.', mime: 'text/markdown', text: DOC_ERDJSON_SCHEMA },
	{ uri: 'dibibest://samples/dbml', name: 'DBML sample', description: 'Small DBML schema (users/posts with a ref) usable as convert_schema input.', mime: 'text/plain', text: SAMPLE_DBML },
	{ uri: 'dibibest://samples/sql', name: 'SQL sample', description: 'Small PostgreSQL DDL schema (users/posts) usable as convert_schema input.', mime: 'text/plain', text: SAMPLE_SQL },
	{ uri: 'dibibest://samples/prisma', name: 'Prisma sample', description: 'Small Prisma schema (User/Post with a relation) usable as convert_schema input.', mime: 'text/plain', text: SAMPLE_PRISMA },
	{ uri: 'dibibest://samples/erdjson', name: 'ERD-JSON sample', description: 'Minimal ERD-JSON document (two nodes, one edge) usable as convert_schema input.', mime: 'application/json', text: SAMPLE_ERDJSON }
];

type PromptSpec = { name: string; description: string; args: [string, string, boolean][]; template: string };

const PROMPTS: PromptSpec[] = [
	{
		name: 'convert-with-fidelity',
		description: 'Convert a schema to a target format and explain the fidelity report in plain language: what survived, what was dropped, what to check by hand.',
		args: [
			['source', 'Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)', true],
			['to', 'Target format id (dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson)', true]
		],
		template: "Convert the following database schema to {to} with the dibibest convert_schema tool.\n\nThen read the fidelity report that follows the converted output and explain it in plain language:\n- how many tables, columns, refs and indexes were kept vs dropped;\n- whether the round-trip is lossless;\n- which dropped constructs the user should verify or add back manually.\n\n<source>\n{source}\n</source>"
	},
	{
		name: 'document-schema',
		description: 'Produce table/column documentation from a schema as Markdown.',
		args: [['source', 'Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)', true]],
		template: "Document the following database schema in Markdown: one sentence on each table's purpose, then a bullet per column with its type and flags (primary key, unique, not null, default, note). Finish with a short paragraph describing the relationships.\n\n<source>\n{source}\n</source>"
	},
	{
		name: 'choose-target-format',
		description: 'Compare what survives in each target format for this source (list_formats knowledge + fidelity reports) and recommend one.',
		args: [['source', 'Schema source text (DBML, SQL DDL, Prisma schema or ERD-JSON)', true]],
		template: "The schema below needs a target format. Candidates (see the dibibest list_formats tool): dbml, sql, sql:mysql, sql:sqlite, prisma, erdjson.\n\nRun dibibest convert_schema from this source to each plausible candidate, compare the fidelity reports (what survives in each), then recommend exactly one target format with a short justification grounded in the reports.\n\n<source>\n{source}\n</source>"
	}
];

/** `resources/list`: the static catalog. */
export function resourcesList() {
	return { resources: RESOURCES.map((r) => ({ uri: r.uri, name: r.name, description: r.description, mimeType: r.mime })) };
}

/** `resources/read`: the text of one catalog entry, or the JSON-RPC error message. */
export function resourcesRead(uri: string | undefined): { ok: true; value: unknown } | { ok: false; error: string } {
	if (uri === undefined) return { ok: false, error: 'params.uri must be a string' };
	const r = RESOURCES.find((r) => r.uri === uri);
	if (!r) return { ok: false, error: "unknown resource uri: " + uri };
	return { ok: true, value: { contents: [{ uri: r.uri, mimeType: r.mime, text: r.text }] } };
}

/** `prompts/list`: the template catalog. */
export function promptsList() {
	return {
		prompts: PROMPTS.map((p) => ({
			name: p.name,
			description: p.description,
			arguments: p.args.map(([name, description, required]) => ({ name, description, required }))
		}))
	};
}

/** `prompts/get`: the first user message with the arguments interpolated, or the JSON-RPC error message. */
export function promptsGet(params: Record<string, unknown>): { ok: true; value: unknown } | { ok: false; error: string } {
	const name = typeof params.name === 'string' ? params.name : undefined;
	const p = PROMPTS.find((p) => p.name === name);
	if (!p) return { ok: false, error: "unknown prompt: " + (name ?? '(none)') };
	const args = (params.arguments && typeof params.arguments === 'object' ? params.arguments : {}) as Record<string, unknown>;
	let text = p.template;
	for (const [arg] of p.args) {
		const value = typeof args[arg] === 'string' ? (args[arg] as string) : '';
		text = text.split('{' + arg + '}').join(value);
	}
	return {
		ok: true,
		value: { description: p.description, messages: [{ role: 'user', content: { type: 'text', text } }] }
	};
}
