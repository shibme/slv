/** What stands between the user and their secrets, and what they can do about it. */

import { html, type Html } from '../../src/html.ts';
import { icon, lock } from '../../src/icons.ts';
import { list } from './format.ts';
import { nameOf } from './parts.ts';
import { state } from './session.ts';
import type { Vault } from './types.ts';

export function advice(): Html | false {
  const { me } = state();
  if (me.status === 'open') return false;
  if (me.status === 'closed')
    return html`<div class="advice">${lock()}<div><strong>${me.environment?.name ? `Your environment ${me.environment.name} isn’t open` : 'Your environment isn’t open'}</strong><p>You can add secrets, but not read any. ${me.problem}</p></div><button type="button" class="button primary" data-do="open-environment">${icon('key')}Open it</button></div>`;
  return html`<div class="advice">${icon('person')}<div><strong>You have no environment yet</strong><p>You can add secrets to every vault. To read them, you need a key of your own, and a reader who gives you access.</p></div><button type="button" class="button primary" data-do="new-self">${icon('plus')}Create your environment</button></div>`;
}

/** For a vault that somebody else has to open for the user */
export function adviceFor(vault: Vault): Html | false {
  const { me } = state();
  if (vault.isOpen) return false;
  if (me.status !== 'open') return advice();
  const names = vault.readers.filter(({ isKnown, isRoot }) => isKnown && !isRoot).map(nameOf);
  const helpers = names.length > 3 ? [...names.slice(0, 3), 'others'] : names;
  return html`<div class="advice">${lock()}<div><strong>You can add secrets here, but not read any</strong><p>${helpers.length ? `${list(helpers)} can give you access.` : 'Somebody who reads this vault can give you access.'} They need your definition for that. It has your name and your public key in it, and nothing secret.</p></div>${me.isRegistered && html`<button type="button" class="button primary" data-do="copy-definition" data-id="${me.environment?.key ?? ''}">${icon('copy')}Copy your definition</button>`}</div>`;
}
