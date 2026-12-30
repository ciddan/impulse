<script lang="ts">
	import type { OtherEq } from "$lib/api";
	import { app } from "$lib/state.svelte";

	let { eq }: { eq: OtherEq } = $props();

	// Turning it off can make the sound louder, so that takes a second click.
	let confirming = $state(false);

	async function turnOff() {
		await app.turnOffOtherEq(eq.lines);
		confirming = false;
	}
</script>

<div class="banner {eq.is_example || confirming ? 'warn' : 'info'}">
	{#if confirming}
		<strong>This can make the sound {eq.is_example ? "up to 6 dB " : ""}louder.</strong>
		<p>Pause your music or turn the volume down first. You can turn it back on later.</p>
		<div class="actions">
			<button disabled={app.busy} onclick={turnOff}>Turn it off now</button>
			<button class="secondary" disabled={app.busy} onclick={() => (confirming = false)}>
				Cancel
			</button>
		</div>
	{:else if eq.is_example}
		<strong>Equalizer APO's example EQ is also active.</strong>
		<p>
			It came with Equalizer APO. It lowers the volume by 6 dB and boosts the bass, on top of your
			headphone profile.
		</p>
		<div class="actions">
			<button disabled={app.busy} onclick={() => (confirming = true)}>Turn off…</button>
			<button class="secondary" disabled={app.busy} onclick={() => app.keepOtherEq(eq.lines)}>
				Keep
			</button>
		</div>
	{:else}
		<strong>Another Equalizer APO setup is also active.</strong>
		<p>It changes the sound on top of your headphone profile. Keep it if you set it up yourself.</p>
		<ul>
			{#each eq.lines as line, i (i)}
				<li title={line}>{line}</li>
			{/each}
		</ul>
		<div class="actions">
			<button class="secondary" disabled={app.busy} onclick={() => app.keepOtherEq(eq.lines)}>
				Keep
			</button>
			<button class="secondary" disabled={app.busy} onclick={() => (confirming = true)}>
				Turn off…
			</button>
		</div>
	{/if}
</div>

<style>
	ul {
		list-style: none;
		margin: 0 0 10px;
		padding: 0;
		max-height: 110px;
		overflow-y: auto;
		font-family: "Cascadia Mono", Consolas, monospace;
		font-size: 12px;
		color: var(--dim);
	}

	li {
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.actions {
		display: flex;
		gap: 8px;
	}
</style>
