<script lang="ts" module>
  const kept = $state({ list: false });
</script>

<script lang="ts">
  import { resolve } from '$app/paths';
  import { get } from '#lib/api.ts';
  import { type Agent, type AgentDocument, app, type Card } from '#lib/app.svelte.ts';
  import AgentForm from '#lib/AgentForm.svelte';
  import Badge from '#lib/Badge.svelte';
  import Events from '#lib/Events.svelte';
  import Figure from '#lib/Figure.svelte';
  import Icon from '#lib/Icon.svelte';
  import Markdown from '#lib/Markdown.svelte';
  import Modal from '#lib/Modal.svelte';
  import Option from '#lib/Option.svelte';
  import { ago, folderName, STAGES } from '#lib/words.ts';

  let chosen = $state<Agent | null>(null);
  /** The agent being edited, or `new`. */
  let editing = $state<AgentDocument | 'new' | null>(null);
  let changed = $state(false);
  /** How many times closing was asked with something not saved. */
  let leaving = $state(0);

  function edit(agent: AgentDocument | 'new') {
    app.message = '';
    changed = false;
    leaving = 0;
    chosen = null;
    editing = agent;
  }

  function leave() {
    if (changed) {
      leaving += 1;
    } else {
      editing = null;
    }
  }

  /** What the agent does now: a card of its stage, or a conversation. */
  function job(agent: Agent): {
    title: string;
    place: string;
    at?: number;
    label: [string, number];
  } {
    const card: Card | undefined = app.cards.find(
      (one) => one.state === 'running' && app.owner(one)?.id === agent.id,
    );
    if (card) {
      return {
        title: card.title,
        place: folderName(card.project),
        at: card.updated_at_ms,
        label: ['Em execução', 0],
      };
    }
    const talk = app.talks.find((one) => one.agent === agent.id && one.state !== 'ready');
    if (talk) {
      return {
        title: talk.title ?? 'Conversa nova',
        place: app.projectOf(talk),
        label: talk.state === 'waiting' ? ['Aguardando', 1] : ['Em conversa', 2],
      };
    }
    return { title: 'Aguardando novo card', place: '', label: ['Disponível', 3] };
  }
</script>

<div class="title">
  <h1>Agentes<span class="count">{app.data.agents.length}</span></h1>
  <div class="actions">
    <div class="switch">
      <button
        aria-label="Grade"
        aria-pressed={!kept.list}
        class={{ active: !kept.list }}
        onclick={() => (kept.list = false)}
      >
        <Icon name="Grid" />
      </button>
      <button
        aria-label="Lista"
        aria-pressed={kept.list}
        class={{ active: kept.list }}
        onclick={() => (kept.list = true)}
      >
        <Icon name="List" />
      </button>
    </div>
    <button
      class="primary"
      onclick={() => {
        app.sessionAgent = null;
        app.panel = 'session';
      }}
    >
      <Icon name="Plus" />Nova sessão
    </button>
  </div>
</div>
<div class={['grid', kept.list && 'list']}>
  {#each app.data.agents as agent (agent.id)}
    {@const now = job(agent)}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <article
      tabindex="0"
      aria-label={agent.name}
      onclick={() => (chosen = agent)}
      onkeydown={(event) => {
        if (event.target === event.currentTarget && ['Enter', ' '].includes(event.key)) {
          event.preventDefault();
          chosen = agent;
        }
      }}
    >
      {#key kept.list}<Figure agent={agent.id} shape={kept.list ? 'row' : 'land'} />{/key}
      <button class="more" aria-label="Opções de {agent.name}"><Icon name="Ellipsis" /></button>
      <div class="info">
        <div class="row">
          <h3 aria-level="2">{agent.name}</h3>
          <Badge label={now.label} />
        </div>
        <div class="role">
          {STAGES[agent.stage] ?? agent.stage}{agent.when ? ' · quando precisa' : ''}
        </div>
        <p class="task">{now.title}</p>
        <div class="branch">
          {#if now.place}<Icon name="Folder" />{now.place}{:else}&nbsp;{/if}
        </div>
      </div>
      <div class="foot">
        <span class="model">{agent.model ?? 'Claude Code'}</span>
        <span class="time"><Icon name="Clock" />{now.at ? ago(now.at) : '—'}</span>
      </div>
    </article>
  {/each}
</div>
<button class="outline recruit" onclick={() => edit('new')}>
  <Icon name="Plus" />Novo agente
</button>
<div class="row section">
  <h2>Atividade recente</h2>
  <a class="link button" href={resolve('/atividade')}><Icon name="ArrowRight" />Ver tudo</a>
</div>
<Events limit={3} />

{#if chosen}
  {@const agent = chosen}
  <Modal title={agent.name} close={() => (chosen = null)}>
    <Figure agent={agent.id} shape="land" />
    <p>{STAGES[agent.stage] ?? agent.stage} · {agent.model ?? 'Claude Code'}</p>
    {#if agent.when}<p>Chamado para: {agent.when}.</p>{/if}
    <Option
      icon="Chat"
      label="Iniciar sessão"
      onclick={() => {
        chosen = null;
        app.sessionAgent = agent.id;
        app.panel = 'session';
      }}
    />
    {#await get<AgentDocument>(`agents/${agent.id}`) then document}
      <Option icon="Settings" label="Editar agente" onclick={() => edit(document)} />
      <details class="tool">
        <summary>
          <Icon name="File" /><span class="grow">Instruções · {agent.id}.md</span><Icon
            name="ChevronDown"
          />
        </summary>
        <div class="pad"><Markdown text={document.instructions} /></div>
      </details>
    {:catch}
      <p class="error">Não consegui ler o documento deste agente.</p>
    {/await}
  </Modal>
{/if}

{#if editing}
  <Modal title={editing === 'new' ? 'Novo agente' : `Editar ${editing.name}`} close={leave}>
    {#if leaving && changed}
      {#key leaving}
        <div
          class="block"
          role="alert"
          {@attach (notice) => notice.scrollIntoView({ block: 'center' })}
        >
          O que você escreveu ainda não foi salvo.
          <div class="actions">
            <button class="primary" onclick={() => (leaving = 0)}>Continuar editando</button>
            <button class="outline" onclick={() => (editing = null)}>Descartar</button>
          </div>
        </div>
      {/key}
    {/if}
    <AgentForm
      agent={editing === 'new' ? null : editing}
      done={() => (editing = null)}
      bind:changed
    />
  </Modal>
{/if}
