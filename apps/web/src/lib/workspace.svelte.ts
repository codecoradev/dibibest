// The one workspace store. Every layout reads `erd` (ERD-JSON, $state.raw) — there
// is no second model. Text and canvas edits both end in `analyze`, so what you see
// is always what the core parsed.
import { convert, renderSvg, toErd, type ErdDoc, type ErdNode, type Fidelity } from './core';
import { svgToPng } from './diagram';
import { placeNodes, sanitizeErd } from './layout';
import {
	deleteProject,
	download,
	extensionFor,
	fileBase,
	formatFromFileName,
	getProject,
	lastProjectId,
	listProjects,
	newId,
	packState,
	persistent,
	saveProject,
	unpackState,
	type ProjectSummary
} from './projects';
import { cloudCreate, cloudDelete, cloudList, cloudOpen, cloudRename, cloudSave, cloudStatus, cloudStateAt, cloudVersions, StaleBaseError, type CloudVersion } from './projects-cloud';
import { auth } from './auth.svelte';

export type Layout = 'text' | 'canvas' | 'explorer';
export const FORMATS = [
	{ id: 'dbml', label: 'DBML' },
	{ id: 'sql', label: 'SQL' },
	{ id: 'prisma', label: 'Prisma' }
] as const;

export const SAMPLE = `Table users {
  id integer [pk]
  email varchar [not null, unique]
  created_at datetime
}

Table orders {
  id integer [pk]
  user_id integer [not null]
  status varchar
  total_cents integer [default: 0]
}

Ref: orders.user_id > users.id
`;

const DEBOUNCE_MS = 150;
const SAVE_MS = 400;
const BLANK = `Table new_table {
  id integer [pk]
}
`;

export type SaveState = 'saved' | 'saving' | 'unsaved' | 'error' | 'conflict';

class Workspace {
	layout = $state<Layout>('text');
	format = $state('dbml');
	text = $state(SAMPLE);
	erd = $state.raw<ErdDoc | null>(null);
	fidelity = $state.raw<Fidelity | null>(null);
	error = $state<string | null>(null);
	parseMs = $state(0);
	/** Explorer: ids of tables hidden by the sidebar checkboxes. */
	hidden = $state.raw<ReadonlySet<string>>(new Set());
	/** Explorer focus mode: id of the focused table. */
	focus = $state<string | null>(null);

	/** The open project: local (IndexedDB) or cloud (the server's store). */
	projectId = $state<string | null>(null);
	projectName = $state('shop-demo');
	projects = $state.raw<ProjectSummary[]>([]);
	saveState = $state<SaveState>('saved');
	/** False when IndexedDB is unavailable: projects last for this session only. */
	persistent = $state(true);
	/** Where the open project lives: `local` (IndexedDB) or `cloud` (the server's store). */
	storage = $state<'local' | 'cloud'>('local');
	/**
	 * The cloud seq the open project was last read/written at (#156): a save only goes out when
	 * it matches the server's head — never an overwrite of an unknown state. `null` = the state
	 * did not come from the cloud copy (fresh local session), so cloud saves are refused.
	 */
	cloudBaseSeq = $state<number | null>(null);
	/** Set when the server refused a save for a stale base: pick a version in the menu. */
	conflict = $state<{ cloudSeq: number } | null>(null);
	/** Whether the server offers cloud storage at all (signed in + reachable). */
	cloudAvailable = $state(false);
	/** Set while copying the local projects to the cloud. */
	migrating = $state(false);

	#timer: ReturnType<typeof setTimeout> | undefined;
	#saveTimer: ReturnType<typeof setTimeout> | undefined;
	/** Bumped on every change; a save only reports "saved" for the latest. */
	#rev = 0;
	#seq = 0;
	/** Cloud saves since the last snapshot: snapshots are periodic, not per keystroke-save. */
	#cloudSinceSnapshot = 0;

	/**
	 * A per-project idempotency key that is unique everywhere: per-tab sequence + a random
	 * installation salt + the save's timestamp. A retry of the SAME payload reuses the key the
	 * server already accepted only if nothing changed — any real edit gets a fresh key, so a
	 * conflict cannot happen between devices (each has its own salt).
	 */
	#cloudKey(projectId: string): string {
		let salt = '';
		try {
			salt = localStorage.getItem('dibibest:cloud-salt') ?? '';
			if (!salt) {
				salt = newId().slice(0, 8);
				localStorage.setItem('dibibest:cloud-salt', salt);
			}
		} catch {
			salt = 'mem';
		}
		return `save-${salt}-${newId()}`;
	}

	/** Open the last project, or the newest, or create the sample project. */
	async boot() {
		this.persistent = await persistent();
		await auth.load();
		if (auth.enabled && auth.user) {
			const st = await cloudStatus();
			this.cloudAvailable = st.on && st.reason === 'ok';
			if (this.cloudAvailable) {
				// the chosen side survives reloads; signed-in users default to their cloud
				try {
					this.storage = localStorage.getItem('dibibest:storage') === 'local' ? 'local' : 'cloud';
				} catch {
					this.storage = 'cloud';
				}
			}
		}
		await this.refreshProjects();
		const id = lastProjectId();
		const target = this.projects.find((p) => p.id === id) ?? this.projects[0];
		if (target) return this.openProject(target.id);
		this.projectId = newId();
		this.projectName = 'shop-demo';
		if (this.storage !== 'cloud' || !this.cloudAvailable) this.storage = 'local';
		await this.analyze();
		await this.saveNow();
	}

	/** The list of the CURRENT storage side (the header shows one list at a time). */
	async refreshProjects() {
		if (this.storage === 'cloud' && this.cloudAvailable) {
			const rows = await cloudList().catch(() => []);
			this.projects = rows.map((p) => ({
				id: p.id,
				name: p.title || p.id,
				format: 'dbml',
				updatedAt: p.createdAt
			}));
			return;
		}
		this.projects = await listProjects().catch(() => []);
	}

	/** Switch the project list (and new saves) between IndexedDB and the server. */
	async useStorage(which: 'local' | 'cloud') {
		if (which === this.storage) return;
		if (which === 'cloud') {
			if (!auth.user) return auth.signIn();
			if (!this.cloudAvailable) return;
		}
		if (this.saveState === 'conflict') {
			this.error = 'resolve the server-version conflict first (project menu)';
			return;
		}
		if (this.saveState === 'unsaved' || this.saveState === 'error') await this.saveNow();
		this.storage = which;
		this.cloudBaseSeq = null;
		this.conflict = null;
		try {
			localStorage.setItem('dibibest:storage', which);
		} catch {
			/* storage blocked: the choice lasts for the session */
		}
		// #156: no automatic migration — copying local projects is an explicit menu action
		// (importLocalToCloud, new ids) so a stale IndexedDB copy can never overwrite the cloud
		this.projectId = null;
		await this.refreshProjects();
		const target = this.projects[0];
		if (target) await this.openProject(target.id);
		else await this.newProject(this.projectName);
	}

	/**
	 * #156: an EXPLICIT copy of the local projects to the cloud, each under a NEW id
	 * (`<id>-imported`) - never onto an existing cloud project's id, so a stale IndexedDB copy
	 * can not replace cloud content. Returns the failed names, if any.
	 */
	async importLocalToCloud(): Promise<string | null> {
		if (!this.cloudAvailable) return 'cloud storage is not available';
		if (this.migrating) return null;
		this.migrating = true;
		this.saveState = 'saving';
		const failed: string[] = [];
		try {
			const local = await listProjects();
			for (const s of local) {
				const p = await getProject(s.id);
				if (!p) continue;
				const newId0 = `${p.id}-imported`;
				try {
					await cloudCreate(newId0, `${p.name} (from this browser)`, 1);
					await cloudSave(newId0, `migrate-${s.updatedAt}`, packState(p), { state: packState(p) });
				} catch {
					failed.push(p.name); // keep going: one broken project must not stop the rest
				}
			}
			await this.refreshProjects();
			return failed.length ? `failed: ${failed.join(', ')}` : null;
		} finally {
			this.migrating = false;
			this.saveState = 'saved';
		}
	}

	/** The key the next save will use; fixed at schedule time so a retry is idempotent. */
	#pendingKey: string | null = null;
	/** True while a cloud save is in flight: a concurrent saveNow defers instead of racing (#162). */
	#cloudInFlight = false;
	/** A save arrived while one was in flight: run it again as soon as the flight lands. */
	#cloudQueued = false;

	/** Debounced autosave after any change to the text or the canvas. */
	scheduleSave() {
		if (!this.projectId) return;
		this.#rev++;
		this.saveState = 'unsaved';
		this.#pendingKey = this.#cloudKey(this.projectId);
		clearTimeout(this.#saveTimer);
		this.#saveTimer = setTimeout(() => this.saveNow(), SAVE_MS);
	}

	async saveNow() {
		clearTimeout(this.#saveTimer);
		if (!this.projectId) return;
		// one cloud save at a time: two in-flight saves would both send the same baseSeq and the
		// second would 409 against the first's own write (#162). A save that arrives mid-flight
		// is queued and runs with the advanced base when the flight lands.
		if (this.storage === 'cloud' && this.#cloudInFlight) {
			this.#cloudQueued = true;
			return;
		}
		// Snapshot BEFORE the await: the user may switch, rename or delete the
		// project, or keep typing, while IndexedDB writes.
		const snap = {
			id: this.projectId,
			name: this.projectName,
			format: this.format,
			text: this.text,
			erd: this.erd,
			updatedAt: Date.now()
		};
		const rev = this.#rev;
		this.saveState = 'saving';
		try {
			if (this.storage === 'cloud' && this.cloudAvailable) {
				// #156: never write over a cloud state we did not just read. A known base goes out
				// with the op (409 on stale); a null base is allowed only for a BRAND-NEW id
				// (created right here at head 0) — a null base on an existing cloud id means the
				// state did not come from the cloud copy, so the save stops and the user decides.
				const known = this.projects.some((p) => p.id === snap.id);
				if (this.cloudBaseSeq === null && known) {
					this.saveState = 'error';
					this.conflict = null;
					return;
				}
				this.#cloudInFlight = true;
				// create on first save ONLY when the id is genuinely new (not on the cloud list);
				// a fresh server project starts at head 0, so baseSeq becomes 0 — the guard above
				// stays for projects opened from the list (their base must be the read seq)
				const is_new = !this.projects.some((p) => p.id === snap.id);
				if (is_new) {
					await cloudCreate(snap.id, snap.name).catch(() => {});
					if (this.cloudBaseSeq === null) this.cloudBaseSeq = 0;
				}
				this.#cloudSinceSnapshot++;
				const withSnapshot = this.#cloudSinceSnapshot >= 10;
				if (withSnapshot) this.#cloudSinceSnapshot = 0;
				// the key is kept until the response confirms: if the response is lost (or the
				// snapshot step failed after the append) the retry reuses the SAME key, so the
				// server answers duplicate: true with the original seq and the base advances —
				// never a spurious conflict for the client's own write (#162 review)
				const key = this.#pendingKey ?? this.#cloudKey(snap.id);
				const saved = await cloudSave(snap.id, key, packState(snap), {
					state: withSnapshot ? packState(snap) : undefined,
					baseSeq: this.cloudBaseSeq ?? undefined
				});
				this.cloudBaseSeq = saved.cloudSeq;
				this.#pendingKey = null;
			} else {
				await saveProject(snap);
			}
			this.#cloudInFlight = false;
			if (this.#cloudQueued) {
				this.#cloudQueued = false;
				if (this.projectId) {
					await this.saveNow();
					return;
				}
			}
		} catch (e) {
			this.#cloudInFlight = false;
			if (snap.id !== this.projectId) return;
			if (e instanceof StaleBaseError) {
				// the server moved on: stop autosave, offer both versions — never overwrite
				this.conflict = { cloudSeq: e.cloudSeq };
				this.saveState = 'conflict';
				return;
			}
			this.saveState = 'error';
			return;
		}
		if (snap.id === this.projectId) {
			// newer edits arrived during the write: their own save is scheduled
			this.saveState = rev === this.#rev ? 'saved' : 'unsaved';
		}
		// Update the list in memory (re-reading every project body on each autosave
		// would be wasteful). Never resurrect a project deleted meanwhile.
		if (snap.id === this.projectId || this.projects.some((p) => p.id === snap.id)) {
			const summary = { id: snap.id, name: snap.name, format: snap.format, updatedAt: snap.updatedAt };
			this.projects = [summary, ...this.projects.filter((p) => p.id !== snap.id)];
		}
	}

	async openProject(id: string) {
		if (this.saveState === 'conflict') {
			// #156: a conflict means the last save was refused — re-saving now would just 409
			// again and then this navigation would drop the edits. The user resolves first
			// (the banner offers both versions); the current state stays in the editor.
			this.error = 'resolve the server-version conflict first (project menu)';
			return;
		}
		if (this.saveState === 'unsaved') await this.saveNow();
		if (this.storage === 'cloud' && this.cloudAvailable) {
			const content = await cloudOpen(id).catch((e: Error) => {
				this.error = `opening the cloud project failed: ${e.message}`;
				return null;
			});
			if (!content) return this.#fallbackAfterCloudFailure(id);
			// resolved state = snapshot + every op's payload, replayed; the web writes one
			// full-state op per save, so the newest state wins
			const ops = content.ops ?? [];
			const last = [...ops].reverse().find((o) => unpackState(o.payload) !== null);
			const state = (last && unpackState(last.payload)) ?? (content.snapshot ? unpackState(content.snapshot.state) : null);
			if (!state) {
				// an empty project (created, first save failed): a live session, not a dead one —
				// the base is the project's head so the next save appends cleanly
				this.projectId = content.id;
				this.cloudBaseSeq = content.seq;
				this.conflict = null;
				const summary = this.projects.find((p) => p.id === content.id);
				this.projectName = summary?.name ?? content.id;
				this.format = 'dbml';
				this.text = BLANK;
				this.erd = sanitizeErd(null);
				this.hidden = new Set();
				this.focus = null;
				await this.analyze(false);
				this.saveState = 'saved';
				return;
			}
			this.projectId = content.id;
			this.cloudBaseSeq = content.seq;
			this.conflict = null;
			const summary = this.projects.find((p) => p.id === content.id);
			this.projectName = summary?.name ?? content.id;
			this.format = state.format;
			this.text = state.text;
			this.erd = sanitizeErd(state.erd);
			this.hidden = new Set();
			this.focus = null;
			await this.analyze(false);
			this.saveState = 'saved';
			return;
		}
		const p = await getProject(id);
		if (!p) return;
		this.storage = 'local';
		this.cloudBaseSeq = null;
		this.conflict = null;
		this.projectId = p.id;
		this.projectName = p.name;
		this.format = p.format;
		this.text = p.text;
		// positions survive: analyze keeps them by node id. Sanitized: a project
		// saved by an older build may hold duplicates that would crash the canvas.
		this.erd = sanitizeErd(p.erd);
		this.hidden = new Set();
		this.focus = null;
		await this.analyze(false);
		this.saveState = 'saved';
		await this.saveNow(); // remembers it as the last project
	}

	/** The version list of the open cloud project (null when not on the cloud side). */
	versions = $state<CloudVersion[] | null>(null);

	async listVersions(): Promise<CloudVersion[] | null> {
		if (this.storage !== 'cloud' || !this.cloudAvailable || !this.projectId) return null;
		this.versions = await cloudVersions(this.projectId).catch(() => null);
		return this.versions;
	}

	/** Opens a past version read-only-ish: loads its state and lets the next save append it. */
	async restoreVersion(seq: number) {
		if (this.storage !== 'cloud' || !this.cloudAvailable || !this.projectId) return;
		if (this.saveState === 'conflict') {
			this.error = 'resolve the server-version conflict first (project menu)';
			return;
		}
		if (this.saveState === 'unsaved') await this.saveNow();
		const content = await cloudStateAt(this.projectId, seq).catch((e: Error) => {
			this.error = `reading the version failed: ${e.message}`;
			return null;
		});
		if (!content) return;
		const ops = content.ops ?? [];
		const last = [...ops].reverse().find((o) => unpackState(o.payload) !== null);
		const state =
			(last && unpackState(last.payload)) ??
			(content.snapshot ? unpackState(content.snapshot.state) : null);
		if (!state) return;
		this.projectId = content.id;
		// the next save appends at the HEAD (the historical seq is only what we displayed):
		// restoring must not send a stale base — the restore op itself lands at the new head
		const head = content.head ?? seq;
		this.cloudBaseSeq = head;
		this.conflict = null;
		this.format = state.format;
		this.text = state.text;
		this.erd = sanitizeErd(state.erd);
		this.hidden = new Set();
		this.focus = null;
		await this.analyze(false);
		// the restore is itself a save: appends a fresh op at the new head (reversible)
		this.saveState = 'unsaved';
		await this.saveNow();
	}

	/**
	 * Resolves a save conflict (#156): 'server' reloads the head (the local state stays as a new
	 * local project); 'mine' does the same explicitly. Both keep every version.
	 */
	async resolveConflict(pick: 'server' | 'mine') {
		const cloudSeq = this.conflict?.cloudSeq;
		const id = this.projectId;
		if (!id) return;
		const name = this.projectName;
		const snap = {
			id: `${id}-mine-${Date.now()}`,
			name: `${name} (my version)`,
			format: this.format,
			text: this.text,
			erd: this.erd,
			updatedAt: Date.now()
		};
		if (pick === 'mine') {
			// the local copy IS where the user stays: no openProject (that would load the cloud
			// or a stale local id), just refresh the list from local storage
			this.conflict = null;
			this.storage = 'local';
			this.cloudBaseSeq = null;
			this.projectId = snap.id;
			this.projectName = snap.name;
			await saveProject(snap);
			this.saveState = 'saved';
			await this.refreshProjects();
			return;
		}
		// 'server': the local state is kept as a copy first, then the head is reloaded.
		// conflict is cleared BEFORE openProject — openProject re-saves when it sees
		// 'conflict', which would append the local text on top of the server head.
		await saveProject(snap);
		this.conflict = null;
		this.saveState = 'saved';
		if (this.storage === 'cloud' && this.cloudAvailable && cloudSeq !== undefined) {
			this.cloudBaseSeq = cloudSeq;
		}
		await this.openProject(id);
	}

	/** A cloud project that cannot be opened (fetch failed, deleted elsewhere): a local session. */
	async #fallbackAfterCloudFailure(id: string) {
		this.storage = 'local';
		this.cloudBaseSeq = null;
		this.projectId = newId();
		this.projectName = this.projects.find((p) => p.id === id)?.name ?? id;
		this.format = 'dbml';
		this.text = BLANK;
		this.erd = sanitizeErd(null);
		this.hidden = new Set();
		this.focus = null;
		await this.analyze(false);
		await this.saveNow();
	}

	async newProject(name = 'Untitled', format = 'dbml', text = BLANK, erd: ErdDoc | null = null) {
		if (this.saveState === 'conflict') {
			this.error = 'resolve the server-version conflict first (project menu)';
			return;
		}
		if (this.saveState === 'unsaved') await this.saveNow();
		this.projectId = newId();
		this.cloudBaseSeq = null;
		this.conflict = null;
		this.projectName = name;
		this.format = format;
		this.text = text;
		this.erd = sanitizeErd(erd);
		this.hidden = new Set();
		this.focus = null;
		await this.analyze(false);
		await this.saveNow();
	}

	async renameProject(name: string) {
		const n = name.trim();
		if (!n || n === this.projectName) return;
		this.projectName = n;
		if (this.storage === 'cloud' && this.cloudAvailable && this.projectId) {
			await cloudRename(this.projectId, n).catch(() => {});
		}
		await this.saveNow();
	}

	async deleteCurrentProject() {
		const id = this.projectId;
		if (!id) return;
		clearTimeout(this.#saveTimer);
		// detach first, so a save still in flight cannot put it back in the list
		const wasCloud = this.storage === 'cloud';
		this.projectId = null;
		this.projects = this.projects.filter((p) => p.id !== id);
		if (wasCloud && this.cloudAvailable) await cloudDelete(id).catch(() => {});
		else await deleteProject(id).catch(() => {});
		await this.refreshProjects();
		const next = this.projects[0];
		if (next) await this.openProject(next.id);
		else await this.newProject();
	}

	/** Import a schema file as a new project. ERD-JSON keeps its canvas positions. */
	async importFile(file: File): Promise<string | null> {
		const src = await file.text();
		const name = file.name.replace(/\.[^.]+$/, '') || 'Imported';
		const from = formatFromFileName(file.name);
		if (from === 'erdjson') {
			const r = await convert(src, 'erdjson', 'dbml');
			if (!r.ok) return r.error;
			await this.newProject(name, 'dbml', r.output, JSON.parse(src));
			return null;
		}
		const r = await toErd(src, from);
		if (!r.ok) return r.error;
		const used = r.from ?? from;
		if (used === 'erdjson') {
			const back = await convert(src, 'erdjson', 'dbml');
			if (!back.ok) return back.error;
			await this.newProject(name, 'dbml', back.output, JSON.parse(src));
			return null;
		}
		const format = FORMATS.some((f) => f.id === used) ? used : 'sql';
		await this.newProject(name, format, src);
		return null;
	}

	/** Download the current schema in `format` (ERD-JSON keeps canvas positions). */
	async exportFile(format: string): Promise<string | null> {
		if (!this.erd) return 'nothing to export yet';
		let text: string;
		if (format === 'erdjson') text = JSON.stringify(this.erd, null, 2) + '\n';
		else if (format === this.format) text = this.text;
		else {
			const r = await convert(JSON.stringify(this.erd), 'erdjson', format);
			if (!r.ok) return r.error;
			text = r.output;
		}
		download(`${fileBase(this.projectName)}.${extensionFor(format)}`, text);
		return null;
	}

	/**
	 * Download the diagram as an image (#60), drawn by the core from the workspace state so
	 * it works even when the canvas is not on screen. Explorer-hidden tables are
	 * left out.
	 */
	async exportImage(kind: 'svg' | 'png', theme: 'dark' | 'light' = 'dark'): Promise<string | null> {
		if (!this.erd) return 'nothing to export yet';
		const hidden = this.layout === 'explorer' ? [...this.hidden] : [];
		const d = await renderSvg(this.erd, theme, hidden);
		if (!d.ok) return d.error;
		const base = `${fileBase(this.projectName)}${theme === 'light' ? '-light' : ''}`;
		if (kind === 'svg') {
			download(`${base}.svg`, new Blob([d.svg], { type: 'image/svg+xml;charset=utf-8' }));
			return null;
		}
		try {
			download(`${base}.png`, await svgToPng(d));
			return null;
		} catch (e) {
			return e instanceof Error ? e.message : 'could not render the image';
		}
	}

	/** Text-pane edit: debounced re-parse. */
	setText(text: string) {
		this.text = text;
		// mark dirty now (not after the debounced parse) so switching projects
		// right after typing still flushes the last keystrokes
		this.scheduleSave();
		clearTimeout(this.#timer);
		this.#timer = setTimeout(() => this.analyze(), DEBOUNCE_MS);
	}

	/** Parse `text` → erd. Positions of nodes already on the canvas survive. */
	async analyze(save = true) {
		const seq = ++this.#seq;
		const r = await toErd(this.text, this.format);
		if (seq !== this.#seq) return; // a newer edit superseded this one
		if (!r.ok) {
			this.error = r.error;
			return;
		}
		const prev = new Map(this.erd?.nodes.filter((n) => n.position).map((n) => [n.id, n.position]));
		const doc: ErdDoc = JSON.parse(r.output);
		// tables already on the canvas stay; new ones go to a free cell (#75)
		placeNodes(doc.nodes, prev);
		this.erd = doc;
		this.fidelity = r.fidelity;
		this.parseMs = r.ms;
		this.error = null;
		if (save) this.scheduleSave();
	}

	/** Switch the text pane's format by re-emitting the current erd. */
	async setFormat(format: string) {
		if (!this.erd || format === this.format) return;
		const r = await convert(JSON.stringify(this.erd), 'erdjson', format);
		if (!r.ok) {
			this.error = r.error;
			return;
		}
		this.format = format;
		this.text = r.output;
		this.fidelity = r.fidelity;
		this.error = null;
		this.scheduleSave();
	}

	/** Canvas edit: regenerate text from the edited doc, then re-parse it back. */
	async commit(doc: ErdDoc) {
		this.erd = doc;
		const r = await convert(JSON.stringify(doc), 'erdjson', this.format);
		if (!r.ok) {
			this.error = r.error;
			return;
		}
		this.text = r.output;
		await this.analyze();
		this.fidelity = r.fidelity;
	}

	/** Dragging only moves pixels — no text change, no reparse. */
	move(positions: Map<string, { x: number; y: number }>) {
		if (!this.erd) return;
		this.erd = {
			...this.erd,
			meta: { ...this.erd.meta, layout: 'manual' },
			nodes: this.erd.nodes.map((n) => ({ ...n, position: positions.get(n.id) ?? n.position }))
		};
		this.scheduleSave();
	}

	addTable() {
		if (!this.erd) return;
		const used = new Set(this.erd.nodes.map((n) => n.id));
		let i = used.size + 1;
		while (used.has(`table_${i}`)) i++;
		const node: ErdNode = {
			id: `table_${i}`,
			name: `table_${i}`,
			position: { x: 40 + (i % 4) * 40, y: 40 + (i % 4) * 40 },
			columns: [{ name: 'id', type: 'integer', isPk: true, isFk: false, isUnique: false, isNullable: false }]
		};
		return this.commit({ ...this.erd, nodes: [...this.erd.nodes, node] });
	}

	/** Delete tables (and every edge touching them) and/or individual edges. */
	remove(tableIds: string[], edgeIds: string[]) {
		if (!this.erd || !(tableIds.length || edgeIds.length)) return;
		const gone = new Set(tableIds);
		const goneEdges = new Set(edgeIds);
		return this.commit({
			...this.erd,
			nodes: this.erd.nodes.filter((n) => !gone.has(n.id)),
			edges: this.erd.edges.filter(
				(e) => !goneEdges.has(e.id) && !gone.has(e.from.table) && !gone.has(e.to.table)
			)
		});
	}

	addRelation(from: { table: string; column: string }, to: { table: string; column: string }) {
		if (!this.erd) return;
		const id = `${from.table}.${from.column}->${to.table}.${to.column}`;
		if (this.erd.edges.some((e) => e.id === id)) return;
		return this.commit({
			...this.erd,
			edges: [
				...this.erd.edges,
				{
					id,
					from: { table: from.table, columns: [from.column] },
					to: { table: to.table, columns: [to.column] },
					kind: 'many-to-one'
				}
			]
		});
	}

	renameColumn(table: string, from: string, to: string) {
		if (!this.erd || !to || to === from) return;
		// a name already used in this table would make two columns one (and crash the keyed canvas list)
		if (this.erd.nodes.find((n) => n.id === table)?.columns.some((c) => c.name === to)) return;
		const rn = (t: string, c: string) => (t === table && c === from ? to : c);
		return this.commit({
			...this.erd,
			nodes: this.erd.nodes.map((n) =>
				n.id === table ? { ...n, columns: n.columns.map((c) => (c.name === from ? { ...c, name: to } : c)) } : n
			),
			edges: this.erd.edges.map((e) => ({
				...e,
				from: { ...e.from, columns: e.from.columns.map((c) => rn(e.from.table, c)) },
				to: { ...e.to, columns: e.to.columns.map((c) => rn(e.to.table, c)) }
			}))
		});
	}

	toggleHidden(id: string) {
		const next = new Set(this.hidden);
		if (!next.delete(id)) next.add(id);
		this.hidden = next;
	}
}

export const ws = new Workspace();
