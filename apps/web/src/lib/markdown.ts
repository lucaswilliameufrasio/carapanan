/** The Markdown agents write, as data. The screens never turn their text into HTML. */
export type Inline =
  | { type: 'text' | 'code' | 'bold' | 'italic'; text: string }
  | { type: 'link'; text: string; href: string };

export type Block =
  | { type: 'heading' | 'paragraph' | 'quote'; text: Inline[] }
  | { type: 'code'; text: string }
  | { type: 'list'; ordered: boolean; start: number; items: { text: Inline[]; depth: number }[] }
  | { type: 'table'; head: Inline[][]; rows: Inline[][][] }
  | { type: 'rule' };

const INLINE =
  /(`+)(.+?)\1|\*\*(.+?)\*\*|\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)|(?<![\w*])\*([^*\s][^*\n]*)\*(?![\w*])|(https?:\/\/[^\s<>)`]+[^\s<>)`.,;:!?'"])/g;

export function inline(text: string): Inline[] {
  const parts: Inline[] = [];
  let end = 0;
  for (const match of text.matchAll(INLINE)) {
    if (match.index > end) {
      parts.push({ type: 'text', text: text.slice(end, match.index) });
    }
    const [all, , code, bold, label, href, italic, address] = match;
    if (code !== undefined) {
      parts.push({ type: 'code', text: code });
    } else if (bold !== undefined) {
      parts.push({ type: 'bold', text: bold.replaceAll('`', '') });
    } else if (label !== undefined && href !== undefined) {
      parts.push({ type: 'link', text: label, href });
    } else if (italic !== undefined) {
      parts.push({ type: 'italic', text: italic });
    } else if (address !== undefined) {
      parts.push({ type: 'link', text: address, href: address });
    }
    end = match.index + all.length;
  }
  if (end < text.length) {
    parts.push({ type: 'text', text: text.slice(end) });
  }
  return parts;
}

const LIST = /^(\s*)(?:[-*+]|(\d{1,9})[.)])\s+(.*)$/;
const SEPARATOR = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

function cells(line: string): Inline[][] {
  return line
    .trim()
    .replace(/^\||\|$/g, '')
    .split(/(?<!\\)\|/)
    .map((cell) => inline(cell.trim().replaceAll('\\|', '|')));
}

export function blocks(source: string): Block[] {
  const lines = source.replaceAll('\r', '').split('\n');
  const result: Block[] = [];
  let paragraph: string[] = [];
  const close = () => {
    if (paragraph.length) {
      result.push({ type: 'paragraph', text: inline(paragraph.join('\n')) });
      paragraph = [];
    }
  };
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index] ?? '';
    const fence = /^\s*(`{3,}|~{3,})/.exec(line)?.[1];
    const heading = /^#{1,6}\s+(.*)$/.exec(line)?.[1];
    const quote = /^>\s?(.*)$/.exec(line)?.[1];
    const list = LIST.exec(line);
    if (fence) {
      close();
      const code: string[] = [];
      // A fence still being written shows what has arrived.
      for (index += 1; index < lines.length; index += 1) {
        const next = lines[index] ?? '';
        if (next.trim().startsWith(fence)) {
          break;
        }
        code.push(next);
      }
      result.push({ type: 'code', text: code.join('\n') });
    } else if (!line.trim()) {
      close();
    } else if (heading !== undefined) {
      close();
      result.push({ type: 'heading', text: inline(heading) });
    } else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      close();
      result.push({ type: 'rule' });
    } else if (quote !== undefined) {
      close();
      result.push({ type: 'quote', text: inline(quote) });
    } else if (list) {
      close();
      const [, space = '', number, text = ''] = list;
      const item = { text: inline(text), depth: Math.min(Math.floor(space.length / 2), 4) };
      const last = result.at(-1);
      if (last?.type === 'list' && (item.depth > 0 || last.ordered === (number !== undefined))) {
        last.items.push(item);
      } else {
        const ordered = number !== undefined;
        result.push({ type: 'list', ordered, start: Number(number ?? 1), items: [item] });
      }
    } else if (line.includes('|') && SEPARATOR.test(lines[index + 1] ?? '')) {
      close();
      const rows: Inline[][][] = [];
      index += 1;
      while ((lines[index + 1] ?? '').includes('|')) {
        index += 1;
        rows.push(cells(lines[index] ?? ''));
      }
      result.push({ type: 'table', head: cells(line), rows });
    } else {
      paragraph.push(line);
    }
  }
  close();
  return result;
}
