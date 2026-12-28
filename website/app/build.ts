/**
 * Makes the page of `slv web`. The result is part of the repository, so that nobody needs Node.js to build SLV, and a
 * check makes sure that it always fits to its source.
 *
 *     npm run app            writes it into crates/slv-web/page
 *     npm run app -- folder  writes it somewhere else
 */
import { cpSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { build as bundle } from 'esbuild';
import { makeGuide } from './guide.ts';
import { startPage } from './start.ts';

const root = import.meta.dirname;
const target = resolve(process.argv[2] ?? join(root, '../../crates/slv-web/page'));
const out = `${target}-${process.pid}`;
process.on('exit', () => rmSync(out, { recursive: true, force: true }));
mkdirSync(out, { recursive: true });
const write = (name: string, text: string | Uint8Array): void => writeFileSync(join(out, name), text);

const BROWSERS = ['chrome133', 'safari18', 'firefox133'];
await bundle({
  entryPoints: { app: join(root, 'src/main.ts'), early: join(root, 'src/early.ts') },
  outdir: out,
  bundle: true,
  format: 'esm',
  minify: true,
  target: 'es2024',
  legalComments: 'none',
  absWorkingDir: root,
});
const { outputFiles } = await bundle({ entryPoints: [join(root, 'styles/app.css')], bundle: true, minify: true, write: false, target: BROWSERS, external: ['/mona-sans.woff2', '/slv.svg'] });
write('app.css', outputFiles[0]!.contents);

const typeface = join(root, '../node_modules/@fontsource-variable/mona-sans');
cpSync(join(typeface, 'files/mona-sans-latin-wght-normal.woff2'), join(out, 'mona-sans.woff2'));
write('mona-sans-license.txt', readFileSync(join(typeface, 'LICENSE')));
for (const [from, to] of [['favicon.ico', 'favicon.ico'], ['img/slv.svg', 'slv.svg']] as const) cpSync(join(root, '../static', from), join(out, to));

write('index.html', startPage());
write('guide.json', JSON.stringify(makeGuide()));

rmSync(target, { recursive: true, force: true });
renameSync(out, target);
const sizes = readdirSync(target).map((name) => `${name} ${Math.round(readFileSync(join(target, name)).length / 1024)} KB`);
console.log(`Built the web interface: ${sizes.join(', ')}`);
