<script lang="ts">
  /* eslint-disable svelte/no-navigation-without-resolve -- every address here goes through resolve */
  import { untrack } from 'svelte';
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { post } from './api.ts';
  import { app } from './app.svelte.ts';
  import Events from './Events.svelte';
  import type { IconName } from './Icon.svelte';
  import Modal from './Modal.svelte';
  import Option from './Option.svelte';
  import TrackerIssues from './TrackerIssues.svelte';
  import type { Engine } from './talk.ts';
  import { ENGINES, folderName, plain, STAGES } from './words.ts';

  const PAGES = [
    ['Precisa de você', '/', 'Inbox'],
    ['Cards', '/cards', 'Cards'],
    ['Agentes', '/agentes', 'Agents'],
    ['Sessões', '/sessoes', 'Chat'],
    ['Resumo', '/resumo', 'Chart'],
    ['Atividade recente', '/atividade', 'History'],
    ['Dispositivos', '/dispositivos', 'Monitor'],
    ['Aparência', '/aparencia', 'Settings'],
  ] as const satisfies readonly (readonly [string, string, IconName])[];

  let wanted = $state('');
  let folder = $state('');
  let other = $state('');
  let agent = $state('');
  let engine = $state<Engine>('claude');
  let text = $state('');
  let research = $state(false);
  let busy = $state(false);
  const found = (value: string) => plain(value).includes(plain(wanted.trim()));
  const projects = $derived(app.data.projects);
  /** Only a project with cards says how to check new ones. */
  const withCards = $derived(
    projects.filter((project) => app.data.cards.some((card) => card.project === project)),
  );

  $effect(() => {
    const panel = app.panel;
    // Only when a panel opens: a refresh must not undo what the person chose in it.
    untrack(() => {
      wanted = '';
      if (panel === 'session' || panel === 'request') {
        const list = panel === 'session' ? projects : withCards;
        folder = list.includes(app.project) ? app.project : (list[0] ?? '');
        agent = app.sessionAgent ?? '';
        app.message = '';
      }
    });
  });

  const close = () => (app.panel = null);

  function visit(path: string) {
    close();
    goto(path);
  }

  async function start(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    await app.open({ workspace: folder || other.trim(), agent: agent || null, engine });
    busy = false;
  }

  async function request(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    if (await app.act(() => post('requests', { project: folder, text, research }))) {
      text = '';
      research = false;
      visit(resolve('/'));
    }
    busy = false;
  }
</script>

{#snippet group(title: string, items: { label: string; icon: IconName; go: () => void }[])}
  {@const shown = items.filter((item) => found(item.label)).slice(0, 8)}
  {#if shown.length}
    <h3>{title}</h3>
    {#each shown as item, index (index)}
      <Option icon={item.icon} label={item.label} onclick={item.go} />
    {/each}
  {/if}
{/snippet}

{#if app.trust}
  {@const trust = app.trust}
  <Modal title="Confiar nesta pasta?" close={() => (app.trust = null)}>
    <div class="block">{trust.folder}</div>
    <p>
      Instruções, hooks e servidores MCP desta pasta podem rodar comandos no seu computador. Confie
      só se você conhece o projeto.
    </p>
    {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
    <div class="actions">
      <button class="primary" onclick={() => app.open({ ...trust.wanted, trust: true })}>
        Confio, abrir
      </button>
      <button class="outline" onclick={() => app.open({ ...trust.wanted, trust: false })}>
        Abrir sem usar as configurações dela
      </button>
    </div>
  </Modal>
{:else if app.panel === 'more'}
  <Modal title="Mais" {close}>
    {#each PAGES.slice(4) as [label, path, icon] (path)}
      <Option {icon} {label} onclick={() => visit(resolve(path))} />
    {/each}
  </Modal>
{:else if app.panel === 'projects'}
  <Modal title="Projetos" {close}>
    {#each ['', ...projects] as project (project)}
      <Option
        icon={app.project === project ? 'Check' : 'Folder'}
        label={project ? folderName(project) : 'Todos os projetos'}
        onclick={() => {
          app.project = project;
          close();
        }}
      />
    {/each}
  </Modal>
{:else if app.panel === 'notices'}
  <Modal title="Notificações" {close}>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div onclick={close}><Events limit={8} /></div>
  </Modal>
{:else if app.panel === 'search'}
  <Modal title="Busca geral" {close}>
    <input
      type="search"
      aria-label="Buscar em todos os projetos"
      placeholder="Cards, agentes, sessões, projetos…"
      bind:value={wanted}
    />
    <div id="results">
      {@render group(
        'Cards',
        app.data.cards.map((card) => ({
          label: `#${card.id} · ${card.title}`,
          icon: 'Cards',
          go: () => visit(resolve('/cards/[id]', { id: String(card.id) })),
        })),
      )}
      {@render group('Sessões', [
        ...app.data.talks.map((talk) => ({
          label: talk.title ?? 'Conversa nova',
          icon: 'Chat' as const,
          go: () => visit(resolve('/sessoes/[id]', { id: String(talk.id) })),
        })),
        ...app.data.saved
          .filter((saved) => !app.data.talks.some((talk) => talk.session === saved.session))
          .map((saved) => ({
            label: saved.title,
            icon: 'History' as const,
            go: () => void app.open({ session: saved.session }),
          })),
      ])}
      {@render group(
        'Agentes',
        app.data.agents.map((one) => ({
          label: one.name,
          icon: 'Agents',
          go: () => visit(resolve('/agentes')),
        })),
      )}
      {@render group(
        'Projetos',
        projects.map((project) => ({
          label: folderName(project),
          icon: 'Folder',
          go: () => {
            app.project = project;
            visit(resolve('/cards'));
          },
        })),
      )}
      {@render group(
        'Páginas',
        PAGES.map(([label, path, icon]) => ({ label, icon, go: () => visit(resolve(path)) })),
      )}
    </div>
  </Modal>
{:else if app.panel === 'session'}
  <Modal title="Nova sessão" {close}>
    <form onsubmit={start}>
      <label>
        Projeto<select bind:value={folder}>
          {#each projects as project (project)}
            <option value={project}>{folderName(project)}</option>
          {/each}
          <option value="">Outra pasta…</option>
        </select>
      </label>
      {#if !folder}
        <label>
          Pasta no computador<input
            bind:value={other}
            placeholder="/home/voce/projeto"
            autocapitalize="off"
            spellcheck="false"
            required
          />
        </label>
      {/if}
      <label>
        Quem responde<select bind:value={engine}>
          {#each Object.entries(ENGINES) as [value, name] (value)}
            <option {value}>{name}</option>
          {/each}
        </select>
      </label>
      <label>
        Agente<select bind:value={agent}>
          <option value="">Sem agente</option>
          {#each app.data.agents as one (one.id)}
            <option value={one.id}>{one.name} · {STAGES[one.stage] ?? one.stage}</option>
          {/each}
        </select>
      </label>
      {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
      <button class="primary" disabled={busy}>{busy ? 'Abrindo…' : 'Iniciar sessão'}</button>
    </form>
  </Modal>
{:else if app.panel === 'request'}
  <Modal title="Novo pedido" {close}>
    {#if withCards.length}
      {#if app.data.tracker}
        <Option
          icon="Inbox"
          label="Trazer uma tarefa do {app.data.tracker}"
          onclick={() => (app.panel = 'tracker')}
        />
      {/if}
      <form onsubmit={request}>
        <label>
          Projeto<select bind:value={folder}>
            {#each withCards as project (project)}
              <option value={project}>{folderName(project)}</option>
            {/each}
          </select>
        </label>
        {#if app.ofStage('research')}
          <label>
            Por onde começar<select bind:value={research}>
              <option value={false}>Propor os cards</option>
              <option value={true}>Pesquisar se vale a pena</option>
            </select>
          </label>
        {/if}
        <label>
          O que você precisa?<textarea
            bind:value={text}
            placeholder="Ex.: Permitir que clientes salvem o carrinho"
            required></textarea>
        </label>
        <p>
          {#if research}
            {app.ofStage('research')?.name} vai ler o projeto e buscar na web. As buscas podem conter
            partes deste texto, mas nunca o código.
          {:else}
            {app.ofStage('intake')?.name ?? 'Um agente'} vai propor os cards. Nada começa antes de você
            aprovar.
          {/if}
        </p>
        {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
        <button class="primary" disabled={busy}>{research ? 'Pesquisar' : 'Criar proposta'}</button>
      </form>
    {:else}
      <p>
        Ainda não há projeto com cards. Crie o primeiro no terminal com <code>
          carapanan work add
        </code>, que diz como preparar e checar o projeto. Os próximos copiam dele.
      </p>
    {/if}
  </Modal>
{:else if app.panel === 'tracker'}
  <Modal title="Trazer do {app.data.tracker}" {close}>
    <TrackerIssues projects={withCards} />
  </Modal>
{/if}
