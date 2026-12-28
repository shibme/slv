import { html, type Html } from '../../src/html.ts';
import { icon, type IconName } from '../../src/icons.ts';
import { arrangeAll, hasNoFocus, keepPlace } from './areas.ts';
import { build, make, setText, shake, when } from './dom.ts';
import { Refusal } from './connection.ts';
import { report } from './toast.ts';
import { topic } from './guide.ts';

export interface Dialog {
  element: HTMLDialogElement;
  form: HTMLFormElement;
  close: () => void;
  /** Shows a problem next to the buttons. */
  complain: (text: string) => void;
  value: (name: string) => string;
  checked: (name: string) => boolean;
  /** Changes what the main button says, and whether it does anything. */
  offer: (text: string, isPossible?: boolean) => void;
}

interface Settings {
  title: string;
  icon: IconName;
  body: Html;
  /** What the main button says. Without it, there is only one to close the dialog. */
  submit?: string;
  cancel?: string;
  isDanger?: boolean;
  isWide?: boolean;
  /** The section of the guide that explains this. */
  guide?: string;
  start?: (dialog: Dialog) => void;
  /** The dialog closes when this is done, unless it returns false. */
  act?: (dialog: Dialog) => Promise<unknown>;
  closed?: () => void;
}

/** Something that belongs to a dialog and may be written on a line of its own, such as the command for it. */
export function openDialog({ title, icon: symbol, body, submit, cancel = submit ? 'Cancel' : 'Close', isDanger, isWide, guide, start, act, closed }: Settings): Dialog {
  const giveBack = keepPlace();
  const element = make<HTMLDialogElement>(html`<dialog class="sheet${isWide && ' wide'}" aria-label="${title}"><form method="dialog" novalidate autocomplete="off">
<header class="sheet-head"><span class="sheet-icon">${icon(symbol)}</span><h2>${title}</h2>${guide && html`<button type="button" class="tool" data-do="dialog-guide" data-section="${guide}" aria-expanded="false" aria-label="Explain this" title="Explain this">${icon('help')}</button>`}<button type="button" class="tool" data-do="dialog-leave" aria-label="Close" title="Close (Esc)">${icon('close')}</button></header>
<div class="sheet-main"><div class="sheet-body">${body}</div></div>
<footer class="sheet-foot"><p class="sheet-problem" role="alert"></p><button type="button" class="button" data-do="dialog-close">${cancel}</button>${submit && html`<button type="submit" class="button ${isDanger ? 'danger' : 'primary'}"><span>${submit}</span></button>`}</footer>
</form></dialog>`);
  const form = element.querySelector('form')!;
  const problem = element.querySelector('.sheet-problem')!;
  const field = (name: string): HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement | null => form.querySelector(`[name="${name}"]`);
  const dialog: Dialog = {
    element,
    form,
    close: () => {
      if (!element.open) return;
      element.classList.add('leaving');
      setTimeout(() => element.close(), matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 170);
    },
    complain: (text) => {
      problem.textContent = text;
      if (text) shake(element.querySelector('.sheet-foot')!);
    },
    value: (name) => {
      const input = field(name);
      return input instanceof HTMLInputElement && input.type === 'radio' ? (form.querySelector<HTMLInputElement>(`[name="${name}"]:checked`)?.value ?? '') : (input?.value ?? '');
    },
    checked: (name) => (field(name) as HTMLInputElement | null)?.checked ?? false,
    offer: (text, isPossible = true) => {
      const button = element.querySelector<HTMLButtonElement>('.sheet-foot [type=submit]')!;
      setText(button.querySelector('span')!, text);
      button.disabled = !isPossible;
    },
  };
  let isBusy = false;
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    if (isBusy || !act) return;
    isBusy = true;
    dialog.complain('');
    element.classList.add('busy');
    act(dialog)
      .then((result) => {
        if (result !== false) dialog.close();
      })
      .catch((error: unknown) => {
        if (error instanceof Refusal && error.kind === 'ended') return;
        if (!(error instanceof Refusal)) report(error);
        else if (error.kind !== 'declined') dialog.complain(error.message.charAt(0).toUpperCase() + error.message.slice(1));
      })
      .finally(() => {
        isBusy = false;
        element.classList.remove('busy');
      });
  });
  // A click next to the dialog closes it, but not if somebody has only let go of the mouse there.
  let pressedOutside = false;
  element.addEventListener('pointerdown', ({ target }) => (pressedOutside = target === element));
  element.addEventListener('click', ({ target }) => {
    if (target === element && pressedOutside && !hasInput(form)) dialog.close();
  });
  // Esc asks once before something is gone that somebody has typed. The button to cancel says it clearly enough, and what
  // only shows something can't lose anything.
  let isWarned = false;
  element.addEventListener('cancel', (event) => {
    event.preventDefault();
    if (isBusy) return;
    if (!submit || !hasInput(form) || isWarned || 'agreed' in element.dataset) {
      dialog.close();
      return;
    }
    isWarned = true;
    dialog.complain(`What you have typed is gone then. ${event.isTrusted ? 'Press Esc' : 'Click'} once more to close this.`);
    form.addEventListener('input', () => {
      isWarned = false;
      dialog.complain('');
    }, { once: true });
  });
  element.addEventListener('close', () => {
    // What was typed is gone along with the dialog.
    form.reset();
    const toasts = element.querySelector('.toasts');
    if (toasts) document.body.append(toasts);
    element.remove();
    if (hasNoFocus()) giveBack();
    closed?.();
  });
  document.body.append(element);
  element.showModal();
  start?.(dialog);
  arrangeAll(form);
  // Where something can get lost, Enter alone doesn't do it.
  const button = form.querySelector<HTMLElement>(`.sheet-foot .button${isDanger ? '' : ':last-child'}`);
  const first = form.querySelector<HTMLElement>('[autofocus]') ?? form.querySelector<HTMLElement>('.sheet-body :is(input, textarea, select):not([type=hidden])') ?? button;
  first?.focus();
  return dialog;
}

const hasInput = (form: HTMLFormElement): boolean => [...form.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input:not([type=checkbox], [type=radio], [type=search]), textarea')].some(({ value, defaultValue }) => value !== defaultValue);

/** True if a reload would lose something that somebody has typed. */
export const hasUnsaved = (): boolean => [...document.querySelectorAll('form')].some(hasInput);

/** The same for the dialog that is open. One that is busy has everything that it needs. */
export function unsavedDialog(): string | undefined {
  const element = [...document.querySelectorAll('dialog.sheet[open]:not(.busy)')].at(-1);
  const form = element?.querySelector<HTMLFormElement>('form:has([type=submit])');
  return form && hasInput(form) ? `What you have typed in “${element!.ariaLabel}” isn’t saved.` : undefined;
}

/** Asks before something can't be undone. */
export const confirm = (title: string, text: string | Html, submit: string, act: () => Promise<unknown>, symbol: IconName = 'trash'): Dialog =>
  openDialog({ title, icon: symbol, body: html`<div class="sheet-text"><p>${text}</p></div>`, submit, isDanger: true, act });

/** A question with two answers. Closing it is a no. */
export const askWhether = (title: string, text: string, submit: string): Promise<boolean> =>
  new Promise((resolve) => {
    let isAgreed = false;
    openDialog({
      title,
      icon: 'pencil',
      body: html`<div class="sheet-text"><p>${text}</p></div>`,
      submit,
      cancel: 'Stay here',
      isDanger: true,
      act: async () => void (isAgreed = true),
      closed: () => resolve(isAgreed),
    });
  });

when({
  'dialog-leave': (button) => button.closest('dialog')!.dispatchEvent(new Event('cancel', { cancelable: true })),
  'dialog-close': (button) => {
    const element = button.closest('dialog')!;
    element.dataset.agreed = '';
    element.dispatchEvent(new Event('cancel', { cancelable: true }));
  },
  'dialog-guide': (button) => {
    const element = button.closest('dialog')!;
    const known = element.querySelector('.sheet-guide');
    button.setAttribute('aria-expanded', String(!known));
    element.classList.toggle('explained', !known);
    if (known) known.remove();
    else element.querySelector('.sheet-main')!.append(build(html`<aside class="sheet-guide prose">${topic(button.dataset.section!)}</aside>`));
  },
});
