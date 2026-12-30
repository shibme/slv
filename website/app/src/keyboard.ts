/** What the keys do. They are the ones of the terminal interface, wherever both can do the same. */

import { all, one } from '../../src/client/dom.ts';
import { html } from '../../src/html.ts';
import { arrange, firstOf, focusOn, hasColumns, inSight, isKeyboardInUse, itemAround, neighbor, sideways, stopOf } from './areas.ts';
import { make } from './dom.ts';
import { leaveGuide, toggleGuide } from './guide.ts';
import { openPalette } from './palette.ts';
import { back, currentView, here, whenShown } from './router.ts';
import { report, say } from './toast.ts';
import { jumpToTree, leaveTree } from './tree.ts';

const ARROWS: Record<string, string> = { ArrowUp: 'ArrowUp', ArrowDown: 'ArrowDown', ArrowLeft: 'ArrowLeft', ArrowRight: 'ArrowRight', Home: 'Home', End: 'End', k: 'ArrowUp', j: 'ArrowDown' };
const TYPING = 'input:not([type=checkbox], [type=radio]), select, textarea, [contenteditable]';
/** Here, the browser or a part of the page needs the arrow keys. */
const OWN_ARROWS = `${TYPING}, [type=radio], [role=tab], pre, .guide-content, .guide-content *, .palette *`;

/** The first step into the list of a view, from anywhere else. */
function enter(key: string): HTMLElement | undefined {
  const area = document.querySelector('main [data-area=main]');
  const step = { ArrowDown: 1, ArrowUp: -1 }[key] as 1 | -1 | undefined;
  return area && step ? inSight(area, step) : undefined;
}

/** Returns false if the browser should do what it always does, such as moving the page. */
function move(key: string, target: HTMLElement, dialog?: HTMLDialogElement): boolean {
  if (target.matches(OWN_ARROWS)) return false;
  const step = { ArrowLeft: -1, ArrowRight: 1 }[key] as 1 | -1 | undefined;
  const menu = target.closest<HTMLDetailsElement>('details.menu');
  if (menu && target.matches('summary') && key === 'ArrowDown') {
    openMenu(menu);
    return true;
  }
  if (step && target.closest('.sheet-foot')) {
    const buttons = all('.sheet-foot button:not(:disabled)', dialog);
    buttons[buttons.indexOf(target) + step]?.focus();
    return true;
  }
  const area = target.closest<HTMLElement>('[data-area]');
  const special = area && step && sideways.get(area.dataset.area!);
  if (special) {
    special(itemAround(target)!, step);
    return true;
  }
  const next = area ? neighbor(area, target, key) : dialog || target.closest('.guide-panel') ? undefined : enter(key);
  if (next) focusOn(next);
  else if (step && !dialog) currentView()?.turn?.(step);
  return next !== undefined;
}

function openMenu(menu: HTMLDetailsElement): void {
  menu.open = true;
  const items = one('.menu-list', menu);
  arrange(items);
  focusOn(firstOf(items)!);
}

const openedMenu = (): HTMLDetailsElement | null => document.querySelector('details.menu[open]');

/** Esc leads out of everything, one step at a time. */
function leave(target: HTMLElement): void {
  const menu = openedMenu();
  if (menu) {
    menu.open = false;
    one('summary', menu).focus();
    return;
  }
  if (leaveTree() || leaveGuide()) return;
  if (!target.matches(TYPING) && !target.closest('main form')) {
    back().catch(report);
    return;
  }
  // Out of a field first. What is in there stays, unless it is only a search.
  const field = target as HTMLInputElement;
  if (field.type === 'search' && field.value) {
    field.value = '';
    field.dispatchEvent(new Event('input', { bubbles: true }));
    return;
  }
  const area = document.querySelector('main [data-area=main]');
  ((area && stopOf(area)) ?? one('main')).focus({ preventScroll: true });
}

/** Buttons with a key, outside of all lists */
const ELSEWHERE = '[data-hotkey]:not([data-area] *)';

/** The button for a key: first in the entry that has the focus, and then anywhere outside of the lists. */
function buttonFor(key: string, target: HTMLElement): HTMLElement | undefined {
  const entry = target.closest('[data-area] [data-key]');
  const isFor = ({ dataset }: HTMLElement): boolean => dataset.hotkey === key;
  const inEntry = entry && all('[data-hotkey]', entry).find(isFor);
  return inEntry || all(`:is(main, .top) ${ELSEWHERE}`).find((button) => isFor(button) && button.checkVisibility());
}

function press(button: HTMLElement): void {
  const menu = button.closest<HTMLDetailsElement>('details.menu');
  if (button.matches(':disabled')) say(button.title, 'note');
  else if (button instanceof HTMLInputElement) {
    button.focus();
    button.select();
  } else if (menu && button.matches('summary')) openMenu(menu);
  else button.click();
}

export function startKeyboard(refresh: () => Promise<void>): void {
  startHints();
  document.addEventListener('keydown', (event) => {
    const { key, altKey, shiftKey } = event;
    const target = event.target as HTMLElement;
    const letter = key.toLowerCase();
    const hasCommand = event.ctrlKey || event.metaKey;
    if (!here()) return;
    // The browser would load the page again, and that ends the session.
    if (key === 'F5' || (hasCommand && letter === 'r' && !altKey)) {
      event.preventDefault();
      refresh().catch(report);
      return;
    }
    if (hasCommand && letter === 'k') {
      event.preventDefault();
      openPalette();
      return;
    }
    if (event.defaultPrevented || event.isComposing || altKey) return;
    const dialog = all<HTMLDialogElement>('dialog[open]').at(-1);
    if (hasCommand) {
      if (key === 'Enter') dialog?.querySelector<HTMLElement>('.sheet-foot [type=submit]')?.click();
      return;
    }
    if (ARROWS[key] && !shiftKey && move(ARROWS[key], target, dialog)) {
      event.preventDefault();
      showHints();
      return;
    }
    // A dialog closes by itself.
    if (dialog) return;
    if (key === 'Escape') {
      event.preventDefault();
      leave(target);
      return;
    }
    if (target.matches(TYPING)) {
      // From a filter to what it has found
      const first = target.matches('[type=search]') && ['ArrowDown', 'Enter'].includes(key) && firstOf(one('main [data-area=main]'));
      if (!first) return;
      event.preventDefault();
      focusOn(first);
      showHints();
      return;
    }
    if ((key === 'Enter' || key === ' ') && target.matches('[data-item]:not(button)')) {
      event.preventDefault();
      const button = target.matches('[data-do]') ? target : target.querySelector<HTMLElement>('[data-enter]');
      if (button) press(button);
      return;
    }
    const tab = /^[1-9]$/.test(key) ? all('.top nav button')[Number(key) - 1] : undefined;
    const action = { '/': openPalette, '?': () => toggleGuide(true), t: () => void jumpToTree().catch(report) }[letter];
    const button = tab ?? buttonFor(letter, target);
    if (!action && !button) return;
    event.preventDefault();
    showHints();
    if (action) action();
    else press(button!);
  });
  // A menu closes when somebody has chosen something, or goes on elsewhere.
  document.addEventListener('click', ({ target }) => {
    const menu = openedMenu();
    if (menu && (!menu.contains(target as Node) || (target as Element).closest('.menu-list button'))) menu.open = false;
  });
  document.addEventListener('focusout', ({ relatedTarget }) => {
    const menu = openedMenu();
    if (menu && relatedTarget && !menu.contains(relatedTarget as Node)) menu.open = false;
  });
}

/* The line that says which keys there are, right where somebody is. It comes with the first key, and goes with the mouse. */
let line: HTMLElement;

type Hint = readonly [keys: string, text: string];

const hintOf = (button: HTMLElement): Hint => [button.dataset.hotkey!, button.dataset.hint ?? (button.title.replace(/ \(.\)$/, '') || button.textContent.trim())];

function hints(): Hint[] {
  const target = document.activeElement as HTMLElement | null;
  const area = target?.closest<HTMLElement>('[data-area]');
  const item = target && area && itemAround(target);
  const entry = item?.closest('[data-key]');
  const usable = (button: HTMLElement): boolean => button.checkVisibility() && !button.matches(':disabled');
  const own = entry ? all('[data-hotkey]', entry).filter(usable).map(hintOf) : [];
  // Where a key does something for the entry, it does nothing else.
  const others = all(`main ${ELSEWHERE}`).filter(usable).map(hintOf).filter(([key]) => !own.some(([other]) => other === key));
  const enters = item && (item.matches('[data-do]') ? 'Open' : entry?.querySelector<HTMLElement>('[data-enter]:not([data-hotkey])')?.textContent.trim());
  const kind = area?.dataset.area;
  // In the folders and in a menu, there is nothing else to do.
  const isApart = kind === 'tree' || kind === 'menu';
  // Letters are only letters there.
  if (target?.matches(TYPING)) return [['Esc', 'Leave the field']];
  if (target?.closest('.guide-panel')) return [['↑↓', 'Read'], ['?', 'Close the guide'], ['Esc', 'Back to the page']];
  const route = here();
  return [
    ...(item || document.querySelector('main [data-area=main] [data-item]') ? [[area && hasColumns(area) ? '↑↓←→' : '↑↓', 'Move'] as const] : []),
    ...(kind === 'tree' ? [['←→', 'Fold and unfold'] as const] : []),
    ...(enters ? [['↵', enters] as const] : []),
    ...own,
    ...(isApart ? [] : others),
    ...(document.body.classList.contains('has-tree') && !isApart ? [['t', 'Folders'] as const] : []),
    ...(currentView()?.turn ? [['←→', 'Previous and next part'] as const] : []),
    ...(route?.view === 'vaults' && !route.folder && !isApart ? [] : [['Esc', kind === 'menu' ? 'Close' : 'Back'] as const]),
  ];
}

function drawHints(): void {
  if (!document.body.classList.contains('keys')) return;
  const text = html`${hints().map(([keys, words]) => html`<span>${(/^[↑↓←→]+$/.test(keys) ? [...keys] : [keys]).map((key) => html`<kbd>${key}</kbd>`)}${words}</span>`)}`;
  line.replaceChildren(...make(html`<p>${text}</p>`).childNodes);
}

function showHints(): void {
  document.body.classList.add('keys');
  drawHints();
}

function startHints(): void {
  line = make(html`<p class="hints" aria-hidden="true"></p>`);
  one('.frame').append(line);
  document.addEventListener('focusin', ({ target }) => {
    if (isKeyboardInUse() && (target as Element).closest('[data-area]')) showHints();
    else drawHints();
  });
  document.addEventListener('pointerdown', () => document.body.classList.remove('keys'));
  whenShown(() => queueMicrotask(drawHints));
}
