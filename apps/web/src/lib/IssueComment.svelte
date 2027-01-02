<script lang="ts">
  import { untrack } from 'svelte';
  import { post } from './api.ts';
  import { app, type IssueOrigin } from './app.svelte.ts';
  import Markdown from './Markdown.svelte';

  /** `changed` reads the card again: the comment may have left even when it failed. */
  let { card, issue, changed }: { card: number; issue: IssueOrigin; changed: () => void } =
    $props();
  // A refresh of the card must not undo what the person wrote.
  let text = $state(untrack(() => issue.comment?.text ?? ''));
  let busy = $state(false);
  const comment = $derived(issue.comment);

  async function send(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    await app.act(() => post(`cards/${card}/comment`, { text }));
    changed();
    busy = false;
  }
</script>

{#if comment}
  <div class="panel pad">
    <h3 aria-level="2">Comentário em {issue.key}</h3>
    {#if comment.sent_at_ms}
      <Markdown text={comment.text} />
      <p class="meta">
        Publicado no {issue.tracker} em {new Date(comment.sent_at_ms).toLocaleDateString('pt-BR')}
      </p>
    {:else}
      <form onsubmit={send}>
        {#if comment.unknown}
          <p>
            O {issue.tracker} não confirmou este comentário. Tente de novo: ele não sai duas vezes.
          </p>
        {:else}
          <p>O time vai ver este texto no {issue.tracker}, com o seu nome. Mude o que quiser.</p>
        {/if}
        <label>
          Texto<textarea rows="10" bind:value={text} readonly={comment.unknown} required></textarea>
        </label>
        <button class="primary" disabled={busy}>
          {comment.unknown ? 'Tentar de novo' : 'Publicar comentário'}
        </button>
      </form>
    {/if}
  </div>
{/if}
