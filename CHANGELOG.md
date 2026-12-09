# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0-beta.4] - 2026-12-09

### Added

- **Live editing on the server (#160, first half of #88)**: a WebSocket room per project at
  \`GET /v1/live/{project}?since_seq=N\` — the measured spike promoted to the real server.
  Server-ordered text (the \`@codemirror/collab\` model, no CRDT): server-side rebase, idempotent
  resubmits, reconnect replay, resync for clients too far behind, a gate that refuses agent
  changes that do not parse. Identity is the real one — session cookie for people, verified
  bearer token for agents — with ownership enforced (foreign project → 404) and an Origin check
  on the upgrade.

## [0.2.0-beta.2] - 2026-12-08

### Added

- **Cloud projects in the web app** (#86): the workspace can save projects to the server's store —
  a Local/Cloud switch in the project menu ("◍ This browser" / "☁ user"), the cloud side listed
  from the server, opening reads the snapshot + replayed ops, saving appends an idempotent op and
  a fresh snapshot in one call, rename/delete work on both sides. First cloud save of the session
  offers copying the local projects over (idempotent by id).
- **Server**: `title` on projects (schema v4 migration, returned in the list), `PATCH /projects/{id}`
  rename (owner-checked), `POST /projects/{id}/ops` accepts `snapshotState` and snapshots it at the
  appended op's seq (explicit `snapshotSeq` still wins), store contract gains rename.

## [0.2.0-beta.1] - 2026-12-07

First public beta: bidirectional schema conversion (DBML ⇄ SQL ⇄ Prisma ⇄ ERD-JSON)
with a fidelity report on every conversion, an ERD web playground, a Rust server,
and MCP surfaces for AI agents (stdio and remote).

### Added

- **Core (crates/dibibest-core):** DBML, PostgreSQL, MySQL and SQLite, Prisma and
  ERD-JSON codecs over one IR, behind a registry that keeps formats independent;
  every conversion carries a fidelity report (tables/columns/refs/indexes kept vs
  total, dropped items, round-trip idempotency) (#19, #20, #28, #29).
- **MCP stdio (dibibest-mcp):** full protocol surface — version negotiation on
  `initialize`, `ping`, `tools/list`, `tools/call` (`convert_schema`,
  `render_diagram`, `detect_format`, `list_formats`), `resources` (format docs and
  samples), `prompts` (convert/document/choose templates), `outputSchema` on tool
  results, SVG + image content blocks, optional `fidelity_detail: full`, stable
  `error[catalog]` codes with valid-value hints and nearest-match suggestions, and
  a `--version` flag (#23, #134, #136, #138, #140).
- **Remote MCP:** Streamable HTTP endpoint speaking the legacy handshake, the
  2025-11-25 revision and the stateless 2026-07-28 era (`server/discover`),
  Open CORS for browser clients, RFC 9728 protected-resource metadata, OAuth via
  Gatehouse (JWT + JWKS verification, CIMD clients, RFC 8707 resource indicators),
  Personal Access Tokens (`dbb_pat_…`, SHA-256 hash entries, no database) and a
  per-identity sliding-window rate limit with 429 + retry-after (#55, #68–#73,
  #99, #106–#108, #137).
- **Contract fixtures:** 55+ JSON cases replayed by both the TypeScript and the
  Rust servers, holding them to one observable behaviour (#98, #99, #106).
- **dibibest-server:** Rust server with the web app, probe endpoints, header/read
  timeouts, connection caps, a write timeout, scheduled database backups with
  retention and a tried restore, an op log + snapshot store behind a SQLite single
  writer, and deploy assets (Dockerfile, compose, docs) (#96, #97, #110, #111,
  #113–#116).
- **Web playground:** three layouts (text-first, canvas-first, explorer) over one
  ERD-JSON; editor assists (auto-close, Tab suggestions, Format); local projects
  in IndexedDB with import/download; CodeCora ID sign-in for import/export; SVG
  and PNG export of the diagram; phone layout; an unauthenticated `/healthz`
  liveness endpoint (#22, #53, #54, #57, #59, #62, #63, #83, #139).
- **CLI:** `dibibest convert` and `dibibest render` (stdin/file → stdout, fidelity
  to stderr) (#23, #65).
- **Tooling:** MCP registry `server.json` validated against the official
  2025-10-17 schema; release pipeline building static musl binaries (amd64 +
  arm64) and the multi-arch GHCR image; protocol conformance and fuzz targets
  (#23, #140, release workflow).

### Fixed

- Core: one-to-many FKs emitted on the correct side with fidelity matching refs
  by endpoints (#46); referential actions `ON DELETE`/`ON UPDATE` across codecs
  (#47); valid SQL for string defaults, expressions and non-plain identifiers
  (#48); expression and partial indexes without DBML backticks (#51); optional
  (`?`) and non-associative (`<>`) relationships no longer corrupt the schema
  (#77); duplicate table/column/enum names refused instead of crashing the canvas
  (#78); DBML block grammar made line-agnostic (#26); fidelity measured against
  source text, not post-parse IR (#29).
- Web: authorization-server metadata answered on the MCP origin (#73); modern
  MCP requests answered 400 so clients fall back to `initialize` (#69); CORS for
  browser origins instead of a 403 (#68); header popups close on outside click
  and Escape (#80); one-row headers and diagram fitting on paste (#81); a project
  saved with duplicates by an older build no longer fails to open (#79);
  return_to that normalises into a protocol-relative path is refused (#101).
- Server: backups and their directory readable by the owner only (#115).

### Security

- Gatehouse OAuth for sign-in and the remote MCP: PKCE, signed cookies, validated
  and cached provider metadata, access-token verification with an algorithm
  allow-list (#100–#103, #105); constant-time PAT hash comparison (#137).

### CI

- fmt / clippy / tests / web checks / MCP smoke, the Cora AI review with a
  `.cora.yaml` (focus areas, a codec↔round-trip-test rule, command-written file
  ignores), branch-naming, conventional-commit and PR-description gates, Trivy
  and cargo-audit scans (#112, #135).
