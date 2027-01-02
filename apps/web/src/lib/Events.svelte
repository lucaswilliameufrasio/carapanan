<script lang="ts">
  import { resolve } from '$app/paths';
  import { app } from './app.svelte.ts';
  import Figure from './Figure.svelte';
  import { ago, EVENTS } from './words.ts';

  let { limit = 80 }: { limit?: number } = $props();
  const shown = $derived(
    app.data.events
      .flatMap((event) => {
        const what = EVENTS[event.kind];
        const card = app.data.cards.find((one) => one.id === event.card);
        return what && card && app.here(card.project) ? [{ event, what, card }] : [];
      })
      .slice(0, limit),
  );
</script>

<div class="panel">
  {#each shown as { event, what, card }, index (index)}
    {@const agent = what.stage ? app.author(event, what.stage) : undefined}
    <a class="log event button" href={resolve('/cards/[id]', { id: String(card.id) })}>
      {#if agent}<Figure agent={agent.id} />{:else}<span class="initial">EU</span>{/if}
      <span class="grow">
        <span class="eventBy"><strong>{agent?.name ?? 'Você'}</strong> {what.text}</span>
        <span class="eventTitle">{card.title}</span>
      </span>
      <small>{ago(event.at_ms)}</small>
    </a>
  {:else}
    <div class="empty">Sem atividade recente</div>
  {/each}
</div>
