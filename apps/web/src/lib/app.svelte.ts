import { goto } from '$app/navigation';
import { Failure, get, post } from './api.ts';
import type { Engine, Talk, TalkState } from './talk.ts';
import { type CardState, ENGINES, folderName } from './words.ts';

export type Card = {
  id: number;
  title: string;
  state: CardState;
  note: string | null;
  project: string;
  source: string;
  attempts: number;
  pull_request: string | null;
  can_talk: boolean;
  /** When the operator said it reached production. */
  live_at_ms: number | null;
  updated_at_ms: number;
};
/** The tracker issue a card came from. */
export type IssueOrigin = {
  key: string;
  tracker: string;
  /** None before the delivery. */
  comment: {
    text: string;
    sent_at_ms: number | null;
    /** It left and nobody knows if it arrived. */
    unknown: boolean;
  } | null;
};
/** A text about what was delivered. */
export type News = {
  /** When it was written. */
  id: number;
  audience: 'technical' | 'team' | 'customers';
  project: string | null;
  days: number;
  cards: number[];
  /** Left out, because something in them looks like a credential. */
  withheld: number[];
};
export type Agent = {
  id: string;
  name: string;
  stage: string;
  model: string | null;
  /** The kind of card that needs it. None works on every card. */
  when: string | null;
};
/** An agent with what its document says. */
export type AgentDocument = Agent & { instructions: string; document: string };
export type CardEvent = { card: number; at_ms: number; kind: string; detail: string };
export type Device = { id: number; name: string; paired_at_ms: number; seen_at_ms: number };
export type Asked = {
  id: number;
  project: string;
  text: string;
  /** It asked if an idea is worth building, and not for cards. */
  research: boolean;
  answer: string | null;
  failed: boolean;
};
export type OpenTalk = {
  id: number;
  session: string | null;
  title: string | null;
  workspace: string;
  agent: string | null;
  engine: Engine;
  card: number | null;
  state: TalkState;
  queued: number;
  model: string;
};
export type SavedTalk = {
  session: string;
  title: string;
  workspace: string;
  agent: string | null;
  engine: Engine;
  updated_at_ms: number;
};
export type Overview = {
  talks: OpenTalk[];
  saved: SavedTalk[];
  requests: Asked[];
  news: News[];
  writing: { busy: boolean; error: string | null };
  cards: Card[];
  agents: Agent[];
  projects: string[];
  events: CardEvent[];
  devices: Device[];
  device: number;
  /** What the connected work tracker is called. */
  tracker: string | null;
};
export type Wanted = {
  workspace?: string;
  agent?: string | null;
  engine?: Engine;
  session?: string;
  card?: number;
  trust?: boolean;
};
export type Theme = 'light' | 'dark' | 'system';

const EMPTY: Overview = {
  talks: [],
  saved: [],
  requests: [],
  news: [],
  writing: { busy: false, error: null },
  cards: [],
  agents: [],
  projects: [],
  events: [],
  devices: [],
  device: 0,
  tracker: null,
};

function remembered(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function remember(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Private windows may refuse it; the choice then lasts until the page closes.
  }
}

/** What every screen shares. */
class App {
  data = $state<Overview>(EMPTY);
  status = $state<'loading' | 'ready' | 'offline' | 'unpaired'>('loading');
  /** Folder of the project the operator is looking at, or every one. */
  project = $state('');
  panel = $state<
    'more' | 'search' | 'notices' | 'projects' | 'session' | 'request' | 'tracker' | null
  >(null);
  /** The agent a new conversation starts with. */
  sessionAgent = $state<string | null>(null);
  /** A folder whose instructions and hooks the operator has not judged yet. */
  trust = $state<{ folder: string; wanted: Wanted } | null>(null);
  message = $state('');
  theme = $state<Theme>('system');
  dark = $state(false);
  /** Messages not sent yet, by conversation. Never written to disk. */
  drafts = $state<Record<number, string>>({});
  /** Latest event the operator has seen. */
  seen = $state(0);

  start() {
    const theme = remembered('carapana-theme');
    this.theme = theme === 'light' || theme === 'dark' ? theme : 'system';
    this.seen = Number(remembered('carapana-seen') ?? 0);
    this.paint();
  }

  paint() {
    const system = matchMedia('(prefers-color-scheme: dark)').matches;
    this.dark = this.theme === 'dark' || (this.theme === 'system' && system);
    document.body.classList.toggle('dark', this.dark);
  }

  setTheme(theme: Theme) {
    this.theme = theme;
    remember('carapana-theme', theme);
    this.paint();
  }

  markSeen() {
    this.seen = this.data.events[0]?.at_ms ?? 0;
    remember('carapana-seen', String(this.seen));
  }

  async refresh() {
    try {
      this.data = await get<Overview>('overview');
      this.status = 'ready';
    } catch (error) {
      // What was already on the screen stays there.
      const code = error instanceof Failure ? error.code : 'internal';
      this.status = code === 'unpaired' ? 'unpaired' : 'offline';
    }
  }

  /** Do something on the computer and show why when it did not work. */
  async act(work: () => Promise<unknown>): Promise<boolean> {
    this.message = '';
    try {
      await work();
      await this.refresh();
      return true;
    } catch (error) {
      this.message = explain(error);
      if (error instanceof Failure && error.code === 'unpaired') {
        this.status = 'unpaired';
      }
      return false;
    }
  }

  /** Open a conversation, asking about the folder first when needed. */
  async open(wanted: Wanted): Promise<boolean> {
    return this.act(async () => {
      const answer = await post<{ id?: number; needs_trust?: string }>('talks', wanted);
      this.panel = null;
      if (answer.needs_trust) {
        this.trust = { folder: answer.needs_trust, wanted };
      } else {
        this.trust = null;
        await goto(`/sessoes/${answer.id}`);
      }
    });
  }

  agent(id: string | null | undefined): Agent | undefined {
    return this.data.agents.find((agent) => agent.id === id);
  }

  /** The agent, or the program that answers when there is none. */
  agentName(id: string | null | undefined, engine: Engine = 'claude'): string {
    return this.agent(id)?.name ?? ENGINES[engine];
  }

  ofStage(stage: string): Agent | undefined {
    return this.data.agents.find((agent) => agent.stage === stage);
  }

  /** Who did something: a review or a test says the name. */
  author(event: CardEvent, stage: string): Agent | undefined {
    const named = this.data.agents.find((agent) => event.detail.startsWith(`${agent.name}: `));
    return named ?? this.ofStage(stage);
  }

  /** Who has the card now. */
  owner(card: Card): Agent | undefined {
    const events = this.data.events;
    const last = events.find((event) => event.card === card.id)?.kind;
    if (card.state === 'proposed') {
      return this.ofStage('intake');
    }
    if (card.state === 'verified') {
      return this.ofStage('test');
    }
    if (card.state === 'running') {
      const stage = { running: 'lead', base: 'lead', review: 'test', test: 'test' }[last ?? ''];
      return this.ofStage(stage ?? 'build');
    }
    return this.ofStage('build');
  }

  projectOf(talk: { card?: number | null; workspace: string }): string {
    const card = this.data.cards.find((one) => one.id === talk.card);
    return folderName(card?.project ?? talk.workspace);
  }

  here(path: string): boolean {
    return !this.project || path === this.project;
  }

  get cards(): Card[] {
    return this.data.cards.filter((card) => this.here(card.project));
  }

  get talks(): OpenTalk[] {
    return this.data.talks.filter(
      (talk) =>
        this.here(talk.workspace) ||
        this.data.cards.some((card) => card.id === talk.card && this.here(card.project)),
    );
  }

  get decisions(): Card[] {
    const waiting: CardState[] = ['proposed', 'needs_operator', 'verified'];
    return this.cards.filter((card) => waiting.includes(card.state));
  }

  get waitingTalks(): OpenTalk[] {
    return this.talks.filter((talk) => talk.state === 'waiting');
  }
}

export const app = new App();

export function explain(error: unknown): string {
  if (!(error instanceof Failure)) {
    return 'Algo deu errado nesta tela. Recarregue a página.';
  }
  const texts: Record<string, string> = {
    offline: 'Sem conexão com o computador. Confira antes de repetir: o pedido pode ter chegado.',
    unpaired: 'Este aparelho não está mais pareado.',
    not_found: 'Não encontrei o que você pediu. Talvez já tenha sido fechado.',
    gone: 'Isso mudou em outra tela. Confira como está agora.',
  };
  return error.message || texts[error.code] || 'O Carapanã teve um problema no computador.';
}

export type { Talk };
