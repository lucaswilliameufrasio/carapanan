/** What the server says about one conversation. Each message brings only the entries that changed. */
export type Entry = { index: number } & (
  | { type: 'user'; text: string }
  | { type: 'answer'; text: string; open: boolean }
  | {
      type: 'tool';
      name: string;
      detail: string;
      output: string;
      state: 'running' | 'done' | 'failed' | 'stopped';
    }
  | { type: 'notice'; text: string }
);

/** The program that answers. */
export type Engine = 'claude' | 'opencode';
export type TalkState = 'waiting' | 'working' | 'paused' | 'ready';
export type Mode = 'plan' | 'ask' | 'edit';
export type Permission = { id: string; tool: string; detail: string };
export type Queued = { id: number; text: string };

export type Talk = {
  id: number;
  session: string | null;
  title: string | null;
  workspace: string;
  agent: string | null;
  engine: Engine;
  card: number | null;
  state: TalkState;
  entries: Entry[];
  total: number;
  queue: Queued[];
  permissions: Permission[];
  mode: Mode;
  model: string;
  effort: string | null;
  efforts: string[];
  models: { value: string; resolved: string; name: string; efforts: string[] }[];
  commands: { name: string; description: string }[];
  quota: { five_hours: number; seven_days: number } | null;
  proposing: boolean;
};

export type Order =
  | { type: 'send' | 'send_now'; text: string }
  | { type: 'interrupt' | 'pause' | 'resume' | 'propose_cards' }
  | { type: 'answer'; id: string; allow: boolean }
  | { type: 'mode'; mode: Mode }
  | { type: 'model'; model: string }
  | { type: 'effort'; effort: string }
  | { type: 'edit_queued'; id: number; text: string }
  | { type: 'move_queued'; id: number; forward: boolean }
  | { type: 'remove_queued'; id: number };

/** The models and the commands come only when they changed. */
export type News = Omit<Talk, 'models' | 'commands'> & Partial<Pick<Talk, 'models' | 'commands'>>;

/** Join what is on the screen with what changed. The server can also take the last entries back. */
export function merge(shown: Talk | undefined, news: News): Talk {
  const entries = shown?.entries.slice(0, news.total) ?? [];
  for (const entry of news.entries) {
    entries[entry.index] = entry;
  }
  return {
    ...news,
    entries,
    models: news.models ?? shown?.models ?? [],
    commands: news.commands ?? shown?.commands ?? [],
  };
}
