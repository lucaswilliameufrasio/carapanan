<script lang="ts">
  let { label }: { label: [string, number] } = $props();
</script>

<span class={['status', `s${label[1]}`]}>{label[0]}</span>
