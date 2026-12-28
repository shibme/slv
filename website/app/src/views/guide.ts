import { all, eachFrame, one } from '../../../src/client/dom.ts';
import { html, type Html } from '../../../src/html.ts';
import { icon, type IconName } from '../../../src/icons.ts';
import { below, enliven, section, topic, visit, type Section } from '../guide.ts';
import { addView, go, here } from '../router.ts';
import { state } from '../session.ts';

const ICONS: Record<string, IconName> = {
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

const parts = (): Section[] => below('');

/** The part that a section belongs to. */
function partOf(id = ''): Section {
  let item = section(id);
  while (item?.parent) item = section(item.parent);
  return item ?? parts()[0]!;
}

const contents = (current: Section): Html => html`<nav class="guide-nav" aria-label="Contents" data-area="contents"><ol>${parts().map((part) => html`<li${part.id === current.id && html` class="now"`}><button type="button" data-item tabindex="-1" data-do="explain" data-section="${part.id}">${icon(ICONS[part.id] ?? 'book')}${part.title}</button>${part.id === current.id && html`<ol>${below(part.id).map(({ id, title }) => html`<li><button type="button" data-item tabindex="-1" data-do="explain" data-section="${id}" data-entry="${id}">${title}</button></li>`)}</ol>`}</li>`)}</ol></nav>`;

const neighbor = (part: Section, step: 1 | -1): Section | undefined => parts()[parts().findIndex(({ id }) => id === part.id) + step];

let stop: (() => void) | undefined;

addView('guide', {
  tab: 'guide',
  guide: [],
  title: ({ section: id }: { section?: string }) => partOf(id).title,
  load: async () => undefined,
  draw: ({ section: id }: { section?: string }) => {
    const part = partOf(id);
    const after = neighbor(part, 1);
    return html`<div class="page guide-page">${contents(part)}<article class="prose guide-article"><p class="guide-version">${icon('book')}The guide for SLV ${state().version}. It is part of the program, so it always fits.</p>${topic(part.id)}${after && html`<footer class="guide-next"><button type="button" class="button" data-do="explain" data-section="${after.id}">Next: ${after.title}${icon('arrow')}</button></footer>`}</article></div>`;
  },
  start: (main, { section: id, words }: { section?: string; words?: string }) => {
    const article = one('.guide-article', main);
    enliven(article);
    const entries = all('[data-entry]', main);
    const headings = entries.map(({ dataset }) => article.querySelector<HTMLElement>(`[data-heading="${dataset.entry}"]`)!);
    // Shows in the contents what is on the screen.
    const mark = eachFrame(() => {
      const current = headings.findLastIndex((heading) => heading.getBoundingClientRect().top < innerHeight * 0.35);
      entries.forEach((entry, index) => entry.toggleAttribute('aria-current', index === current));
    });
    addEventListener('scroll', mark, { passive: true });
    stop = () => removeEventListener('scroll', mark);
    mark();
    if (id && section(id)?.parent) requestAnimationFrame(() => visit(article, id, words));
  },
  turn: (step) => {
    const route = here();
    const part = route?.view === 'guide' && neighbor(partOf(route.section), step);
    if (part) void go({ view: 'guide', section: part.id }, { kind: step > 0 ? 'forward' : 'back' });
  },
  stop: () => stop?.(),
});

