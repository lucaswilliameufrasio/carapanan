<script lang="ts">
  import '../app.css';
  import { afterNavigate } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { page } from '$app/state';
  import { app } from '#lib/app.svelte.ts';
  import Icon from '#lib/Icon.svelte';
  import Panels from '#lib/Panels.svelte';
  import { folderName } from '#lib/words.ts';

  let { children } = $props();
  let main = $state<HTMLElement>();
  let bar = $state(0);
  const REFRESH_MS = 4000;

  const pairing = $derived(page.url.pathname === '/parear');
  const section = $derived(page.url.pathname.split('/')[1] ?? '');
  /** The design gives some screens their own width. */
  const layout = $derived(
    { sessoes: '3', atividade: '7', dispositivos: '8', aparencia: '8' }[section] ?? '0',
  );
  const waiting = $derived(app.decisions.length + app.waitingTalks.length);
  const unread = $derived((app.data.events[0]?.at_ms ?? 0) > app.seen);

  app.start();

  $effect(() => {
    if (pairing) {
      return;
    }
    app.refresh();
    const timer = setInterval(() => {
      if (document.visibilityState === 'visible' && app.status !== 'unpaired') {
        app.refresh();
      }
    }, REFRESH_MS);
    return () => clearInterval(timer);
  });

  // The browser bar and the keyboard can move or shrink only the visible part of the page.
  function fit() {
    const view = window.visualViewport;
    if (view && view.scale !== 1) {
      return;
    }
    const height = Math.floor(view?.height ?? innerHeight);
    bar = app.inset ? Math.min(56, Math.floor(height / 5)) : 0;
    const root = document.documentElement.style;
    root.setProperty('--extra', `${bar}px`);
    root.setProperty('--top', `${Math.max(0, view?.offsetTop ?? 0)}px`);
    root.setProperty('--view', `${height}px`);
    document.body.classList.toggle('low', height - bar < 490);
    document.body.classList.toggle('tiny', height - bar < 245);
  }

  $effect(() => {
    fit();
    const view = window.visualViewport;
    const system = matchMedia('(prefers-color-scheme: dark)');
    const repaint = () => app.paint();
    view?.addEventListener('resize', fit);
    view?.addEventListener('scroll', fit);
    system.addEventListener('change', repaint);
    return () => {
      view?.removeEventListener('resize', fit);
      view?.removeEventListener('scroll', fit);
      system.removeEventListener('change', repaint);
    };
  });

  afterNavigate(({ type }) => {
    app.message = '';
    if (type !== 'enter') {
      main?.focus({ preventScroll: true });
    }
    if (type === 'link' || type === 'goto') {
      main?.scrollTo(0, 0);
    }
  });

  function shortcut(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      app.panel = 'search';
    }
  }
</script>

<svelte:window onresize={fit} onkeydown={shortcut} />
<svelte:head><title>Carapanã</title></svelte:head>

{#if pairing}
  <main bind:this={main} tabindex="-1">{@render children()}</main>
{:else if app.status === 'unpaired'}
  <main>
    <div class="panel pad gate">
      <h1>Parear este aparelho</h1>
      <p>
        No computador onde o Carapanã roda, use <code>carapanan web pair</code> e abra aqui o link que
        aparecer. Ele funciona uma vez, por dez minutos.
      </p>
      <button class="outline" onclick={() => app.refresh()}>Tentar de novo</button>
    </div>
  </main>
{:else}
  <header>
    <div class="flex">
      <a class="brand button" href={resolve('/')}>
        <svg class="logo" viewBox="0 0 32 32" fill="currentColor" aria-hidden="true">
          <path
            d="M1 4h8v3h4v5h6V7h4V4h8v9h-4v3h-5v3h6v4h3v5h-4v-4h-6v-3h-3v6h-4v-6h-3v3H5v4H1v-5h3v-4h6v-3H5v-3H1zM12 1h2v5h-2zm6 0h2v5h-2z"
          /><path fill="var(--surface)" d="M5 8h4v4H5zm18 0h4v4h-4zm-11 6h3v3h-3zm5 0h3v3h-3z" />
        </svg>Carapanã
      </a>
      <span class="sep"></span>
      <button
        class="project"
        aria-label="Trocar projeto: {app.project ? folderName(app.project) : 'Todos os projetos'}"
        onclick={() => (app.panel = 'projects')}
      >
        <Icon name="Folder" />{app.project ? folderName(app.project) : 'Todos os projetos'}<Icon
          name="ChevronDown"
        />
      </button>
    </div>
    <nav aria-label="Principal">
      <a
        class={['button', section === '' && 'active']}
        aria-current={section === '' ? 'page' : undefined}
        href={resolve('/')}
      >
        <Icon name="Inbox" /><span class="longLabel">Precisa de você</span><span class="shortLabel">
          Decisões
        </span><span class="num">{waiting}</span>
      </a>
      <a
        class={['button', section === 'cards' && 'active']}
        aria-current={section === 'cards' ? 'page' : undefined}
        href={resolve('/cards')}
      >
        <Icon name="Cards" />Cards
      </a>
      <a
        class={['button', section === 'agentes' && 'active']}
        aria-current={section === 'agentes' ? 'page' : undefined}
        href={resolve('/agentes')}
      >
        <Icon name="Agents" />Agentes
      </a>
      <a
        class={['button', section === 'sessoes' && 'active']}
        aria-current={section === 'sessoes' ? 'page' : undefined}
        href={resolve('/sessoes')}
      >
        <Icon name="Chat" />Sessões
      </a>
      <button
        class={{ active: ['resumo', 'atividade', 'dispositivos', 'aparencia'].includes(section) }}
        onclick={() => (app.panel = 'more')}
      >
        <Icon name="Ellipsis" />Mais
      </button>
    </nav>
    <div class="tools">
      <button aria-label="Busca geral" onclick={() => (app.panel = 'search')}>
        <Icon name="Search" />
      </button>
      <button
        id="theme"
        aria-label="Trocar tema"
        onclick={() => app.setTheme(app.dark ? 'light' : 'dark')}
      >
        <Icon name={app.dark ? 'Sun' : 'Moon'} />
      </button>
      <button
        class={{ notify: unread }}
        aria-label={unread ? 'Notificações · novas atividades' : 'Notificações'}
        onclick={() => {
          app.panel = 'notices';
          app.markSeen();
        }}
      >
        <Icon name="Bell" />
      </button>
    </div>
  </header>
  <main bind:this={main} tabindex="-1" data-page={layout}>
    {#if app.status === 'offline'}
      <div class="notice row" role="status">
        <span class="grow">
          <b>Sem conexão com o computador.</b> Você está vendo a última atualização.
        </span>
        <button class="outline" onclick={() => app.refresh()}>Reconectar</button>
      </div>
    {/if}
    {#if app.status === 'loading'}
      <div class="panel pad" aria-busy="true"><div class="skeleton"></div></div>
    {:else}
      <!-- Another card or conversation is another screen: no dialog or answer crosses over. -->
      {#key page.url.pathname}{@render children()}{/key}
    {/if}
  </main>
  <Panels />
{/if}
