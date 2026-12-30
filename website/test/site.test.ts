import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { test } from 'node:test';
import { compose, defaults, TASKS } from '../src/composer.ts';
import { loadScreens } from '../src/screens.ts';
import { shell } from '../src/shell.ts';

test('the site of a fork only names the fork', () => {
  const folder = mkdtempSync(join(tmpdir(), 'slv-website-'));
  try {
    execFileSync(process.execPath, [join(import.meta.dirname, '../build.ts'), folder], {
      env: { ...process.env, GITHUB_REPOSITORY: 'Example/Fork', SLV_SITE_URL: 'https://example.github.io/', SLV_BASE_URL: 'fork' },
    });
    const files = readdirSync(folder, { recursive: true, encoding: 'utf8' }).filter((name) => /\.(html|md|txt|xml|json|js|css)$/.test(name));
    const read = (name: string): string => readFileSync(join(folder, name), 'utf8');
    for (const name of files) assert.doesNotMatch(read(name), /amagioss|https:\/\/slv\.sh/, name);
    assert.match(read('docs.md'), /curl -fsSL https:\/\/example\.github\.io\/fork\/scripts\/install\.sh \| sh/);
    assert.match(read('docs.md'), /ghcr\.io\/example\/fork/);
    assert.match(read('index.html'), /<link rel="canonical" href="https:\/\/example\.github\.io\/fork\/">/);
    assert.match(read('docs/index.html'), /<link rel="alternate" type="text\/markdown" title="Guide for AI agents" href="\/fork\/llms\.txt">/);
    assert.doesNotMatch(read('docs.md'), /<!--/, 'marks for the site are of no use for agents');
    assert.match(read('docs/quick-start/index.html'), /content="0; url=\/fork\/docs\/#your-first-vault"/, 'old addresses still lead somewhere');
    assert.ok(!files.some((name) => name.startsWith('slv')), 'the old Go module only belongs to slv.sh');
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test('no part of the pages stays dark in the light, or the other way round', () => {
  const files = ['../src/styles', '../app/styles'].flatMap((folder) => readdirSync(join(import.meta.dirname, folder)).map((name) => join(import.meta.dirname, folder, name)));
  for (const file of files) {
    const name = basename(file);
    const styles = readFileSync(file, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
    if (!['base.css', 'print.css'].includes(name)) assert.doesNotMatch(styles, /color-scheme/, `${name} fixes a part to one theme`);
    // Metal and ruby look the same in both. Everything else has to name two colors, or use one that does.
    for (const [line] of styles.matchAll(/^\s*(?:background|color|border-color):[^;]*;/gm)) {
      const alone = line.replace(/light-dark\((?:[^()]|\([^()]*\))*\)/g, '').match(/#[0-9a-f]{3,8}\b/gi) ?? [];
      const known = ['#fff', '#000', '#cb6079', '#a13b52', '#752a3b', '#b04a62'];
      for (const color of alone) assert.ok(known.includes(color.toLowerCase()), `${name}: ${line.trim()}`);
    }
  }
});

test('every key below the terminal does something', () => {
  const { screens, moves, first, chosen, rows } = loadScreens();
  const page = readFileSync(join(import.meta.dirname, '../src/widgets.ts'), 'utf8');
  const [, list = ''] = page.match(/aria-label="Keys">\$\{\[(.*?)\]\.map/) ?? [];
  const keys = [...list.matchAll(/\['(\w+)'/g)].map(([, key]) => ({ Tab: '\t', Enter: '\r', Escape: '\x1b' })[key!] ?? key!);
  assert.ok(keys.length > 10 && screens[first]);
  // On a phone, the window moves to what is chosen, so the recording has to tell what that is.
  const classes = chosen.split(',').map((name) => `class="${name.slice(1)}"`);
  assert.ok(screens[first].some((row) => classes.some((name) => rows[row]!.includes(name))), 'Nothing is chosen on the first screen');
  for (const key of keys) assert.ok(Object.values(moves).some((ways) => ways[key]), `The recording knows no use for ${JSON.stringify(key)}`);
  for (const ways of Object.values(moves)) for (const next of Object.values(ways)) assert.ok(next === null || screens[next], `There is no screen "${next}"`);
});

test('the demo shows the release that the site belongs to', () => {
  const about = `SLV (Secure Local Vault) : Securely store, share, and access secrets alongside the codebase.
SLV Version  : v98.7.65
Built At     : 01 Feb 2031 03:04:05 AM +00:00
Release      : https://github.com/example/slv/releases/tag/v98.7.65
Git Commit   : ${'0123456789'.repeat(4)}
Web          : https://slv.sh
Platform     : windows/arm64
Rust Version : 2.34.5 (abcdef012 2031-01-02)`;
  const [recorded, released] = [loadScreens(''), loadScreens(about)];
  const page = ({ rows, screens }: typeof recorded, name: string): string => screens[name]!.map((row) => rows[row]!.replace(/<[^>]+>/g, ' ')).join(' ').replace(/\s+/g, ' ');
  const [, old = ''] = page(recorded, 'menu').match(/SLV Version : (\S+)/) ?? [];
  assert.match(old, /^\d+\.\d+\.\d+$/);
  for (const name of Object.keys(released.screens)) {
    assert.ok(page(released, name).includes(' SLV Version : 98.7.65 '), name);
    assert.ok(!page(released, name).includes(old), `${name} still shows ${old}`);
  }
  const facts = ['Version 98.7.65', 'Built At 01 Feb 2031 03:04:05 AM +00:00', 'Release https://github.com/example/slv/releases/tag/v98.7. …', 'Platform windows/arm64', 'Rust Version 2.34.5'];
  for (const fact of facts) assert.ok(page(released, 'system').includes(` ${fact} `), fact);
  // Every row is as wide as before, or the frames would break.
  const width = (row: string): number => [...row.matchAll(/<i[^>]*>/g)].reduce((sum, [part]) => sum + Number(part.match(/--n:(\d+)/)?.[1] ?? 1), 0);
  assert.deepEqual(released.rows.map(width), recorded.rows.map(width));
});

test('the command builder quotes values and falls back to examples', () => {
  const task = TASKS.find(({ id }) => id === 'add')!;
  const values = { ...defaults(task), vault: "Alice's shop.slv.yaml", name: '' };
  assert.equal(compose(task, values), "slv vault put -v 'Alice'\\''s shop.slv.yaml' -n API_KEY");
});

test('commands are recognized wherever they stand', () => {
  const commands = (code: string): string[] => [...shell(code).matchAll(/<span class="t-command">([^<]+)/g)].map(([, name]) => name!);
  assert.deepEqual(commands('openssl rand -hex 32 | slv vault put \\\n  -v a.slv.yaml --value - # comment'), ['openssl', 'slv']);
  assert.deepEqual(commands('slv vault run -v a.slv.yaml -- npm start'), ['slv', 'npm']);
  assert.deepEqual(commands('source <(slv completion zsh)'), ['source', 'slv']);
});
