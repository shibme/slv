/** The documentation of this version of SLV. It is part of the program, so it always fits and needs no network. */

import { html, raw, type Html } from '../../src/html.ts';
import { all, calm } from '../../src/client/dom.ts';
import { setUpTabs, openTabAround } from '../../src/client/tabs.ts';
import { icon } from '../../src/icons.ts';
import { arrangeAll, focusOn, keepPlace } from './areas.ts';
import { build, fill, make, when } from './dom.ts';
import { prefer, preferences } from './preferences.ts';
import { currentView, go, here, whenShown } from './router.ts';
import { ask } from './session.ts';
import { report } from './toast.ts';

export interface Section {
  id: string;
  level: number;
  title: string;
  /** The section above it. */
  parent: string;
  html: string;
  /** For the search */
  text: string;
  rows: [name: string, text: string][];
}

const sections = new Map<string, Section>();
export const guide = (): Section[] => [...sections.values()];
export const section = (id: string): Section | undefined => sections.get(id);
export const below = (id: string): Section[] => guide().filter(({ parent }) => parent === id);

export async function loadGuide(): Promise<void> {
  const { sections: list } = await ask<{ sections: Section[] }>('guide', {}, { quiet: true });
  for (const item of list) sections.set(item.id, item);
}

/** A section with everything below it. */
export function topic(id: string, top = true): Html {
  const item = sections.get(id);
  if (!item) return html`<p>The guide has nothing about this.</p>`;
  const tag = raw(`h${top ? 2 : Math.min(4, item.level)}`);
  return html`<section data-section="${id}"><${tag} data-heading="${id}">${item.title}</${tag}>${raw(item.html)}${below(id).map((child) => topic(child.id, false))}</section>`;
}

/** One of the interactive pieces of the guide, to show it somewhere else as well. */
export function piece(id: string, name: string): HTMLElement | undefined {
  const item = sections.get(id);
  const element = item && build(raw(item.html)).querySelector<HTMLElement>(`[data-widget="${name}"]`);
  return element ?? undefined;
}

let copies = 0;

/** Lets the pieces of the documentation work, wherever they are shown. */
export function enliven(area: Element): void {
  // The same section can be on the page more than once, so its parts need other names.
  const mark = `g${++copies}-`;
  for (const element of all('[id]', area)) element.id = mark + element.id;
  for (const name of ['aria-controls', 'aria-labelledby', 'for']) for (const element of all(`[${name}]`, area)) element.setAttribute(name, mark + element.getAttribute(name)!);
  for (const element of area.querySelectorAll<HTMLElement>('[data-style]')) {
    for (const rule of element.dataset.style!.split(';')) {
      const [name = '', value = ''] = rule.split(':');
      element.style.setProperty(name.trim(), value.trim());
    }
  }
  for (const link of area.querySelectorAll<HTMLAnchorElement>('a[href^="http"]')) Object.assign(link, { target: '_blank', rel: 'noopener noreferrer' });
  setUpTabs(area);
  const pieces: Record<string, () => Promise<{ default: (element: HTMLElement) => void }>> = {
    access: () => import('../../src/client/access.ts'),
    keys: () => import('../../src/client/keys.ts'),
    quantum: () => import('../../src/client/quantum.ts'),
  };
  for (const element of all('[data-widget]', area)) void pieces[element.dataset.widget!]?.().then((piece) => piece.default(element)).catch(report);
}

/** Brings a section into view and lights it up. */
export function visit(area: Element, id: string, words = ''): void {
  const heading = area.querySelector<HTMLElement>(`[data-heading="${CSS.escape(id)}"]`);
  if (!heading) return;
  const row = words ? [...(heading.parentElement?.querySelectorAll<HTMLElement>('td:first-child') ?? [])].find(({ textContent }) => textContent?.trim() === words) : undefined;
  const target = row ?? heading;
  openTabAround(target);
  target.scrollIntoView({ block: row ? 'center' : 'start', behavior: calm.matches ? 'instant' : 'smooth' });
  target.classList.add('found');
  setTimeout(() => target.classList.remove('found'), 2600);
}

/* The panel at the side */
let panel: HTMLElement | undefined;
let shown = '';
const trail: string[] = [];
/** Gives the focus back to the view. */
let giveBack = (): void => undefined;

function draw(id: string): void {
  shown = id;
  const topics = (currentView()?.guide ?? []).filter((other) => sections.has(other));
  const part = [...ancestors(id)].at(-1);
  fill(
    panel!.querySelector('.guide-topics')!,
    html`${topics.map((other) => html`<button type="button" data-item tabindex="${other === id ? 0 : -1}" data-do="guide-topic" data-section="${other}" aria-pressed="${other === id ? 'true' : 'false'}">${sections.get(other)!.title}</button>`)}`,
  );
  arrangeAll(panel!);
  const area = panel!.querySelector<HTMLElement>('.guide-content')!;
  fill(area, topic(id));
  enliven(area);
  area.scrollTop = 0;
  const open = panel!.querySelector<HTMLElement>('[data-do=guide-open]')!;
  open.querySelector('span')!.textContent = part ? `More in “${part.title}”` : 'Open the guide';
  panel!.querySelector<HTMLElement>('[data-do=guide-back]')!.hidden = !trail.length;
}

function* ancestors(id: string): Generator<Section> {
  for (let item = sections.get(id); item; item = sections.get(item.parent)) yield item;
}

function openPanel(id = currentView()?.guide[0] ?? 'the-idea'): void {
  trail.length = 0;
  if (!panel) {
    panel = make(html`<aside class="guide-panel" aria-label="Guide">
<header><button type="button" class="tool" data-do="guide-back" aria-label="Back" hidden>${icon('arrow', 'back')}</button><strong>${icon('book')}Guide</strong><button type="button" class="tool" data-do="guide-close" aria-label="Close the guide" title="Close the guide">${icon('close')}</button></header>
<div class="guide-topics" role="group" aria-label="Topics for this page" data-area="topics"></div>
<div class="guide-content prose" tabindex="0"></div>
<footer><button type="button" class="more" data-do="guide-open"><span></span>${icon('arrow')}</button></footer>
</aside>`);
    document.querySelector('.frame')!.append(panel);
    document.body.classList.add('guided');
    tellRoom();
    prefer({ isGuideOpen: true });
  }
  draw(id);
  for (const button of all('[data-do=help]')) button.setAttribute('aria-expanded', 'true');
}

/** Others at the sides of the view have more room now, or less. */
const tellRoom = (): unknown => document.dispatchEvent(new Event('slv-room'));

function hidePanel(): void {
  if (!panel) return;
  const old = panel;
  const hadFocus = old.contains(document.activeElement);
  panel = undefined;
  document.body.classList.remove('guided');
  old.classList.add('leaving');
  old.inert = true;
  setTimeout(() => old.remove(), 320);
  tellRoom();
  if (hadFocus) giveBack();
  for (const button of all('[data-do=help]')) button.setAttribute('aria-expanded', 'false');
}

function closePanel(): void {
  hidePanel();
  prefer({ isGuideOpen: false });
}

/** Opens the guide next to the view, or closes it. Whoever does that with a key can read on with the arrow keys. */
export function toggleGuide(isByKey = false): void {
  if (here()?.view === 'guide') return;
  if (panel) {
    closePanel();
    return;
  }
  giveBack = keepPlace();
  openPanel();
  if (isByKey) panel!.querySelector<HTMLElement>('.guide-content')!.focus({ preventScroll: true });
}

/** Esc leads back to the view. Where the guide covers that, it closes. Returns false if nobody is in the guide. */
export function leaveGuide(): boolean {
  if (!panel) return false;
  const isInFront = getComputedStyle(panel).position === 'fixed';
  const isThere = isInFront || panel.contains(document.activeElement);
  if (isInFront) closePanel();
  else if (isThere) giveBack();
  return isThere;
}

whenShown((route, view) => {
  // As a view of its own, the guide doesn't need the panel.
  if (route.view === 'guide') hidePanel();
  else if (panel) {
    trail.length = 0;
    draw(view.guide[0]!);
  } else if (preferences().isGuideOpen && innerWidth > 1240) openPanel();
});

when({
  help: () => toggleGuide(),
  'guide-close': closePanel,
  'guide-topic': (button) => {
    const hadFocus = document.activeElement === button;
    trail.length = 0;
    draw(button.dataset.section!);
    const now = panel!.querySelector<HTMLElement>('.guide-topics [aria-pressed=true]');
    if (hadFocus && now) focusOn(now);
  },
  'guide-back': () => draw(trail.pop()!),
  'guide-open': () => go({ view: 'guide', section: shown }),
  /** From anywhere on the page */
  explain: ({ dataset }) => (here()?.view === 'guide' ? go({ view: 'guide', section: dataset.section! }) : openPanel(dataset.section)),
});

/** Links between sections stay where they are read: in the panel, in a dialog, or in the guide itself. */
document.addEventListener('click', (event) => {
  const link = (event.target as Element).closest<HTMLAnchorElement>('.prose a[href^="#"]');
  if (!link) return;
  event.preventDefault();
  const id = decodeURIComponent(link.hash.slice(1));
  if (!sections.has(id)) return;
  const aside = link.closest('.sheet-guide');
  if (aside) {
    fill(aside, topic(id));
    enliven(aside);
    aside.scrollTop = 0;
  } else if (link.closest('.guide-panel')) {
    trail.push(shown);
    draw(id);
  } else void go({ view: 'guide', section: id });
});

/** A small button that leads to the guide. */
export const explain = (id: string, label = 'How does this work?', isItem = false): Html => html`<button type="button" class="explain"${isItem && raw(' data-item tabindex="-1"')} data-do="explain" data-section="${id}">${icon('help')}<span>${label}</span></button>`;

