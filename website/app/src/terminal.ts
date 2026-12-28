/** Some questions are only asked in the terminal: passwords, and everything that a page alone must not decide. */

import { html } from '../../src/html.ts';
import { icon } from '../../src/icons.ts';
import { make, when } from './dom.ts';
import { ask } from './session.ts';

/** Shows that the terminal waits for an answer, until there is one. */
export async function inTerminal<T>(text: string, work: Promise<T>): Promise<T> {
  const element = make<HTMLDialogElement>(html`<dialog class="terminal-wait" aria-label="Look at your terminal"><div class="window"><div class="window-bar"><i></i><i></i><i></i><span>slv web</span></div><p class="terminal-line"><b>›</b> <span class="terminal-dots"></span></p></div><h2>${icon('terminal')}Look at your terminal</h2><p>${text}</p><button type="button" class="button" data-do="terminal-cancel">Cancel</button></dialog>`);
  element.addEventListener('cancel', (event) => {
    event.preventDefault();
    void ask('cancel');
  });
  document.body.append(element);
  // If nothing has to be asked, it doesn't flash.
  const timer = setTimeout(() => element.showModal(), 260);
  try {
    return await work;
  } finally {
    clearTimeout(timer);
    element.remove();
  }
}

when({ 'terminal-cancel': () => ask('cancel') });
