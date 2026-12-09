// /healthz — unauthenticated liveness probe for uptime checks and the compose
// deployment (#133). Deliberately outside the MCP auth path: Pages dispatches
// functions/ files by filename, so this never reaches server/mcp.ts, which
// handles only /mcp. Keep the answer tiny and allocation-free.
export const onRequestGet = () => Response.json({ ok: true, version: '0.2.0-beta.4' });
