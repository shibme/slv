/** Who can become a reader, and how somebody chooses them. */

import { html, type Html } from '../../src/html.ts';
import { icon } from '../../src/icons.ts';
import { one } from '../../src/client/dom.ts';
import { firstOf, focusOn } from './areas.ts';
import { settled, sync } from './dom.ts';
import { kindOf, nameOf, symbolOf } from './parts.ts';
import { ask } from './session.ts';
import { report } from './toast.ts';
import type { Environment, People } from './types.ts';

export const loadPeople = (isDue = false): Promise<People> => ask<People>('environments', { isDue }, { quiet: isDue });

/** Everybody that SLV knows, first the user, then the spare key, then all others. */
export function everybody({ self, inUse, root, list }: People): Environment[] {
  const known = new Map<string, Environment>();
  for (const env of [self, inUse, root, ...list]) if (env && !known.has(env.owner)) known.set(env.owner, env);
  return [...known.values()];
}

const matches = ({ name, email, type, tags }: Environment, query: string): boolean => [name, email, type, ...(tags ?? [])].join('\n').toLowerCase().includes(query);

const stranger = (key: string): Environment => ({ key, owner: key, name: null, email: null, type: null, tags: null, isQuantumSafe: key.length > 200, isKnown: false, isMe: false, isRoot: false });

interface Cluster {
  name: string;
  environment: Environment;
}

export interface Picker {
  chosen: () => Environment[];
}

export const pickerField = (label: string): Html => html`<div class="picker field full"><span class="picker-label">${label}</span>
<div class="picker-search">${icon('search')}<input type="search" name="reader" aria-label="Search for readers" placeholder="Name, email or tag. Or paste a public key or a definition" autocomplete="off" spellcheck="false"></div>
<ul class="picker-chosen" aria-label="Chosen" data-area="chosen" hidden></ul>
<ul class="picker-list" role="listbox" aria-multiselectable="true" aria-label="${label}" data-area="people"></ul>
<p class="picker-empty" hidden></p>
<button type="button" class="more picker-cluster">${icon('cube')}Use the environment of the cluster that kubectl is connected to</button></div>`;

/** Lets somebody choose readers. Those who can read the vault already are shown, but can't be chosen. */
export function startPicker(area: Element, people: People, { chosen = [], present = new Set() }: { chosen?: Environment[]; present?: Set<string> }, changed: (chosen: Environment[]) => void): Picker {
  const field = one(' .picker', area);
  const input = one<HTMLInputElement>('input', field);
  const list = one('.picker-list', field);
  const empty = one('.picker-empty', field);
  const chips = one('.picker-chosen', field);
  const candidates = new Map(everybody(people).map((env) => [env.owner, env]));
  const picked = new Set(chosen.map(({ owner }) => owner));
  for (const env of chosen) candidates.set(env.owner, env);

  function draw(animated = false): void {
    const query = input.value.trim().toLowerCase();
    const isKey = query.startsWith('slv_');
    const found = [...candidates.values()].filter((env) => !query || isKey || picked.has(env.owner) || matches(env, query));
    sync(
      list,
      found.slice(0, 60).map((env) => {
        const isPresent = present.has(env.owner);
        const isPicked = picked.has(env.owner) || isPresent;
        return {
          key: env.owner,
          markup: html`<li role="option" data-item tabindex="-1" aria-selected="${String(isPicked)}" aria-disabled="${String(isPresent)}" class="person"><span class="person-icon">${icon(symbolOf(env))}</span><span class="person-text"><strong>${nameOf(env)}</strong><small>${isPresent ? 'Can read it already' : [kindOf(env), env.email, ...(env.tags ?? [])].filter(Boolean).join(' · ')}</small></span><span class="person-mark">${icon('check')}</span></li>`,
        };
      }),
      animated,
    );
    // Whoever is chosen stays in sight, also when the list shows others.
    const names = result();
    const wasInChips = chips.contains(document.activeElement);
    sync(chips, names.map((env) => ({ key: env.owner, markup: html`<li><button type="button" class="chip" data-item tabindex="-1" data-owner="${env.owner}" aria-label="Don’t choose ${nameOf(env)}">${icon(symbolOf(env))}${nameOf(env)}${icon('close')}</button></li>` })), false);
    chips.hidden = names.length === 0;
    if (wasInChips && !names.length) input.focus();
    empty.hidden = found.length > 0;
    empty.textContent = people.profile ? 'Nobody in your profile has this name. You can also paste a public key.' : 'You have no profile with the names of your team. Paste a public key or a definition.';
  }

  function toggle(owner: string): void {
    if (present.has(owner)) return;
    if (!picked.delete(owner)) picked.add(owner);
    draw();
    changed(result());
  }

  /** A key that somebody has pasted becomes a candidate, and is chosen at once. */
  const read = settled(async (text: string) => {
    if (!/^SLV_(EPK|EDS)_\w+$/.test(text)) return;
    try {
      let env = [...candidates.values()].find(({ key }) => key === text) ?? stranger(text);
      if (text.startsWith('SLV_EDS_')) env = (await ask<{ environment: Environment }>('environment.read', { definition: text })).environment;
      candidates.set(env.owner, env);
      if (!present.has(env.owner)) picked.add(env.owner);
      input.value = '';
      draw(true);
      changed(result());
    } catch (error) {
      report(error);
    }
  }, 60);

  const result = (): Environment[] => [...picked].map((owner) => candidates.get(owner)!).filter(Boolean);
  input.addEventListener('input', () => {
    draw();
    void read(input.value.trim());
  });
  chips.addEventListener('click', ({ target }) => {
    const chip = (target as Element).closest<HTMLElement>('[data-owner]');
    if (chip) toggle(chip.dataset.owner!);
  });
  list.addEventListener('click', ({ target }) => {
    const item = (target as Element).closest<HTMLElement>('[data-key]');
    if (item) toggle(item.dataset.key!);
  });
  list.addEventListener('keydown', (event) => {
    const item = event.target as HTMLElement;
    if (event.key === 'ArrowUp' && item === list.firstElementChild) {
      event.preventDefault();
      input.focus();
    }
    if ((event.key === ' ' || event.key === 'Enter') && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      toggle(item.dataset.key!);
    }
  });
  input.addEventListener('keydown', (event) => {
    // The first time, Esc only empties the search. Not every browser does that by itself.
    if (event.key === 'Escape' && input.value) {
      event.preventDefault();
      input.value = '';
      draw();
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      const first = firstOf(list);
      if (first) focusOn(first);
    }
    // The only one that is left is the one that somebody means.
    if (event.key === 'Enter' && input.value && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      const items = [...list.children].filter((item) => item.getAttribute('aria-selected') === 'false') as HTMLElement[];
      if (items.length !== 1) return;
      input.value = '';
      toggle(items[0]!.dataset.key!);
    }
  });
  one('.picker-cluster', field).addEventListener('click', async (event) => {
    const button = event.currentTarget as HTMLButtonElement;
    button.classList.add('busy');
    try {
      const { environment, name } = await ask<Cluster>('cluster');
      const env = environment.name ? environment : { ...environment, name: `Cluster ${name}` };
      candidates.set(env.owner, env);
      if (!present.has(env.owner)) picked.add(env.owner);
      draw(true);
      changed(result());
    } catch (error) {
      report(error);
    } finally {
      button.classList.remove('busy');
    }
  });
  draw();
  changed(result());
  return { chosen: result };
}
