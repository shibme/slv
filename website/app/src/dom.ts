import { calm } from '../../src/client/dom.ts';
import { Html } from '../../src/html.ts';
import { arrange, handOver } from './areas.ts';
import { ago } from './format.ts';

/** The browser refuses all markup that doesn't come from here. */
const policy = (globalThis as { trustedTypes?: { createPolicy: (name: string, rules: { createHTML: (text: string) => string }) => { createHTML: (text: string) => string } } }).trustedTypes?.createPolicy('slv', { createHTML: (text) => text });

/** Makes elements from `html`, which escapes every text that is inserted. A plain text never gets here. */
export function build(markup: Html): DocumentFragment {
  if (!(markup instanceof Html)) throw new TypeError('Only `html` can make elements');
  const template = document.createElement('template');
  template.innerHTML = policy ? policy.createHTML(markup.value) : markup.value;
  tellTimes(template.content);
  return document.importNode(template.content, true);
}

function tellTimes(area: ParentNode = document): void {
  for (const element of area.querySelectorAll('time')) setText(element, ago(Date.parse(element.dateTime)));
}
setInterval(() => tellTimes(), 20_000);

/**
 * Changes a text only if it is another one. Safari forgets a click if the text under the pointer is replaced between the
 * two halves of it, and leaving a field is enough for that.
 */
export function setText(element: Element, text: string): void {
  if (element.textContent !== text) element.textContent = text;
}

export const make = <T extends HTMLElement = HTMLElement>(markup: Html): T => build(markup).firstElementChild as T;

export const fill = (element: Element, markup: Html): void => element.replaceChildren(build(markup));

/* What a click does. Every part of the page says that for its own buttons. */
type Action = (button: HTMLElement, event: MouseEvent) => unknown;
const actions = new Map<string, Action>();

export function when(rules: Record<string, Action>): void {
  for (const [name, action] of Object.entries(rules)) {
    if (actions.has(name)) throw new Error(`Two parts of the page use "${name}"`);
    actions.set(name, action);
  }
}

/** Does what a click on a button with this name would do. */
export const perform = async (name: string, button = document.body): Promise<unknown> => actions.get(name)!(button, new MouseEvent('click'));

export function listenToClicks(failed: (error: unknown) => void): void {
  // A second click doesn't start the same thing again before it is done. Otherwise, a dialog could open twice.
  const busy = new WeakSet<HTMLElement>();
  document.addEventListener('click', (event) => {
    const button = (event.target as Element).closest<HTMLElement>('[data-do]');
    if (!button || button.matches(':disabled')) return;
    const action = actions.get(button.dataset.do!);
    if (!action) return;
    event.preventDefault();
    if (busy.has(button)) return;
    busy.add(button);
    void (async () => action(button, event))().catch(failed).finally(() => busy.delete(button));
  });
}

const EASE = 'cubic-bezier(0.2, 0.75, 0.2, 1)';
const drawn = new WeakMap<Element, string>();

export interface Entry {
  key: string;
  markup: Html;
  /** Brings a list inside of the entry up to date, which has entries of its own. */
  fillIn?: (element: HTMLElement) => void;
}

/**
 * Brings a list up to date. New entries unfold, those that are gone fold up, and the others stay as they are. Whoever uses
 * the keyboard keeps their place.
 */
export function sync(list: Element, entries: Entry[], animated = true): void {
  const moves = animated && !calm.matches && list.isConnected;
  const old = new Map(([...list.children] as HTMLElement[]).filter((child) => !child.classList.contains('leaving')).map((child) => [child.dataset.key!, child]));
  const wanted = new Set(entries.map(({ key }) => key));
  const stays = (element: Element): boolean => old.get((element as HTMLElement).dataset.key!) === element && wanted.has((element as HTMLElement).dataset.key!);
  /** The next one that stays. Those that are gone fold up between the others, at the place where they were. */
  const after = (element?: Element): Element | null => {
    let next = element ? element.nextElementSibling : list.firstElementChild;
    while (next && !stays(next)) next = next.nextElementSibling;
    return next;
  };
  let place: HTMLElement | undefined;
  for (const { key, markup, fillIn } of entries) {
    const known = old.get(key);
    let element = known;
    if (!known || drawn.get(known) !== markup.value) {
      element = make(markup);
      element.dataset.key = key;
      drawn.set(element, markup.value);
      if (known) {
        const giveTo = handOver(known);
        known.replaceWith(element);
        giveTo(element);
      }
      old.set(key, element);
    }
    fillIn?.(element!);
    const next = after(place);
    if (element !== next) {
      const giveTo = handOver(element!);
      list.insertBefore(element!, next);
      giveTo(element);
      if (!known && moves) unfold(element!);
    }
    place = element!;
  }
  for (const element of [...old.values()].filter((other) => !stays(other))) {
    const giveTo = handOver(element);
    let before = element.previousElementSibling;
    while (before && !stays(before)) before = before.previousElementSibling;
    const next = (after(element) ?? before) as HTMLElement | null;
    if (moves) void foldUp(element).then(() => element.remove());
    else element.remove();
    giveTo(next);
  }
  if (list.matches('[data-area]')) arrange(list);
}

function unfold(element: HTMLElement): void {
  const { height } = element.getBoundingClientRect();
  element.style.overflow = 'hidden';
  const animation = element.animate([{ height: '0px', minHeight: '0px', opacity: 0 }, { height: `${height}px`, minHeight: '0px', opacity: 1 }], { duration: 380, easing: EASE });
  void animation.finished.catch(() => undefined).then(() => element.style.removeProperty('overflow'));
}

async function foldUp(element: HTMLElement): Promise<void> {
  element.classList.add('leaving');
  element.inert = true;
  const { height } = element.getBoundingClientRect();
  element.style.overflow = 'hidden';
  await element.animate([{ height: `${height}px`, minHeight: '0px', opacity: 1 }, { height: '0px', minHeight: '0px', opacity: 0, paddingBlock: '0px' }], { duration: 300, easing: EASE, fill: 'forwards' }).finished.catch(() => undefined);
}

/**
 * While one view turns into the next one, the browser only shows pictures of them, and a click on a picture goes nowhere.
 * Whoever is that fast doesn't need to see the rest. So the pictures go, and what is below them gets the click.
 */
function letClicksThrough(running: ViewTransition): void {
  const press = (): void => {
    running.skipTransition();
    const pass = (event: MouseEvent): void => {
      const below = document.elementFromPoint(event.clientX, event.clientY) as HTMLElement | null;
      if (!below || below === event.target || !(event.target as Node).contains(below)) return;
      event.stopImmediatePropagation();
      below.closest<HTMLElement>('input, textarea, button, [tabindex]')?.focus();
      below.click();
    };
    addEventListener('click', pass, { capture: true, once: true });
  };
  addEventListener('pointerdown', press, { capture: true, once: true });
  void running.finished.catch(() => undefined).then(() => removeEventListener('pointerdown', press, true));
}

/** Changes the page, and lets the old view turn into the new one where the browser can do that. */
export async function transition(change: () => void, kind = 'page'): Promise<void> {
  // Below a dialog, nobody would see it, and pictures of a blurred page take a while on a computer without a graphics card.
  if (!document.startViewTransition || calm.matches || document.hidden || document.querySelector('dialog[open]')) {
    change();
    return;
  }
  document.documentElement.dataset.change = kind;
  // Some browsers only say much later that the page has changed, so this doesn't wait for them.
  const changed = Promise.withResolvers<void>();
  const running = document.startViewTransition(() => {
    try {
      change();
      changed.resolve();
    } catch (error) {
      changed.reject(error);
    }
  });
  running.ready.catch(() => undefined);
  letClicksThrough(running);
  // The new view matters more than the way to it. A computer that is too busy to draw goes there at once.
  const patience = setTimeout(() => running.skipTransition(), 500);
  void running.finished.catch(() => undefined).then(() => delete document.documentElement.dataset.change);
  await changed.promise.finally(() => clearTimeout(patience));
}

export const shake = (element: Element): void => {
  if (!calm.matches) element.animate([{ translate: '0' }, { translate: '-6px' }, { translate: '5px' }, { translate: '-3px' }, { translate: '0' }], { duration: 380 });
};

/** Waits until nothing new has come for a moment. */
export function settled<T extends unknown[]>(action: (...values: T) => void, pause = 160): (...values: T) => void {
  let timer = 0;
  return (...values) => {
    clearTimeout(timer);
    timer = window.setTimeout(() => action(...values), pause);
  };
}
