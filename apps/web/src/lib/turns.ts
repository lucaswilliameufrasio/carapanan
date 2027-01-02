import type { Entry } from './talk.ts';

export type Turn =
  | { type: 'user'; key: number; text: string }
  | { type: 'agent'; key: number; parts: Exclude<Entry, { type: 'user' }>[] };

/** What the agent said and did in a row is one turn. */
export function turns(entries: Entry[]): Turn[] {
  const result: Turn[] = [];
  for (const entry of entries) {
    const last = result.at(-1);
    if (entry.type === 'user') {
      result.push({ type: 'user', key: entry.index, text: entry.text });
    } else if (last?.type === 'agent') {
      last.parts.push(entry);
    } else {
      result.push({ type: 'agent', key: entry.index, parts: [entry] });
    }
  }
  return result;
}
