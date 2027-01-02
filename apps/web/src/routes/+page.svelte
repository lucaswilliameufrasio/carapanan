<script lang="ts">
  import { resolve } from '$app/paths';
  import { post } from '#lib/api.ts';
  import { app } from '#lib/app.svelte.ts';
  import Badge from '#lib/Badge.svelte';
  import Decision from '#lib/Decision.svelte';
  import Empty from '#lib/Empty.svelte';
  import Events from '#lib/Events.svelte';
  import Figure from '#lib/Figure.svelte';
  import Icon from '#lib/Icon.svelte';
  import { folderName, TALK_STATES } from '#lib/words.ts';

  const count = $derived(app.decisions.length + app.waitingTalks.length);
  const requests = $derived(app.data.requests.filter((asked) => app.here(asked.project)));
  const intake = $derived(app.ofStage('intake'));
</script>

<div class="title">
  <h1>Precisa de você<span class="count">{count}</span></h1>
  <div class="actions">
    <button class="primary" onclick={() => (app.panel = 'request')}>
      <Icon name="Plus" />Novo pedido
    </button>
  </div>
</div>

{#each requests as asked (asked.id)}
  <div class="panel pad notice" role="status">
    <div class="row">
      <Figure agent={intake?.id} />
      <div class="grow">
        <b>{intake?.name ?? 'Agente'}</b>
        <div class="meta">{folderName(asked.project)} · {asked.text.slice(0, 140)}</div>
      </div>
      {#if asked.answer === null}
        <Badge label={['Analisando', 2]} />
      {:else}
        <button
          aria-label="Dispensar"
          onclick={() => app.act(() => post(`requests/${asked.id}/forget`))}
        >
          <Icon name="X" />
        </button>
      {/if}
    </div>
    {#if asked.answer !== null}
      <p class={['aside', asked.failed && 'error']}>{asked.answer}</p>
    {/if}
  </div>
{/each}

{#if count}
  <div class="two">
    {#each app.waitingTalks as talk (talk.id)}
      <div class="panel pad decision">
        <div class="row">
          <Figure agent={talk.agent} />
          <div class="grow">
            <b>{app.agentName(talk.agent)}</b>
            <div class="meta">{app.projectOf(talk)}</div>
          </div>
          <Badge label={TALK_STATES.waiting} />
        </div>
        <div>
          <h3 aria-level="2">{talk.title ?? 'Conversa nova'}</h3>
          <p>O agente espera a sua permissão para continuar.</p>
        </div>
        <div class="actions">
          <a class="primary button" href={resolve('/sessoes/[id]', { id: String(talk.id) })}>
            Ver permissão
          </a>
        </div>
      </div>
    {/each}
    {#each app.decisions as card (card.id)}<Decision {card} />{/each}
  </div>
{:else}
  <Empty title="Tudo em dia" text="Não há decisões pendentes.">
    <a class="outline button" href={resolve('/cards')}>Acompanhar cards</a>
  </Empty>
{/if}

<div class="row section">
  <h2>Atividade recente</h2>
  <a class="link button" href={resolve('/atividade')}><Icon name="ArrowRight" />Ver tudo</a>
</div>
<Events limit={4} />
