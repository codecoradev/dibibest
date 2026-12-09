<script lang="ts">
	import { ws } from '../workspace.svelte';
	import { toErd } from '../core';

	// The two texts of a conflict: what the user has, and what the server head holds.
	// The server side is fetched once, when the banner is shown.
	let serverText = $state<string | null>(null);
	let showCompare = $state(false);
	let compareError = $state<string | null>(null);

	// the compare state must not leak into the NEXT conflict: when the banner clears (resolved,
	// or a new conflict with a different seq), everything is reset and re-read on demand
	$effect(() => {
		if (ws.saveState !== 'conflict') {
			serverText = null;
			showCompare = false;
			compareError = null;
		}
	});

	async function loadServerText() {
		if (!ws.projectId) return;
		serverText = null;
		compareError = null;
		try {
			// the head content via the same adapter the workspace uses (state at cloudSeq)
			const seq = ws.conflict?.cloudSeq;
			const res = await fetch(
				`/projects/${encodeURIComponent(ws.projectId)}/state${seq === undefined ? '' : `?seq=${seq}`}`,
				{ headers: { accept: 'application/json' } }
			);
			if (!res.ok) throw new Error(`HTTP ${res.status}`);
			const body = (await res.json()) as {
				snapshot: { state: string } | null;
				ops: { payload: string }[];
			};
			// the same resolution rule the workspace uses: the newest op payload, else the snapshot
			const last = [...(body.ops ?? [])].pop();
			const raw = last?.payload ?? body.snapshot?.state ?? null;
			if (!raw) throw new Error('the server version is empty');
			const parsed = JSON.parse(raw) as { text?: string };
			if (typeof parsed.text !== 'string') throw new Error('the server version has no text');
			serverText = parsed.text;
		} catch (e) {
			compareError = e instanceof Error ? e.message : 'could not read the server version';
		}
	}

	// Per-table diff counts, computed by the core's fidelity (not a new engine): convert both
	// sides to ERD-JSON and compare the table sets.
	const myTables = $derived(ws.erd?.nodes.length ?? 0);
	let serverTables = $state<number | null>(null);
	$effect(() => {
		if (serverText === null) {
			serverTables = null;
			return;
		}
		void toErd(serverText, ws.format).then((r) => {
			if (!r.ok) {
				serverTables = null;
				return;
			}
			try {
				const doc = JSON.parse(r.output) as { nodes?: unknown[] };
				serverTables = doc.nodes?.length ?? null;
			} catch {
				serverTables = null;
			}
		});
	});

	async function openServer() {
		await ws.resolveConflict('server');
	}

	async function keepMine() {
		await ws.resolveConflict('mine');
	}
</script>

{#if ws.saveState === 'conflict'}
	<div class="banner" role="alert">
		<div class="banner-text">
			<strong>The server version changed while you were editing.</strong>
			<span>
				your editor has {myTables} table{myTables === 1 ? '' : 's'}
				{#if serverTables !== null}
					· the server has {serverTables} table{serverTables === 1 ? '' : 's'}
				{/if}
				— pick below; nothing is overwritten until you choose.
			</span>
		</div>
		<div class="banner-actions">
			<button onclick={keepMine}>Keep my version (new project)</button>
			<button onclick={openServer}>Open the server version (keep mine as a copy)</button>
			<button
				class:active={showCompare}
				onclick={() => {
					showCompare = !showCompare;
					// every open re-reads the server head: the version may have moved since the
					// banner appeared, and a failed read must be retryable
					if (showCompare) loadServerText();
				}}>
				{showCompare ? 'Hide comparison' : 'Compare'}
			</button>
		</div>
		{#if compareError}<div class="banner-error">{compareError}</div>{/if}
		{#if showCompare && serverText !== null}
			<div class="compare">
				<div class="side">
					<h4>My version ({myTables} tables)</h4>
					<pre>{ws.text}</pre>
				</div>
				<div class="side">
					<h4>Server version ({serverTables ?? '?'} tables)</h4>
					<pre>{serverText}</pre>
				</div>
			</div>
		{/if}
	</div>
{/if}

<style>
	.banner {
		border: 1px solid var(--border-strong, #b46);
		background: color-mix(in srgb, #b46 12%, transparent);
		padding: 0.9rem 1rem;
		display: grid;
		gap: 0.75rem;
	}
	.banner-text {
		display: grid;
		gap: 0.2rem;
	}
	.banner-actions {
		display: flex;
		gap: 0.5rem;
		flex-wrap: wrap;
	}
	.banner-actions button.active {
		font-weight: 600;
	}
	.banner-error {
		color: var(--danger, #f66);
	}
	.compare {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 0.75rem;
	}
	.side {
		border: 1px solid var(--border, #444);
		padding: 0.5rem;
		min-width: 0;
	}
	.side h4 {
		margin: 0 0 0.4rem;
	}
	.side pre {
		max-height: 14rem;
		overflow: auto;
		font-size: 0.8rem;
		white-space: pre-wrap;
		margin: 0;
	}
	@media (max-width: 760px) {
		.compare {
			grid-template-columns: 1fr;
		}
	}
</style>
