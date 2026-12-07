import { describe, expect, test } from 'bun:test';
import { onRequestGet } from '../functions/healthz';

describe('GET /healthz', () => {
	test('answers 200 { ok: true, version } without auth or arguments', () => {
		const res = onRequestGet();
		expect(res.status).toBe(200);
	});

	test('the body is the liveness document with the app version', async () => {
		const res = onRequestGet();
		const body = (await res.json()) as { ok: boolean; version: string };
		expect(body.ok).toBe(true);
		expect(body.version).toMatch(/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/);
	});
});
