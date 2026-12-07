// Personal Access Tokens for the remote MCP (#131): the owner reversed the old
// "there are no API keys" stance so headless clients (CI jobs, agents,
// server-to-server) can call the endpoint without a browser login. There is
// still no database (epic #52): the operator publishes SHA-256 hashes of the
// tokens as the `DIBIBEST_PATS` secret — one `<sha256hex>:<label>` entry per
// line or comma — and verification compares the presented token's hash against
// those entries in constant time. Tokens themselves are never stored or logged.

/** What a Personal Access Token looks like; OAuth JWTs (which contain dots) never match. */
export const PAT_PATTERN = /^dbb_pat_[A-Za-z0-9]{32,}$/;

/** True when the bearer token has the shape of a Personal Access Token. */
export const isPat = (token: string): boolean => PAT_PATTERN.test(token);

export type PatEntry = { hash: string; label: string };

/** `<sha256hex>:<label>` entries separated by commas or newlines. Malformed entries are skipped, not fatal. */
export function parsePats(raw: string | undefined): PatEntry[] {
	if (!raw) return [];
	const out: PatEntry[] = [];
	for (const line of raw.split(/[\n,]/)) {
		const i = line.indexOf(':');
		const hash = i === -1 ? '' : line.slice(0, i).trim().toLowerCase();
		const label = i === -1 ? '' : line.slice(i + 1).trim();
		if (/^[0-9a-f]{64}$/.test(hash) && label) out.push({ hash, label });
	}
	return out;
}

/** A verified PAT caller — the same identity shape the OAuth path produces; `sub` is what the rate limiter keys on. */
export type PatIdentity = { sub: string; label: string };

const enc = new TextEncoder();

const hexToBytes = (hex: string): Uint8Array<ArrayBuffer> => {
	const out = new Uint8Array(new ArrayBuffer(hex.length / 2));
	for (let i = 0; i < out.length; i++) out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
	return out;
};

/** Compare two byte strings without leaking where they first differ. */
function equalConstTime(a: Uint8Array, b: Uint8Array): boolean {
	let diff = a.length ^ b.length;
	for (let i = 0; i < a.length; i++) diff |= a[i]! ^ b[i]!;
	return diff === 0;
}

/** The identity (`pat:<label>`) when `token` is a well-formed PAT matching one entry, null otherwise. */
export async function verifyPat(token: string, env: { DIBIBEST_PATS?: string }): Promise<PatIdentity | null> {
	if (!isPat(token)) return null;
	const entries = parsePats(env.DIBIBEST_PATS);
	if (entries.length === 0) return null;
	const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', enc.encode(token)));
	let label: string | null = null;
	for (const e of entries) {
		// every entry is compared, so the work does not depend on which one matches
		if (equalConstTime(digest, hexToBytes(e.hash))) label = e.label;
	}
	return label ? { sub: `pat:${label}`, label } : null;
}
