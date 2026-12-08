// Cloud projects: the REST API of the dibibest server (`/projects`, issue #86).
// One shape with the local adapter (`projects.ts`), so the workspace can switch
// between them without knowing which one answered. Requires sign-in: the routes
// read the `dibibest_session` cookie the server set, and answer 401 without one.

import type { ErdDoc } from './core';

export type CloudProject = {
	id: string;
	title: string;
	seq: number;
	schemaVersion: number;
	createdAt: number;
};

export type CloudSnapshot = { seq: number; state: string; schemaVersion: number };

export type CloudOp = { seq: number; key: string; actor: string; payload: string; schemaVersion: number };

export type CloudProjectContent = {
	id: string;
	seq: number;
	snapshot: CloudSnapshot | null;
	ops: CloudOp[];
};

export type CloudEnabled = { on: boolean; reason: string };

/** Asks the server whether project storage is there and the user is signed in. */
export async function cloudStatus(): Promise<CloudEnabled> {
	try {
		const res = await fetch('/projects', { headers: { accept: 'application/json' }, cache: 'no-store' });
		if (res.status === 401) return { on: true, reason: 'sign-in' };
		if (res.ok) return { on: true, reason: 'ok' };
		return { on: false, reason: `HTTP ${res.status}` };
	} catch {
		return { on: false, reason: 'offline' };
	}
}

async function api<T>(method: string, uri: string, body?: unknown): Promise<T> {
	const res = await fetch(uri, {
		method,
		headers: {
			'content-type': 'application/json',
			accept: 'application/json'
		},
		body: body === undefined ? undefined : JSON.stringify(body)
	});
	const text = await res.text();
	let json: unknown = null;
	try {
		json = JSON.parse(text);
	} catch {
		/* non-JSON (an SPA page behind a stale server): handled below */
	}
	if (!res.ok) {
		const why =
			(json as { error?: string } | null)?.error ??
			(res.status === 401 ? 'sign in to use cloud projects' : `HTTP ${res.status}`);
		throw new Error(why);
	}
	return json as T;
}

export async function cloudList(): Promise<CloudProject[]> {
	const r = await api<{ projects: CloudProject[] }>('GET', '/projects');
	return r.projects;
}

export async function cloudCreate(id: string, title: string, schemaVersion = 1): Promise<void> {
	await api('POST', '/projects', { id, title, schemaVersion });
}

/** One page of the project content (the server caps the ops per answer). */
export async function cloudOpenPage(id: string, after?: number, limit?: number): Promise<CloudProjectContent> {
	const q = new URLSearchParams();
	if (after !== undefined) q.set('after', String(after));
	if (limit !== undefined) q.set('limit', String(limit));
	const qs = q.toString();
	return api<CloudProjectContent>('GET', `/projects/${encodeURIComponent(id)}${qs ? `?${qs}` : ''}`);
}

/** The whole project content: pages through every op after the snapshot, in order. */
export async function cloudOpen(id: string): Promise<CloudProjectContent> {
	let page = await cloudOpenPage(id);
	while (page.ops.at(-1) && (page as { hasMore?: boolean }).hasMore) {
		const next = await cloudOpenPage(id, page.ops.at(-1)!.seq);
		page = { ...next, ops: [...page.ops, ...next.ops] };
	}
	return page;
}

/** One save = one op (idempotent by `key`); with `state`, also a snapshot at the appended seq. */
export async function cloudSave(
	id: string,
	key: string,
	payload: string,
	options: { state?: string; schemaVersion?: number } = {}
): Promise<{ seq: number; duplicate: boolean }> {
	return api('POST', `/projects/${encodeURIComponent(id)}/ops`, {
		key,
		payload,
		schemaVersion: options.schemaVersion ?? 1,
		snapshotState: options.state
	});
}

export async function cloudRename(id: string, title: string): Promise<void> {
	await api('PATCH', `/projects/${encodeURIComponent(id)}`, { title });
}

export async function cloudDelete(id: string): Promise<void> {
	await api('DELETE', `/projects/${encodeURIComponent(id)}`);
}
