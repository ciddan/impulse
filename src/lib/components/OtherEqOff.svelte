<script lang="ts">
	import { app } from "$lib/state.svelte";

	// Turning it on changes the volume, so that takes a second click.
	let confirming = $state(false);

	async function turnOn() {
		await app.turnOnOtherEq();
		confirming = false;
	}
</script>

{#if app.status?.eapo.other_eq_off}
	<div class="hint">
		{#if confirming}
			This changes the volume. Pause your music or turn the volume down first.
			<button class="link" disabled={app.busy} onclick={turnOn}>Turn it on now</button>
			<span class="dot">·</span>
			<button class="link" disabled={app.busy} onclick={() => (confirming = false)}>Cancel</button>
		{:else}
			You turned off the other EQ in Equalizer APO.
			<button class="link" disabled={app.busy} onclick={() => (confirming = true)}>
				Turn it back on…
			</button>
		{/if}
	</div>
{/if}
