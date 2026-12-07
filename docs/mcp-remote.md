# Remote MCP: Personal Access Tokens

The remote MCP at `https://dibibest.codecora.dev/mcp` accepts two kinds of
bearer token:

1. **OAuth** — the interactive path. Clients discover Gatehouse from the
   protected-resource metadata (RFC 9728), log in with a CodeCora ID, and send
   the resulting access token. This is what Claude and other MCP clients do.
2. **Personal Access Tokens (PATs)** — the headless path, added in #131. CI
   jobs, agents and server-to-server callers cannot click through a browser
   login; a PAT lets them call the same read-only tools without one. This
   reverses the earlier "there are no API keys" stance, by owner decision.

Both paths produce the same verified identity and the same tools; there is no
scope difference today (everything the remote MCP serves is read-only).

## What a PAT looks like

    dbb_pat_<32 or more alphanumerics>

The prefix `dbb_pat_` is fixed; the rest is random alphanumerics (40 chars is
a good length). The verification pattern is `/^dbb_pat_[A-Za-z0-9]{32,}$/`.

## How verification works (no database)

dibibest has no server-side database (epic #52), so PATs are not stored —
their **SHA-256 hashes** are. The operator publishes them as one Pages secret:

    <sha256hex>:<label>[,<sha256hex>:<label>...]

Entries are separated by commas or newlines; `<label>` is a short name you
choose (e.g. `ci`, `laptop-agent`). Verification digests the presented token
with SHA-256 and compares the hash against every entry in constant time; the
caller identity becomes `pat:<label>`. Plaintext tokens exist only where you
generated them and in the client config — never on the server, never in logs.

### Minting a token and publishing its hash

Generate a token locally (any generator works; `openssl` is shown), hash it,
and put `<hash>:<label>` into the `DIBIBEST_PATS` secret. Never paste a
complete token anywhere but the client config:

    # 1. generate 40 alnum characters:
    openssl rand -base64 30 | tr -dc 'A-Za-z0-9' | head -c 40
    # 2. assemble the client secret in your editor or clipboard only: the
    #    literal prefix `dbb_pat_` followed by those 40 characters.
    # 3. hash the FULL secret: run the hasher, then type or paste the secret
    #    and press Enter, then Ctrl-D to end input — nothing is written to disk:
    shasum -a 256   # macOS; on Linux: sha256sum
    # 4. append the label to the hex digest; that line is one secret entry:
    #    <sha256hex>:ci

    wrangler pages secret put DIBIBEST_PATS --project-name dibibest
    # paste one or more `<sha256hex>:<label>` entries, comma- or newline-separated

Rotating or revoking a token = removing its entry (or replacing it) and
redeploying/re-running `wrangler pages secret put`; the next request with the
old token gets `401 invalid_token`.

## Calling the MCP with a PAT

    curl -sS https://dibibest.codecora.dev/mcp \
      -H 'authorization: Bearer dbb_pat_…' \
      -H 'content-type: application/json' \
      -H 'accept: application/json' \
      -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'

A conversion:

    curl -sS https://dibibest.codecora.dev/mcp \
      -H 'authorization: Bearer dbb_pat_…' \
      -H 'content-type: application/json' \
      -H 'accept: application/json' \
      -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"convert_schema","arguments":{"source":"Table users { id integer [pk] }","to":"sql"}}}'

Wrong or malformed tokens get the same `401` shape as the OAuth path, with
`WWW-Authenticate: Bearer … resource_metadata="…/.well-known/oauth-protected-resource/mcp"`.

MCP client config (e.g. Claude Code) — the token replaces the OAuth flow:

    { "mcpServers": { "dibibest": { "url": "https://dibibest.codecora.dev/mcp",
                                    "headers": { "authorization": "Bearer dbb_pat_…" } } } }

## Rate limiting (per identity, best effort)

Every verified caller — OAuth `sub` or `pat:<label>` — is limited to
`DIBIBEST_MCP_RPM` requests per minute (default 60, #132). Over the limit the
endpoint answers `429` with a `retry-after` header and `{"error":"rate limited"}`.

The counter is an in-memory sliding window **per isolate**: Cloudflare Pages
runs many isolates and shares nothing between them, so the limit is best
effort — a burst can land on different isolates and the effective ceiling is a
small multiple of the configured limit, and `retry-after` is approximate.
This is deliberate while the architecture stays database-free; hard, precise
quotas (e.g. for billing) would need Durable Objects/KV and are an explicit
future decision, not part of #131/#132's first step.

## Resolution of #131

#131 asked for an owner decision first: **approved** — PATs are accepted
alongside OAuth, hashed at rest (SHA-256 in the `DIBIBEST_PATS` secret, never
plaintext), scoped to the existing read-only tools (the remote MCP has no
write tools), identified as `pat:<label>`. The per-token list/revoke UI and
audit fields (created, last-used) from the issue remain open work; revocation
today is operator-side via the secret, as described above.
