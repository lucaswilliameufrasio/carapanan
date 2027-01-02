import type { Page } from '@playwright/test';

/** Stands in for `carapanan web serve`, whose own tests are in Rust. */
export type Computer = {
  sent: { path: string; body: unknown }[];
  overview: Record<string, unknown>;
  talk: Record<string, unknown>;
  failure: { status: number; body: unknown } | 'offline' | null;
  /** Show the conversation as it is now. */
  show: () => Promise<void>;
  drop: () => Promise<void>;
};

const HOUR = 3_600_000;
export const card = (id: number, state: string, more = {}) => ({
  id,
  state,
  title: `feat: entrega ${id}`,
  note: null,
  project: '/casa/loja',
  source: 'local',
  attempts: 0,
  pull_request: null,
  can_talk: false,
  live_at_ms: null,
  updated_at_ms: Date.now() - HOUR,
  ...more,
});

export async function computer(page: Page): Promise<Computer> {
  const cards = [
    card(3, 'proposed'),
    card(2, 'needs_operator', { note: 'O limite é 10 ou 15 minutos?' }),
    card(1, 'delivered'),
  ];
  const fake: Computer = {
    sent: [],
    failure: null,
    overview: {
      talks: [
        {
          id: 7,
          session: 's',
          title: 'Carrinho',
          workspace: '/casa/loja',
          agent: 'mutuca',
          engine: 'claude',
          card: null,
          state: 'ready',
          queued: 0,
          model: 'modelo',
        },
      ],
      saved: [],
      requests: [],
      news: [],
      writing: { busy: false, error: null },
      cards,
      agents: [
        { id: 'dona-zuzu', name: 'Dona Zuzu', stage: 'intake', model: null, when: null },
        { id: 'pium', name: 'Pium', stage: 'research', model: null, when: null },
        { id: 'mutuca', name: 'Mutuca', stage: 'build', model: null, when: null },
        { id: 'zumbido', name: 'Zumbido', stage: 'announce', model: null, when: null },
      ],
      projects: ['/casa/loja'],
      events: [{ card: 1, at_ms: Date.now() - HOUR, kind: 'delivered', detail: '' }],
      devices: [{ id: 1, name: 'Meu Linux', paired_at_ms: 1, seen_at_ms: Date.now() }],
      device: 1,
      tracker: null,
    },
    talk: {
      id: 7,
      session: 's',
      title: 'Carrinho',
      workspace: '/casa/loja',
      agent: 'mutuca',
      engine: 'claude',
      card: null,
      state: 'ready',
      entries: Array.from({ length: 30 }, (_, index) =>
        index % 2
          ? { index, type: 'answer', text: `Resposta **${index}**`, open: false }
          : { index, type: 'user', text: `Pedido ${index}` },
      ),
      total: 30,
      queue: [],
      permissions: [],
      mode: 'ask',
      model: 'modelo',
      effort: null,
      efforts: ['low', 'high'],
      models: [{ value: 'modelo', resolved: 'modelo', name: 'Modelo', efforts: [] }],
      commands: [{ name: 'compact', description: 'Resume a conversa' }],
      quota: { five_hours: 4, seven_days: 19 },
      proposing: false,
    },
    show: async () => {
      await page.locator('#stream').waitFor();
      await page.evaluate((talk) => {
        const open = (window as unknown as { streams: EventSource[] }).streams.at(-1);
        open?.onmessage?.(new MessageEvent('message', { data: JSON.stringify(talk) }));
      }, fake.talk);
    },
    drop: () =>
      page.evaluate(() => {
        const open = (window as unknown as { streams: EventSource[] }).streams.at(-1);
        open?.onerror?.(new Event('error'));
      }),
  };

  await page.addInitScript((first) => {
    const streams: unknown[] = [];
    Object.assign(window, {
      streams,
      EventSource: class {
        onopen?: () => void;
        onmessage?: (event: MessageEvent) => void;
        constructor() {
          streams.push(this);
          setTimeout(() => {
            this.onopen?.();
            this.onmessage?.(new MessageEvent('message', { data: first }));
          });
        }
        close() {}
      },
    });
  }, JSON.stringify(fake.talk));

  await page.route('**/api/**', async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace('/api/', '');
    if (fake.failure === 'offline') {
      return route.abort();
    }
    if (fake.failure) {
      return route.fulfill({ status: fake.failure.status, json: fake.failure.body });
    }
    if (request.method() === 'POST') {
      fake.sent.push({ path, body: request.postDataJSON() });
      const made = { talks: { id: 7 }, 'tracker/cards': { id: 3 } }[path];
      return route.fulfill({ json: made ?? {} });
    }
    if (path === 'tracker/projects') {
      return route.fulfill({ json: { projects: [{ id: 'p1', key: 'LOJA', name: 'Loja' }] } });
    }
    if (path === 'tracker/issues') {
      const issue = { number: 12, key: 'LOJA-12', title: 'Salvar o carrinho', card: null };
      const other = { number: 9, key: 'LOJA-9', title: 'Carrinho vazio', card: 'delivered' };
      return route.fulfill({ json: { issues: [issue, other] } });
    }
    if (path.startsWith('news/')) {
      const [news] = fake.overview.news as object[];
      return route.fulfill({ json: { ...news, text: '## Novo\n\n- Pix no carrinho' } });
    }
    const id = Number(/^cards\/(\d+)$/.exec(path)?.[1]);
    if (id) {
      const found = (fake.overview.cards as { id: number }[]).find((one) => one.id === id);
      return route.fulfill({
        json: {
          request: 'Pedido <b>completo</b>',
          checks: ['npm test'],
          commit: null,
          events: [],
          plan: null,
          report: null,
          feedback: null,
          issue: null,
          files: [],
          ...found,
        },
      });
    }
    const agent = (fake.overview.agents as { id: string }[]).find(
      (one) => path === `agents/${one.id}`,
    );
    if (agent) {
      return route.fulfill({ json: { ...agent, instructions: 'Faça bem.', document: 'visto' } });
    }
    return route.fulfill({ json: path === 'overview' ? fake.overview : { text: '' } });
  });
  return fake;
}
