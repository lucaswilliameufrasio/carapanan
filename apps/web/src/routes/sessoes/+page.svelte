<script lang="ts">
  import { resolve } from '$app/paths';
  import { app } from '#lib/app.svelte.ts';
  import Badge from '#lib/Badge.svelte';
  import Figure from '#lib/Figure.svelte';
  import Icon from '#lib/Icon.svelte';
  import { ago, folderName, TALK_STATES } from '#lib/words.ts';

  const saved = $derived(
    app.data.saved.filter(
      (one) =>
        app.here(one.workspace) && !app.data.talks.some((talk) => talk.session === one.session),
    ),
  );
</script>

<div class="title">
  <h1>Sessões<span class="count">{app.talks.length + saved.length}</span></h1>
  <div class="actions">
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
{#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
<div class="panel sessionList">
  {#each app.talks as talk (talk.id)}
    {@const draft = app.drafts[talk.id]}
    <a class="log button" href={resolve('/sessoes/[id]', { id: String(talk.id) })}>
      <Figure agent={talk.agent} />
      <span class="grow">
        <b>{talk.title ?? 'Conversa nova'}</b>
        <small>
          {app.agentName(talk.agent, talk.engine)} · {app.projectOf(talk)}{talk.model
            ? ` · ${talk.model}`
            : ''}{#if talk.queued}<span class="queueCount">{talk.queued} na fila</span>{/if}
        </small>
        {#if draft}<span class="preview">Rascunho: {draft}</span>{/if}
      </span>
      <Badge label={TALK_STATES[talk.state]} />
      <Icon name="ArrowRight" />
    </a>
  {/each}
  {#each saved as one (one.session)}
    <button class="log" onclick={() => app.open({ session: one.session })}>
      <Figure agent={one.agent} />
      <span class="grow">
        <b>{one.title}</b>
        <small>
          {app.agentName(one.agent, one.engine)} · {folderName(one.workspace)} · {ago(
            one.updated_at_ms,
          )}
        </small>
      </span>
      <Icon name="ArrowRight" />
    </button>
  {/each}
  {#if !app.talks.length && !saved.length}
    <div class="empty">
      <Figure agent="dona-zuzu" big />
      <h3 aria-level="2">Nenhuma sessão</h3>
      <p>Comece uma conversa em um projeto.</p>
    </div>
  {/if}
</div>
