<script lang="ts">
  import { post } from './api.ts';
  import { app, type AgentDocument } from './app.svelte.ts';
  import { agentId, agentStages, STAGES } from './words.ts';

  let {
    agent,
    done,
    changed = $bindable(false),
  }: {
    /** None creates one. */
    agent: AgentDocument | null;
    done: () => void;
    /** There is something typed that closing would lose. */
    changed?: boolean;
  } = $props();

  // The form starts from the document and then belongs to who is typing.
  // svelte-ignore state_referenced_locally
  const first = {
    name: agent?.name ?? '',
    stage: agent?.stage ?? 'test',
    model: agent?.model ?? '',
    when: agent?.when ?? '',
    instructions: agent?.instructions ?? '',
  };
  let form = $state({ ...first });
  let busy = $state(false);
  let removing = $state(false);
  const id = $derived(agent?.id ?? agentId(form.name));
  const stages = $derived(agentStages(app.data.agents, agent?.id));
  const reviews = $derived(form.stage === 'review');
  /** Who plans and who writes are in every card. */
  const judges = $derived(reviews || form.stage === 'test');
  const claude = $derived(reviews && /claude|anthropic/i.test(form.model));

  $effect(() => {
    changed = JSON.stringify(form) !== JSON.stringify(first);
  });

  async function send(path: string, body: unknown) {
    busy = true;
    if (await app.act(() => post(path, body))) {
      done();
    }
    busy = false;
  }

  function save(event: SubmitEvent) {
    event.preventDefault();
    void send(`agents/${id}`, {
      ...form,
      // The document keeps it in one line.
      when: judges ? form.when.replace(/\s+/g, ' ') : null,
      seen: agent?.document ?? null,
    });
  }
</script>

<form onsubmit={save}>
  <label>
    Nome<input bind:value={form.name} maxlength="60" autocomplete="off" required />
  </label>
  {#if !agent && id}<p>O documento será <code>{id}.md</code>.</p>{/if}
  <label>
    Etapa<select bind:value={form.stage} disabled={stages.length === 1}>
      {#each stages as stage (stage)}<option value={stage}>{STAGES[stage]}</option>{/each}
    </select>
  </label>
  {#if stages.length === 1}
    <p>O time precisa de exatamente um agente em {STAGES.build}, então ele não muda de etapa.</p>
  {/if}
  <label>
    Modelo<input
      bind:value={form.model}
      placeholder={reviews ? 'provedor/modelo' : 'Padrão do Claude Code'}
      autocapitalize="off"
      autocomplete="off"
      spellcheck="false"
      required={reviews}
    />
  </label>
  {#if reviews}
    <p class={{ error: claude }}>
      Quem revisa roda no OpenCode e precisa ser de outra família que não a Claude.
    </p>
  {/if}
  {#if judges}
    <label>
      Quando chamar<textarea bind:value={form.when} placeholder="Em todo card"></textarea>
    </label>
    <p>
      {form.when.trim()
        ? `${app.ofStage('lead')?.name ?? 'A líder técnica'} lê isto e decide em cada card.`
        : 'Vazio, participa de todo card.'}
    </p>
  {/if}
  <label>
    Instruções<textarea class="document" bind:value={form.instructions} required></textarea>
  </label>
  <p>Vale para os próximos cards e conversas. As permissões não mudam por aqui.</p>
  {#if app.message}<p class="error" role="alert">{app.message}</p>{/if}
  {#if removing}
    <p>O documento fica guardado no computador como <code>{id}.removed</code>.</p>
  {/if}
  <div class="actions">
    <button class="primary" disabled={busy || claude || !id || !changed}>
      {agent ? 'Salvar' : 'Criar agente'}
    </button>
    {#if agent && agent.stage !== 'build'}
      {#if removing}
        <button
          type="button"
          class="outline"
          disabled={busy}
          onclick={() => send(`agents/${agent.id}/remove`, { seen: agent.document })}
        >
          Tirar {agent.name} do time
        </button>
        <button type="button" class="outline" onclick={() => (removing = false)}>Manter</button>
      {:else}
        <button type="button" class="outline" onclick={() => (removing = true)}>Remover…</button>
      {/if}
    {/if}
  </div>
</form>
