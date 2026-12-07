import { describe, expect, test } from 'bun:test';
import { DEFAULT_RPM, rateLimit, resetRateLimits, rpmOf } from './ratelimit';

const tick = (() => {
	let t = 0;
	return () => ++t * 1000; // ms: 1s apart
})();

describe('rateLimit', () => {
	test('allows up to the limit, then refuses with retry-after', () => {
		resetRateLimits();
		for (let i = 0; i < 3; i++) expect(rateLimit('u1', 3, tick).ok).toBe(true);
		const refused = rateLimit('u1', 3, tick);
		expect(refused.ok).toBe(false);
		if (!refused.ok) expect(refused.retryAfterS).toBeGreaterThan(0);
	});

	test('identities are independent', () => {
		resetRateLimits();
		expect(rateLimit('a', 1, tick).ok).toBe(true);
		expect(rateLimit('a', 1, tick).ok).toBe(false);
		expect(rateLimit('b', 1, tick).ok).toBe(true);
	});

	test('sliding window: entries expire 60s after they were counted', () => {
		resetRateLimits();
		let t = 0;
		const clock = () => (t += 1000);
		expect(rateLimit('u', 2, clock).ok).toBe(true); // t=1s
		expect(rateLimit('u', 2, clock).ok).toBe(true); // t=2s
		expect(rateLimit('u', 2, clock).ok).toBe(false); // t=3s
		t = 60_000; // both entries are now older than the window
		expect(rateLimit('u', 2, clock).ok).toBe(true);
	});

	test('retry-after counts down to the oldest expiry', () => {
		resetRateLimits();
		let t = 0;
		const clock = () => (t += 1000);
		rateLimit('u', 1, clock); // t=1s, expires at t=61s
		t = 30_000;
		const refused = rateLimit('u', 1, clock); // t=31s
		expect(refused.ok).toBe(false);
		if (!refused.ok) expect(refused.retryAfterS).toBe(30); // 61 - 31
	});

	test('resetRateLimits forgets every window', () => {
		resetRateLimits();
		expect(rateLimit('u', 1, tick).ok).toBe(true);
		expect(rateLimit('u', 1, tick).ok).toBe(false);
		resetRateLimits();
		expect(rateLimit('u', 1, tick).ok).toBe(true);
	});
});

describe('rpmOf', () => {
	test('parses the env var, falls back to the default', () => {
		expect(rpmOf(undefined)).toBe(DEFAULT_RPM);
		expect(rpmOf('')).toBe(DEFAULT_RPM);
		expect(rpmOf('nonsense')).toBe(DEFAULT_RPM);
		expect(rpmOf('0')).toBe(DEFAULT_RPM);
		expect(rpmOf('-5')).toBe(DEFAULT_RPM);
		expect(rpmOf(' 120 ')).toBe(120);
		expect(rpmOf('7.9')).toBe(7);
	});
});
