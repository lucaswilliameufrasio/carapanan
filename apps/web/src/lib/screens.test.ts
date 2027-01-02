import { describe, expect, it } from 'vitest';
import type { Card } from './app.svelte.ts';
import { blocks, inline } from './markdown.ts';
import { shortcuts } from './shortcuts.ts';
import { bars } from './summary.ts';
import { agentId, agentStages, check, modelGroups } from './words.ts';

describe('markdown', () => {
  it('keeps what an agent writes as text, never as a page', () => {
    expect(blocks('<img src=x onerror=alert(1)>')).toEqual([
      { type: 'paragraph', text: [{ type: 'text', text: '<img src=x onerror=alert(1)>' }] },
    ]);
  });

  it('only links to web addresses', () => {
    expect(inline('[a](javascript:alert(1))').some((part) => part.type === 'link')).toBe(false);
    expect(inline('veja https://exemplo.com/a.')).toContainEqual({
      type: 'link',
      text: 'https://exemplo.com/a',
      href: 'https://exemplo.com/a',
    });
  });

  it('reads lists, tables and a fence that is still arriving', () => {
    const types = blocks('1. um\n   - dois\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```js\nlet a').map(
      (block) => block.type,
    );
    expect(types).toEqual(['list', 'table', 'code']);
  });

  it('leaves snake_case and multiplication alone', () => {
    expect(inline('2 * 3 * 4 e nome_do_campo')).toHaveLength(1);
  });
});

describe('shortcuts', () => {
  const commands = [{ name: 'compact', description: 'Resume a conversa' }];

  it('offers ours first and then those of the agent', () => {
    const all = shortcuts('/', commands) ?? [];
    expect(all[0]?.own).toBe('mudancas');
    expect(all.at(-1)).toMatchObject({ name: 'compact', own: null });
  });

  it('closes when the message goes on', () => {
    expect(shortcuts('/compact agora', commands)).toBeNull();
    expect(shortcuts('olá', commands)).toBeNull();
  });
});

describe('modelGroups', () => {
  it('splits the provider from the model and leaves a plain name alone', () => {
    const groups = modelGroups([{ name: 'A / Um' }, { name: 'Opus' }, { name: 'A / Dois / x' }]);
    expect(groups).toEqual([
      ['A', [{ name: 'Um' }, { name: 'Dois / x' }]],
      ['', [{ name: 'Opus' }]],
    ]);
  });
});

describe('agents', () => {
  it('names the document after the agent', () => {
    expect(agentId(' Dona Zuzu (2) ')).toBe('dona-zuzu-2');
    expect(agentId('Muriçoca')).toBe('muricoca');
    expect(agentId('!')).toBe('');
  });

  it('offers only the stages that keep the team whole', () => {
    const team = [
      { id: 'a', stage: 'build' },
      { id: 'b', stage: 'lead' },
    ];
    expect(agentStages(team, 'a')).toEqual(['build']);
    expect(agentStages(team, 'b')).toContain('lead');
    expect(agentStages(team)).toEqual(['intake', 'research', 'review', 'test', 'announce']);
  });
});

describe('summary', () => {
  it('counts each delivered card once, in its own day', () => {
    const now = new Date(2026, 2, 10, 15);
    const card = (title: string, day: number, state = 'delivered') =>
      ({ title, state, updated_at_ms: new Date(2026, 2, day, 23, 59).getTime() }) as Card;
    const cards = [
      card('fix: a', 10),
      card('feat: b', 4),
      card('feat: c', 3),
      card('d', 9, 'ready'),
    ];
    const week = bars(cards, 0, now);
    expect(week).toHaveLength(7);
    expect(week[6]).toMatchObject({ fixes: 1, changes: 0 });
    expect(week[0]).toMatchObject({ fixes: 0, changes: 1 });
    const sum = week.reduce((total, bar) => total + bar.changes + bar.fixes, 0);
    expect(sum).toBe(2);
    expect(bars(cards, 2, now)[11]).toMatchObject({ fixes: 1, changes: 2 });
  });
});

it('reads a check by its exit code', () => {
  expect(check('export PATH=x; npm test: exit 0')).toEqual({ command: 'npm test', passed: true });
  expect(check('npm test: exit 10').passed).toBe(false);
});
