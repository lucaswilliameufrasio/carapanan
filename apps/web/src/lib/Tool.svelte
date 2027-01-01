<script lang="ts">
  import Diff from './Diff.svelte';
  import Icon, { type IconName } from './Icon.svelte';
  import type { Entry } from './talk.ts';
  import { toolName } from './words.ts';

  let { tool, folder }: { tool: Extract<Entry, { type: 'tool' }>; folder: string } = $props();
  const STATES = {
    running: ['Em andamento', 's2'],
    done: ['Concluído', 's0'],
    failed: ['Falhou', 'failed'],
    stopped: ['Interrompido', 's1'],
  } as const;
  const ICONS: Record<string, IconName> = {
    Read: 'File',
    Write: 'Edit',
    Edit: 'Edit',
    MultiEdit: 'Edit',
    Bash: 'Terminal',
    Grep: 'Search',
    Glob: 'Search',
    WebSearch: 'Search',
  };
  const first = $derived((tool.detail.split('\n')[0] ?? '').replaceAll(`${folder}/`, ''));
  const rest = $derived(tool.detail.includes('\n') ? tool.detail : '');
</script>

<details class="tool">
  <summary>
    <Icon name={ICONS[tool.name] ?? 'Activity'} />
    <span class="grow">{toolName(tool.name)}{first ? ` · ${first}` : ''}</span>
    <strong class={STATES[tool.state][1]}>{STATES[tool.state][0]}</strong>
    <Icon name="ChevronDown" />
  </summary>
  {#if rest}<Diff text={rest} />{/if}
  {#if tool.output}<Diff text={tool.output} />
  {:else if !rest}<pre>Sem resultado.</pre>{/if}
</details>
