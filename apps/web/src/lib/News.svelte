<script lang="ts">
  import { get, post } from './api.ts';
  import { app, type News } from './app.svelte.ts';
  import Badge from './Badge.svelte';
  import { copy } from './copy.ts';
  import Figure from './Figure.svelte';
  import Icon from './Icon.svelte';
  import Markdown from './Markdown.svelte';
  import Modal from './Modal.svelte';
  import { AUDIENCES, ago, folderName, SPANS } from './words.ts';

  let asking = $state(false);
  let audience = $state<News['audience']>('team');
  let days = $state(7);
  let busy = $state(false);
  let reading = $state<(News & { text: string }) | null>(null);
  let copied = $state('');

  const writer = $derived(app.ofStage('announce'));
  const told = $derived(app.data.news.filter((news) => !news.project || app.here(news.project)));
  /** Delivered, but nobody said yet that customers have it. */
  const notLive = $derived(
    app.cards.filter((card) => card.state === 'delivered' && !card.live_at_ms).slice(0, 10),
  );
  const span = (wanted: number) =>
    SPANS.find(([value]) => value === wanted)?.[1] ?? `Últimos ${wanted} dias`;

  async function write(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    const project = app.project || null;
    if (await app.act(() => post('news', { audience, days, project }))) {
      asking = false;
    }
    busy = false;
  }

  function read(news: News) {
    copied = '';
    return app.act(async () => {
      reading = await get(`news/${news.id}`);
    });
  }
</script>

<div class="row section">
  <h2>Novidades</h2>
  {#if writer}
    <button
      class="outline"
      disabled={app.data.writing.busy}
      onclick={() => {
        app.message = '';
        asking = true;
      }}
    >
      <Icon name="Plus" />Escrever texto
    </button>
  {/if}
</div>
{#if app.message && !asking}<p class="error" role="alert">{app.message}</p>{/if}
<div class="panel">
  {#if app.data.writing.busy}
    <div class="log" role="status">
      <Figure agent={writer?.id} />
      <span class="grow"><b>{writer?.name ?? 'Agente'}</b><small>Pode sair desta tela</small></span>
      <Badge label={['Escrevendo', 2]} />
    </div>
  {:else if app.data.writing.error}
    <p class="aside error" role="alert">O último texto não saiu: {app.data.writing.error}</p>
  {/if}
  {#each told as news (news.id)}
    <button class="log" onclick={() => read(news)}>
      <Figure agent={writer?.id} />
      <span class="grow">
        <b>{AUDIENCES[news.audience]}</b>
        <small>
          {span(news.days)} · {news.project ? folderName(news.project) : 'Todos os projetos'} ·
          {news.cards.length}
          {news.cards.length === 1 ? 'entrega' : 'entregas'} · {ago(news.id)}
        </small>
      </span>
      <Icon name="ArrowRight" />
    </button>
  {:else}
    {#if !app.data.writing.busy}
      <div class="empty">
        {writer
          ? `${writer.name} conta o que foi entregue, para o time ou para os clientes.`
          : 'Crie um agente na etapa Comunicação para escrever as novidades.'}
      </div>
    {/if}
  {/each}
</div>

{#if asking}
  <Modal title="Escrever novidades" close={() => (asking = false)}>
    <form onsubmit={write}>
      <label>
        Para quem<select bind:value={audience}>
          {#each Object.entries(AUDIENCES) as [value, name] (value)}
            <option {value}>{name}</option>
          {/each}
        </select>
      </label>
      <label>
        Período<select bind:value={days}>
          {#each SPANS as [value, name] (value)}<option {value}>{name}</option>{/each}
        </select>
      </label>
      <p>
        {app.project ? `Só ${folderName(app.project)}.` : 'Todos os projetos.'} Nada é enviado a ninguém.
      </p>
      {#if audience === 'customers'}
        <p>Entra só o que você marcou como no ar.</p>
        {#if notLive.length}
          <b>Já está no ar?</b>
          {#each notLive as card (card.id)}
            <div class="line">
              <span class="grow">{card.title}</span>
              <button
                type="button"
                class="outline"
                aria-label={`${card.title}: está no ar`}
                onclick={() => app.act(() => post(`cards/${card.id}/live`, { live: true }))}
              >
                No ar
              </button>
            </div>
          {/each}
        {/if}
      {/if}
      {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
      <button class="primary" disabled={busy}>{busy ? 'Pedindo…' : 'Escrever'}</button>
    </form>
  </Modal>
{/if}
{#if reading}
  {@const text = reading.text}
  <Modal title={AUDIENCES[reading.audience]} close={() => (reading = null)}>
    <p>Rascunho de {writer?.name ?? 'um agente'}. Leia antes de mostrar a alguém.</p>
    {#if reading.withheld.length}
      <p class="error">
        Ficou de fora por parecer ter uma credencial: {reading.withheld
          .map((id) => `#${id}`)
          .join(', ')}.
      </p>
    {/if}
    <Markdown {text} />
    <br />
    <button
      class="primary"
      onclick={async () => (copied = (await copy(text)) ? 'Copiado' : 'Não consegui copiar')}
    >
      {copied || 'Copiar texto'}
    </button>
  </Modal>
{/if}
