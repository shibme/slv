/** Questions to SLV and its answers. Everything goes through one connection, and with that, the session ends. */

import { begin, type Agreement } from './noise.ts';

/** The largest message, without what the encryption adds, and without the mark at its start. */
const PART = 65_535 - 16 - 1;
const [MORE, LAST] = [0, 1];

/** Something that SLV didn't do, with a reason that people understand. */
export class Refusal extends Error {
  readonly kind: string;
  constructor(kind: string, text: string) {
    super(text);
    this.kind = kind;
  }
}

/** Why the connection is over. SLV sends these numbers. */
export type End = 'lost' | 'unknown' | 'unreadable' | 'twice' | 'declined' | 'stranger' | 'idle' | 'new-link' | 'finished' | 'quit';
const ENDS: Record<number, End> = { 4001: 'unknown', 4002: 'unreadable', 4003: 'twice', 4004: 'declined', 4005: 'stranger', 4006: 'idle', 4007: 'new-link', 4008: 'finished', 4009: 'quit' };

export interface Settings {
  /** Not the user, but the page itself wants to know. */
  quiet?: boolean;
}

export interface Connection {
  sessionId: string;
  version: string;
  /** Fulfilled when the user has agreed in the terminal. */
  agreed: Promise<void>;
  ask: <T>(action: string, details?: object, settings?: Settings) => Promise<T>;
}

type Listener = (event: { event: string; [name: string]: unknown }) => void;

export async function connect(link: Uint8Array<ArrayBuffer>, listen: Listener, ended: (reason: End) => void): Promise<Connection> {
  // This takes a moment. The socket comes after it, so that nothing happens there before somebody listens.
  const handshake = await begin(link);
  const socket = new WebSocket(`ws://${location.host}/session`);
  socket.binaryType = 'arraybuffer';
  const waiting = new Map<number, { resolve: (value: never) => void; reject: (error: Refusal) => void }>();
  const agreement = Promise.withResolvers<Agreement>();
  const agreed = Promise.withResolvers<void>();
  // Nobody may be there to hear about it.
  for (const { promise } of [agreement, agreed]) promise.catch(() => undefined);
  let keys: Agreement | undefined;
  let received: Uint8Array[] = [];
  let count = 0;

  async function receive(data: Uint8Array<ArrayBuffer>): Promise<void> {
    if (!keys) {
      keys = await handshake.finish(data);
      agreement.resolve(keys);
      return;
    }
    const part = await keys.receiving.open(data);
    received.push(part.subarray(1));
    if (part[0] !== LAST) return;
    const text = await new Blob(received as BlobPart[]).text();
    received = [];
    const message = JSON.parse(text) as { id?: number; ok?: never; error?: { kind: string; text: string }; event?: string };
    if (message.event === 'welcome') agreed.resolve();
    else if (message.event) listen(message as { event: string });
    const question = waiting.get(message.id ?? -1);
    if (!question) return;
    waiting.delete(message.id!);
    if (message.error) question.reject(new Refusal(message.error.kind, message.error.text));
    else question.resolve(message.ok!);
  }

  /* Both directions keep their order, however long a single step takes. */
  let [reading, writing] = [Promise.resolve(), Promise.resolve()];
  socket.addEventListener('message', ({ data }) => {
    reading = reading.then(() => receive(new Uint8Array(data as ArrayBuffer))).catch(() => socket.close());
  });
  socket.addEventListener('close', ({ code }) => {
    void reading.then(() => {
      const end = new Refusal('ended', 'The connection to SLV has ended.');
      for (const { reject } of waiting.values()) reject(end);
      waiting.clear();
      agreement.reject(end);
      agreed.reject(end);
      ended(ENDS[code] ?? 'lost');
    });
  });
  function send(text: string): void {
    const message = new TextEncoder().encode(text);
    writing = writing.then(async () => {
      for (let start = 0; start === 0 || start < message.length; start += PART) {
        const part = message.subarray(start, start + PART);
        const marked = new Uint8Array(part.length + 1);
        marked[0] = start + PART < message.length ? MORE : LAST;
        marked.set(part, 1);
        socket.send(await keys!.sending.seal(marked));
      }
    });
  }

  socket.addEventListener('open', () => socket.send(handshake.first));
  const { sessionId, greeting } = await agreement.promise;
  const { version } = JSON.parse(new TextDecoder().decode(greeting)) as { version: string };
  return {
    sessionId,
    version,
    agreed: agreed.promise,
    ask: <T>(action: string, details: object = {}, { quiet = false }: Settings = {}) =>
      new Promise<T>((resolve, reject) => {
        if (socket.readyState !== WebSocket.OPEN) {
          reject(new Refusal('ended', 'The connection to SLV has ended.'));
          return;
        }
        waiting.set(++count, { resolve, reject });
        send(JSON.stringify({ id: count, action, with: details, quiet }));
      }),
  };
}
