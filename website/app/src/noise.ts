/**
 * The encryption between this page and SLV: `Noise_NNpsk0_25519_AESGCM_SHA256`.
 * See https://noiseprotocol.org/noise.html
 *
 * The key in the link only proves that the two belong together. Each side adds a temporary pair of keys, so whoever has
 * the link and listens still can't read anything. All of the calculations are done by the browser itself.
 */

const NAME = 'Noise_NNpsk0_25519_AESGCM_SHA256';
/** Both sides have to mean the same thing by the messages that they exchange. */
const PURPOSE = 'slv web 1';

type Bytes = Uint8Array<ArrayBuffer>;
const crypto = globalThis.crypto.subtle;
const encode = (text: string): Bytes => new TextEncoder().encode(text);

export function join(...parts: Uint8Array[]): Bytes {
  const all = new Uint8Array(parts.reduce((size, part) => size + part.length, 0));
  let position = 0;
  for (const part of parts) {
    all.set(part, position);
    position += part.length;
  }
  return all;
}

const hash = async (data: Bytes): Promise<Bytes> => new Uint8Array(await crypto.digest('SHA-256', data));

async function authenticate(key: Bytes, data: Bytes): Promise<Bytes> {
  const secret = await crypto.importKey('raw', key, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return new Uint8Array(await crypto.sign('HMAC', secret, data));
}

/** Makes several keys out of the last one and something new. */
async function derive(last: Bytes, input: Bytes, count: 2 | 3): Promise<Bytes[]> {
  const secret = await authenticate(last, input);
  const keys: Bytes[] = [];
  for (let number = 1; number <= count; number++) keys.push(await authenticate(secret, join(keys.at(-1) ?? new Uint8Array(), Uint8Array.of(number))));
  return keys;
}

/** The number of a message, in the form that the encryption needs. */
function nonce(count: number): Bytes {
  const bytes = new Uint8Array(12);
  new DataView(bytes.buffer).setBigUint64(4, BigInt(count));
  return bytes;
}

const importKey = (key: Bytes): Promise<CryptoKey> => crypto.importKey('raw', key, 'AES-GCM', false, ['encrypt', 'decrypt']);

/** Messages in one direction. Each has the next number, so none can be repeated, left out or swapped. */
class Direction {
  private count = 0;
  /** Not even this page can read the key, only use it. */
  private readonly key: CryptoKey;
  constructor(key: CryptoKey) {
    this.key = key;
  }
  async seal(message: Bytes): Promise<Bytes> {
    return new Uint8Array(await crypto.encrypt({ name: 'AES-GCM', iv: nonce(this.count++) }, this.key, message));
  }
  async open(message: Bytes): Promise<Bytes> {
    return new Uint8Array(await crypto.decrypt({ name: 'AES-GCM', iv: nonce(this.count++) }, this.key, message));
  }
}

interface Pair {
  secret: CryptoKey;
  public: Bytes;
}

async function newPair(): Promise<Pair> {
  const pair = (await crypto.generateKey({ name: 'X25519' }, false, ['deriveBits'])) as CryptoKeyPair;
  return { secret: pair.privateKey, public: new Uint8Array(await crypto.exportKey('raw', pair.publicKey)) };
}

/** What both sides can calculate, each with its own secret key and the public one of the other. */
async function agree(mine: Pair, theirs: Bytes): Promise<Bytes> {
  const other = await crypto.importKey('raw', theirs, { name: 'X25519' }, false, []);
  return new Uint8Array(await crypto.deriveBits({ name: 'X25519', public: other }, mine.secret, 256));
}

export interface Agreement {
  /** What SLV says about itself. */
  greeting: Bytes;
  sending: Direction;
  receiving: Direction;
  sessionId: string;
  hash: Bytes;
}

/** The first message, and what to do with the answer. The last two only change for tests. */
export async function begin(link: Bytes, purpose = PURPOSE, greeting: Bytes = new Uint8Array(), mine?: Pair): Promise<{ first: Bytes; finish: (answer: Bytes) => Promise<Agreement> }> {
  const pair = mine ?? (await newPair());
  let seen = encode(NAME);
  let chain = seen;
  let key: Bytes = new Uint8Array();
  const add = async (data: Bytes): Promise<void> => void (seen = await hash(join(seen, data)));
  const mix = async (data: Bytes): Promise<void> => void ([chain, key] = (await derive(chain, data, 2)) as [Bytes, Bytes]);

  await add(encode(purpose));
  let extra: Bytes;
  [chain, extra, key] = (await derive(chain, link, 3)) as [Bytes, Bytes, Bytes];
  await add(extra);
  await add(pair.public);
  await mix(pair.public);
  const sealed = new Uint8Array(await crypto.encrypt({ name: 'AES-GCM', iv: nonce(0), additionalData: seen }, await importKey(key), greeting));
  await add(sealed);

  return {
    first: join(pair.public, sealed),
    finish: async (answer) => {
      const [theirs, text] = [answer.slice(0, 32), answer.slice(32)];
      await add(theirs);
      await mix(theirs);
      await mix(await agree(pair, theirs));
      const opened = new Uint8Array(await crypto.decrypt({ name: 'AES-GCM', iv: nonce(0), additionalData: seen }, await importKey(key), text));
      await add(text);
      const [mineKey, theirKey] = (await derive(chain, new Uint8Array(), 2)) as [Bytes, Bytes];
      return { greeting: opened, sending: new Direction(await importKey(mineKey)), receiving: new Direction(await importKey(theirKey)), sessionId: sessionId(seen), hash: seen };
    },
  };
}

const CHARACTERS = 'ABCDEFGHJKMNPQRSTUVWXYZ23456789';

/** Eight characters that the terminal calculates as well. If both show the same, nobody is in between. */
function sessionId(seen: Bytes): string {
  let number = new DataView(seen.buffer).getBigUint64(0);
  let id = '';
  for (let position = 0; position < 8; position++) {
    if (position === 4) id += '-';
    id += CHARACTERS[Number(number % BigInt(CHARACTERS.length))];
    number /= BigInt(CHARACTERS.length);
  }
  return id;
}

/** Reads the key from the end of a link. It has 32 bytes, in the form of Base64 that fits into an address. */
export function readLink(hash: string): Bytes | undefined {
  const [, key] = hash.match(/^#([\w-]{43})(\.(light|dark))?$/) ?? [];
  if (!key) return undefined;
  return Uint8Array.from(atob(key.replaceAll('-', '+').replaceAll('_', '/')), (letter) => letter.charCodeAt(0));
}
