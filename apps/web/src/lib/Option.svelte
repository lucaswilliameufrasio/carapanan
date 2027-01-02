<script lang="ts">
  import Icon, { type IconName } from './Icon.svelte';

  let { icon, label, onclick }: { icon: IconName; label: string; onclick: () => void } = $props();
</script>

<button type="button" class={['option', icon === 'Check' && 'chosen']} {onclick}>
  <Icon name={icon} />{label}
</button>
