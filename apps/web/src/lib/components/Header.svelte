<script lang="ts">
	import { FORMATS, ws, type Layout } from '../workspace.svelte';
	import { convert } from '../core';
	import { copy } from '../clipboard';
	import { auth } from '../auth.svelte';
	import FidelityPanel from './FidelityPanel.svelte';
	import Logo from './Logo.svelte';

	const LAYOUTS: { id: Layout; label: string; short: string }[] = [
		{ id: 'text', label: '▤ Text-first', short: 'Text' },
		{ id: 'canvas', label: '▦ Canvas-first', short: 'Canvas' },
		{ id: 'explorer', label: '☰ Explorer', short: 'Explorer' }
	];
	const EXPORTS = [...FORMATS, { id: 'erdjson', label: 'ERD-JSON' }];
	const DOWNLOADS = [
		{ id: 'dbml', label: 'DBML' },
		{ id: 'sql', label: 'SQL (PostgreSQL)' },
		{ id: 'sql:mysql', label: 'SQL (MySQL)' },
		{ id: 'sql:sqlite', label: 'SQL (SQLite)' },
		{ id: 'prisma', label: 'Prisma' },
		{ id: 'erdjson', label: 'ERD-JSON' }
	];
	const IMAGES = [
		{ kind: 'png', theme: 'dark', label: 'Image (PNG, dark)' },
		{ kind: 'png', theme: 'light', label: 'Image (PNG, light)' },
		{ kind: 'svg', theme: 'dark', label: 'Image (SVG)' }
	] as const;
	const SAVE_LABEL = { saved: 'Saved locally', saving: 'Saving…', unsaved: 'Unsaved changes', error: 'Not saved', conflict: 'Server version changed' };

	let showFidelity = $state(false);
	let showExport = $state(false);
	let showProjects = $state(false);
	let projectsEl = $state<HTMLElement>();
	let importError = $state<string | null>(null);
	let showVersions = $state(false);
	let versionError = $state<string | null>(null);

	async function versions() {
		versionError = null;
		const list = await ws.listVersions();
		if (list === null) versionError = 'version history is on cloud projects only';
		else showVersions = true;
	}

	async function restore(seq: number) {
		versionError = null;
		await ws.restoreVersion(seq);
		showVersions = false;
	}
	let exportEl = $state<HTMLElement>();
	let chipEl = $state<HTMLElement>();
	let fidelityEl = $state<HTMLElement>();

	/** A click or tap anywhere outside an open popup closes it (its own toggle button excluded). */
	function dismissOutside(e: PointerEvent) {
		const t = e.target as Node;
		if (showProjects && !projectsEl?.contains(t)) showProjects = false;
		if (showExport && !exportEl?.contains(t)) showExport = false;
		if (showFidelity && !fidelityEl?.contains(t) && !chipEl?.contains(t)) showFidelity = false;
	}
	function dismissKey(e: KeyboardEvent) {
		if (e.key !== 'Escape' || !(showProjects || showExport || showFidelity)) return;
		showProjects = showExport = showFidelity = false;
	}
	/** One popup at a time: opening one closes the others. */
	function toggle(which: 'projects' | 'export' | 'fidelity') {
		const open = { projects: showProjects, export: showExport, fidelity: showFidelity }[which];
		showProjects = showExport = showFidelity = false;
		if (which === 'projects') showProjects = !open;
		else if (which === 'export') showExport = !open;
		else showFidelity = !open;
	}
	let copied = $state<string | null>(null);
	let notice = $state<string | null>(null);
	let fileInput: HTMLInputElement;

	function flash(msg: string) {
		notice = msg;
		setTimeout(() => (notice = null), 4000);
	}

	/** Import, copy and download need sign-in when the deployment has it enabled. */
	function gate(action: string): boolean {
		if (auth.mayTransfer) return true;
		showProjects = false;
		showExport = false;
		flash(`Sign in with CodeCora ID to ${action}. Redirecting…`);
		setTimeout(() => auth.signIn('/app'), 900);
		return false;
	}

	function chooseFile() {
		if (gate('import files')) fileInput.click();
	}

	async function importChosen(e: Event) {
		const input = e.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		showProjects = false;
		if (!file) return;
		const err = await ws.importFile(file);
		flash(err ? `Import failed: ${err}` : `Imported ${file.name}`);
	}

	async function downloadAs(to: string) {
		if (!gate('download files')) return;
		showExport = false;
		const err = await ws.exportFile(to);
		if (err) flash(`Export failed: ${err}`);
	}

	async function downloadImage(kind: 'png' | 'svg', theme: 'dark' | 'light') {
		if (!gate('download images')) return;
		showExport = false;
		const err = await ws.exportImage(kind, theme);
		if (err) flash(`Image export failed: ${err}`);
	}

	async function rename() {
		showProjects = false;
		const name = prompt('Project name', ws.projectName);
		if (name !== null) await ws.renameProject(name);
	}

	async function remove() {
		showProjects = false;
		if (confirm(`Delete "${ws.projectName}" from this browser? This cannot be undone.`)) await ws.deleteCurrentProject();
	}

	async function create() {
		showProjects = false;
		await ws.newProject();
	}

	async function open(id: string) {
		showProjects = false;
		await ws.openProject(id);
	}

	// Chip numbers come straight from the core Fidelity struct.
	const chip = $derived.by(() => {
		const f = ws.fidelity;
		if (!f) return null;
		const parts = [f.tables, f.columns, f.refs, f.indexes];
		const kept = parts.reduce((a, o) => a + o.kept, 0);
		const total = parts.reduce((a, o) => a + o.total, 0);
		const lossless = f.idempotent && kept === total && !f.dropped?.length;
		const pct = total ? Math.floor((kept / total) * 100) : 100;
		return {
			lossless,
			text: lossless ? 'round-trip 100% lossless' : `round-trip ${pct}% · ${f.dropped?.length ?? 0} dropped`,
			short: lossless ? '100%' : `${pct}%`
		};
	});

	async function exportAs(to: string) {
		if (!ws.erd || !gate('copy schemas')) return;
		const r = to === ws.format ? { ok: true as const, output: ws.text } : await convert(JSON.stringify(ws.erd), 'erdjson', to);
		if (!r.ok) return (ws.error = r.error);
		copied = (await copy(r.output)) ? to : null;
		showExport = false;
		setTimeout(() => (copied = null), 2000);
	}
</script>

<svelte:window onpointerdown={dismissOutside} onkeydown={dismissKey} />

<header class="topbar">
	<div class="brand">
		<Logo size={22} /> <span class="name">dibibest</span>
		<div class="projects" bind:this={projectsEl}>
			<button
				class="project-name"
				aria-haspopup="menu"
				aria-expanded={showProjects}
				aria-label="Projects: {ws.projectName}"
				onclick={() => toggle('projects')}>/ {ws.projectName} ▾</button
			>
			{#if showProjects}
				<div class="menu left" role="menu" aria-label="Projects">
					{#if ws.cloudAvailable}
						<div class="menu-label" role="group" aria-label="Where projects are saved">
							<button
								role="menuitemradio"
								aria-checked={ws.storage === 'local'}
								class:active={ws.storage === 'local'}
								onclick={() => ws.useStorage('local')}>◍ This browser</button
							>
							<button
								role="menuitemradio"
								aria-checked={ws.storage === 'cloud'}
								class:active={ws.storage === 'cloud'}
								onclick={() => ws.useStorage('cloud')}>☁ {auth.user?.email?.split('@')[0] ?? 'Cloud'}</button
							>
						</div>
						<div class="sep" role="separator"></div>
					{/if}
					<button role="menuitem" onclick={create}>＋ New project</button>
					<button role="menuitem" onclick={chooseFile}>⇪ Import file…{#if !auth.mayTransfer}<span class="fmt">sign in</span>{/if}</button>
					<button role="menuitem" onclick={rename}>✎ Rename…</button>
					<button role="menuitem" class="danger" onclick={remove}>✕ Delete…</button>
					{#if ws.projects.length}
						<div class="sep" role="separator"></div>
						<div class="menu-label">{ws.storage === 'cloud' ? 'On the server' : 'Saved in this browser'}</div>
						{#each ws.projects as p (p.id)}
							<button role="menuitem" aria-current={p.id === ws.projectId} onclick={() => open(p.id)}>
								{p.name}<span class="fmt">{p.format}</span>
							</button>
						{/each}
					{:else if ws.storage === 'cloud'}
						<div class="menu-label">no cloud projects yet — this save creates one</div>
					{/if}
					{#if ws.migrating}
						<div class="menu-label">copying local projects…</div>
					{/if}
					{#if ws.storage === 'cloud' && !ws.migrating}
						<button
							role="menuitem"
							onclick={async () => {
								const err = await ws.importLocalToCloud();
								if (err) importError = err;
							}}>⇪ Copy local projects to the server (new copies)</button
						>
						{#if importError}<div class="menu-label danger">{importError}</div>{/if}
					{/if}
					{#if ws.storage === 'cloud'}
						<button role="menuitem" onclick={versions}>🕘 Version history…</button>
						{#if versionError}<div class="menu-label danger">{versionError}</div>{/if}
						{#if showVersions}
							<div class="menu-label">versions — restoring appends a new op</div>
							{#each ws.versions ?? [] as v (v.seq)}
								<button role="menuitem" onclick={() => restore(v.seq)}>
									seq {v.seq}{#if v.kind === 'snapshot'}<span class="fmt">snapshot</span>{:else}<span class="fmt">head</span>{/if}
								</button>
							{/each}
						{/if}
						<div class="sep" role="separator"></div>
					{/if}
					{#if ws.saveState === 'conflict'}
						<div class="sep" role="separator"></div>
						<div class="menu-label danger">the server version changed while you edited</div>
						<button role="menuitem" onclick={() => ws.resolveConflict('server')}>
							⤓ Open the server version (keep mine as a copy)
						</button>
						<button role="menuitem" onclick={() => ws.resolveConflict('mine')}>
							⤒ Keep my version (saved as a new project)
						</button>
					{/if}
				</div>
			{/if}
		</div>
		<input
			bind:this={fileInput}
			type="file"
			accept=".dbml,.sql,.prisma,.json,.txt"
			aria-label="Import schema file"
			hidden
			onchange={importChosen}
		/>
	</div>
	<span
		class="save"
		class:warn={ws.saveState === 'error' || ws.saveState === 'conflict' || !ws.persistent}
		class:busy={ws.saveState === 'saving' || ws.saveState === 'unsaved'}
		title={ws.saveState === 'conflict'
			? 'The server version changed while you were editing — pick a version in the project menu'
			: ws.persistent
				? SAVE_LABEL[ws.saveState]
				: 'Browser storage is unavailable: projects last for this session only'}
	>
		<span class="dot" aria-hidden="true"></span><span class="save-text">{ws.persistent ? SAVE_LABEL[ws.saveState] : 'Session only'}</span>
	</span>
	<div class="modes">
		{#if ws.layout === 'text'}
			<div class="seg" role="tablist" aria-label="Source format">
				{#each FORMATS as f (f.id)}
					<button role="tab" aria-selected={ws.format === f.id} onclick={() => ws.setFormat(f.id)}>{f.label}</button>
				{/each}
			</div>
		{/if}
		<div class="seg layout" role="tablist" aria-label="Workspace layout">
			{#each LAYOUTS as l (l.id)}
				<button role="tab" aria-selected={ws.layout === l.id} aria-label={l.label.slice(2)} title={l.label.slice(2)} onclick={() => (ws.layout = l.id)}
						><span class="long">{l.label}</span><span class="short">{l.short}</span></button
					>
			{/each}
		</div>
	</div>
	<div class="spacer"></div>
	{#if chip}
		<button
			bind:this={chipEl}
			class="chip"
			class:lossy={!chip.lossless}
			aria-expanded={showFidelity}
			aria-label={chip.text}
			onclick={() => toggle('fidelity')}>◈ <span class="long">{chip.text}</span><span class="short">{chip.short}</span></button
		>
	{/if}
	<div class="export" bind:this={exportEl}>
		<button class="btn-primary" aria-expanded={showExport} onclick={() => toggle('export')}>
			{copied ? `Copied ${copied} ✓` : 'Export ▾'}
		</button>
		{#if showExport}
			<div class="menu" role="menu">
				{#each EXPORTS as f (f.id)}
					<button role="menuitem" onclick={() => exportAs(f.id)}
						>Copy as {f.label}{#if !auth.mayTransfer}<span class="fmt">sign in</span>{/if}</button
					>
				{/each}
				<div class="sep" role="separator"></div>
				{#each IMAGES as im (im.label)}
					<button role="menuitem" onclick={() => downloadImage(im.kind, im.theme)}
						>Download {im.label}{#if !auth.mayTransfer}<span class="fmt">sign in</span>{/if}</button
					>
				{/each}
				<div class="sep" role="separator"></div>
				{#each DOWNLOADS as f (f.id)}
					<button role="menuitem" onclick={() => downloadAs(f.id)}
						>Download {f.label}{#if !auth.mayTransfer}<span class="fmt">sign in</span>{/if}</button
					>
				{/each}
			</div>
		{/if}
	</div>
	{#if auth.enabled}
		{#if auth.user}
			<form method="POST" action="/auth/logout" class="account">
				<span class="who" title={auth.user.email}>{auth.user.name ?? auth.user.email}</span>
				<button type="submit" class="link">Sign out</button>
			</form>
		{:else}
			<button class="link" onclick={() => auth.signIn('/app')}>Sign in</button>
		{/if}
	{/if}
	{#if showFidelity}<div class="fidelity-wrap" bind:this={fidelityEl}><FidelityPanel /></div>{/if}
	{#if notice}<div class="notice" role="status">{notice}</div>{/if}
</header>

<style>
	.topbar {
		position: relative;
		height: 48px;
		flex: 0 0 48px;
		background: var(--bg-1);
		border-bottom: 1px solid var(--line);
		display: flex;
		align-items: center;
		gap: var(--sp-3);
		padding: 0 var(--sp-4);
	}
	.brand {
		display: flex;
		align-items: center;
		gap: var(--sp-2);
		font-weight: 650;
		min-width: 0;
	}
	.menu-label {
		display: flex;
		gap: 2px;
	}
	.menu-label button {
		flex: 1;
		opacity: 0.7;
	}
	.menu-label button.active {
		opacity: 1;
		font-weight: 600;
	}
	.projects {
		position: relative;
		min-width: 0;
	}
	.project-name {
		color: var(--text-2);
		font-weight: 500;
		padding: 4px 6px;
		border-radius: var(--r-sm);
		display: block;
		max-width: 240px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.project-name:hover {
		background: var(--bg-2);
		color: var(--text-1);
	}
	.save {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		font-size: 12px;
		color: var(--text-3);
		white-space: nowrap;
	}
	.save .dot {
		width: 7px;
		height: 7px;
		border-radius: 50%;
		background: var(--ok);
		flex: none;
	}
	.save.busy .dot {
		background: var(--text-3);
	}
	.save.warn {
		color: var(--warn);
	}
	.save.warn .dot {
		background: var(--warn);
	}
	.fidelity-wrap {
		display: contents;
	}
	.menu.left {
		left: 0;
		right: auto;
		min-width: 240px;
		max-height: 70vh;
		overflow-y: auto;
	}
	.menu .sep {
		height: 1px;
		background: var(--line);
		margin: var(--sp-1) 0;
	}
	.menu-label {
		font-size: 11px;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--text-2);
		padding: 4px var(--sp-3);
	}
	.menu button[aria-current='true'] {
		color: var(--text-1);
		background: var(--bg-3);
	}
	.menu .fmt {
		float: right;
		font-size: 11px;
		color: var(--text-2);
		margin-left: var(--sp-3);
	}
	.menu .danger:hover {
		color: var(--err, #ff6b6b);
	}
	.account {
		display: flex;
		align-items: center;
		gap: var(--sp-2);
	}
	.who {
		max-width: 160px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-size: 12.5px;
		color: var(--text-2);
	}
	.link {
		white-space: nowrap;
		font-size: 13px;
		color: var(--text-2);
		padding: 5px 8px;
		border-radius: var(--r-sm);
	}
	.link:hover {
		color: var(--text-1);
		background: var(--bg-2);
	}
	.notice {
		position: absolute;
		top: calc(100% + 4px);
		left: 50%;
		max-width: calc(100vw - 24px);
		transform: translateX(-50%);
		z-index: 40;
		background: var(--bg-2);
		border: 1px solid var(--line);
		border-radius: var(--r-md);
		padding: 6px 14px;
		font-size: 13px;
		box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
	}
	.seg {
		flex: none;
		display: flex;
		gap: 2px;
		background: var(--bg-2);
		border: 1px solid var(--line);
		border-radius: var(--r-md);
		padding: 2px;
	}
	.seg button {
		white-space: nowrap;
		padding: 5px 14px;
		border-radius: 8px;
		color: var(--text-2);
		font-weight: 550;
		font-size: 13px;
	}
	.seg button[aria-selected='true'] {
		background: var(--bg-3);
		color: var(--text-1);
		box-shadow: inset 0 0 0 1px var(--line);
	}
	.seg.layout button[aria-selected='true'] {
		background: var(--accent-strong);
		color: #fff;
		box-shadow: none;
	}
	.spacer {
		flex: 1;
	}
	.modes {
		display: contents;
	}
	.chip .short,
	.seg .short {
		display: none;
	}

	/* Laptop widths: keep one tidy row. Short tab and chip labels, the save state as a dot. */
	@media (max-width: 1480px) and (min-width: 761px) {
		.seg .long,
		.chip .long {
			display: none;
		}
		.seg .short,
		.chip .short {
			display: inline;
		}
		.save-text {
			position: absolute;
			width: 1px;
			height: 1px;
			overflow: hidden;
			clip-path: inset(50%);
			white-space: nowrap;
		}
		.who {
			max-width: 110px;
		}
	}

	/* Phones: two rows. Brand, project, fidelity, export and account on top;
	   format and layout switches below, scrolling sideways when they do not fit. */
	@media (max-width: 760px) {
		.topbar {
			height: auto;
			flex: 0 0 auto;
			flex-wrap: wrap;
			row-gap: var(--sp-2);
			column-gap: var(--sp-2);
			padding: var(--sp-2) var(--sp-3);
			padding-top: calc(var(--sp-2) + env(safe-area-inset-top));
		}
		.brand {
			min-width: 0;
			flex: 0 1 auto;
		}
		.brand .name,
		.save,
		.who {
			display: none;
		}
		.menu-label {
		display: flex;
		gap: 2px;
	}
	.menu-label button {
		flex: 1;
		opacity: 0.7;
	}
	.menu-label button.active {
		opacity: 1;
		font-weight: 600;
	}
	.projects {
			min-width: 0;
		}
		.project-name {
			display: block;
			max-width: 40vw;
			overflow: hidden;
			text-overflow: ellipsis;
			white-space: nowrap;
			padding: 8px 6px;
		}
		.chip {
			padding: 6px 10px;
		}
		.chip .long,
		.seg .long {
			display: none;
		}
		.chip .short,
		.seg .short {
			display: inline;
		}
		.btn-primary {
			padding: 8px 12px;
		}
		.link {
			padding: 8px 6px;
		}
		.modes {
			order: 10;
			flex: 1 0 100%;
			display: flex;
			gap: var(--sp-2);
			overflow-x: auto;
			scrollbar-width: none;
		}
		.modes::-webkit-scrollbar {
			display: none;
		}
		.seg {
			flex: 0 0 auto;
		}
		.seg button {
			padding: 7px 11px;
			white-space: nowrap;
		}
		.menu {
			max-width: calc(100vw - 24px);
		}
		.menu.left {
			min-width: min(240px, calc(100vw - 24px));
		}
		.menu button {
			padding: 11px var(--sp-3);
			white-space: normal;
		}
	}
	.chip {
		display: inline-flex;
		align-items: center;
		white-space: nowrap;
		flex: none;
		gap: 6px;
		font-size: 12.5px;
		font-weight: 600;
		color: var(--ok);
		background: rgba(62, 207, 142, 0.09);
		border: 1px solid rgba(62, 207, 142, 0.25);
		padding: 4px 10px;
		border-radius: 999px;
		font-variant-numeric: tabular-nums;
	}
	.chip.lossy {
		color: var(--warn);
		background: rgba(245, 181, 68, 0.09);
		border-color: rgba(245, 181, 68, 0.3);
	}
	.btn-primary {
		white-space: nowrap;
		background: var(--accent-strong);
		color: #fff;
		font-weight: 600;
		font-size: 13.5px;
		padding: 7px 16px;
		border-radius: var(--r-md);
	}
	.export {
		position: relative;
	}
	.menu {
		position: absolute;
		right: 0;
		top: 40px;
		z-index: 30;
		min-width: 180px;
		max-height: calc(100dvh - 120px);
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		background: var(--bg-2);
		border: 1px solid var(--line);
		border-radius: var(--r-md);
		padding: var(--sp-1);
		box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
	}
	.menu button {
		white-space: nowrap;
		text-align: left;
		padding: 7px var(--sp-3);
		border-radius: var(--r-sm);
		color: var(--text-2);
	}
	.menu button:hover {
		background: var(--bg-3);
		color: var(--text-1);
	}
</style>
