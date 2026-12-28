import { html, raw, type Html } from '../html.ts';
import { icon, lock, type IconName } from '../icons.ts';
import type { Page } from '../layout.ts';
import { flatten, type Document, type Section } from '../markdown.ts';
import { changedOn, site } from '../site.ts';

const PART_ICONS: Record<string, IconName> = {
  'the-idea': 'idea',
  'get-started': 'play',
  environments: 'person',
  vaults: 'file',
  profiles: 'people',
  'web-interface': 'laptop',
  'terminal-interface': 'terminal',
  'pipelines-and-containers': 'branch',
  kubernetes: 'cube',
  'use-slv-from-your-own-programs': 'code',
  security: 'shield',
  recipes: 'check',
  commands: 'list',
  reference: 'book',
  'inside-slv': 'chip',
};

/** The bar at the top. Every part belongs to one of these, so there is always one that says where the reader is. */
const GROUPS: [title: string, ...parts: string[]][] = [
  ['The idea', 'the-idea'],
  ['Get started', 'get-started'],
  ['Everyday use', 'environments', 'vaults', 'profiles', 'web-interface', 'terminal-interface'],
  ['Automation', 'pipelines-and-containers', 'kubernetes', 'use-slv-from-your-own-programs'],
  ['Security', 'security'],
  ['Recipes', 'recipes'],
  ['Commands', 'commands'],
  ['Reference', 'reference'],
  ['Inside SLV', 'inside-slv'],
];

const partIcon = ({ id, title }: Section): IconName => {
  const name = PART_ICONS[id];
  if (!name) throw new Error(`The part "${title}" has no icon`);
  return name;
};

const heading = ({ id, level, heading: title }: Section): Html => {
  const tag = raw(`h${level}`);
  return html`<${tag} id="${id}"><a class="anchor" href="#${id}">${title}</a></${tag}>`;
};

const KINDS: Record<number, string> = { 2: 'part', 3: 'topic', 4: 'entry' };

function section(item: Section, number = 0): Html {
  return html`<section class="${KINDS[item.level] ?? 'entry'}${item.id === 'commands' && ' commands'}" aria-labelledby="${item.id}">
${number > 0 ? html`<header class="part-head" data-number="${number}"><p class="part-number">${icon(partIcon(item))}Part ${number}</p>${heading(item)}</header>` : heading(item)}
${item.body}
${item.id === 'commands' && html`<div class="filter" data-filter hidden>${icon('search')}<input type="search" aria-label="Filter commands and options" placeholder="Filter commands and options, for example “prefix”" autocomplete="off" spellcheck="false"><output aria-live="polite"></output></div>`}
${item.children.map((child) => section(child))}
</section>`;
}

const searchField = (): Html => html`<button type="button" class="search-field" data-search="${site.path()}">${icon('search')}<span>Search</span><kbd>/</kbd></button>`;

const contents = (parts: Section[]): Html => html`<nav class="contents" id="contents" aria-label="Contents">
${searchField()}
<ol>${parts.map((part, index) => html`<li><a href="#${part.id}"><span class="number">${index + 1}</span>${part.title}</a>${part.children.length > 0 && html`<div class="fold"><ol>${part.children.map(({ id, title }) => html`<li><a href="#${id}">${title}</a></li>`)}</ol></div>`}</li>`)}</ol>
</nav>`;

/** Where the reader is, and the way to every other part. On phones it is a button that opens the contents. */
const bar = (): Html => html`<div class="bar"><div class="bar-inner">
<button type="button" class="bar-contents" aria-expanded="false" aria-controls="contents" data-contents>${icon('list')}<span data-current>Contents</span>${icon('chevron')}</button>
<nav class="bar-groups slide" aria-label="Parts" data-slide>${GROUPS.map(([title, ...parts]) => html`<a href="#${parts[0]}" data-parts="${parts.join(' ')}">${title}</a>`)}</nav>
<div class="bar-tools"><button type="button" class="tool" data-search="${site.path()}" aria-label="Search the documentation">${icon('search')}</button><button type="button" class="tool" data-theme-switch aria-label="Switch between light and dark">${icon('sun')}${icon('moon')}</button></div>
</div><div class="progress" aria-hidden="true"></div></div>`;

const map = (parts: Section[]): Html => html`<nav class="map" aria-label="All parts"><ol>${parts.map(
  (part, index) => html`<li><a class="spot" href="#${part.id}"><span class="map-number">${index + 1}</span>${icon(partIcon(part))}<strong>${part.title}</strong><small>${part.children.map(({ title }) => title).join(', ')}</small></a></li>`,
)}<li class="map-agents"><div class="spot">${icon('robot')}<strong>For AI agents</strong><small>Two plain files with everything that an agent needs to work with SLV.</small><p><a href="${site.path('llms.txt')}">${icon('file')}Guide: llms.txt</a><a href="${site.path('docs.md')}">${icon('book')}This page: docs.md</a><button type="button" data-copy="${site.url('llms.txt')}">${icon('copy')}<span>Copy the address</span></button></p></div></li></ol></nav>`;

export function docsPage(document: Document): Page {
  const known = GROUPS.flatMap(([, ...parts]) => parts).join();
  if (known !== document.parts.map(({ id }) => id).join()) throw new Error('The bar has to name all parts, in the order of the document');
  const words = flatten(document.parts).reduce((count, { text, rows }) => count + [text, ...rows.flat()].join(' ').split(' ').length, 0);
  const minutes = Math.round(words / 230 / 5) * 5;
  const description = 'The complete guide to SLV in one page: the idea, encrypted vaults, environments, teams, GitHub Actions, Kubernetes, security, every command and every message.';
  return {
    path: 'docs/',
    name: 'docs',
    title: 'SLV documentation: vaults, commands, Kubernetes and security',
    description,
    bar: bar(),
    facts: [
      {
        '@type': 'TechArticle',
        '@id': `${site.url('docs/')}#article`,
        headline: 'SLV documentation',
        description,
        url: site.url('docs/'),
        image: site.url('img/slv-social-card.jpg'),
        inLanguage: 'en',
        dateModified: changedOn('website/content/docs.md'),
        wordCount: words,
        articleSection: document.parts.map(({ title }) => title),
        about: { '@id': `${site.url()}#software` },
        encoding: { '@type': 'MediaObject', encodingFormat: 'text/markdown', contentUrl: site.url('docs.md') },
      },
      {
        '@type': 'BreadcrumbList',
        itemListElement: [
          { '@type': 'ListItem', position: 1, name: site.name, item: site.url() },
          { '@type': 'ListItem', position: 2, name: 'Documentation', item: site.url('docs/') },
        ],
      },
    ],
    body: html`<header class="cover">
<div class="cover-inner">
<div class="cover-text">
<h1>Everything about SLV, in one place</h1>
<p class="lead">${document.lead}</p>
<p class="cover-about">${document.about}</p>
<div class="actions"><a class="button primary" href="#${document.parts[0]?.id}">Start reading${icon('arrow')}</a><button type="button" class="button" data-print>${icon('print')}Print or save as PDF</button><span class="quiet">About ${minutes} minutes for all ${document.parts.length} parts</span></div>
</div>
<nav class="tasks" aria-labelledby="tasks"><h2 id="tasks">What do you want to do?</h2><ul>${document.tasks.map(({ want, target }) => html`<li><a href="${target}">${want}${icon('arrow')}</a></li>`)}</ul></nav>
${map(document.parts)}
</div>
</header>
<div class="docs-body">
<aside class="contents-side">${contents(document.parts)}</aside>
<article class="prose">
${document.parts.map((part, index) => section(part, index + 1))}
<footer class="docs-end"><p>${lock()}<span>Something is missing, wrong or hard to understand? <a href="${site.github}/edit/main/website/content/docs.md" rel="noopener">Improve this document</a> or <a href="${site.github}/issues/new" rel="noopener">tell us about it</a>.</span></p></footer>
</article>
<nav class="rail" aria-label="In this part" data-rail hidden><p>In this part</p><ol></ol><div class="rail-tools"><button type="button" data-markdown="${site.path('docs.md')}">${icon('copy')}<span>Copy as Markdown</span></button><a href="#">${icon('up')}Back to the start</a></div></nav>
</div>`,
  };
}

/** What the search looks through: every heading, with its text and the rows of its tables. */
export const searchIndex = (document: Document): string =>
  JSON.stringify(document.parts.flatMap((part) => flatten([part]).map(({ id, title, text, rows, level }) => ({ id, title, part: level === 2 ? '' : part.title, text, rows }))));
