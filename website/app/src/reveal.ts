/** Values that somebody can read for a moment. */

import { calm, one } from '../../src/client/dom.ts';
import { scramble, settle } from '../../src/client/scramble.ts';
import { html, type Html } from '../../src/html.ts';
import { icon } from '../../src/icons.ts';
import { say } from './toast.ts';

/** As long as in the terminal interface */
const SHOWN_FOR = 10_000;

export interface Value {
  value: string;
  isText: boolean;
}

/** The rows with a value that somebody can read right now, and what hides it again. */
const shown = new Map<HTMLElement, () => void>();

export const isShown = (row: HTMLElement): boolean => shown.has(row);
export const hide = (row: HTMLElement): void => shown.get(row)?.();
export const hideAll = (): void => shown.forEach((hideOne) => hideOne());

/** The button for that. The ring around it shows how long the value stays readable. */
export const eye = (action: string, name: string, more: Html): Html => html`<button type="button" class="tool eye" data-do="${action}" data-enter tabindex="-1" aria-pressed="false" aria-label="Show ${name}" ${more}><svg class="ring" viewBox="0 0 36 36" aria-hidden="true"><circle cx="18" cy="18" r="16" pathLength="1"/></svg>${icon('eye')}${icon('hide')}</button>`;

/** Shows the value of a row. After a while, the text that hides it comes back. */
export function show(row: HTMLElement, { value, isText }: Value, cover: string): void {
  const code = one('[data-value]', row);
  const button = one('.eye', row);
  const isLong = value.length > 160 || value.includes('\n');
  const mark = (isReadable: boolean): void => {
    row.classList.toggle('shown', isReadable);
    row.classList.toggle('long', isReadable && isLong);
    button.setAttribute('aria-pressed', String(isReadable));
    button.title = isReadable ? 'Hide (x)' : 'Show (x)';
  };
  row.style.setProperty('--shown-for', `${SHOWN_FOR}ms`);
  mark(true);
  if (isLong) {
    settle(code, value);
    if (!calm.matches) code.animate([{ opacity: 0 }, { opacity: 1 }], 300);
  } else scramble(code, value, 460);
  if (!isText) say('This value isn’t text, so you see it as Base64.', 'note');
  const hideIt = (): void => {
    clearTimeout(timer);
    shown.delete(row);
    mark(false);
    scramble(code, cover, 420);
  };
  const timer = window.setTimeout(hideIt, SHOWN_FOR);
  shown.set(row, hideIt);
}

document.addEventListener('visibilitychange', () => {
  if (document.hidden) hideAll();
});
