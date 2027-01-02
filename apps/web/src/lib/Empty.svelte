<script lang="ts">
  import type { Snippet } from 'svelte';
  import Figure from './Figure.svelte';

  let { title, text, children }: { title: string; text: string; children?: Snippet } = $props();
</script>

<div class="panel pad">
  <div class="empty">
    <Figure agent="antenor" big />
    <h3 aria-level="2">{title}</h3>
    <p>{text}</p>
    {@render children?.()}
  </div>
</div>
