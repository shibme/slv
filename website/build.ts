import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, parse, resolve } from 'node:path';
import { build as bundle } from 'esbuild';
import { layout, type Assets, type Page } from './src/layout.ts';
import { cleanMarkdown, parseDocument } from './src/markdown.ts';
import { movedPages } from './src/moved.ts';
import { docsPage, searchIndex } from './src/pages/docs.ts';
import { homePage } from './src/pages/home.ts';
import { missingPage } from './src/pages/missing.ts';
import { loadScreens } from './src/screens.ts';
import { changedOn, localize, site } from './src/site.ts';
import { docsWidgets } from './src/widgets.ts';

const root = import.meta.dirname;
const target = resolve(process.argv[2] ?? join(root, 'build'));
/** Everything goes here first, so that there is always a complete site at the target. */
const out = `${target}-${process.pid}`;
process.on('exit', () => rmSync(out, { recursive: true, force: true }));
const content = (name: string): string => localize(readFileSync(join(root, 'content', name), 'utf8'));

function write(name: string, text: string | Uint8Array): string {
  mkdirSync(dirname(join(out, name)), { recursive: true });
  writeFileSync(join(out, name), text);
  return name;
}

/** The name changes with the content, so browsers can keep the file for as long as they like. */
function writeAsset(name: string, text: string | Uint8Array): string {
  const { name: stem, ext } = parse(name);
  return write(`assets/${stem}-${createHash('sha256').update(text).digest('hex').slice(0, 10)}${ext}`, text);
}

async function bundleStyles(font: string, more: string): Promise<string> {
  const { outputFiles } = await bundle({ entryPoints: [join(root, 'src/styles/main.css')], bundle: true, minify: true, write: false, target: ['chrome123', 'safari17.5', 'firefox128'] });
  const face = `@font-face{font-family:Mona;src:url(${basename(font)}) format("woff2");font-weight:200 900;font-display:swap}`;
  return writeAsset('site.css', face + outputFiles[0]!.text + more);
}

async function bundleScripts(): Promise<string> {
  const { metafile } = await bundle({
    entryPoints: [join(root, 'src/client/main.ts')],
    bundle: true,
    splitting: true,
    format: 'esm',
    minify: true,
    target: 'es2023',
    outdir: join(out, 'assets'),
    entryNames: '[name]-[hash]',
    chunkNames: '[name]-[hash]',
    metafile: true,
    absWorkingDir: root,
  });
  const [entry] = Object.entries(metafile.outputs).find(([, { entryPoint }]) => entryPoint === 'src/client/main.ts')!;
  return `assets/${basename(entry)}`;
}

/** Every link inside the site has to lead somewhere, down to the heading. */
function checkLinks(pages: Map<string, string>): void {
  const ids = new Map([...pages].map(([path, markup]) => [path, new Set([...markup.matchAll(/\sid="([^"]+)"/g)].map(([, id]) => id))]));
  const problems: string[] = [];
  for (const [path, markup] of pages) {
    const seen = [...markup.matchAll(/\sid="([^"]+)"/g)].map(([, id]) => id!);
    for (const id of new Set(seen.filter((name, index) => seen.indexOf(name) !== index))) problems.push(`${path}: the id "${id}" is there twice`);
    for (const [, address = ''] of markup.matchAll(/\s(?:href|src|data-index|data-screens)="([^"]+)"/g)) {
      if (/^(https?:|mailto:)/.test(address) && !address.startsWith(site.url())) continue;
      const [target = '', id] = address.replace(site.origin, '').split('#');
      const file = target === '' ? path : target.startsWith(site.base) ? target.slice(site.base.length) : undefined;
      const known = file !== undefined && (ids.has(file) || (file !== '' && existsSync(join(out, file)) && !file.endsWith('/')));
      // The installers and the charts are added to the site after this build.
      if (!known && !/^(scripts|charts)\b/.test(file ?? '')) problems.push(`${path || 'start page'}: ${address} does not exist`);
      else if (id && !ids.get(file ?? '')?.has(id)) problems.push(`${path || 'start page'}: ${address} has no such heading`);
    }
  }
  if (problems.length) throw new Error(`Broken links:\n${[...new Set(problems)].join('\n')}`);
}

cpSync(join(root, 'static'), out, { recursive: true });

const screens = loadScreens();
const { styles: screenStyles, ...screenData } = screens;
const screensAddress = site.path(writeAsset('screens.json', JSON.stringify(screenData)));
const markdown = content('docs.md');
const document = parseDocument(markdown, docsWidgets(screens, screensAddress));
const typeface = join(root, 'node_modules/@fontsource-variable/mona-sans');
const font = writeAsset('mona-sans.woff2', readFileSync(join(typeface, 'files/mona-sans-latin-wght-normal.woff2')));
write('assets/mona-sans-license.txt', readFileSync(join(typeface, 'LICENSE')));
const assets: Assets = {
  font,
  styles: await bundleStyles(font, screenStyles),
  script: await bundleScripts(),
  search: writeAsset('search.json', searchIndex(document)),
};

write('docs.md', cleanMarkdown(markdown));
write('llms.txt', content('llms.md'));
const pages: Page[] = [homePage(document, screens, screensAddress), docsPage(document), missingPage()];
const markup = new Map([...pages.map((page): [string, string] => [page.path, layout(page, assets)]), ...movedPages()]);
for (const [path, text] of markup) write(path === '' || path.endsWith('/') ? `${path}index.html` : path, text);

write(
  'sitemap.xml',
  `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${pages
  .filter(({ name }) => name !== 'missing')
  .map(({ path, name }) => `<url><loc>${site.url(path)}</loc><lastmod>${changedOn(join(root, name === 'docs' ? 'content/docs.md' : 'src/pages/home.ts'))}</lastmod></url>`)
  .join('\n')}
</urlset>
`,
);
write('robots.txt', `User-agent: *\nAllow: /\n\nSitemap: ${site.url('sitemap.xml')}\n`);
checkLinks(markup);

rmSync(target, { recursive: true, force: true });
renameSync(out, target);

console.log(`Built ${site.url()} for ${site.repository}`);
