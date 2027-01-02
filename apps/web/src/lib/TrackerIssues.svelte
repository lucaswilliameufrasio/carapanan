<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { get, post } from './api.ts';
  import { app } from './app.svelte.ts';
  import Option from './Option.svelte';
  import { CARD_STATES, type CardState, folderName } from './words.ts';

  type Issue = { number: number; key: string; title: string; card: CardState | null };

  /** The local projects that say how to check a card. */
  let { projects }: { projects: string[] } = $props();
  let sources = $state<{ id: string; key: string; name: string }[]>();
  let from = $state('');
  let folder = $state('');
  let query = $state('');
  /** None before the first search. */
  let found = $state<Issue[]>();
  let busy = $state(true);

  async function work(task: () => Promise<unknown>) {
    busy = true;
    await app.act(task);
    busy = false;
  }

  onMount(() => {
    folder = projects.includes(app.project) ? app.project : (projects[0] ?? '');
    void work(async () => {
      const answer = await get<{ projects: NonNullable<typeof sources> }>('tracker/projects');
      sources = answer.projects;
      from = sources[0]?.id ?? '';
    });
  });

  function search(event: SubmitEvent) {
    event.preventDefault();
    const wanted = new URLSearchParams({ project: from, query: query.trim() });
    void work(async () => {
      found = (await get<{ issues: Issue[] }>(`tracker/issues?${wanted}`)).issues;
    });
  }

  const choose = (issue: Issue) =>
    work(async () => {
      const wanted = { from, number: issue.number, project: folder };
      const { id } = await post<{ id: number }>('tracker/cards', wanted);
      app.panel = null;
      await goto(resolve('/cards/[id]', { id: String(id) }));
    });
</script>

{#if sources?.length}
  <form onsubmit={search}>
    <label>
      Projeto no {app.data.tracker}<select bind:value={from} onchange={() => (found = undefined)}>
        {#each sources as source (source.id)}
          <option value={source.id}>{source.key} · {source.name}</option>
        {/each}
      </select>
    </label>
    <label>
      Projeto no computador<select bind:value={folder}>
        {#each projects as project (project)}
          <option value={project}>{folderName(project)}</option>
        {/each}
      </select>
    </label>
    <label>
      Palavras do título ou do texto<input
        type="search"
        bind:value={query}
        autocomplete="off"
        required
      />
    </label>
    <button class="primary" disabled={busy}>{busy ? 'Aguarde…' : 'Buscar'}</button>
  </form>
  {#if found?.length}
    <br />
    <h3>Escolha a tarefa</h3>
    <p>Ela vira um card proposto. Nada começa antes de você ler e aprovar.</p>
    {#each found as issue (issue.number)}
      <Option
        icon="Cards"
        label="{issue.key} · {issue.title}{issue.card ? ` · ${CARD_STATES[issue.card][0]}` : ''}"
        onclick={() => !busy && choose(issue)}
      />
    {/each}
  {:else if found}
    <br />
    <p>Nenhuma tarefa com essas palavras.</p>
  {/if}
{:else if sources}
  <p>
    Nenhum projeto liberado. No {app.data.tracker}, dê à sua conta permissão de MCP nos projetos que
    o Carapanã pode ler.
  </p>
{:else if busy}
  <div aria-busy="true"><div class="skeleton"></div></div>
{/if}
{#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
