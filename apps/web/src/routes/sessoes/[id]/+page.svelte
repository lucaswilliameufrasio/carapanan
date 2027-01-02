<script lang="ts">
  import { untrack } from 'svelte';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { page } from '$app/state';
  import { follow, get, order, post } from '#lib/api.ts';
  import { app, explain } from '#lib/app.svelte.ts';
  import Badge from '#lib/Badge.svelte';
  import Diff from '#lib/Diff.svelte';
  import Empty from '#lib/Empty.svelte';
  import Figure from '#lib/Figure.svelte';
  import Icon from '#lib/Icon.svelte';
  import Markdown from '#lib/Markdown.svelte';
  import Modal from '#lib/Modal.svelte';
  import Option from '#lib/Option.svelte';
  import { type OwnName, type Shortcut, shortcuts } from '#lib/shortcuts.ts';
  import type { Mode, Order, Talk } from '#lib/talk.ts';
  import Tool from '#lib/Tool.svelte';
  import { turns } from '#lib/turns.ts';
  import { effortName, modelGroups, MODES, TALK_STATES, toolName } from '#lib/words.ts';

  type Panel = 'options' | 'context' | 'queue' | 'changes' | 'settings';
  const NEAR_END = 45;

  let talk = $state.raw<Talk>();
  let connected = $state(false);
  let panel = $state<Panel | null>(null);
  let changes = $state<string | null>(null);
  let editing = $state<{ id: number; text: string } | null>(null);
  let problem = $state('');
  let sending = $state(false);
  let choice = $state(0);
  let following = $state(true);
  let size = '';
  let stream = $state<HTMLElement>();
  let field = $state<HTMLTextAreaElement>();

  // The layout makes a new screen for each address, so this one never changes.
  const id = Number(page.params.id);
  const draft = $derived(app.drafts[id] ?? '');
  const busy = $derived(talk?.state === 'working' || talk?.state === 'waiting');
  const name = $derived(app.agentName(talk?.agent, talk?.engine));
  const request = $derived(talk?.permissions[0]);
  const menu = $derived(shortcuts(draft, talk?.commands ?? []));
  /** The server forgets open conversations when it restarts; the saved ones remain. */
  const gone = $derived(
    !connected && app.status === 'ready' && !app.data.talks.some((one) => one.id === id),
  );
  const list = $derived(turns(talk?.entries ?? []));

  $effect(() =>
    follow(
      id,
      (news) => (talk = news),
      (state) => {
        connected = state;
        if (!state) {
          // It may be a dropped network, a revoked device or a closed conversation.
          app.refresh();
        }
      },
    ),
  );

  const end = () => stream?.scrollTo(0, stream.scrollHeight);

  $effect(() => {
    void talk;
    if (untrack(() => following)) {
      end();
    }
  });

  // The keyboard of a phone changes the height of the history.
  $effect(() => {
    if (!stream) {
      return;
    }
    const box = stream;
    const observer = new ResizeObserver(() => {
      size = `${box.clientWidth}x${box.clientHeight}`;
      if (following) {
        end();
      }
    });
    observer.observe(stream);
    return () => observer.disconnect();
  });

  // The field grows with the text, up to the limit of the design.
  $effect(() => {
    void draft;
    if (field) {
      field.style.height = 'auto';
      field.style.height = `${field.scrollHeight + 2}px`;
    }
  });

  function track() {
    // Turning the screen also scrolls, and that is not the person leaving the end.
    if (stream && `${stream.clientWidth}x${stream.clientHeight}` === size) {
      following = stream.scrollHeight - stream.clientHeight - stream.scrollTop < NEAR_END;
    }
  }

  function write(text: string) {
    app.drafts[id] = text;
    choice = 0;
  }

  async function ask(wanted: Order): Promise<boolean> {
    problem = '';
    try {
      await order(id, wanted);
      return true;
    } catch (error) {
      problem = explain(error);
      return false;
    }
  }

  async function send(type: 'send' | 'send_now') {
    const text = draft.trim();
    if (!text || !connected || sending) {
      field?.focus();
      return;
    }
    sending = true;
    // The draft only leaves when the computer confirms, and only if it is still the same.
    if ((await ask({ type, text })) && app.drafts[id]?.trim() === text) {
      write('');
      following = true;
      end();
    }
    sending = false;
    if (matchMedia('(pointer: fine)').matches) {
      field?.focus();
    }
  }

  async function showChanges() {
    panel = 'changes';
    changes = null;
    try {
      changes = (await get<{ text: string }>(`talks/${id}/changes`)).text;
    } catch (error) {
      problem = explain(error);
      panel = null;
    }
  }

  const OWN: Record<OwnName, () => void> = {
    mudancas: showChanges,
    fila: () => (panel = 'queue'),
    pausar: () => ask({ type: 'pause' }),
    retomar: () => ask({ type: 'resume' }),
    opcoes: () => (panel = 'settings'),
    planejar: () => ask({ type: 'mode', mode: 'plan' }),
    perguntar: () => ask({ type: 'mode', mode: 'ask' }),
    editar: () => ask({ type: 'mode', mode: 'edit' }),
    card: () => ask({ type: 'propose_cards' }),
    nova: () => (app.panel = 'session'),
  };

  function run(command: Shortcut | undefined) {
    if (!command) {
      return;
    }
    if (command.own) {
      write('');
      OWN[command.own]();
    } else {
      // The agent's own commands often take something after the name.
      write(`/${command.name} `);
      field?.focus();
    }
  }

  function type(event: KeyboardEvent) {
    if (event.isComposing) {
      return;
    }
    if (menu?.length && ['ArrowUp', 'ArrowDown', 'Enter', 'Tab'].includes(event.key)) {
      event.preventDefault();
      if (event.key === 'Enter' || event.key === 'Tab') {
        run(menu[choice]);
      } else {
        const step = event.key === 'ArrowUp' ? -1 : 1;
        choice = (choice + step + menu.length) % menu.length;
        document.getElementById(`command-${choice}`)?.scrollIntoView({ block: 'nearest' });
      }
    } else if (event.key === 'Escape' && menu) {
      event.preventDefault();
      write('');
    } else if (event.key === 'Enter' && !event.shiftKey) {
      // On a phone, Enter is the only way to start a new line.
      if (matchMedia('(pointer: coarse)').matches && !event.ctrlKey) {
        return;
      }
      event.preventDefault();
      send(event.altKey || event.ctrlKey ? 'send_now' : 'send');
    }
  }

  async function saveQueued(event: SubmitEvent) {
    event.preventDefault();
    if (editing && (await ask({ type: 'edit_queued', id: editing.id, text: editing.text }))) {
      editing = null;
    }
  }
</script>

{#snippet quota(value: NonNullable<Talk['quota']>)}
  {#each [['5 horas', value.five_hours], ['7 dias', value.seven_days]] as const as [label, used] (label)}
    <div class="row"><b>Limite de {label}</b><span>{used}% usado</span></div>
    <div class="meter"><div style="width:{used}%"></div></div>
  {/each}
{/snippet}

{#snippet links(current: Talk)}
  <button class="log" onclick={showChanges}>
    <Icon name="File" /><span class="grow">Mudanças</span><Icon name="ArrowRight" />
  </button>
  {#if current.card}
    <a class="log button" href={resolve('/cards/[id]', { id: String(current.card) })}>
      <Icon name="Cards" /><span class="grow">Card #{current.card}</span><Icon name="ArrowRight" />
    </a>
  {:else}
    <button
      class="log"
      disabled={current.proposing}
      onclick={() => {
        panel = null;
        ask({ type: 'propose_cards' });
      }}
    >
      <Icon name="Cards" /><span class="grow">
        {current.proposing ? 'Propondo cards…' : 'Propor cards desta conversa'}
      </span><Icon name="ArrowRight" />
    </button>
  {/if}
{/snippet}

{#snippet choices(current: Talk)}
  <select
    aria-label="Modo"
    title="Modo"
    value={current.mode}
    onchange={(event) => ask({ type: 'mode', mode: event.currentTarget.value as Mode })}
  >
    {#each MODES as [mode, label] (mode)}<option value={mode}>{label}</option>{/each}
  </select>
  <select
    aria-label="Modelo"
    title="Modelo"
    value={current.models.find(
      (model) => model.resolved === current.model || model.value === current.model,
    )?.value ?? ''}
    onchange={(event) => ask({ type: 'model', model: event.currentTarget.value })}
  >
    <option value="" disabled>{current.model || 'Modelo'}</option>
    {#each modelGroups(current.models) as [provider, models] (provider)}
      {#if provider}
        <optgroup label={provider}>
          {#each models as model (model.value)}
            <option value={model.value}>{model.name}</option>
          {/each}
        </optgroup>
      {:else}
        {#each models as model (model.value)}
          <option value={model.value}>{model.name}</option>
        {/each}
      {/if}
    {/each}
  </select>
  {#if current.efforts.length}
    <select
      aria-label="Esforço"
      title="Esforço"
      value={current.effort ?? ''}
      disabled={busy}
      onchange={(event) => ask({ type: 'effort', effort: event.currentTarget.value })}
    >
      <option value="" disabled>Esforço</option>
      {#each current.efforts as effort (effort)}
        <option value={effort}>{effortName(effort)}</option>
      {/each}
    </select>
  {/if}
{/snippet}

{#if gone}
  <Empty
    title="Esta conversa foi fechada"
    text="Ela continua guardada. Abra de novo para seguir de onde parou."
  >
    {#if talk?.session}
      {@const session = talk.session}
      <button class="primary" onclick={() => app.open({ session })}>Abrir de novo</button>
    {/if}
    <a class="outline button" href={resolve('/sessoes')}>Ver sessões</a>
  </Empty>
{:else if !talk}
  <div class="panel pad" aria-busy="true"><div class="skeleton"></div></div>
{:else}
  <div class="studio">
    <div class="chatHead">
      <a class="return outline button" aria-label="Voltar às sessões" href={resolve('/sessoes')}>
        <Icon name="ArrowRight" /><span class="smallHide">Sessões</span>
      </a>
      <h1 class="grow" title={talk.title}>{talk.title ?? 'Conversa nova'}</h1>
      {#if talk.card}
        <a class="outline cardLink button" href={resolve('/cards/[id]', { id: String(talk.card) })}>
          <Icon name="Cards" />Card #{talk.card}
        </a>
      {/if}
      <button
        class="outline compactOnly"
        aria-label="Contexto"
        title="Contexto"
        onclick={() => (panel = 'context')}
      >
        <span class="contextIcon"><Icon name="Cards" /></span>Contexto
      </button>
      <button class="outline" aria-label="Opções da sessão" onclick={() => (panel = 'options')}>
        <Icon name="Ellipsis" />
      </button>
    </div>
    <div class="room">
      <div class="panel thread">
        <div class="strip">
          <Figure agent={talk.agent} />
          <div class="grow"><b>{name}</b><small>{app.projectOf(talk)}</small></div>
          {#if talk.quota}<span class="compactOnly">Limite · {talk.quota.five_hours}%</span>{/if}
          <span role="status"><Badge label={TALK_STATES[talk.state]} /></span>
          {#if talk.state === 'paused'}
            <button aria-label="Retomar" title="Retomar" onclick={() => ask({ type: 'resume' })}>
              <Icon name="Play" />Retomar
            </button>
          {/if}
          {#if busy}
            <button aria-label="Parar" title="Parar" onclick={() => ask({ type: 'interrupt' })}>
              <Icon name="Stop" />Parar
            </button>
          {/if}
          <button class="outline" onclick={() => (panel = 'queue')}>
            Fila · {talk.queue.length}
          </button>
        </div>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          id="stream"
          class="stream"
          role="log"
          aria-label="Histórico da conversa"
          aria-live="off"
          tabindex="0"
          bind:this={stream}
          onscroll={track}
        >
          {#each list as turn (turn.key)}
            {#if turn.type === 'user'}
              <div class="turn me">
                <p>{turn.text}</p>
                <span class="initial" aria-hidden="true">EU</span>
              </div>
            {:else}
              <div class="turn">
                <Figure agent={talk.agent} />
                <div class="grow">
                  <b>{name}</b>
                  {#each turn.parts as part (part.index)}
                    {#if part.type === 'answer'}<Markdown text={part.text} level={2} />
                    {:else if part.type === 'tool'}<Tool tool={part} folder={talk.workspace} />
                    {:else}<p class="aside">{part.text}</p>{/if}
                  {/each}
                </div>
              </div>
            {/if}
          {:else}
            <div class="empty">
              <Figure agent={talk.agent} big />
              <h3>Converse com {name}</h3>
              <p>Descreva o que precisa ou digite / para ver os comandos.</p>
              <button
                class="outline"
                onclick={() => {
                  write('/');
                  field?.focus();
                }}
              >
                <Icon name="Terminal" />Ver comandos
              </button>
            </div>
          {/each}
          {#if request}
            {@const asked = request}
            <div class="review s1" role="group" aria-label="Aguardando aprovação">
              <div class="reviewHead">
                <b><Icon name="Terminal" />Aguardando aprovação</b>
                <small>
                  {toolName(asked.tool)}{talk.permissions.length > 1
                    ? ` · mais ${talk.permissions.length - 1} depois`
                    : ''}
                </small>
              </div>
              <Diff text={asked.detail} />
              <div class="actions">
                {#if connected}
                  <button
                    class="outline"
                    onclick={() => ask({ type: 'answer', id: asked.id, allow: false })}
                  >
                    Negar
                  </button>
                  <button
                    class="primary"
                    onclick={() => ask({ type: 'answer', id: asked.id, allow: true })}
                  >
                    <Icon name="Check" />Permitir uma vez
                  </button>
                {:else}Reconecte para decidir.{/if}
              </div>
            </div>
          {/if}
        </div>
        <div id="notice" role="status">
          {#if !connected}
            <div class="connection s1">
              <span class="grow">
                <b>Conexão perdida</b><small>Tentando de novo. Seu rascunho está aqui.</small>
              </span>
            </div>
          {:else if problem}
            <div class="connection s1">
              <span class="grow">{problem}</span>
              <button aria-label="Fechar aviso" onclick={() => (problem = '')}>
                <Icon name="X" />
              </button>
            </div>
          {/if}
        </div>
        <div class="composer">
          <button
            class="outline jump"
            hidden={following}
            onclick={() => {
              following = true;
              end();
            }}
          >
            Fim <Icon name="ChevronDown" />
          </button>
          <div
            class="commands"
            id="commands"
            role="listbox"
            aria-label="Comandos disponíveis"
            hidden={!menu}
          >
            {#if menu}
              <button class="dismiss" aria-label="Fechar comandos" onclick={() => write('')}>
                Comandos <Icon name="X" />
              </button>
              {#each menu as command, index (command.name)}
                <button
                  role="option"
                  id="command-{index}"
                  aria-selected={choice === index}
                  onclick={() => run(command)}
                >
                  /{command.name}<small>{command.text}</small>
                </button>
              {:else}
                <p>Nenhum comando. Esc para fechar.</p>
              {/each}
            {/if}
          </div>
          <textarea
            id="draft"
            rows="1"
            aria-label="Mensagem"
            aria-controls="commands"
            aria-autocomplete="list"
            aria-activedescendant={menu?.length ? `command-${choice}` : undefined}
            placeholder="Mensagem ou / para comandos"
            value={draft}
            bind:this={field}
            oninput={(event) => write(event.currentTarget.value)}
            onkeydown={type}></textarea>
          {#if busy}
            <div class="hint">Enviar agora interrompe a tarefa atual.</div>
          {/if}
          <div class="dock">
            {@render choices(talk)}
            <div class="controls">
              <button
                aria-label="Comandos"
                title="Comandos"
                onclick={() => {
                  if (!draft) {
                    write('/');
                  }
                  field?.focus();
                }}
              >
                <Icon name="Terminal" />
              </button>
              <button
                class="config"
                aria-label="Opções de envio"
                title="Opções de envio"
                onclick={() => (panel = 'settings')}
              >
                <Icon name="Settings" />
              </button>
              {#if busy}
                <button
                  class="outline"
                  disabled={!connected || sending}
                  onclick={() => send('send')}
                >
                  Pôr na fila
                </button>
              {/if}
              <button
                id="send"
                class="primary"
                disabled={!connected || sending}
                onclick={() => send(busy ? 'send_now' : 'send')}
              >
                {busy ? 'Enviar agora' : 'Enviar'}<Icon name="ArrowRight" />
              </button>
            </div>
          </div>
        </div>
      </div>
      <aside>
        <div class="panel pad">
          <Figure agent={talk.agent} shape="land" />
          <h3>{name}</h3>
          <p class="meta">{talk.workspace}</p>
          <div class="model">
            {talk.model}{talk.effort ? ` · ${effortName(talk.effort)}` : ''}
          </div>
        </div>
        <div class="panel">{@render links(talk)}</div>
        {#if talk.quota}<div class="panel pad">{@render quota(talk.quota)}</div>{/if}
        {#if talk.queue.length}
          <div class="panel pad">
            <div class="row">
              <h3>Fila · {talk.queue.length}</h3>
              <button class="link" onclick={() => (panel = 'queue')}>Gerenciar</button>
            </div>
            {#each talk.queue.slice(0, 3) as queued, index (queued.id)}
              <div class="line"><span class="grow">{index + 1}. {queued.text}</span></div>
            {/each}
          </div>
        {/if}
      </aside>
    </div>
  </div>

  {#if panel === 'queue'}
    <Modal
      title={editing ? 'Editar mensagem' : 'Fila de mensagens'}
      close={() => {
        editing = null;
        panel = null;
      }}
    >
      {#if problem}<p class="error" role="alert">{problem}</p>{/if}
      {#if editing}
        <form onsubmit={saveQueued}>
          <textarea aria-label="Mensagem na fila" bind:value={editing.text} required></textarea>
          <button class="primary">Salvar</button>
        </form>
      {:else}
        <p>
          {talk.queue.length
            ? talk.state === 'paused'
              ? 'A fila está parada. Retome para enviar as mensagens em ordem.'
              : 'As mensagens saem em ordem, assim que a tarefa atual terminar.'
            : 'As mensagens em espera aparecerão aqui.'}
        </p>
        {#each talk.queue as queued, index (queued.id)}
          <div class="queueRow">
            <b>{index + 1}.</b>
            {queued.text}
            <div class="actions">
              <button onclick={() => (editing = { ...queued })}>Editar</button>
              {#if index}
                <button onclick={() => ask({ type: 'move_queued', id: queued.id, forward: true })}>
                  Subir
                </button>
              {/if}
              {#if index < talk.queue.length - 1}
                <button onclick={() => ask({ type: 'move_queued', id: queued.id, forward: false })}>
                  Descer
                </button>
              {/if}
              <button onclick={() => ask({ type: 'remove_queued', id: queued.id })}>Remover</button>
            </div>
          </div>
        {/each}
      {/if}
    </Modal>
  {:else if panel === 'changes'}
    <Modal title="Mudanças" close={() => (panel = null)}>
      {#if changes === null}<p>Lendo os arquivos…</p>
      {:else if changes.trim()}<Diff text={changes} />
      {:else}<p>Nenhum arquivo alterado.</p>{/if}
    </Modal>
  {:else if panel === 'context'}
    <Modal title="Contexto" close={() => (panel = null)}>
      <h3>{talk.title ?? 'Conversa nova'}</h3>
      <p>{name} · {talk.workspace}</p>
      <div class="panel">{@render links(talk)}</div>
      <br />
      {#if talk.quota}{@render quota(talk.quota)}{/if}
      <p>{talk.model}{talk.effort ? ` · Esforço ${effortName(talk.effort).toLowerCase()}` : ''}</p>
    </Modal>
  {:else if panel === 'settings'}
    <Modal title="Opções de envio" close={() => (panel = null)}>
      <div class="stack">{@render choices(talk)}</div>
      <p>O esforço só muda com o agente parado.</p>
      {#if problem}<p class="error" role="alert">{problem}</p>{/if}
    </Modal>
  {:else if panel === 'options'}
    <Modal title="Sessão" close={() => (panel = null)}>
      <Option
        icon="Plus"
        label="Nova sessão"
        onclick={() => {
          panel = null;
          app.panel = 'session';
        }}
      />
      <Option icon="Settings" label="Opções de envio" onclick={() => (panel = 'settings')} />
      <Option icon="File" label="Mudanças" onclick={showChanges} />
      {#if busy || talk.queue.length}
        <Option
          icon="Pause"
          label="Parar e segurar a fila"
          onclick={() => {
            panel = null;
            ask({ type: 'pause' });
          }}
        />
      {/if}
      <Option
        icon="Search"
        label="Busca geral"
        onclick={() => {
          panel = null;
          app.panel = 'search';
        }}
      />
      <Option
        icon="Ellipsis"
        label="Mais"
        onclick={() => {
          panel = null;
          app.panel = 'more';
        }}
      />
      <Option
        icon={app.dark ? 'Sun' : 'Moon'}
        label="Trocar tema"
        onclick={() => app.setTheme(app.dark ? 'light' : 'dark')}
      />
      <Option
        icon="X"
        label="Fechar esta conversa"
        onclick={async () => {
          panel = null;
          if (await app.act(() => post(`talks/${id}/close`))) {
            await goto(resolve('/sessoes'));
          } else {
            problem = app.message;
          }
        }}
      />
    </Modal>
  {/if}
{/if}
