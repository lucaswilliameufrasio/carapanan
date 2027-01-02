<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';

  let { title, close, children }: { title: string; close: () => void; children: Snippet } =
    $props();
  let dialog: HTMLDialogElement;

  $effect(() => {
    dialog.showModal();
    const field = dialog.querySelector<HTMLElement>('input, textarea');
    // A phone would cover half of the dialog with its keyboard.
    const typing = matchMedia('(pointer: fine)').matches || field?.matches('[type=search]');
    const target = (typing && field) || dialog.querySelector('button');
    target?.focus({ preventScroll: true });
    return () => dialog.close();
  });

  function outside(event: MouseEvent) {
    const box = dialog.getBoundingClientRect();
    const inside =
      event.clientX >= box.left &&
      event.clientX <= box.right &&
      event.clientY >= box.top &&
      event.clientY <= box.bottom;
    if (event.target === dialog && !inside) {
      close();
    }
  }
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="modal-title"
  onclick={outside}
  oncancel={(event) => {
    event.preventDefault();
    close();
  }}
>
  <div class="row">
    <h2 id="modal-title">{title}</h2>
    <button type="button" aria-label="Fechar" onclick={close}><Icon name="X" /></button>
  </div>
  {@render children()}
</dialog>
