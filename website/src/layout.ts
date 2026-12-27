import { createHash } from 'node:crypto';
import { html, raw, type Html } from './html.ts';
import { github, icon, logo } from './icons.ts';
import { site } from './site.ts';

export interface Assets {
  font: string;
  styles: string;
  script: string;
  search: string;
}

export interface Page {
  /** Folder below the start of the site: empty for the start page. */
  path: string;
  title: string;
  description: string;
  name: 'home' | 'docs' | 'missing';
  body: Html;
  /** A second row in the header. */
  bar?: Html;
  /** Facts about the page for search engines, in the words of schema.org. */
  facts?: object[];
}

/** Runs before the page is drawn, so that it never flashes in the wrong colors. */
const EARLY = `document.documentElement.classList.add('js');try{const t=localStorage.getItem('slv-theme');if(t)document.documentElement.dataset.theme=t}catch{}`;

/** Fetches the next page while somebody is still deciding to click. */
const RULES = JSON.stringify({ prerender: [{ where: { href_matches: `${site.base}*` }, eagerness: 'moderate' }] });

/** The page may only load from its own address. */
const POLICY = [
  "default-src 'none'",
  `script-src 'self' ${[EARLY, RULES].map((script) => `'sha256-${createHash('sha256').update(script).digest('base64')}'`).join(' ')}`,
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data:",
  "font-src 'self'",
  "connect-src 'self'",
  "base-uri 'none'",
  "form-action 'none'",
].join('; ');

/** The start page leads to its own parts, the documentation has a bar for them. */
const NAVIGATION: Record<'home' | 'docs', [path: string, label: string][]> = {
  home: [
    ['#how', 'How it works'],
    ['#where', 'Where it runs'],
    ['#terminal', 'Try it'],
    ['#security', 'Security'],
    ['docs/', 'Documentation'],
    ['docs/#commands', 'Commands'],
  ],
  docs: [
    ['', 'Overview'],
    ['docs/', 'Documentation'],
  ],
};

const header = ({ name, path: here, bar }: Page): Html => html`<header class="top">
<div class="top-inner">
<a class="brand" href="${site.path()}" aria-label="SLV, start page">${logo('top')}<span>SLV</span></a>
<nav class="slide" aria-label="Main" data-slide>${NAVIGATION[name === 'docs' ? 'docs' : 'home'].map(([path, label]) => html`<a href="${site.path(path)}"${path === here && path !== '' && raw(' aria-current="page"')}>${label}</a>`)}</nav>
<div class="top-tools">
<button type="button" class="search-button" data-search="${site.path()}" aria-label="Search the documentation">${icon('search')}<span>Search</span><kbd>/</kbd></button>
<button type="button" class="tool" data-theme-switch aria-label="Switch between light and dark">${icon('sun')}${icon('moon')}</button>
<a class="tool" href="${site.github}" aria-label="SLV on GitHub" rel="noopener">${github()}</a>
</div>
</div>
${bar}
</header>`;

const footer = (): Html => html`<footer class="bottom">
<div class="bottom-inner">
<div class="bottom-brand"><a class="brand" href="${site.path()}">${logo('end')}<span>${site.longName}</span></a><p>Free software under the <a href="${site.github}/blob/main/LICENSE" rel="noopener">MIT license</a>. This site has no trackers and no cookies, and loads nothing from anywhere else.</p></div>
<nav aria-label="Learn"><h2>Learn</h2><a href="${site.path('docs/#get-started')}">Get started</a><a href="${site.path('docs/#the-idea')}">The idea</a><a href="${site.path('docs/#commands')}">Commands</a><a href="${site.path('docs/#security')}">Security</a></nav>
<nav aria-label="Use it with"><h2>Use it with</h2><a href="${site.path('docs/#github-actions')}">GitHub Actions</a><a href="${site.path('docs/#kubernetes')}">Kubernetes</a><a href="${site.path('docs/#containers')}">Containers</a><a href="${site.path('docs/#the-c-library')}">Your own programs</a></nav>
<nav aria-label="Project"><h2>Project</h2><a href="${site.github}" rel="noopener">Source code</a><a href="${site.github}/releases" rel="noopener">Releases</a><a href="${site.github}/issues" rel="noopener">Issues</a><a href="${site.path('docs/#contribute')}">Contribute</a></nav>
<nav aria-label="For AI agents"><h2>For AI agents</h2><a href="${site.path('llms.txt')}">llms.txt</a><a href="${site.path('docs.md')}">docs.md</a></nav>
</div>
</footer>`;

export function layout(page: Page, assets: Assets): string {
  const address = site.url(page.path);
  const image = site.url('img/slv-social-card.jpg');
  const hidden = page.name === 'missing';
  return html`<!doctype html>
<html lang="en" data-page="${page.name}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="${POLICY}">
<title>${page.title}</title>
<meta name="description" content="${page.description}">
${hidden ? raw('<meta name="robots" content="noindex">') : html`<meta name="robots" content="index, follow, max-snippet:-1, max-image-preview:large">
<link rel="canonical" href="${address}">
<meta property="og:type" content="${page.name === 'docs' ? 'article' : 'website'}">
<meta property="og:site_name" content="${site.longName} (${site.name})">
<meta property="og:title" content="${page.title}">
<meta property="og:description" content="${page.description}">
<meta property="og:url" content="${address}">
<meta property="og:image" content="${image}">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="Commit your secrets. Safely. Next to it a vault file with encrypted values.">
<meta name="twitter:card" content="summary_large_image">
<link rel="alternate" type="text/markdown" title="Guide for AI agents" href="${site.path('llms.txt')}">
<link rel="alternate" type="text/markdown" title="SLV documentation in Markdown" href="${site.path('docs.md')}">
<link rel="describedby" type="text/markdown" href="${site.path('llms.txt')}">`}
<meta name="theme-color" content="#f4f5f7" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#0b0d0f" media="(prefers-color-scheme: dark)">
<link rel="icon" href="${site.path('favicon.ico')}" sizes="32x32">
<link rel="icon" href="${site.path('img/slv.svg')}" type="image/svg+xml">
<link rel="apple-touch-icon" href="${site.path('img/touch-icon.png')}">
<link rel="preload" href="${site.path(assets.font)}" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="${site.path(assets.styles)}">
<script>${raw(EARLY)}</script>
<script type="module" src="${site.path(assets.script)}"></script>
<script type="speculationrules">${raw(RULES)}</script>
${page.facts?.length ? html`<script type="application/ld+json">${raw(JSON.stringify({ '@context': 'https://schema.org', '@graph': page.facts }).replaceAll('<', '\\u003c'))}</script>` : ''}
</head>
<body data-index="${site.path(assets.search)}">
<a class="skip" href="#content">Skip to the content</a>
${header(page)}
<main id="content">${page.body}</main>
${footer()}
</body>
</html>
`.value;
}
