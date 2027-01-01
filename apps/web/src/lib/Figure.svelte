<script lang="ts">
  import { app } from './app.svelte.ts';
  import { figure } from './figure.ts';
  import { draw } from './pixel.ts';

  let {
    agent,
    shape = 'face',
    big = false,
  }: {
    agent: string | null | undefined;
    shape?: 'face' | 'land' | 'row';
    big?: boolean;
  } = $props();
  let canvas: HTMLCanvasElement;

  $effect(() => draw(canvas, figure(agent), shape !== 'land', app.dark));
</script>

<canvas
  bind:this={canvas}
  class={{ land: shape !== 'face', face: shape === 'face', portrait: shape !== 'land', big }}
  aria-hidden="true"
></canvas>
