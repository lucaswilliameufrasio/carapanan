import { merge, type News, type Order, type Talk } from './talk.ts';

/** Why a request failed, in terms the screens act on. */
export type FailureCode = 'offline' | 'unpaired' | 'not_found' | 'gone' | 'refused' | 'internal';

export class Failure extends Error {
  readonly code: FailureCode;

  constructor(code: FailureCode, message = '') {
    super(message);
    this.code = code;
  }
}

const CODES: FailureCode[] = ['unpaired', 'not_found', 'gone', 'refused', 'internal'];

async function request<T>(path: string, body?: unknown): Promise<T> {
  let response: Response;
  try {
    response = await fetch(`/api/${path}`, {
      ...(body !== undefined && {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      }),
      signal: AbortSignal.timeout(30_000),
    });
  } catch {
    // Not sent again by itself: the computer may have received it.
    throw new Failure('offline');
  }
  const answer = await response.json().catch(() => undefined);
  if (response.ok) {
    return answer as T;
  }
  const code = CODES.find((known) => known === answer?.error) ?? 'internal';
  throw new Failure(code, answer?.message ?? '');
}

export const get = <T>(path: string) => request<T>(path);
export const post = <T>(path: string, body: unknown = {}) => request<T>(path, body);
export const order = (talk: number, wanted: Order) => post(`talks/${talk}/orders`, wanted);

/** Follow a conversation until the returned function is called. */
export function follow(
  id: number,
  show: (talk: Talk) => void,
  connected: (connected: boolean) => void,
): () => void {
  let talk: Talk | undefined;
  const events = new EventSource(`/api/talks/${id}/events`);
  events.onopen = () => {
    // Each connection starts with the whole conversation.
    talk = undefined;
    connected(true);
  };
  events.onmessage = (event: MessageEvent<string>) => {
    talk = merge(talk, JSON.parse(event.data) as News);
    show(talk);
  };
  events.onerror = () => connected(false);
  return () => events.close();
}
