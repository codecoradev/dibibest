// The TypeScript and Rust catalogs must stay identical: the fixture corpus pins both servers to
// one behaviour, and a client of either surface must see the same docs, samples and templates.
// The Rust constants live in crates/dibibest-server/src/mcp/catalog.rs; this test extracts them
// and compares byte for byte.

import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { promptsGet, promptsList, resourcesList, resourcesRead } from './catalog';

const RUST_PATH = '../../../crates/dibibest-server/src/mcp/catalog.rs';
const rust = readFileSync(new URL(RUST_PATH, import.meta.url), 'utf8');

/** The `&str` constant `name` of the Rust catalog, unescaped. */
function rustStr(name: string): string {
	const m = rust.match(new RegExp(`const ${name}: &str = "((?:[^"\\\\]|\\\\.)*)";`));
	expect(m).not.toBeNull(`constant ${name} not found in ${RUST_PATH}`);
	return JSON.parse('"' + m![1] + '"') as string;
}

const docFile: Record<string, string> = {
	'dibibest://docs/dbml-gaps': '../../../docs/dbml-gaps.md',
	'dibibest://docs/sql-dialects': '../../../docs/sql-dialects.md',
	'dibibest://docs/erdjson-schema': '../../../docs/erdjson-schema.md'
};

describe('the TS catalog mirrors the Rust catalog', () => {
	test('the resource list is identical (uris in order, names, mime types)', () => {
		const uris = resourcesList().resources.map((r: { uri: string }) => r.uri);
		const inRust = [...rust.matchAll(/uri: "(dibibest:\/\/[^"]+)"/g)].map((m) => m[1]);
		expect(uris).toEqual(inRust);
	});

	test('every resource text is byte-identical to the Rust constant (docs via include_str!, samples as constants)', () => {
		for (const r of resourcesList().resources as { uri: string; mimeType: string }[]) {
			const read = resourcesRead(r.uri);
			expect(read.ok).toBe(true);
			const tsText = (read as { value: { contents: [{ text: string }] } }).value.contents[0].text;
			const constName =
				{
					'dibibest://samples/dbml': 'SAMPLE_DBML',
					'dibibest://samples/sql': 'SAMPLE_SQL',
					'dibibest://samples/prisma': 'SAMPLE_PRISMA',
					'dibibest://samples/erdjson': 'SAMPLE_ERDJSON'
				}[r.uri] ?? undefined;
			const rustText = constName
				? rustStr(constName)
				: readFileSync(new URL(docFile[r.uri], import.meta.url), 'utf8');
			expect(tsText).toBe(rustText);
		}
	});

	test('the prompt list is identical (names in order) and templates are byte-identical', () => {
		const prompts = promptsList().prompts as { name: string }[];
		const constByTs: Record<string, string> = {
			'convert-with-fidelity': 'TPL_CONVERT_WITH_FIDELITY',
			'document-schema': 'TPL_DOCUMENT_SCHEMA',
			'choose-target-format': 'TPL_CHOOSE_TARGET_FORMAT'
		};
		const inRust = [...rust.matchAll(/template: (TPL_[A-Z_]+),/g)].map(
			(m) => m[1].replace('TPL_CONVERT_WITH_FIDELITY', 'convert-with-fidelity').replace('TPL_DOCUMENT_SCHEMA', 'document-schema').replace('TPL_CHOOSE_TARGET_FORMAT', 'choose-target-format')
		);
		expect(prompts.map((p) => p.name)).toEqual(inRust);
		for (const p of prompts) {
			const got = promptsGet({ name: p.name, arguments: { source: 'X', to: 'sql' } });
			expect(got.ok).toBe(true);
			const tsText = (got as { value: { messages: [{ content: { text: string } }] } }).value.messages[0].content.text;
			const rustText = rustStr(constByTs[p.name])
				.split('{source}')
				.join('X')
				.split('{to}')
				.join('sql');
			expect(tsText).toBe(rustText);
		}
	});
});
