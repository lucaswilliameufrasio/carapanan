<script lang="ts">
  import { blocks, type Inline } from './markdown.ts';

  /** `level` is where the text sits below the headings of the screen. */
  let { text, level = 3 }: { text: string; level?: number } = $props();
  const parts = $derived(blocks(text));
</script>

{#snippet line(content: Inline[])}
  {#each content as part, index (index)}
    {#if part.type === 'code'}<code>{part.text}</code>
    {:else if part.type === 'bold'}<b>{part.text}</b>
    {:else if part.type === 'italic'}<em>{part.text}</em>
    {:else if part.type === 'link'}
      <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- outside the app -->
      <a href={part.href} target="_blank" rel="noreferrer">
        {part.text}
      </a>
    {:else}{part.text}{/if}
  {/each}
{/snippet}

<div class="prose">
  {#each parts as block, index (index)}
    {#if block.type === 'heading'}
      <h4 aria-level={level}>{@render line(block.text)}</h4>
    {:else if block.type === 'quote'}
      <blockquote>{@render line(block.text)}</blockquote>
    {:else if block.type === 'code'}
      <pre>{block.text}</pre>
    {:else if block.type === 'rule'}
      <hr />
    {:else if block.type === 'list'}
      <svelte:element
        this={block.ordered ? 'ol' : 'ul'}
        start={block.ordered ? block.start : undefined}
      >
        {#each block.items as item, place (place)}
          <li style:margin-left="{item.depth * 18}px">{@render line(item.text)}</li>
        {/each}
      </svelte:element>
    {:else if block.type === 'table'}
      <div class="scroll">
        <table>
          <thead>
            <tr>
              {#each block.head as cell, place (place)}<th>{@render line(cell)}</th>{/each}
            </tr>
          </thead>
          <tbody>
            {#each block.rows as row, place (place)}
              <tr>
                {#each row as cell, column (column)}<td>{@render line(cell)}</td>{/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <p>{@render line(block.text)}</p>
    {/if}
  {/each}
</div>
