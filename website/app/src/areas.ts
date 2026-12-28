/**
 * Lists and grids are one stop for the Tab key. Inside of them, the arrow keys move.
 *
 * An area is an element with `data-area`. What takes the focus in it has `data-item`. Its buttons are in the same entry of
 * the list, the one with `data-key`, and are not a stop of their own.
 */

import { all } from '../../src/client/dom.ts';

/** A vault can have thousands of secrets, so nothing here looks at more of them than it has to. */
const isThere = (item: Element): boolean => !item.closest('.leaving') && item.checkVisibility();

/** The items from one on, or from the first or last one, in the order of the page or against it. */
function* walk(area: Element, from?: Element, step: 1 | -1 = 1): Generator<HTMLElement> {
  const items = all('[data-item]', area);
  let index = from ? items.indexOf(from as HTMLElement) + step : step > 0 ? 0 : items.length - 1;
  for (; items[index]; index += step) if (isThere(items[index]!)) yield items[index]!;
}

export const firstOf = (area: Element): HTMLElement | undefined => walk(area).next().value ?? undefined;

/** The item that Tab leads to. */
export function stopOf(area: Element): HTMLElement | undefined {
  const stop = area.querySelector<HTMLElement>('[data-item][tabindex="0"]');
  return stop && isThere(stop) ? stop : undefined;
}

const entryOf = (item: Element): Element => item.closest('[data-key]') ?? item;

/** The item that an element belongs to: a row for its buttons, and itself for a card that is a button. */
export const itemAround = (element: Element): HTMLElement | null => element.closest<HTMLElement>('[data-item]') ?? element.closest('[data-area] [data-key]')?.querySelector<HTMLElement>('[data-item]') ?? null;

export function setStop(item: HTMLElement): void {
  for (const other of all('[data-item][tabindex="0"]', item.closest('[data-area]')!)) other.tabIndex = -1;
  item.tabIndex = 0;
}

/** Makes sure that every area is exactly one stop. */
export function arrange(area: Element): void {
  const now = [...area.querySelectorAll('[aria-current]')].find((item) => item.matches('[data-item]') && isThere(item)) as HTMLElement | undefined;
  const item = stopOf(area) ?? now ?? firstOf(area);
  if (item) setStop(item);
}
export const arrangeAll = (inside: ParentNode): void => all('[data-area]', inside).forEach(arrange);

/** Moves the focus. The page only scrolls as far as it has to, and at once, because the next key may come soon. */
export function focusOn(item: HTMLElement): void {
  item.focus({ preventScroll: true });
  item.scrollIntoView({ block: 'nearest', behavior: 'instant' });
}

const placeOf = (item: HTMLElement): DOMRect => entryOf(item).getBoundingClientRect();
const isBeside = (item: DOMRect, other: DOMRect): boolean => Math.abs((item.top + item.bottom) / 2 - (other.top + other.bottom) / 2) < item.height / 2;
const distance = (item: DOMRect, other: DOMRect): number => Math.abs(item.left + item.right - other.left - other.right);

/** The item above or below, as somebody sees it: there may be one column, or several. */
function beyond(area: Element, item: HTMLElement, step: 1 | -1): HTMLElement | undefined {
  const own = placeOf(item);
  let row: DOMRect | undefined;
  let best: { item: HTMLElement; far: number } | undefined;
  for (const other of walk(area, item, step)) {
    const place = placeOf(other);
    if (!row && isBeside(own, place)) continue;
    // One row further is too far.
    if (row && !isBeside(row, place)) break;
    row ??= place;
    const far = distance(own, place);
    if (!best || far < best.far) best = { item: other, far };
  }
  return best?.item;
}

/** Areas where the arrow keys to the left and to the right do something of their own, by their names. */
export const sideways = new Map<string, (item: HTMLElement, step: 1 | -1) => void>();

export function hasColumns(area: Element): boolean {
  const [first, second] = walk(area);
  return Boolean(first && second && isBeside(placeOf(first), placeOf(second)));
}

/** What one of the arrow keys leads to, or nothing at the edge. */
export function neighbor(area: Element, from: HTMLElement, key: string): HTMLElement | undefined {
  if (key === 'Home') return firstOf(area);
  if (key === 'End') return walk(area, undefined, -1).next().value ?? undefined;
  const item = itemAround(from);
  if (!item) return firstOf(area);
  if (key === 'ArrowDown') return beyond(area, item, 1);
  if (key === 'ArrowUp') return beyond(area, item, -1);
  // To the side, there are the buttons of an item first, and then the item in the next column.
  const step = key === 'ArrowRight' ? 1 : -1;
  const parts = [item, ...all<HTMLButtonElement>('button:not(:disabled)', entryOf(item)).filter((button) => button !== item && button.checkVisibility())];
  return parts[parts.indexOf(from) + step] ?? (hasColumns(area) ? (walk(area, item, step).next().value ?? undefined) : undefined);
}

/** The first item on the screen, or the next one in that direction. */
export function inSight(area: Element, step: 1 | -1): HTMLElement | undefined {
  const isAbove = (item: HTMLElement): boolean => item.getBoundingClientRect().bottom < 90;
  const isBelow = (item: HTMLElement): boolean => item.getBoundingClientRect().top > innerHeight - 30;
  const stop = stopOf(area);
  if (stop && !isAbove(stop) && !isBelow(stop)) return stop;
  let last: HTMLElement | undefined;
  for (const item of walk(area)) {
    if (!isAbove(item)) return step > 0 || !isBelow(item) ? item : last;
    last = item;
  }
  return step < 0 ? last : undefined;
}

/**
 * Another element takes the place of an entry. If Tab led to the old one, it leads to the new one now, and if the old one
 * had the focus, the new one gets it. Call this before the old one is gone, and what it returns after that.
 */
export function handOver(from: HTMLElement): (to?: HTMLElement | null) => void {
  const itemIn = (entry: HTMLElement): HTMLElement | null => (entry.matches('[data-item]') ? entry : entry.querySelector<HTMLElement>('[data-item]'));
  const old = itemIn(from);
  const active = from.contains(document.activeElement) ? (document.activeElement as HTMLElement) : undefined;
  return (to) => {
    const item = to && itemIn(to);
    if (!item) return;
    if (old?.tabIndex === 0) item.tabIndex = 0;
    if (!active) return;
    const action = active === old ? undefined : active.dataset.do;
    ((action && to.querySelector<HTMLElement>(`[data-do="${action}"]:not(:disabled)`)) || item).focus({ preventScroll: true });
  };
}

/** Remembers what has the focus. What this returns gives it back, or to what is at its place then. */
export function keepPlace(): () => void {
  const before = document.activeElement as HTMLElement | null;
  const area = before?.closest('[data-area]');
  const menu = before?.closest('details')?.querySelector('summary');
  return () => {
    // A row that somebody has just removed is still folding up.
    const isThere = before !== document.body && before?.isConnected && !before.closest('.leaving') && before.checkVisibility();
    const next = isThere ? before : (menu ?? (area?.isConnected ? stopOf(area) : undefined) ?? document.querySelector<HTMLElement>('main'));
    next?.focus({ preventScroll: true });
  };
}
export const hasNoFocus = (): boolean => !document.activeElement || document.activeElement === document.body;

document.addEventListener('focusin', ({ target }) => {
  const item = target instanceof Element ? itemAround(target) : null;
  if (item?.closest('[data-area]')) setStop(item);
});

let isByKey = false;
const setByKey = (value: boolean) => (): void => void (isByKey = value);
document.addEventListener('keydown', setByKey(true), true);
document.addEventListener('pointerdown', setByKey(false), true);
/** True if somebody has used the keyboard last, and not the mouse. */
export const isKeyboardInUse = (): boolean => isByKey;
