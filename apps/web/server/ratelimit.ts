// Per-identity rate limit for the remote MCP (#132): a sliding one-minute
// window in memory, per isolate. Pages Functions scale across many isolates
// and nothing is shared between them, so this is best effort by design: the
// effective ceiling is a small multiple of the configured limit and
// `retry-after` is approximate. Precision (hard quotas, billing) would need
// Durable Objects — an owner call deliberately not taken while the
// architecture stays without a database (epic #52).

export type Now = () => number;

const WINDOW_MS = 60_000;

/** Requests per identity per minute when `DIBIBEST_MCP_RPM` is not set or unusable. */
export const DEFAULT_RPM = 60;

const windows = new Map<string, number[]>();

/** Test hook: forget every window. */
export function resetRateLimits() {
	windows.clear();
}

/** Requests per minute from `DIBIBEST_MCP_RPM`; missing or nonsensical values fall back to the default. */
export function rpmOf(raw: string | undefined): number {
	const v = Number(raw?.trim());
	return Number.isFinite(v) && v >= 1 ? Math.floor(v) : DEFAULT_RPM;
}

export type Limit = { ok: true } | { ok: false; retryAfterS: number };

/** Count one request for `key` at `now()` (ms) and say whether it is over `rpm`. */
export function rateLimit(key: string, rpm: number, now: Now = Date.now): Limit {
	const t = now();
	const window = (windows.get(key) ?? []).filter((ts) => ts > t - WINDOW_MS);
	if (window.length >= rpm) {
		windows.set(key, window);
		return { ok: false, retryAfterS: Math.max(1, Math.ceil((window[0]! + WINDOW_MS - t) / 1000)) };
	}
	window.push(t);
	windows.set(key, window);
	return { ok: true };
}
