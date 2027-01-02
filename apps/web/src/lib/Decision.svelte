<script lang="ts">
  import { resolve } from '$app/paths';
  import { post } from './api.ts';
  import { app, type Card } from './app.svelte.ts';
  import Badge from './Badge.svelte';
  import Figure from './Figure.svelte';
  import Modal from './Modal.svelte';
  import { ago, folderName } from './words.ts';

  /** `full` is the card's own page, where the decision is made after reading. */
  let { card, full = false }: { card: Card; full?: boolean } = $props();
  let asking = $state<'delivered' | 'cancel' | 'retry' | null>(null);
  let guidance = $state('');
  let busy = $state(false);
  const owner = $derived(app.owner(card));
  const kind = $derived<[string, number]>(
    card.state === 'proposed'
      ? ['Proposta', 2]
      : card.state === 'verified'
        ? ['Revisão', 1]
        : ['Pergunta', 1],
  );
  const text = $derived(
    card.state === 'proposed'
      ? 'Leia o pedido. Nada começa antes de você aprovar.'
      : card.state === 'verified'
        ? 'As checagens, a revisão e o teste passaram. Confira as provas antes de integrar.'
        : (card.note ?? 'O agente parou e precisa de uma decisão sua.'),
  );

  async function decide(action: string, body: unknown = {}) {
    busy = true;
    if (await app.act(() => post(`cards/${card.id}/${action}`, body))) {
      asking = null;
      guidance = '';
    }
    busy = false;
  }
</script>

<div class="panel pad decision">
  <div class="row">
    <Figure agent={owner?.id} />
    <div class="grow">
      <b>{owner?.name ?? 'Equipe'}</b>
      <div class="meta">{folderName(card.project)} · #{card.id} · {ago(card.updated_at_ms)}</div>
    </div>
    <Badge label={kind} />
  </div>
  <div>
    {#if !full}<h3 aria-level="2">{card.title}</h3>{/if}
    <p>{text}</p>
  </div>
  <div class="actions">
    {#if card.state === 'proposed'}
      {#if full}
        <button class="primary" disabled={busy} onclick={() => decide('approve')}>
          Aprovar card
        </button>
        <button class="outline" disabled={busy} onclick={() => (asking = 'cancel')}>Recusar</button>
      {:else}
        <a class="primary button" href={resolve('/cards/[id]', { id: String(card.id) })}>
          Ler e aprovar
        </a>
      {/if}
    {:else if card.state === 'verified'}
      {#if full}
        {#if card.pull_request}
          <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -->
          <a class="primary button" href={card.pull_request} target="_blank" rel="noreferrer">
            Abrir a PR
          </a>
        {/if}
        <button class="outline" disabled={busy} onclick={() => (asking = 'delivered')}>
          Já fiz o merge
        </button>
        {#if !card.pull_request}
          <button class="outline" disabled={busy} onclick={() => (asking = 'retry')}>
            Pedir ajustes
          </button>
        {/if}
      {:else}
        <a class="primary button" href={resolve('/cards/[id]', { id: String(card.id) })}>
          Conferir entrega
        </a>
      {/if}
    {:else if full}
      <button class="primary" disabled={busy} onclick={() => (asking = 'retry')}>Responder</button>
    {:else}
      <a class="primary button" href={resolve('/cards/[id]', { id: String(card.id) })}>Responder</a>
    {/if}
  </div>
</div>

{#if asking === 'retry'}
  <Modal title="Orientar o agente" close={() => (asking = null)}>
    <form
      onsubmit={(event) => {
        event.preventDefault();
        decide('retry', { message: guidance });
      }}
    >
      <p>O card volta para a fila e o agente começa por esta orientação.</p>
      <label>Orientação<textarea bind:value={guidance} required></textarea></label>
      {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
      <button class="primary" disabled={busy}>Enviar</button>
    </form>
  </Modal>
{:else if asking}
  <Modal
    title={asking === 'cancel' ? 'Cancelar card?' : 'Marcar como entregue?'}
    close={() => (asking = null)}
  >
    <p>
      {asking === 'cancel'
        ? `“${card.title}” sai da fila. O que já foi feito continua guardado.`
        : 'Confirme só depois do merge. O Carapanã não faz o merge por você.'}
    </p>
    {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
    <button class="primary" disabled={busy} onclick={() => decide(asking ?? '')}>Confirmar</button>
  </Modal>
{/if}
