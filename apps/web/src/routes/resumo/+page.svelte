<script lang="ts">
  import { app } from '#lib/app.svelte.ts';
  import CardRow from '#lib/CardRow.svelte';
  import News from '#lib/News.svelte';
  import { bars, PERIODS } from '#lib/summary.ts';

  const RANGES = ['Últimos 7 dias', 'Últimas 4 semanas', 'Últimos 12 meses'];
  let period = $state(0);
  let chosen = $state(-1);
  const data = $derived(bars(app.cards, period));
  const changes = $derived(data.reduce((sum, bar) => sum + bar.changes, 0));
  const fixes = $derived(data.reduce((sum, bar) => sum + bar.fixes, 0));
  const highest = $derived(Math.max(1, ...data.map((bar) => bar.changes + bar.fixes)));
  const delivered = $derived(app.cards.filter((card) => card.state === 'delivered').slice(0, 20));
  const say = (label: string, more: number, fixed: number) =>
    `${label}: ${more} ${more === 1 ? 'melhoria' : 'melhorias'}, ${fixed} ${fixed === 1 ? 'correção' : 'correções'}`;
</script>

<div class="title"><h1>Resumo</h1></div>
<div class="tabs three">
  {#each PERIODS as label, index (label)}
    <button
      class={{ active: period === index }}
      aria-pressed={period === index}
      onclick={() => {
        period = index;
        chosen = -1;
      }}
    >
      {label}
    </button>
  {/each}
</div>
<div class="panel pad">
  <div class="row wrap">
    <div>
      <div class="muted">Cards entregues · {RANGES[period]}</div>
      <div class="metric">{changes + fixes}</div>
    </div>
    <div class="flex wrap">
      <span><i class="key"></i>{changes} melhorias</span>
      <span><i class="key alt"></i>{fixes} correções</span>
    </div>
  </div>
  <div class="chart">
    {#each data as bar, index (index)}
      {@const total = bar.changes + bar.fixes}
      <button
        aria-pressed={chosen === index}
        aria-label={say(bar.label, bar.changes, bar.fixes)}
        onclick={() => (chosen = index)}
      >
        <b>{total}</b><span class="bar" style="--fraction:{total / highest}">
          <i style="height:{(100 * bar.changes) / (total || 1)}%"></i><i
            style="height:{(100 * bar.fixes) / (total || 1)}%"
          ></i>
        </span><small>{bar.label}</small>
      </button>
    {/each}
  </div>
  <div class="chartNote" role="status">
    {#if data[chosen]}{say(data[chosen].label, data[chosen].changes, data[chosen].fixes)}
    {:else}Selecione uma barra para ver os detalhes.{/if}
  </div>
</div>
<News />
<div class="row section"><h2>Entregas recentes</h2></div>
<div class="panel">
  {#each delivered as card (card.id)}<CardRow {card} />{:else}
    <div class="empty">Nenhuma entrega ainda</div>
  {/each}
</div>
