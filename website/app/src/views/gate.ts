/** Everything before somebody is in, and after they have left. */

import field from '../../../src/client/field.ts';
import { calm, one, wave } from '../../../src/client/dom.ts';
import { scramble } from '../../../src/client/scramble.ts';
import { html, type Html } from '../../../src/html.ts';
import { icon, lock, logo } from '../../../src/icons.ts';
import type { End } from '../connection.ts';
import { fill, make } from '../dom.ts';

type Reason = End | 'no-link' | 'reloaded' | 'old-browser';

const ENTER = html`Press <kbd>Enter</kbd> in the terminal with SLV to get a new link.`;
const ENDS: Record<Reason, { title: string; text: Html; isOver?: boolean }> = {
  'no-link': { title: 'Open SLV from your terminal', text: html`Only a link from there opens this page. Go to the folder with your vaults and start it:`, isOver: true },
  'old-browser': { title: 'This browser is too old', text: html`It can’t encrypt the connection to SLV. Use a current version of Chrome, Edge, Firefox or Safari.` },
  reloaded: { title: 'The reload has ended the session', text: html`The key for the connection was only in the memory of this page, and nowhere else. ${ENTER}` },
  lost: { title: 'SLV isn’t there any more', text: html`The connection has ended, and this page has forgotten everything that it knew. If SLV is still running, press <kbd>Enter</kbd> in its terminal. If not, start it again:`, isOver: true },
  unknown: { title: 'This link doesn’t work any more', text: html`Every link works only once. Your terminal shows the current one. If not, press <kbd>Enter</kbd> there to get a new one.` },
  unreadable: { title: 'Something was wrong with the connection', text: html`A message arrived that nobody can read, so SLV has closed the connection. ${ENTER}` },
  twice: { title: 'Somebody has used this link twice', text: html`If that wasn’t you, somebody else has it. SLV has closed the connection at once, and the link is worthless now. ${ENTER}` },
  declined: { title: 'You have refused this page', text: html`It got nothing. ${ENTER}` },
  stranger: { title: 'This browser belongs to somebody else', text: html`SLV only talks to programs of the user who has started it.` },
  idle: { title: 'Locked', text: html`Nobody has used SLV for a while, so it has closed the connection and forgotten your key. Press <kbd>Enter</kbd> in its terminal to open it again.` },
  'new-link': { title: 'SLV is open somewhere else', text: html`There is a newer link, and only one page at a time can be connected.` },
  finished: { title: 'The session has ended', text: html`This page has forgotten everything that it knew. ${ENTER}` },
  quit: { title: 'SLV has ended', text: html`This page has forgotten everything that it knew. To go on, start it again:`, isOver: true },
};

let gate: HTMLElement | undefined;

/** The wall of encrypted letters, with the logo in front of it. */
function open(state: string): HTMLElement {
  gate ??= document.querySelector<HTMLElement>('#gate') ?? undefined;
  if (!gate?.querySelector('canvas')) {
    const fresh = make(html`<div class="gate" id="gate"><canvas class="gate-field" aria-hidden="true"></canvas><div class="gate-first"><div class="emblem"><div>${logo('gate')}</div></div><div class="gate-card" role="status" aria-live="polite"></div></div></div>`);
    if (gate) gate.replaceWith(fresh);
    else document.body.append(fresh);
    gate = fresh;
    field(one<HTMLElement>('canvas', gate));
  }
  gate.dataset.state = state;
  return one('.gate-card', gate);
}

export function showConnecting(): void {
  fill(open('connecting'), html`<p class="gate-step"><span class="dots"><i></i><i></i><i></i></span>Agreeing on a key with SLV</p>`);
}

/** Both sides have the same key now. Only the user can tell whether it is the right SLV. */
export function showComparison(sessionId: string): void {
  const card = open('compare');
  fill(
    card,
    html`<h1>Does your terminal show the same ID?</h1>
<div class="gate-map" aria-hidden="true"><span>${icon('laptop')}This page</span><i></i><b>${lock()}</b><i></i><span>${icon('terminal')}Your terminal</span></div>
<output class="session-id" aria-label="Session ID: ${[...sessionId.replace('-', '')].join(' ')}">${sessionId}</output>
<p class="gate-text">Then press <kbd>Enter</kbd> there. Now you know that this page talks to your own SLV, and that nobody is in between.</p>
<p class="gate-note">Until you agree, this page gets nothing, not even the names of your vaults.</p>`,
  );
  const id = one('.session-id', card);
  id.textContent = 'XXXX-XXXX';
  scramble(id, sessionId, 900);
}

/** The lock opens, and the page behind it appears. */
export async function showWelcome(): Promise<void> {
  if (!gate) return;
  gate.dataset.state = 'open';
  const heading = gate.querySelector('h1');
  if (heading) heading.textContent = 'Connected';
  const symbol = gate.querySelector('.gate-map b') ?? gate;
  wave('open', symbol);
  if (!calm.matches) await new Promise((resolve) => setTimeout(resolve, 820));
}

export function removeGate(): void {
  gate?.remove();
  gate = undefined;
}

export function showEnd(reason: Reason): void {
  const { title, text, isOver } = ENDS[reason];
  const card = open('ended');
  fill(card, html`<span class="gate-lock">${lock()}</span><h1>${title}</h1><p class="gate-text">${text}</p>${isOver && html`<div class="cli-code"><pre><code>slv web</code></pre><button type="button" class="copy" data-do="copy-code" aria-label="Copy the command">${icon('copy')}${icon('check')}</button></div>`}`);
  document.title = `${title} – SLV`;
  wave('locked', one('.gate-lock', card));
}
