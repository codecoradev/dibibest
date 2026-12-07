import { describe, expect, test } from 'bun:test';
import { isPat, parsePats, verifyPat } from './pat';

const enc = new TextEncoder();
const sha256hex = async (s: string) =>
	[...new Uint8Array(await crypto.subtle.digest('SHA-256', enc.encode(s)))]
		.map((b) => b.toString(16).padStart(2, '0'))
		.join('');

describe('isPat', () => {
	test('accepts the documented shape', () => {
		expect(isPat(`dbb_pat_${'a1B2c3D4'.repeat(5)}`)).toBe(true); // 40 chars
		expect(isPat(`dbb_pat_${'a'.repeat(32)}`)).toBe(true); // the minimum
	});

	test.each([
		['too short', `dbb_pat_${'a'.repeat(31)}`],
		['wrong prefix', `tok_${'a'.repeat(32)}`],
		['uppercase prefix', `DBB_PAT_${'a'.repeat(32)}`],
		['hyphens are not alphanumerics', `dbb_pat_${'a'.repeat(31)}-a`],
		['a JWT has dots', 'aaa.bbb.ccc'],
		['empty', '']
	])('%s → false', (_n, t) => expect(isPat(t)).toBe(false));
});

describe('parsePats', () => {
	test('newline- and comma-separated entries', () => {
		const A = 'a'.repeat(64);
		const B = 'b'.repeat(64);
		expect(parsePats(`${A}:ci,${B}:ops`)).toEqual([
			{ hash: A, label: 'ci' },
			{ hash: B, label: 'ops' }
		]);
		expect(parsePats(`${A}:ci\n${B}:ops`)).toEqual([
			{ hash: A, label: 'ci' },
			{ hash: B, label: 'ops' }
		]);
	});

	test('malformed entries are skipped, not fatal', () => {
		expect(parsePats('no-colon-here')).toEqual([]);
		expect(parsePats(`short:${'a'.repeat(63)}`)).toEqual([]);
		expect(parsePats(`${'a'.repeat(64)}:`)).toEqual([]);
		expect(parsePats(`ZZZZ:${'a'.repeat(64)}:uppercase`)).toEqual([]); // hash must be hex
		expect(parsePats(`no-colon,${'a'.repeat(64)}:good`)).toEqual([{ hash: `${'a'.repeat(64)}`, label: 'good' }]);
		expect(parsePats(undefined)).toEqual([]);
		expect(parsePats('')).toEqual([]);
	});
});

describe('verifyPat', () => {
	test('a matching token resolves to pat:<label>', async () => {
		const token = `dbb_pat_${'T'.repeat(40)}`;
		const env = { DIBIBEST_PATS: `${await sha256hex(token)}:ci` };
		expect(await verifyPat(token, env)).toEqual({ sub: 'pat:ci', label: 'ci' });
	});

	test('uppercase hex hashes are accepted (normalised)', async () => {
		const token = `dbb_pat_${'U'.repeat(33)}`;
		const upper = (await sha256hex(token)).toUpperCase();
		expect(await verifyPat(token, { DIBIBEST_PATS: `${upper}:ops` })).toEqual({ sub: 'pat:ops', label: 'ops' });
	});

	test('unknown token → null; any token with no entries → null', async () => {
		const token = `dbb_pat_${'V'.repeat(36)}`;
		const env = { DIBIBEST_PATS: `${await sha256hex(`dbb_pat_${'W'.repeat(36)}`)}:ci` };
		expect(await verifyPat(token, env)).toBeNull();
		expect(await verifyPat(token, {})).toBeNull();
		expect(await verifyPat(token, { DIBIBEST_PATS: 'garbage' })).toBeNull();
	});

	test('a non-PAT token is refused without even hashing', async () => {
		expect(await verifyPat('oauth-jwt-value', { DIBIBEST_PATS: 'irrelevant' })).toBeNull();
	});

	test('one entry among many matches', async () => {
		const [a, b, c] = [`dbb_pat_${'A'.repeat(40)}`, `dbb_pat_${'B'.repeat(40)}`, `dbb_pat_${'C'.repeat(40)}`];
		const env = { DIBIBEST_PATS: [`${await sha256hex(a)}:one`, `${await sha256hex(b)}:two`].join('\n') };
		expect(await verifyPat(a, env)).toEqual({ sub: 'pat:one', label: 'one' });
		expect(await verifyPat(b, env)).toEqual({ sub: 'pat:two', label: 'two' });
		expect(await verifyPat(c, env)).toBeNull();
	});
});
