# Versioning

SemVer, enforced per **release**, decided when a release branch is cut (existing published
versions are never renamed). The base for every decision is the **previous tag** — `git
describe --tags` — never a changelog entry.

## What counts

| Bump | Trigger (since the previous tag) |
|---|---|
| **MAJOR** | A breaking change to something another party depends on: the MCP tool schemas (input/output shape), the REST project API (routes, request/response fields, status semantics), the ERD-JSON contract, the stored op/snapshot formats, a server env var or its meaning, minimum self-host requirements (image entrypoint, compose shape) |
| **MINOR** | New capabilities that do not break anything: new MCP tools, new REST routes or fields, new editor features, storage schema migrations that carry old data forward (v1→v4 style), new env vars |
| **PATCH** | Pure fixes with no new surface: bug fixes, de-flaked tests, dependency bumps without API changes, review fixes, CI plumbing |

## Rules

1. **Beta honours the semver rules**: during `0.x`, breaking changes bump MINOR (SemVer 0.x
   convention) and are listed under a **Breaking Changes** heading in the CHANGELOG; MINOR and
   PATCH keep their normal meaning. The `0.2.0-beta.N` suffix is the pre-release marker —
   `0.2.0-beta.2 → 0.2.0-beta.3` is the same version, just a later build.
2. **One decision per release, recorded in the PR** that cuts the release branch: the PR body
   states the bump and the reasons (list the triggers). A reviewer checks the claim against the
   log since the previous tag.
3. **Fix releases do not re-litigate**: if a release is cut only for fixes, it is a PATCH bump
   even when the diff is large.
4. **The version lives in one place**: the workspace `Cargo.toml` (all crates inherit), mirrored
   to `server.json`, `apps/web/package.json`, the remote-MCP `VERSION` constant and `/healthz`.
   Release automation reads the version from `Cargo.toml` and stamps the image tags — nothing else
   is edited by hand.
5. **Pre-release labels**: `beta.N` increments per build; a stable `0.2.0` drops the suffix.
   Breaking changes after a stable release follow rule 1's MAJOR row.

## Examples from this repository

- `0.1.0 → 0.2.0-beta.1`: the first beta of the 0.2 capability set (MINOR-style: new MCP tools,
  project storage, REST routes) with a pre-release marker.
- `0.2.0-beta.2`: PATCH-style content (conflict guards, fixes) under the same capability set,
  beta-increment only.
- A future `0.3.0-beta.1` would be cut when the first breaking or new-capability change lands
  after `0.2.0` (e.g. the live-editing room changing the ops route's write semantics, #160/#161).
