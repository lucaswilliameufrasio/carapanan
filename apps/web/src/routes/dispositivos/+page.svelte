<script lang="ts">
  import { post } from '#lib/api.ts';
  import { app, type Device } from '#lib/app.svelte.ts';
  import Badge from '#lib/Badge.svelte';
  import Icon from '#lib/Icon.svelte';
  import Modal from '#lib/Modal.svelte';
  import { ago } from '#lib/words.ts';

  let link = $state('');
  let copied = $state(false);
  let revoking = $state<Device | null>(null);
  const ACTIVE_MS = 3 * 60 * 1000;

  async function pair() {
    copied = false;
    await app.act(async () => {
      link = (await post<{ link: string }>('devices/link')).link;
    });
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(link);
      copied = true;
    } catch {
      // Outside https the browser refuses, and the link stays selectable.
    }
  }
</script>

<div class="title">
  <h1>Dispositivos<span class="count">{app.data.devices.length}</span></h1>
  <div class="actions">
    <button class="primary" onclick={pair}><Icon name="Plus" />Parear dispositivo</button>
  </div>
</div>
{#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
<div class="panel">
  {#each app.data.devices as device (device.id)}
    {@const here = device.id === app.data.device}
    {@const active = here || Date.now() - device.seen_at_ms < ACTIVE_MS}
    <div class="log deviceRow">
      <Icon name="Monitor" />
      <span class="grow">
        <b>{device.name}</b>
        <small>
          {here
            ? 'Este aparelho'
            : active
              ? 'Ativo agora'
              : `Último acesso: ${ago(device.seen_at_ms)}`} · pareado em {new Date(
            device.paired_at_ms,
          ).toLocaleDateString('pt-BR')}
        </small>
      </span>
      <Badge label={active ? ['Conectado', 0] : ['Offline', 3]} />
      <button class="outline" onclick={() => (revoking = device)}>Revogar</button>
    </div>
  {/each}
</div>
<div class="row section"><h2>Acesso remoto</h2></div>
<div class="panel pad">
  <p>
    Um aparelho pareado lê as sessões, conversa com os agentes e responde às aprovações. Revogue os
    que você não usa mais.
  </p>
</div>

{#if link}
  <Modal title="Parear dispositivo" close={() => (link = '')}>
    <p>Abra este link no outro aparelho em até dez minutos. Ele funciona uma vez.</p>
    <div class="block">{link}</div>
    <p>Quem abrir o link ganha o mesmo acesso que você. Não o envie a outra pessoa.</p>
    <button class="primary" onclick={copy}>{copied ? 'Copiado' : 'Copiar link'}</button>
  </Modal>
{/if}
{#if revoking}
  {@const device = revoking}
  <Modal title="Revogar acesso?" close={() => (revoking = null)}>
    <p>
      {device.id === app.data.device
        ? 'Este é o aparelho que você está usando. Ele perde o acesso agora.'
        : `${device.name} perde o acesso agora.`} Para voltar, será preciso parear de novo.
    </p>
    <button
      class="primary"
      onclick={async () => {
        await app.act(() => post(`devices/${device.id}/revoke`));
        revoking = null;
      }}
    >
      Revogar acesso
    </button>
  </Modal>
{/if}
