import { all, calm, one, replay } from '../../../src/client/dom.ts';
import { scramble } from '../../../src/client/scramble.ts';
import { html, type Html } from '../../../src/html.ts';
import { icon, lock } from '../../../src/icons.ts';
import { adviceFor } from '../advice.ts';
import { focusOn, isKeyboardInUse, setStop } from '../areas.ts';
import { copySecret } from '../clipboard.ts';
import { Refusal } from '../connection.ts';
import { confirm } from '../dialog.ts';
import { fill, make, setText, shake, sync, when, type Entry } from '../dom.ts';
import { at, count, quote } from '../format.ts';
import { commandBox, commandLine, detailOf, grow, hotkey, nameOf, randomValue, readFile, secretField, setCommand, setSecret, symbolOf, tag, time } from '../parts.ts';
import { eye, hide, hideAll, isShown, show, type Value } from '../reveal.ts';
import { addView, go, here, moved, type Route } from '../router.ts';
import { ask, watchState } from '../session.ts';
import { report, say } from '../toast.ts';
import type { Environment, Item, Step, Vault } from '../types.ts';
import { created } from '../new-vault.ts';
import { toAllVaults, wayUp } from '../tree.ts';
import * as dialogs from '../vault-dialogs.ts';
import { historyOf, lastChanges, loadHistory, watchHistory } from '../vault-history.ts';
import { stem } from '../vault-list.ts';

let vault: Vault;
let watcher: ResizeObserver | undefined;
let editing: string | undefined;

const page = (): HTMLElement | null => document.querySelector('.vault-page');
const rowOf = (name: string): HTMLElement | null => page()?.querySelector(`.secret[data-key="${CSS.escape(name)}"]`) ?? null;
const itemOf = (name: string): Item | undefined => vault.items.find((item) => item.name === name);

const row = (item: Item): Entry => {
  const canRead = vault.isOpen || item.isPlain;
  // Without a way to do something, the tooltip says why.
  const can = (key: string, title: string): Html => (canRead ? hotkey(key, title) : html`data-hotkey="${key}" title="Only readers can see values" disabled`);
  return {
    key: item.name,
    markup: html`<li class="secret${item.isPlain && ' plain'}${item.isDamaged && ' damaged'}" role="row" data-item tabindex="-1" aria-label="${item.name}${item.isPlain && ', not encrypted'}">
<span class="secret-name" role="gridcell" title="${item.name}">${item.name}</span>
<span class="secret-value" role="gridcell"><code translate="no" data-value>${item.isPlain ? item.value : item.sealed}</code>${item.isPlain ? tag('not encrypted', 'amber') : item.isDamaged && tag('damaged', 'amber')}</span>
<span class="secret-when" role="gridcell">${time(item.at)}</span>
<span class="secret-actions" role="gridcell">
${!item.isPlain && eye('secret-show', item.name, can('x', 'Show'))}
<button type="button" class="tool" data-do="secret-copy" tabindex="-1" aria-label="Copy ${item.name}" ${can('c', 'Copy')}>${icon('copy')}${icon('check')}</button>
<button type="button" class="tool" data-do="secret-edit" tabindex="-1" aria-label="Change ${item.name}" ${hotkey('e', 'Change')}>${icon('pencil')}</button>
<button type="button" class="tool" data-do="secret-remove" tabindex="-1" aria-label="Remove ${item.name}" ${hotkey('d', 'Remove')}>${icon('trash')}</button>
</span></li>`,
  };
};

/** An environment can be there with two keys. For people, that is one reader. */
function readers(): { env: Environment; keys: number }[] {
  const known = new Map<string, { env: Environment; keys: number }>();
  for (const env of vault.readers) {
    const same = known.get(env.owner);
    if (same) same.keys++;
    else known.set(env.owner, { env, keys: 1 });
  }
  return [...known.values()].sort((a, b) => Number(b.env.isMe) - Number(a.env.isMe) || Number(a.env.isRoot) - Number(b.env.isRoot));
}

const reader = ({ env, keys }: { env: Environment; keys: number }): Entry => ({
  key: env.owner,
  markup: html`<li class="reader${env.isMe && ' me'}" data-item tabindex="-1"><span class="reader-icon">${icon(symbolOf(env))}</span><span class="reader-text"><strong>${nameOf(env)}</strong><small>${[detailOf(env), keys > 1 && 'two keys', !env.isQuantumSafe && vault.isQuantumSafe && 'classic key'].filter(Boolean).join(' · ')}</small></span>${vault.isOpen && html`<button type="button" class="tool" data-do="vault-revoke" data-owner="${env.owner}" tabindex="-1" aria-label="Take access away from ${nameOf(env)}" ${hotkey('d', 'Take access away')}>${icon('close')}</button>`}</li>`,
});

const menuItem = (action: string, symbol: Parameters<typeof icon>[0], text: string, hint: string, isDanger = false): Html => html`<button type="button" class="${isDanger && 'danger'}" data-item tabindex="-1" data-do="${action}">${icon(symbol)}<span><strong>${text}</strong><small>${hint}</small></span></button>`;

const draw = (): Html => html`<div class="page vault-page">
<header class="page-head">
<div class="page-title">${wayUp(toAllVaults())}<h1 data-title></h1><p class="page-sub" data-facts></p></div>
<div class="actions"><button type="button" class="button" data-do="vault-history" ${hotkey('h', 'History')}>${icon('history')}History</button><button type="button" class="button" data-do="vault-import">${icon('upload')}Import</button><button type="button" class="button" data-do="vault-run">${icon('play')}Run a program</button>
<details class="menu"><summary class="button" aria-label="More actions" ${hotkey('m', 'More')}>${icon('dots')}</summary><div class="menu-list" data-area="menu">
${menuItem('vault-export', 'download', 'Export', 'All values as JSON, YAML or .env')}
${menuItem('vault-ref', 'link', 'Move values out of a file', 'Leave references in a configuration file')}
${menuItem('vault-deref', 'file', 'Fill in a file', 'Put the values in place of the references')}
${menuItem('vault-kubernetes', 'cube', 'Take over a Kubernetes secret', 'With its name, type and labels')}
${menuItem('vault-details', 'gear', 'Name and details', 'Also for Kubernetes')}
${menuItem('vault-rename', 'pencil', 'Rename the file', 'The name of the vault stays')}
${menuItem('vault-delete', 'trash', 'Delete the vault', 'The file and everything in it', true)}
</div></details></div>
</header>
<div class="advice-place"></div>
<div class="vault-map">
<svg class="wires" aria-hidden="true"></svg>
<section class="readers" aria-labelledby="readers"><h2 id="readers">Who can read it</h2><ul class="reader-list" data-area="readers"></ul><button type="button" class="reader-add" data-do="vault-grant">${icon('plus')}<span>Give access</span></button></section>
<div class="vault-key" aria-hidden="true"><span>${icon('key')}</span><strong>Key of the vault</strong></div>
<section class="vault-file window" aria-labelledby="secrets"><h2 class="hidden-label" id="secrets">Secrets</h2>
<div class="window-bar">${icon('file')}<span data-file></span><span class="vault-state" data-state></span></div>
<p class="key-line" title="Everybody can use this key to add secrets, and nobody can read any with it">${icon('pencil')}<span>Key for writing</span><code class="cipher" data-public-key></code></p>
<form class="add-form" novalidate autocomplete="off">
<input class="add-name" name="name" placeholder="NAME" aria-label="Name of the secret" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" data-1p-ignore data-lpignore="true" ${hotkey('a', 'Add')}>
${secretField('value', 'Value of the secret', { placeholder: 'Type or paste a value', isLabelHidden: true })}
<button type="submit" class="button primary"><span>Encrypt and add</span></button>
<div class="add-more"><label class="plain-check"><input type="checkbox" name="isPlain"><span>Don’t encrypt it</span></label><p class="add-note" aria-live="polite"></p><button type="button" class="more" data-do="secret-load" hidden>Load the current value</button><button type="button" class="more" data-do="secret-cancel" hidden>Cancel</button></div>
</form>
<ul class="secret-list" role="grid" aria-labelledby="secrets" data-area="main"></ul>
<p class="secret-none" hidden>${icon('lock')}Nothing in here yet. Type the first secret above, or drop a <code>.env</code> file anywhere on this page.</p>
<footer class="vault-foot"><span data-count></span><span data-kind></span></footer>
</section>
</div>
<section class="next-steps" hidden></section>
<div class="cli-place">${commandLine('slv vault')}</div>
<div class="drop-here" aria-hidden="true"><div>${icon('upload')}<strong>Drop it to import the secrets</strong><span>.env, JSON or YAML</span></div></div>
</div>`;

/** For a new vault with its first secrets in it */
const nextSteps = (): Html => html`<h2>What comes next</h2><ul>
<li><strong>${icon('branch')}Commit the file</strong><p>It belongs to your code. Without a key of a reader, nobody can read the values.</p>${commandBox(`git add ${quote(vault.path)}`)}</li>
<li><strong>${icon('people')}Let others read it</strong><p>A colleague, a pipeline or a cluster gets the key of the vault, encrypted for them.</p><button type="button" class="more" data-do="vault-grant">Give access${icon('arrow')}</button></li>
<li><strong>${icon('play')}Use it</strong><p>Your program gets the secrets as environment variables, and nothing is written to disk.</p><button type="button" class="more" data-do="vault-run">Run a program${icon('arrow')}</button></li>
</ul>`;

/** Shows another state of the vault, with what has changed. */
export function update(next: Vault, animated = true): void {
  // Somebody has gone on to another vault while SLV was busy with this one.
  if (next.path !== vault.path) return;
  const area = page();
  const before = new Map(vault.items.map((item) => [item.name, item.sealed]));
  const hadReaders = new Set(vault.readers.map(({ owner }) => owner));
  const isNewKey = vault.publicKey !== next.publicKey;
  vault = next;
  if (!area) return;
  const text = (selector: string, value: string): void => void (one(selector, area).textContent = value);
  area.classList.toggle('open', vault.isOpen);
  text('[data-title]', stem(vault.file));
  one('[data-facts]', area).replaceChildren(...make(html`<p><code>${vault.path}</code>${vault.name !== stem(vault.file).replace(/[^\w-]/g, '_') && html`<span>called ${vault.name}</span>`}${vault.namespace && tag(`namespace ${vault.namespace}`, 'cube')}${vault.type && tag(vault.type)}</p>`).childNodes);
  text('[data-file]', vault.file);
  one('[data-state]', area).replaceChildren(...make(html`<span>${lock()}${vault.isOpen ? 'You can read it' : 'You can only add'}</span>`).childNodes);
  text('[data-public-key]', vault.publicKey.slice(0, 120));
  text('[data-count]', count(vault.items.length, 'secret'));
  text('[data-kind]', `${vault.isQuantumSafe ? 'Post-quantum key' : 'Classic key'}${vault.hasFingerprints ? ', with fingerprints' : ''}`);
  sync(one('.secret-list', area), vault.items.map(row), animated);
  sync(one('.reader-list', area), readers().map(reader), animated);
  one('.secret-none', area).hidden = vault.items.length > 0;
  one<HTMLButtonElement>('.reader-add', area).disabled = !vault.isOpen;
  one('.reader-add', area).title = vault.isOpen ? '' : 'Only readers can give access';
  setCommand(one('.cli-place', area), `slv vault -v ${quote(vault.path)}`);
  fill(one('.advice-place', area), html`${adviceFor(vault)}`);
  const steps = one('.next-steps', area);
  const isNew = created.has(vault.path) && vault.items.length > 0;
  if (isNew && steps.hidden) fill(steps, nextSteps());
  steps.hidden = !isNew;
  // Whatever has another value now dissolves into it.
  if (animated) {
    for (const { name, sealed } of vault.items) {
      const old = before.get(name);
      const code = rowOf(name)?.querySelector<HTMLElement>('[data-value]');
      if (!old || !sealed || old === sealed || !code) continue;
      code.textContent = old;
      scramble(code, sealed, 700);
    }
    if (isNewKey) replay(one('.vault-key', area), 'renewed');
  }
  const fresh = new Set(vault.readers.map(({ owner }) => owner).filter((owner) => !hadReaders.has(owner)));
  drawWires(fresh);
  // The rows and readers move for a moment longer.
  if (animated) for (const delay of [120, 260, 420]) setTimeout(() => drawWires(fresh), delay);
  describeForm();
  tellWho();
  readHistory();
}

/** Looks in the background who has changed what. Without an answer, the page is still complete. */
const readHistory = (): void => void loadHistory(vault.path).catch(() => undefined);

const who = (name: string, { commit, author = '', date = '', message = '' }: Step): Html => {
  const when = Date.parse(date);
  const [text = ''] = message.split('\n');
  const title = commit ? [at(when), text].filter(Boolean).join(': ') : 'The file has a value that isn’t in any commit yet';
  return html`<button type="button" class="who${!commit && ' pending'}" data-do="secret-history" tabindex="-1" aria-label="History of ${name}${commit ? `, last changed by ${author}` : ', not committed yet'}" data-hint="Its history" ${hotkey('h', title)}><strong>${commit ? author : 'not committed'}</strong>${commit ? time(when) : time(itemOf(name)?.at)}</button>`;
};
const told = new WeakMap<Element, string>();

/** Adds who has changed the secrets last, as soon as that is known. */
function tellWho(): void {
  const history = historyOf(vault.path);
  // One for another state of the file could name the wrong person.
  if (!history || history.version !== vault.version) return;
  const last = lastChanges(history);
  for (const row of all('.secret:not(.leaving)', page() ?? document)) {
    const name = row.dataset.key!;
    const step = last.get(name);
    const cell = one('.secret-when', row);
    const markup = step && who(name, step);
    if (!markup || told.get(cell) === markup.value) continue;
    fill(cell, markup);
    told.set(cell, markup.value);
  }
}

/** Lines from the readers to the key of the vault, and from there to the values. */
function drawWires(fresh = new Set<string>()): void {
  const area = page();
  const map = area?.querySelector<HTMLElement>('.vault-map');
  const svg = map?.querySelector<SVGSVGElement>('.wires');
  if (!area || !map || !svg) return;
  const base = map.getBoundingClientRect();
  const key = one('.vault-key span', map).getBoundingClientRect();
  if (!key.width || getComputedStyle(svg).display === 'none') return;
  svg.setAttribute('viewBox', `0 0 ${base.width} ${base.height}`);
  const [x, y] = [key.left - base.left, key.top - base.top + key.height / 2];
  const wire = (name: string, line: string, kind: string): Entry => ({ key: name, markup: html`<g class="${kind}"><path d="${line}"/><path class="flow-dots" d="${line}"/></g>` });
  const wires = [...map.querySelectorAll<HTMLElement>('.reader:not(.leaving)')].map((element) => {
    const { right, top, height } = element.getBoundingClientRect();
    const [fromX, fromY] = [right - base.left, top - base.top + height / 2];
    const bend = (x - fromX) * 0.55;
    const kind = fresh.has(element.dataset.key!) ? 'fresh' : element.matches('.me') && vault.isOpen ? 'now' : '';
    return wire(element.dataset.key!, `M${fromX} ${fromY}C${fromX + bend} ${fromY} ${x - bend} ${y} ${x} ${y}`, kind);
  });
  const file = one('.vault-file', map).getBoundingClientRect();
  wires.push(wire('file', `M${key.right - base.left} ${y}H${file.left - base.left}`, vault.isOpen ? 'now' : ''));
  drawLines(svg, wires);
}

/** Elements of a drawing need another way to be made than those of a page. */
function drawLines(svg: SVGSVGElement, wires: Entry[]): void {
  const holder = make(html`<div><svg>${wires.map(({ markup }) => markup)}</svg></div>`);
  svg.replaceChildren(...holder.querySelector('svg')!.childNodes);
}

/* The form that adds and changes secrets */
const form = (): HTMLFormElement | null => page()?.querySelector<HTMLFormElement>('.add-form') ?? null;
const fields = (): { name: HTMLInputElement; value: HTMLTextAreaElement; isPlain: HTMLInputElement } => form()!.elements as never;

/** Says what will happen, while somebody types. */
function describeForm(): void {
  const element = form();
  if (!element) return;
  const { name, value, isPlain } = fields();
  const text = name.value.trim();
  const old = itemOf(text);
  const isWrong = text !== '' && (!/^[\w.-]+$/.test(text) || !/\w/.test(text) || text.startsWith('..'));
  const note = one('.add-note', element);
  element.classList.toggle('replaces', Boolean(old));
  note.classList.toggle('wrong', isWrong && !old);
  const hint = isWrong && !old ? 'Only letters, digits, _, - and . are possible.' : old ? (editing ? `Type a new value for ${text}.` : `There is a ${text} already. This replaces its value.`) : isPlain.checked ? 'Everybody who has the file can read this value.' : value.value.includes('\n') ? '' : text && document.activeElement === value ? 'Enter adds it. Shift+Enter begins a new line.' : '';
  setText(note, hint);
  const verb = isPlain.checked ? (old ? 'Replace' : 'Add') : old ? 'Encrypt and replace' : 'Encrypt and add';
  setText(one('[type=submit] span', element), verb);
  one('[data-do=secret-load]', element).hidden = !(editing && old && (vault.isOpen || old.isPlain) && !value.value);
  one('[data-do=secret-cancel]', element).hidden = !editing;
}

function clearForm(): void {
  const element = form();
  if (!element) return;
  editing = undefined;
  const { name, value } = fields();
  name.defaultValue = '';
  element.reset();
  value.classList.remove('readable');
  one('[data-do=secret-eye]', element).setAttribute('aria-pressed', 'false');
  grow(value);
  describeForm();
}

/** Leaves the secret as it is, and goes back to it. */
function stopEditing(): void {
  const row = editing && rowOf(editing);
  clearForm();
  if (row) focusOn(row);
}

function edit(name: string): void {
  const item = itemOf(name)!;
  clearForm();
  editing = name;
  const { name: field, value, isPlain } = fields();
  // Nobody has typed that, so nothing is lost with it.
  field.defaultValue = field.value = name;
  isPlain.checked = item.isPlain;
  describeForm();
  value.focus();
  form()!.scrollIntoView({ block: 'nearest', behavior: calm.matches ? 'instant' : 'smooth' });
}

async function add(): Promise<void> {
  const element = form()!;
  const { name, value, isPlain } = fields();
  const text = name.value.trim();
  const old = itemOf(text);
  if (!text) {
    name.focus();
    shake(name);
    return;
  }
  const isEdited = editing === text;
  const isKept = value.value === '' && old !== undefined && isEdited && old.isPlain !== isPlain.checked;
  if (!value.value && !isKept) {
    value.focus();
    shake(one('.secret-box', element));
    return;
  }
  const from = one('.secret-box', element).getBoundingClientRect();
  element.classList.add('busy');
  try {
    const next = await ask<Vault>('secret.put', { path: vault.path, version: vault.version, name: text, value: isKept ? null : value.value, isPlain: isPlain.checked, replace: Boolean(old) });
    if (next.path !== vault.path) return;
    clearForm();
    update(next);
    fly(from, text);
    say(isKept ? (next.items.find((item) => item.name === text)?.isPlain ? `${text} isn’t encrypted any more` : `${text} is encrypted now`) : old ? `Replaced ${text}` : `Added ${text}`);
    // Whoever has changed one goes on from there, and whoever has added one often has another.
    const row = isEdited && rowOf(text);
    if (row) focusOn(row);
    else fields().name.focus();
  } catch (error) {
    if (error instanceof Refusal && error.kind === 'changed') await reload();
    throw error;
  } finally {
    element.classList.remove('busy');
  }
}

/** What was typed moves into the file, and arrives there encrypted. The value itself is never seen on the way. */
function fly(from: DOMRect, name: string): void {
  const target = rowOf(name);
  if (!target) return;
  const arrive = (): void => replay(target, 'fresh');
  if (calm.matches) {
    arrive();
    return;
  }
  const code = one('[data-value]', target);
  const to = code.getBoundingClientRect();
  const letter = make(html`<span class="flying" aria-hidden="true">••••••••••••</span>`);
  document.body.append(letter);
  const [x, y] = [Math.max(from.left, to.left), to.top + to.height / 2];
  letter.animate([{ translate: `${from.left + 12}px calc(${from.top + from.height / 2}px - 50%)` }, { translate: `${x}px calc(${y}px - 50%)` }], { duration: 640, easing: 'cubic-bezier(0.5, 0, 0.2, 1)', fill: 'forwards' });
  scramble(letter, itemOf(name)?.sealed?.slice(0, 30) ?? randomValue(12), 640);
  code.style.opacity = '0';
  setTimeout(() => {
    letter.remove();
    code.style.removeProperty('opacity');
    arrive();
  }, 650);
}

export async function reload(): Promise<void> {
  update(await ask<Vault>('vault', { path: vault.path }, { quiet: true }));
}

function start(main: HTMLElement, _: unknown, before?: Route): void {
  update(vault, false);
  // Whoever comes back from the history of a secret goes on there.
  const row = before?.view === 'history' && before.secret !== undefined && rowOf(before.secret);
  if (row) {
    setStop(row);
    if (isKeyboardInUse()) queueMicrotask(() => focusOn(row));
  }
  const element = form()!;
  const { value } = fields();
  let isWarned = false;
  element.addEventListener('submit', (event) => {
    event.preventDefault();
    if (!element.classList.contains('busy')) add().catch(report);
  });
  element.addEventListener('input', () => {
    isWarned = false;
    describeForm();
  });
  element.addEventListener('focusin', describeForm);
  value.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      element.requestSubmit();
    }
  });
  element.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || !editing) return;
    event.preventDefault();
    if (!value.value || isWarned) stopEditing();
    else {
      isWarned = true;
      setText(one('.add-note', element), 'The new value is gone then. Press Esc once more to cancel.');
    }
  });
  watcher = new ResizeObserver(() => drawWires());
  watcher.observe(one('.vault-map', main));
  for (const list of main.querySelectorAll('.reader-list, .vault-file')) watcher.observe(list);
  setUpDrop(main);
}

/** Somebody can drop a file anywhere on the page. */
function setUpDrop(main: HTMLElement): void {
  const area = one('.vault-page', main);
  let depth = 0;
  const hasFile = (event: DragEvent): boolean => event.dataTransfer?.types.includes('Files') ?? false;
  const count = (event: DragEvent, step: number): void => {
    if (!hasFile(event)) return;
    event.preventDefault();
    depth = Math.max(0, depth + step);
    area.classList.toggle('dropping', depth > 0);
  };
  area.addEventListener('dragenter', (event) => count(event, 1));
  area.addEventListener('dragleave', (event) => count(event, -1));
  area.addEventListener('dragover', (event) => hasFile(event) && event.preventDefault());
  area.addEventListener('drop', (event) => {
    if (!hasFile(event)) return;
    event.preventDefault();
    depth = 0;
    area.classList.remove('dropping');
    const file = event.dataTransfer!.files[0];
    if (!file) return;
    void readFile(file).then((content) => dialogs.openImport(vault, update, { file: file.name, ...content }));
  });
}

/** The file has another name now. Everything on the page stays, also what somebody is typing. */
function rename(next: Vault): void {
  const { path } = vault;
  vault = { ...vault, path: next.path };
  update(next);
  moved(path, next.path);
}

addView('vault', {
  tab: 'vaults',
  guide: ['secrets-on-the-page', 'add-and-change-secrets', 'read-secrets', 'see-what-has-changed', 'give-and-take-away-access', 'anatomy-of-a-vault', 'run-a-program-with-secrets', 'move-between-vaults', 'keys-in-the-web-interface'],
  title: ({ path }: { path: string }) => stem(path.split('/').at(-1)!),
  load: async ({ path }: { path: string }) => {
    const next = await ask<Vault>('vault', { path });
    return () => {
      vault = next;
    };
  },
  draw,
  start,
  refresh: async () => {
    if (here()?.view !== 'vault') return;
    const before = vault;
    try {
      const next = await ask<Vault>('vault', { path: vault.path }, { quiet: true });
      // Whatever has changed on the page meanwhile is newer than this answer.
      if (vault !== before) return;
      if (next.version !== vault.version || next.isOpen !== vault.isOpen || next.readers.some((env, index) => env.name !== vault.readers[index]?.name)) update(next);
      // The file is the same, but it may be committed now.
      else readHistory();
    } catch (error) {
      if (error instanceof Refusal && error.kind === 'missing') say('This vault isn’t there any more.', 'note');
      else throw error;
    }
  },
  unsaved: () => {
    const element = form();
    if (!element || !fields().value.value) return undefined;
    return `You have typed a value for ${fields().name.value.trim() || 'a new secret'}, but it isn’t in the vault yet.`;
  },
  stop: () => {
    hideAll();
    editing = undefined;
    watcher?.disconnect();
  },
  forget: () => {
    vault = undefined!;
  },
});

// What the user can do with the vault depends on their environment.
watchState(() => {
  if (here()?.view === 'vault') update(vault, false);
});
watchHistory(() => {
  if (here()?.view === 'vault') tellWho();
});

const rowAround = (button: HTMLElement): HTMLElement => button.closest<HTMLElement>('.secret')!;
const nameIn = (button: HTMLElement): string => rowAround(button).dataset.key!;

when({
  'secret-show': async (button) => {
    if (isShown(rowAround(button))) {
      hide(rowAround(button));
      return;
    }
    const { path } = vault;
    const name = nameIn(button);
    const value = await ask<Value>('secret.show', { path, name });
    // Another vault can have a secret with the same name.
    const row = path === vault.path && rowOf(name);
    if (row) show(row, value, itemOf(name)?.sealed ?? '');
  },
  'secret-history': (button) => go({ view: 'history', path: vault.path, secret: nameIn(button) }),
  'secret-copy': async (button) => {
    const name = nameIn(button);
    await copySecret('secret.copy', { path: vault.path, name });
    button.classList.add('done');
    setTimeout(() => button.classList.remove('done'), 1400);
    say(html`Copied <strong>${name}</strong>`);
  },
  'secret-edit': (button) => edit(nameIn(button)),
  'secret-cancel': stopEditing,
  'secret-load': async () => {
    const { path } = vault;
    const name = editing;
    const { value } = await ask<{ value: string }>('secret.show', { path, name });
    if (path !== vault.path || name !== editing) return;
    const { value: area } = fields();
    setSecret(area, value);
    area.focus();
    area.select();
  },
  'secret-remove': (button) => {
    const name = nameIn(button);
    confirm(`Remove ${name}?`, html`The value is gone from the file. If somebody has committed it before, you can bring it back from the history, and readers can still open it there.`, 'Remove', async () => {
      update(await ask<Vault>('secret.remove', { path: vault.path, version: vault.version, names: [name] }));
      say(`Removed ${name}`);
    });
  },
  'vault-history': () => go({ view: 'history', path: vault.path }),
  'vault-import': () => dialogs.openImport(vault, update),
  'vault-run': () => dialogs.openRun(vault, 'program'),
  'vault-shell': () => dialogs.openRun(vault, 'shell'),
  'vault-export': () => dialogs.openExport(vault),
  'vault-ref': () => dialogs.openReference(vault, update),
  'vault-deref': () => dialogs.openDereference(vault),
  'vault-kubernetes': () => dialogs.openKubernetes(vault, update),
  'vault-details': () => dialogs.openDetails(vault, update),
  'vault-rename': () => dialogs.openRename(vault, rename),
  'vault-delete': () => dialogs.openDelete(vault),
  'vault-grant': () => dialogs.openGrant(vault, update),
  'vault-revoke': ({ dataset }) => dialogs.openRevoke(vault, dataset.owner!, update),
});
