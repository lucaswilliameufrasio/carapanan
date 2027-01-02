<script lang="ts">
  import { resolve } from '$app/paths';
  import { app, type Card } from './app.svelte.ts';
  import Badge from './Badge.svelte';
  import Figure from './Figure.svelte';
  import { ago, CARD_STATES, folderName } from './words.ts';

  let { card }: { card: Card } = $props();
  const owner = $derived(app.owner(card));
</script>

<a class="log card button" href={resolve('/cards/[id]', { id: String(card.id) })}>
  <Figure agent={owner?.id} />
  <span class="grow">
    <b>{card.title}</b>
    <small>
      #{card.id} · {folderName(card.project)} · {owner?.name ?? 'Equipe'} · {ago(
        card.updated_at_ms,
      )}
    </small>
  </span>
  <Badge label={CARD_STATES[card.state]} />
</a>
