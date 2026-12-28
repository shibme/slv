import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join as path } from 'node:path';
import { test } from 'node:test';
import { isInside, rowsOf, treeOf } from '../app/src/folders.ts';
import { begin, join, readLink } from '../app/src/noise.ts';

const hex = (bytes: Uint8Array): string => Buffer.from(bytes).toString('hex');
const bytes = (text: string): Uint8Array<ArrayBuffer> => new Uint8Array(Buffer.from(text, 'hex'));

/** A pair of keys with a secret key that is known. */
async function pairOf(seed: string): Promise<{ secret: CryptoKey; public: Uint8Array<ArrayBuffer> }> {
  const secret = await crypto.subtle.importKey('pkcs8', join(bytes('302e020100300506032b656e04220420'), bytes(seed)), { name: 'X25519' }, true, ['deriveBits']);
  const { x } = await crypto.subtle.exportKey('jwk', secret);
  return { secret, public: new Uint8Array(Buffer.from(x!, 'base64url')) };
}

/** Calculated by others: the only vector for this protocol from https://github.com/haskell-cryptography/cacophony */
test('the encryption calculates what the standard wants', async () => {
  const vector = JSON.parse(readFileSync(path(import.meta.dirname, 'noise.json'), 'utf8')) as {
    init_prologue: string;
    init_psks: [string];
    init_ephemeral: string;
    handshake_hash: string;
    messages: { payload: string; ciphertext: string }[];
  };
  const [first, answer, ...messages] = vector.messages;
  const purpose = Buffer.from(vector.init_prologue, 'hex').toString();
  const page = await begin(bytes(vector.init_psks[0]), purpose, bytes(first!.payload), await pairOf(vector.init_ephemeral));
  assert.equal(hex(page.first), first!.ciphertext);
  const { greeting, sending, receiving, hash } = await page.finish(bytes(answer!.ciphertext));
  assert.equal(hex(greeting), answer!.payload);
  assert.equal(hex(hash), vector.handshake_hash);
  assert.ok(messages.length >= 4);
  for (const [index, { payload, ciphertext }] of messages.entries()) {
    if (index % 2 === 0) assert.equal(hex(await sending.seal(bytes(payload))), ciphertext);
    else assert.equal(hex(await receiving.open(bytes(ciphertext))), payload);
  }
  await assert.rejects(receiving.open(bytes(messages[1]!.ciphertext)), 'a message can only be read once');
});

test('the page in the program is made from this source', () => {
  const folder = mkdtempSync(path(tmpdir(), 'slv-app-'));
  const page = path(import.meta.dirname, '../../crates/slv-web/page');
  try {
    // It must not make a difference who does this, and where.
    const env = { ...process.env, GITHUB_REPOSITORY: 'Example/Fork', SLV_SITE_URL: 'https://example.com' };
    execFileSync(process.execPath, [path(import.meta.dirname, '../app/build.ts'), folder], { env });
    assert.deepEqual(readdirSync(page).sort(), readdirSync(folder).sort());
    for (const name of readdirSync(folder)) assert.ok(readFileSync(path(folder, name)).equals(readFileSync(path(page, name))), `${name} is old. Run "npm run app"`);
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test('only a complete key is a link', () => {
  for (const mark of ['', '.light', '.dark']) assert.equal(readLink(`#${'A'.repeat(43)}${mark}`)?.length, 32);
  assert.deepEqual([...readLink(`#${'_-'.repeat(21)}8`)!].slice(0, 3), [255, 239, 254]);
  for (const text of ['', '#', '42', '44', '42=', '42 ', '43.blue', '43.darker']) {
    const hash = text.replace(/\d+/, (count) => `#${'A'.repeat(Number(count))}`);
    assert.equal(readLink(hash), undefined, hash);
  }
});

/** The folders at the side, with a line for each row. */
function draw(files: string[], isOpen: (path: string) => boolean = () => true): string[] {
  const vaults = files.map((path) => ({ path, file: path.split('/').at(-1)!, folder: path.split('/').slice(0, -1).join('/'), changed: null }));
  const rows = rowsOf(treeOf(vaults), ({ path }) => isOpen(path));
  return rows.map((row) => `${'  '.repeat(row.level - 1)}${row.position}/${row.siblings} ${'vault' in row ? row.vault.file : `${row.folder.label} (${row.folder.count})`}`);
}

test('vaults are shown in their folders', () => {
  assert.deepEqual(draw(['shop', 'b/x', 'b/c/y', 'a/z10', 'a/z9', 'Billing']), ['1/4 a (2)', '  1/2 z9', '  2/2 z10', '2/4 b (2)', '  1/2 c (1)', '    1/1 y', '  2/2 x', '3/4 Billing', '4/4 shop']);
  // Folders with nothing but another one in them are one row, up to the first that has something to choose from.
  assert.deepEqual(draw(['a/b/c/one', 'a/b/c/two']), ['1/1 a/b/c (2)', '  1/2 one', '  2/2 two']);
  assert.deepEqual(draw(['a/b/c/one', 'a/b/d/e/two']), ['1/1 a/b (2)', '  1/2 c (1)', '    1/1 one', '  2/2 d/e (1)', '    1/1 two']);
  assert.deepEqual(draw(['a/b/one', 'a/two']), ['1/1 a (2)', '  1/2 b (1)', '    1/1 one', '  2/2 two']);
  // What is in a folder that is folded up doesn't take part, whatever it is itself.
  assert.deepEqual(draw(['a/b/one', 'a/two', 'three'], (path) => path !== 'a'), ['1/2 a (2)', '2/2 three']);
  assert.deepEqual(draw([]), []);
  assert.ok(isInside('a/b', '') && isInside('a/b', 'a') && !isInside('ab/c', 'a') && !isInside('a', 'a'));
});
