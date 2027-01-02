import type { Card } from './app.svelte.ts';

export const PERIODS = ['Semana', 'Mês', 'Ano'] as const;
export type Bar = { label: string; changes: number; fixes: number };

const isFix = (card: Card) => /^fix\b/i.test(card.title);

/** Delivered cards by day, by week or by month, ending today. */
export function bars(cards: Card[], period: number, now = new Date()): Bar[] {
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const spans: { from: Date; to: Date; label: string }[] = [];
  if (period === 2) {
    for (let back = 11; back >= 0; back -= 1) {
      const from = new Date(today.getFullYear(), today.getMonth() - back, 1);
      const to = new Date(today.getFullYear(), today.getMonth() - back + 1, 1);
      const label = from.toLocaleDateString('pt-BR', { month: 'short' }).replace('.', '');
      spans.push({ from, to, label });
    }
  } else {
    const days = period === 0 ? 1 : 7;
    const count = period === 0 ? 7 : 4;
    for (let back = count - 1; back >= 0; back -= 1) {
      const date = (ahead: number) =>
        new Date(today.getFullYear(), today.getMonth(), today.getDate() + 1 - back * days + ahead);
      const from = date(-days);
      const label =
        period === 0
          ? from.toLocaleDateString('pt-BR', { weekday: 'short' }).replace('.', '')
          : from.toLocaleDateString('pt-BR', { day: '2-digit', month: '2-digit' });
      spans.push({ from, to: date(0), label });
    }
  }
  return spans.map(({ from, to, label }) => {
    const inside = cards.filter(
      (card) =>
        card.state === 'delivered' &&
        card.updated_at_ms >= from.getTime() &&
        card.updated_at_ms < to.getTime(),
    );
    const fixes = inside.filter(isFix).length;
    return { label, fixes, changes: inside.length - fixes };
  });
}
