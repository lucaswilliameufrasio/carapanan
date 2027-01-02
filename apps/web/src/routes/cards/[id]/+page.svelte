<script lang="ts">
  import { page } from '$app/state';
  import { Failure, get, post } from '#lib/api.ts';
  import { app, type Card, type CardEvent, explain, type IssueOrigin } from '#lib/app.svelte.ts';
  import Badge from '#lib/Badge.svelte';
  import Decision from '#lib/Decision.svelte';
  import Diff from '#lib/Diff.svelte';
  import Empty from '#lib/Empty.svelte';
  import Figure from '#lib/Figure.svelte';
  import Icon from '#lib/Icon.svelte';
  import IssueComment from '#lib/IssueComment.svelte';
  import Markdown from '#lib/Markdown.svelte';
  import Modal from '#lib/Modal.svelte';
  import { CARD_STATES, check, folderName, STAGES } from '#lib/words.ts';

  type File = { group: 'artifact' | 'attempt'; kind: string; name: string; path: string };
  type Detail = Card & {
    request: string;
    checks: string[];
    commit: string | null;
    events: CardEvent[];
    plan: string | null;
    report: string | null;
    feedback: string | null;
    issue: IssueOrigin | null;
    files: File[];
  };
  const TABS = ['Pedido e plano', 'Checagens', 'Diff e revisão', 'Provas'];
  const WAITING = ['proposed', 'needs_operator', 'verified'];
  const FEW = 12;

  let card = $state<Detail>();
  let failure = $state('');
  let tab = $state(0);
  let side = $state<HTMLElement>();
  let allPictures = $state(false);
  let reading = $state<{ name: string; text: string } | null>(null);
  let cancelling = $state(false);
  // The layout makes a new screen for each address, so this one never changes.
  const id = Number(page.params.id);
  const line = $derived(app.data.cards.find((one) => one.id === id));
  /** Changes when the card does, and at every refresh while an agent has it. */
  const moved = $derived(
    line?.state === 'running' || line?.state === 'publishing'
      ? app.data
      : `${line?.state} ${line?.updated_at_ms}`,
  );
  const owner = $derived(card && app.owner(card));
  const files = $derived(card?.files ?? []);
  const pictures = $derived(
    files.filter((file) => file.group === 'artifact' && file.kind === 'image'),
  );
  const videos = $derived(
    files.filter((file) => file.group === 'artifact' && file.kind === 'video'),
  );
  const texts = $derived(files.filter((file) => file.kind === 'text'));
  /** Only the paths, so reading the card again does not read the same files again. */
  const diff = $derived(files.find((file) => file.name === 'changes.diff')?.path);
  const review = $derived(
    files.find((file) => file.name === `${app.ofStage('review')?.id}.md`)?.path,
  );
  /** The checks of the last attempt, which starts with the lead. */
  const checks = $derived.by(() => {
    const events = card?.events ?? [];
    const start = events.findLastIndex((event) => event.kind === 'lead');
    const last = events.slice(start + 1);
    const unstable = last.filter((event) => event.kind === 'unstable').map((event) => event.detail);
    return last
      .filter((event) => event.kind === 'check')
      .map((event) => ({
        ...check(event.detail),
        unstable: unstable.some((script) => event.detail.startsWith(`${script}: `)),
      }));
  });
  const steps = $derived.by(() => {
    const events = card?.events ?? [];
    const done = new Set(
      events
        .slice(events.findLastIndex((event) => event.kind === 'lead') + 1)
        .map((event) => event.kind),
    );
    const planned = events.some((event) => event.kind === 'lead');
    return [
      ['intake', true],
      ['lead', planned],
      ['build', done.has('check')],
      ['review', done.has('review')],
      ['test', done.has('test')],
    ] as const;
  });
  /** Who the lead called besides the usual team, and whether each one approved this attempt. */
  const extras = $derived.by(() => {
    const events = card?.events ?? [];
    const names = events.findLast((event) => event.kind === 'team')?.detail ?? '';
    const last = events.slice(events.findLastIndex((event) => event.kind === 'lead') + 1);
    return names
      .split(', ')
      .filter(Boolean)
      .map((name) => ({
        name,
        done: last.some((event) => event.detail === `${name}: approved`),
      }));
  });

  const address = (path: string) =>
    `/api/cards/${id}/files/${path.split('/').map(encodeURIComponent).join('/')}`;

  async function read(path: string): Promise<string> {
    const response = await fetch(address(path));
    if (!response.ok) {
      throw new Failure(
        response.status === 413 ? 'refused' : 'not_found',
        'Não consegui abrir este arquivo.',
      );
    }
    return response.text();
  }

  async function show(file: File) {
    try {
      reading = { name: file.name, text: await read(file.path) };
    } catch (error) {
      app.message = explain(error);
    }
  }

  // The list is refreshed all the time; the details only when the card moved or is moving.
  $effect(() => {
    void moved;
    load();
  });

  function load() {
    get<Detail>(`cards/${id}`).then(
      (answer) => {
        card = answer;
        failure = '';
      },
      (error) => (failure = explain(error)),
    );
  }
</script>

<button class="back" onclick={() => history.back()}><Icon name="ArrowRight" />Voltar</button>
{#if !card}
  {#if failure}
    <Empty title="Não deu para abrir o card" text={failure} />
  {:else}
    <div class="panel pad" aria-busy="true"><div class="skeleton"></div></div>
  {/if}
{:else}
  <div class="title">
    <h1>{card.title}</h1>
    <div class="actions">
      <Badge label={CARD_STATES[card.state]} />
      {#if card.can_talk}
        <button class="outline" onclick={() => app.open({ card: id })}>
          <Icon name="Chat" />Conversa com {app.ofStage('build')?.name ?? 'o agente'}
        </button>
      {/if}
      {#if WAITING.includes(card.state)}
        <button
          class="cardJump outline"
          onclick={() => {
            side?.scrollIntoView({ block: 'start' });
            side?.querySelector<HTMLElement>('button, a')?.focus({ preventScroll: true });
          }}
        >
          <Icon name="ChevronDown" />Ver decisão
        </button>
      {/if}
    </div>
  </div>
  {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
  <div class="tabs">
    {#each TABS as label, index (label)}
      <button
        class={{ active: tab === index }}
        aria-pressed={tab === index}
        onclick={() => (tab = index)}
      >
        {label}
      </button>
    {/each}
  </div>
  <div class="two wide">
    <div class="stack">
      {#if tab === 0}
        <div class="panel pad">
          <h3 aria-level="2">Pedido</h3>
          <Markdown text={card.request} />
        </div>
        {#if card.feedback}
          <div class="panel pad">
            <h3 aria-level="2">Última orientação</h3>
            <Markdown text={card.feedback} />
          </div>
        {/if}
        {#if card.plan}
          <div class="panel pad">
            <h3 aria-level="2">Plano · {app.ofStage('lead')?.name ?? 'Líder técnica'}</h3>
            <Markdown text={card.plan} />
          </div>
        {/if}
        <div class="panel pad">
          <h3 aria-level="2">Etapas</h3>
          {#each steps as [stage, done] (stage)}
            <div class="line">
              <span class="grow">{app.ofStage(stage)?.name ?? 'Agente'} · {STAGES[stage]}</span>
              <span role="img" aria-label={done ? 'Feita' : 'Pendente'}>
                <Icon name={done ? 'Check' : 'Circle'} />
              </span>
            </div>
          {/each}
          {#each extras as { name, done } (name)}
            <div class="line">
              <span class="grow">{name} · chamado para este card</span>
              <span role="img" aria-label={done ? 'Feita' : 'Pendente'}>
                <Icon name={done ? 'Check' : 'Circle'} />
              </span>
            </div>
          {/each}
        </div>
      {:else if tab === 1}
        <div class="panel pad">
          <h3 aria-level="2">Checagens</h3>
          {#each checks as { command, passed, unstable }, index (index)}
            <div class="line">
              <code class="grow">{command}</code>
              <Badge label={unstable ? ['Instável', 1] : passed ? ['Passou', 0] : ['Falhou', 1]} />
            </div>
          {:else}
            {#each card.checks as command, index (index)}
              <div class="line">
                <code class="grow">{check(command).command}</code>
                <Badge label={['Pendente', 3]} />
              </div>
            {/each}
          {/each}
          {#if checks.some((one) => one.unstable)}
            <p class="meta">Instável: falhou e passou ao repetir, sem mudar o código.</p>
          {/if}
          {#if card.attempts}<p class="meta">Tentativas: {card.attempts}</p>{/if}
        </div>
      {:else if tab === 2}
        {#if diff}
          {#await read(diff)}
            <div class="panel pad" aria-busy="true"><div class="skeleton"></div></div>
          {:then text}
            <div class="panel pad">
              <h3 aria-level="2">Diff</h3>
              <Diff {text} />
            </div>
          {:catch error}
            <p class="error" role="alert">{explain(error)}</p>
          {/await}
        {:else}
          <Empty title="Sem alterações ainda" text="O diff aparece depois da primeira tentativa." />
        {/if}
        {#if review}
          {#await read(review) then text}
            <div class="panel pad">
              <h3 aria-level="2">Revisão · {app.ofStage('review')?.name}</h3>
              <Markdown {text} />
            </div>
          {/await}
        {/if}
      {:else if files.length || card.report}
        {#each videos as file (file.path)}
          <div class="panel pad">
            <h3 aria-level="2">{file.name}</h3>
            <!-- svelte-ignore a11y_media_has_caption -->
            <video src={address(file.path)} controls playsinline preload="metadata"></video>
          </div>
        {/each}
        {#if pictures.length}
          <div class="panel pad">
            <h3 aria-level="2">Capturas · {pictures.length}</h3>
            <div class="gallery">
              {#each allPictures ? pictures : pictures.slice(0, FEW) as file (file.path)}
                <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -->
                <a href={address(file.path)} target="_blank">
                  <img src={address(file.path)} alt="" loading="lazy" />{file.name}
                </a>
              {/each}
            </div>
            {#if !allPictures && pictures.length > FEW}
              <br /><button class="outline" onclick={() => (allPictures = true)}>Ver todas</button>
            {/if}
          </div>
        {/if}
        {#if texts.length}
          <div class="panel pad">
            <h3 aria-level="2">Arquivos e logs</h3>
            {#each texts as file (file.path)}
              <button class="option" onclick={() => show(file)}>
                <Icon name="File" />{file.name}
              </button>
            {/each}
          </div>
        {/if}
        {#if card.report}
          <div class="panel pad">
            <h3 aria-level="2">Relatório</h3>
            <Markdown text={card.report} />
          </div>
        {/if}
      {:else}
        <Empty title="Sem provas ainda" text="As provas aparecem depois da validação." />
      {/if}
    </div>
    <div class="stack" bind:this={side}>
      {#if WAITING.includes(card.state)}<Decision {card} full />{/if}
      {#if card.issue}<IssueComment card={id} issue={card.issue} changed={load} />{/if}
      <div class="panel pad">
        <Figure agent={owner?.id} shape="land" />
        <br />
        <h3 aria-level="2">{owner?.name ?? 'Equipe'}</h3>
        <p>{CARD_STATES[card.state][0]} · {folderName(card.project)} #{card.id}</p>
        {#if card.issue}<p>Veio de {card.issue.key}, no {card.issue.tracker}</p>{/if}
        {#if line?.live_at_ms}
          <p>No ar desde {new Date(line.live_at_ms).toLocaleDateString('pt-BR')}</p>
        {/if}
        {#if card.commit}<div class="branch">{card.commit.slice(0, 10)}</div>{/if}
        <div class="actions">
          {#if card.pull_request}
            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -->
            <a class="outline button" href={card.pull_request} target="_blank" rel="noreferrer">
              <Icon name="PullRequest" />PR #{card.pull_request.split('/').at(-1)}
            </a>
          {/if}
          {#if card.state === 'delivered'}
            <button
              class={line?.live_at_ms ? 'link' : 'outline'}
              onclick={() => app.act(() => post(`cards/${id}/live`, { live: !line?.live_at_ms }))}
            >
              {line?.live_at_ms ? 'Desmarcar' : 'Está no ar'}
            </button>
          {/if}
          {#if ['ready', 'needs_operator', 'verified'].includes(card.state)}
            <button class="link" onclick={() => (cancelling = true)}>Cancelar card</button>
          {/if}
        </div>
      </div>
    </div>
  </div>
{/if}

{#if cancelling}
  <Modal title="Cancelar card?" close={() => (cancelling = false)}>
    <p>Ele sai da fila. O que já foi feito continua guardado.</p>
    <button
      class="primary"
      onclick={async () => {
        await app.act(() => post(`cards/${id}/cancel`));
        cancelling = false;
      }}
    >
      Confirmar cancelamento
    </button>
  </Modal>
{/if}
{#if reading}
  <Modal title={reading.name} close={() => (reading = null)}><Diff text={reading.text} /></Modal>
{/if}
