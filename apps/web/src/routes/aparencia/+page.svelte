<script lang="ts">
  import { app, type Theme } from '#lib/app.svelte.ts';

  const themes: [Theme, string][] = [
    ['light', 'Claro'],
    ['dark', 'Escuro'],
    ['system', 'Igual ao do aparelho'],
  ];
</script>

<div class="title"><h1>Aparência</h1></div>
<div class="panel pad">
  <h3 aria-level="2">Tema</h3>
  {#each themes as [theme, label] (theme)}
    <label class="line">
      <input
        class="check"
        type="radio"
        name="theme"
        checked={app.theme === theme}
        onchange={() => app.setTheme(theme)}
      />{label}
    </label>
  {/each}
</div>
