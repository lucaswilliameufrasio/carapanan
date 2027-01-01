<script lang="ts">
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { post } from '#lib/api.ts';
  import { app, explain } from '#lib/app.svelte.ts';

  // The code is in the address only until it is read.
  const code = location.hash.slice(1);
  history.replaceState(history.state, '', location.pathname);

  const system = /Android|iPhone|iPad|Mac|Windows|Linux/.exec(navigator.userAgent)?.[0];
  let name = $state(system ? `Meu ${system}` : 'Meu aparelho');
  let problem = $state('');
  let busy = $state(false);

  async function pair(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    try {
      await post('pair', { code, name });
      app.status = 'loading';
      await goto(resolve('/'), { replaceState: true });
    } catch (error) {
      problem = explain(error);
      busy = false;
    }
  }
</script>

<div class="panel pad gate">
  <h1>Parear este aparelho</h1>
  {#if code}
    <form onsubmit={pair}>
      <p>Ele poderá conversar com os agentes e aprovar o que eles pedem no seu computador.</p>
      <label>Nome do aparelho<input bind:value={name} maxlength="60" required /></label>
      {#if problem}<p class="error" role="alert">{problem}</p>{/if}
      <button class="primary" disabled={busy}>{busy ? 'Pareando…' : 'Parear'}</button>
    </form>
  {:else}
    <p>
      Falta o código. No computador, use <code>carapanan web pair</code> e abra o link inteiro que aparecer.
    </p>
  {/if}
</div>
