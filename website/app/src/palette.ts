/** Finds everything: vaults, secrets, environments, what somebody can do, and the guide. */

import { one } from '../../src/client/dom.ts';
import { escape, html, raw, type Html } from '../../src/html.ts';
import { icon, type IconName } from '../../src/icons.ts';
import { focusOn } from './areas.ts';
import { fill, make, perform } from './dom.ts';
import { guide } from './guide.ts';
import { nameOf, symbolOf } from './parts.ts';
import { everybody, loadPeople } from './people.ts';
import { go, here, type Route } from './router.ts';
import { ask } from './session.ts';
import { report } from './toast.ts';
import type { People } from './types.ts';
import { knownVaults, stem } from './vault-list.ts';

interface Entry {
  title: string;
  kind: string;
  icon: IconName;
  /** More words to find it by. */
  text: string;
  /** Lower for what people mean less often. */
  weight: number;
  open: () => unknown;
}

let dialog: HTMLDialogElement | undefined;
let entries: Entry[] = [];
let results: Entry[] = [];
let words: string[] = [];
let chosen = 0;

const press = (action: string) => (): void => document.querySelector<HTMLElement>(`.top [data-do="${action}"]`)?.click();
const start = (action: string, route?: Route) => async (): Promise<void> => {
  if (route && here()?.view !== route.view) await go(route);
  await perform(action);
};

const ACTIONS: [title: string, symbol: IconName, text: string, open: () => unknown][] = [
  ['New vault', 'plus', 'create file', start('new-vault')],
  ['New environment', 'plus', 'create machine key person', start('new-environment', { view: 'environments' })],
  ['Add somebody to the profile', 'people', 'definition colleague joins', start('add-somebody', { view: 'environments' })],
  ['New profile', 'plus', 'create git http team', start('new-profile', { view: 'profiles' })],
  ['Switch between light and dark', 'moon', 'theme colors', press('theme')],
  ['Refresh', 'refresh', 'reload read again', press('refresh')],
  ['This session', 'lock', 'connection id encryption', start('session')],
  ['About this installation', 'gear', 'version system reset folder', () => go({ view: 'system' })],
  ['End the session', 'exit', 'close quit lock', () => ask('end').catch(() => undefined)],
];

const HERE: [title: string, symbol: IconName, text: string, action: string][] = [
  ['Show the history', 'history', 'git log who when changed old value restore bring back', 'vault-history'],
  ['Import secrets', 'upload', '.env json yaml file', 'vault-import'],
  ['Export all secrets', 'download', 'json yaml env copy', 'vault-export'],
  ['Give access', 'people', 'reader grant share', 'vault-grant'],
  ['Run a program with the secrets', 'play', 'command', 'vault-run'],
  ['Open a shell with the secrets', 'terminal', 'command line bash zsh', 'vault-shell'],
  ['Move values out of a file', 'link', 'reference ref', 'vault-ref'],
  ['Fill in a file', 'file', 'dereference deref', 'vault-deref'],
  ['Take over a Kubernetes secret', 'cube', 'k8s', 'vault-kubernetes'],
  ['Name and details', 'gear', 'namespace type', 'vault-details'],
  ['Rename the file', 'pencil', '', 'vault-rename'],
];

function collect(people?: People): Entry[] {
  const vaults = knownVaults();
  const isVault = here()?.view === 'vault';
  return [
    ...(isVault ? HERE.map(([title, symbol, text, action]) => ({ title, icon: symbol, text, kind: 'This vault', weight: 8, open: start(action) })) : []),
    ...vaults.map(({ path, file, name = '', namespace = '' }) => ({ title: stem(file), kind: path, icon: 'file' as const, text: `${path} ${name} ${namespace} vault`, weight: 12, open: () => go({ view: 'vault', path }) })),
    ...vaults.flatMap(({ path, secrets = [] }) => secrets.map((secret) => ({ title: secret, kind: path, icon: 'key' as const, text: 'secret', weight: 4, open: async () => {
      await go({ view: 'vault', path });
      const row = document.querySelector<HTMLElement>(`.secret[data-key="${CSS.escape(secret)}"]`);
      if (!row) return;
      row.scrollIntoView({ block: 'center', behavior: 'instant' });
      row.classList.add('fresh');
      focusOn(row);
    } }))),
    ...(people ? everybody(people).map((env) => ({ title: nameOf(env), kind: 'Environment', icon: symbolOf(env), text: [env.email, env.type, ...(env.tags ?? [])].join(' '), weight: 6, open: () => go({ view: 'environments', key: env.key }) })) : []),
    ...ACTIONS.map(([title, symbol, text, open]) => ({ title, icon: symbol, text, kind: 'Action', weight: 5, open })),
    ...guide().flatMap(({ id, title, text, rows, parent }) => [
      { title, kind: 'Guide', icon: 'book' as const, text, weight: parent ? 0 : 1, open: () => go({ view: 'guide', section: id }) },
      ...rows.map(([name, more]) => ({ title: name, kind: `Guide, ${title}`, icon: 'book' as const, text: more, weight: -12, open: () => go({ view: 'guide', section: id, words: name } as Route) })),
    ]),
  ];
}

function rank({ title, kind, text, weight }: Entry, query: string): number {
  const name = title.toLowerCase();
  const everything = `${name} ${kind} ${text}`.toLowerCase();
  if (!words.every((word) => everything.includes(word))) return 0;
  let score = 20 + weight;
  if (name === query) score += 60;
  if (name.startsWith(query)) score += 40;
  for (const word of words) score += new RegExp(`(^|[^a-z0-9])${word.replace(/[^\w\s]/g, '\\$&')}`).test(name) ? 30 : name.includes(word) ? 14 : 0;
  return Math.max(1, score - Math.min(8, title.length / 12));
}

const mark = (text: string): Html => {
  if (!words.length) return html`${text}`;
  const pattern = words.map((word) => escape(word).replace(/[^\w\s]/g, '\\$&')).join('|');
  return raw(escape(text).replace(new RegExp(pattern, 'gi'), '<mark>$&</mark>'));
};

/** The part of a text around the first word that was found. */
function excerpt({ text, kind }: Entry): string {
  if (!kind.startsWith('Guide')) return kind;
  const found = words.map((word) => text.toLowerCase().indexOf(word)).find((position) => position >= 0) ?? 0;
  const start = Math.max(0, text.lastIndexOf(' ', Math.max(0, found - 30)) + 1);
  return `${start > 0 ? '… ' : ''}${text.slice(start, start + 120)}`;
}

/** Before somebody types: the vaults, and what they can do. */
function suggestions(): Entry[] {
  const vaults = entries.filter((entry) => entry.icon === 'file' && entry.kind !== 'This vault').slice(0, 5);
  return [...entries.filter(({ kind }) => kind === 'This vault').slice(0, 5), ...vaults, ...entries.filter(({ kind }) => kind === 'Action')];
}

function show(): void {
  const query = one<HTMLInputElement>('input', dialog).value.trim().toLowerCase();
  words = query.split(/\s+/).filter(Boolean);
  results = words.length
    ? entries
        .map((entry) => [rank(entry, query), entry] as const)
        .filter(([score]) => score > 0)
        .sort(([a], [b]) => b - a)
        .slice(0, 16)
        .map(([, entry]) => entry)
    : suggestions();
  fill(
    one('.palette-results', dialog),
    results.length
      ? html`${results.map((entry, index) => html`<button type="button" id="result-${index}" role="option" tabindex="-1" aria-selected="false" data-index="${index}">${icon(entry.icon)}<strong>${mark(entry.title)}</strong><small>${mark(excerpt(entry))}</small></button>`)}`
      : html`<p class="palette-empty">Nothing found. Try another word.</p>`,
  );
  choose(0);
}

function choose(index: number): void {
  const items = [...dialog!.querySelectorAll<HTMLElement>('[role=option]')];
  chosen = items.length ? (index + items.length) % items.length : 0;
  items.forEach((item, position) => item.setAttribute('aria-selected', String(position === chosen)));
  items[chosen]?.scrollIntoView({ block: 'nearest' });
  one('input', dialog).setAttribute('aria-activedescendant', items.length ? `result-${chosen}` : '');
}

function open(entry?: Entry): void {
  if (!entry) return;
  dialog!.close();
  void Promise.resolve(entry.open()).catch(report);
}

export function openPalette(): void {
  if (dialog?.open) return;
  dialog = make<HTMLDialogElement>(html`<dialog class="palette app-palette" aria-label="Search everything"><div class="palette-field">${icon('search')}<input type="search" role="combobox" aria-expanded="true" aria-controls="palette-results" aria-label="Search" placeholder="Vaults, secrets, people, actions and the guide" autocomplete="off" spellcheck="false"><button type="button" aria-label="Esc: close the search" data-close><kbd>Esc</kbd></button></div>
<div class="palette-results" id="palette-results" role="listbox" aria-label="Results"></div>
<div class="palette-keys" aria-hidden="true"><span><kbd>↑</kbd><kbd>↓</kbd>Choose</span><span><kbd>↵</kbd>Open</span><span><kbd>Esc</kbd>Close</span></div></dialog>`);
  const input = one<HTMLInputElement>('input', dialog);
  const element = dialog;
  entries = collect();
  input.addEventListener('input', show);
  element.addEventListener('click', ({ target }) => {
    if (target === element || (target as Element).closest('[data-close]')) element.close();
    const item = (target as Element).closest<HTMLElement>('[data-index]');
    if (item) open(results[Number(item.dataset.index)]);
  });
  element.addEventListener('pointermove', ({ target }) => {
    const item = (target as Element).closest<HTMLElement>('[data-index]');
    if (item?.ariaSelected === 'false') choose(Number(item.dataset.index));
  });
  element.addEventListener('keydown', (event) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step) {
      event.preventDefault();
      choose(chosen + step);
    }
    // Browsers would only empty the field first.
    if (event.key === 'Escape') {
      event.preventDefault();
      element.close();
    }
    if (event.key === 'Enter') {
      event.preventDefault();
      open(results[chosen]);
    }
  });
  element.addEventListener('close', () => {
    element.remove();
    if (dialog === element) entries = results = [];
  });
  document.body.append(element);
  element.showModal();
  input.focus();
  show();
  // The names of the team come a moment later.
  loadPeople()
    .then((people) => {
      if (!element.open) return;
      entries = collect(people);
      if (input.value) show();
    })
    .catch(() => undefined);
}
