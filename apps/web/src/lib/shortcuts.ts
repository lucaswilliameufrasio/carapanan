import type { Talk } from './talk.ts';
import { plain } from './words.ts';

/** What the page itself does. Any other command goes to Claude Code. */
export const OWN = [
  ['mudancas', 'Ver arquivos alterados'],
  ['fila', 'Gerenciar mensagens'],
  ['pausar', 'Parar e segurar a fila'],
  ['retomar', 'Continuar com a fila'],
  ['opcoes', 'Modo, modelo e esforço'],
  ['planejar', 'Modo Planejar'],
  ['perguntar', 'Modo Perguntar'],
  ['editar', 'Modo Editar'],
  ['card', 'Propor cards desta conversa'],
  ['nova', 'Nova sessão'],
] as const;

export type OwnName = (typeof OWN)[number][0];
export type Shortcut = { name: string; text: string; own: OwnName | null };

/** The commands that match a draft, or null when it is not choosing one. */
export function shortcuts(draft: string, commands: Talk['commands']): Shortcut[] | null {
  if (!draft.startsWith('/') || /\s/.test(draft)) {
    return null;
  }
  const wanted = plain(draft.slice(1));
  const all: Shortcut[] = [
    ...OWN.map(([name, text]) => ({ name, text, own: name })),
    ...commands
      .filter((command) => !OWN.some(([name]) => name === command.name))
      .map((command) => ({ name: command.name, text: command.description, own: null })),
  ];
  const starts = all.filter((one) => plain(one.name).startsWith(wanted));
  const others = all.filter(
    (one) => !starts.includes(one) && plain(`${one.name} ${one.text}`).includes(wanted),
  );
  return [...starts, ...others].slice(0, 40);
}
