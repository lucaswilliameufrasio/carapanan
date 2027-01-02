<script lang="ts">
  let { text }: { text: string } = $props();
  const LIMIT = 1500;
  let all = $state(false);
  const lines = $derived(text.split('\n'));
  const shown = $derived(all ? lines : lines.slice(0, LIMIT));

  function tone(line: string): string {
    if (/^[+](?![+][+])/.test(line)) {
      return 'diff s0';
    }
    return /^[-−](?![-][-])/.test(line) ? 'diff minus' : '';
  }
</script>

<pre class="block">{#each shown as line, index (index)}{#if tone(line)}<span class={tone(line)}
        >{line}</span
      >{:else}{line + '\n'}{/if}{/each}</pre>
{#if shown.length < lines.length}
  <button type="button" class="outline" onclick={() => (all = true)}>
    Mostrar as {lines.length} linhas
  </button>
{/if}
