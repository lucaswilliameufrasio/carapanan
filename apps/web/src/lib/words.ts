/** Everything the server names in English and the operator reads in Portuguese. */
import type { Engine, Mode, TalkState } from './talk.ts';

export type CardState =
  | 'proposed'
  | 'ready'
  | 'running'
  | 'publishing'
  | 'verified'
  | 'needs_operator'
  | 'delivered'
  | 'cancelled';

/** A label and the tone of the design: 0 green, 1 amber, 2 violet, 3 grey. */
type Label = [string, 0 | 1 | 2 | 3];

export const CARD_STATES: Record<CardState, Label> = {
  proposed: ['Proposto', 2],
  ready: ['Pronto', 3],
  running: ['Em andamento', 0],
  publishing: ['Publicando', 0],
  needs_operator: ['Precisa de você', 1],
  verified: ['Verificado', 2],
  delivered: ['Entregue', 0],
  cancelled: ['Cancelado', 3],
};

export const TALK_STATES: Record<TalkState, Label> = {
  waiting: ['Aprovação', 1],
  working: ['Executando', 2],
  paused: ['Pausado', 2],
  ready: ['Disponível', 0],
};

export const MODES: [Mode, string][] = [
  ['plan', 'Planejar'],
  ['ask', 'Perguntar'],
  ['edit', 'Editar'],
];

export const ENGINES: Record<Engine, string> = { claude: 'Claude Code', opencode: 'OpenCode' };

const EFFORTS: Record<string, string> = {
  low: 'Baixo',
  medium: 'Médio',
  high: 'Alto',
  xhigh: 'Muito alto',
  max: 'Máximo',
  persistent: 'Persistente',
  default: 'Padrão',
};
export const effortName = (effort: string) => EFFORTS[effort] ?? effort;

/** OpenCode names a model as `Provider / Model`, and offers hundreds of them. */
export function modelGroups<M extends { name: string }>(models: M[]): [string, M[]][] {
  const groups = new Map<string, M[]>();
  for (const model of models) {
    const cut = model.name.indexOf(' / ');
    const provider = cut < 0 ? '' : model.name.slice(0, cut);
    const shown = cut < 0 ? model : { ...model, name: model.name.slice(cut + 3) };
    groups.set(provider, [...(groups.get(provider) ?? []), shown]);
  }
  return [...groups];
}

export const STAGES: Record<string, string> = {
  intake: 'Produto',
  research: 'Pesquisa',
  lead: 'Líder técnica',
  build: 'Desenvolvimento',
  review: 'Revisão de código',
  test: 'Testes',
  announce: 'Comunicação',
};

/** Who a text about the deliveries is for. */
export const AUDIENCES = {
  team: 'Resumo para o time',
  technical: 'Changelog técnico',
  customers: 'Novidades para clientes',
};

export const SPANS: [number, string][] = [
  [1, 'Último dia'],
  [7, 'Últimos 7 dias'],
  [30, 'Últimos 30 dias'],
  [90, 'Últimos 3 meses'],
  [365, 'Último ano'],
];

/** The stages an agent can have: one writes the code, and at most one leads. */
export function agentStages(team: { id: string; stage: string }[], id?: string): string[] {
  if (team.some((one) => one.id === id && one.stage === 'build')) {
    return ['build'];
  }
  const led = team.some((one) => one.id !== id && one.stage === 'lead');
  return Object.keys(STAGES).filter((stage) => stage !== 'build' && !(led && stage === 'lead'));
}

/** The file name of a new agent, such as `vaga-lume` for Vaga-lume. */
export const agentId = (name: string) =>
  plain(name)
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-|-$/g, '');

const TOOLS: Record<string, string> = {
  Read: 'Ler',
  Write: 'Criar',
  Edit: 'Editar',
  MultiEdit: 'Editar',
  Bash: 'Executar',
  Grep: 'Buscar',
  Glob: 'Buscar',
  WebSearch: 'Pesquisar',
  WebFetch: 'Abrir página',
  Task: 'Delegar',
  Agent: 'Delegar',
};
export const toolName = (tool: string) => TOOLS[tool] ?? tool;

/** What happened to a card, and which stage of the team did it. None is the operator. */
export const EVENTS: Record<string, { text: string; stage: string | null }> = {
  proposed: { text: 'propôs', stage: 'intake' },
  ready: { text: 'aprovou', stage: null },
  running: { text: 'começou', stage: 'lead' },
  lead: { text: 'planejou', stage: 'lead' },
  review: { text: 'revisou', stage: 'review' },
  test: { text: 'testou', stage: 'test' },
  verified: { text: 'verificou', stage: 'test' },
  needs_operator: { text: 'precisa de você em', stage: 'lead' },
  delivered: { text: 'entregou', stage: null },
  live: { text: 'marcou como no ar', stage: null },
  not_live: { text: 'tirou do ar', stage: null },
  commented: { text: 'comentou no tracker', stage: null },
  cancelled: { text: 'cancelou', stage: null },
};

export function ago(at: number, now = Date.now()): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) {
    return 'agora';
  }
  if (minutes < 60) {
    return `${minutes} min`;
  }
  if (minutes < 24 * 60) {
    return `${Math.floor(minutes / 60)} h`;
  }
  const days = Math.floor(minutes / (24 * 60));
  return days < 30 ? `${days} d` : new Date(at).toLocaleDateString('pt-BR');
}

export const folderName = (path: string) => path.split('/').filter(Boolean).at(-1) ?? path;

/** Compare what a person typed without caring about case or accents. */
export const plain = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** A check as its last command and its exit code. */
export function check(detail: string): { command: string; passed: boolean } {
  const cut = detail.lastIndexOf(': exit ');
  const command = (cut < 0 ? detail : detail.slice(0, cut)).replace(/^export [^;]+;\s*/, '');
  return { command, passed: cut >= 0 && detail.slice(cut + 7).trim() === '0' };
}
