import { html, type Html } from '../../src/html.ts';
import { icon, type IconName } from '../../src/icons.ts';
import { make } from './dom.ts';
import { Refusal } from './connection.ts';

type Kind = 'good' | 'bad' | 'note';
const SYMBOLS: Record<Kind, IconName> = { good: 'check', bad: 'shield', note: 'idea' };

function region(): HTMLElement {
  const known = document.querySelector<HTMLElement>('.toasts');
  // Above dialogs as well, which cover everything else.
  const host = document.querySelector('dialog[open]:last-of-type') ?? document.body;
  if (known?.parentElement === host) return known;
  const list = known ?? make(html`<div class="toasts" role="status" aria-live="polite"></div>`);
  host.append(list);
  return list;
}

/** Says something at the edge of the page. Whatever is bad stays longer. */
export function say(text: string | Html, kind: Kind = 'good'): void {
  const toast = make(html`<div class="toast ${kind}">${icon(SYMBOLS[kind])}<p>${text}</p><button type="button" aria-label="Close">${icon('close')}</button></div>`);
  const list = region();
  while (list.children.length > 3) list.firstElementChild!.remove();
  list.append(toast);
  const leave = (): void => {
    toast.classList.add('leaving');
    setTimeout(() => toast.remove(), 260);
  };
  const timer = setTimeout(leave, kind === 'good' ? 3200 : 9000);
  toast.addEventListener('click', () => {
    clearTimeout(timer);
    leave();
  });
}

/** Tells why something didn't work, unless the user knows already. */
export function report(error: unknown): void {
  if (error instanceof Refusal && ['ended', 'declined'].includes(error.kind)) return;
  if (!(error instanceof Refusal)) console.error(error);
  const text = error instanceof Error ? error.message : String(error);
  say(text.charAt(0).toUpperCase() + text.slice(1), 'bad');
}
