<script lang="ts" module>
  import type { CardState } from '#lib/words.ts';

  // Coming back from a card keeps the filter.
  const kept = $state<{ state: CardState | null }>({ state: null });
</script>

<script lang="ts">
  import { app } from '#lib/app.svelte.ts';
  import CardRow from '#lib/CardRow.svelte';
  import Empty from '#lib/Empty.svelte';
  import Icon from '#lib/Icon.svelte';
  import Modal from '#lib/Modal.svelte';
  import Option from '#lib/Option.svelte';
  import { CARD_STATES } from '#lib/words.ts';

  let choosing = $state(false);
  const shown = $derived(app.cards.filter((card) => !kept.state || card.state === kept.state));

  function choose(state: CardState | null) {
    kept.state = state;
    choosing = false;
  }
</script>

<div class="title">
  <h1>Cards<span class="count">{shown.length}</span></h1>
  <div class="actions">
    <button
      class="outline filter"
      aria-label="Filtrar por estado"
      onclick={() => (choosing = true)}
    >
      <Icon name="Filter" />{kept.state ? 'Filtrado' : 'Filtrar'}
    </button>
    <button class="primary" onclick={() => (app.panel = 'request')}>
      <Icon name="Plus" />Novo pedido
    </button>
  </div>
</div>
{#if kept.state}
  <div class="notice row">
    {CARD_STATES[kept.state][0]}
    <button class="link" onclick={() => choose(null)}><Icon name="X" />Limpar</button>
  </div>
{/if}
{#if shown.length}
  <div class="panel">
    {#each shown as card (card.id)}<CardRow {card} />{/each}
  </div>
{:else}
  <Empty title="Nenhum card aqui" text="Escolha outro estado ou crie um pedido." />
{/if}

{#if choosing}
  <Modal title="Filtrar por estado" close={() => (choosing = false)}>
    <Option icon={kept.state ? 'Circle' : 'Check'} label="Todos" onclick={() => choose(null)} />
    {#each Object.entries(CARD_STATES) as [state, [label]] (state)}
      <Option
        icon={kept.state === state ? 'Check' : 'Circle'}
        {label}
        onclick={() => choose(state as CardState)}
      />
    {/each}
  </Modal>
{/if}
