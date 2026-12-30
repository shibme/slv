/** The folders at the side of the vaults. From every vault, they are the way to all others. */

import { all, one } from '../../src/client/dom.ts';
import { html, raw, type Html } from '../../src/html.ts';
import { icon, lock } from '../../src/icons.ts';
import { arrange, focusOn, keepPlace, sideways, stopOf } from './areas.ts';
import { sync, when, type Entry } from './dom.ts';
import { isInside, rowsOf, treeOf, type Folder, type Row } from './folders.ts';
import { prefer, preferences } from './preferences.ts';
import { go, here, vaultAt, whenShown } from './router.ts';
import { state } from './session.ts';
import { knownVaults, rootName, stem, watchVaults } from './vault-list.ts';

/** With more vaults than this, only the folders around the open one are unfolded. */
const MANY = 24;
/** As in the style sheet */
const WIDTH = 224;
/** What a vault needs, so that its readers are still next to the file. */
const VAULT = 1000;

/** The folders that somebody has unfolded, or folded up. */
const chosen = new Map<string, boolean>();
/** Gives the focus back to the page. */
let giveBack = (): void => undefined;

export const tree = (): Html => html`<aside class="tree" aria-label="Folders">
<header class="tree-head"><strong title="${state().folder}">${icon('folder')}<span>${rootName()}</span></strong><button type="button" class="tool" data-do="tree-hide" aria-label="Fold the folders away" title="Fold away">${icon('sidebar')}</button></header>
<ul class="tree-list" role="tree" aria-label="Vaults in their folders" data-area="tree"></ul>
</aside>`;

export const toAllVaults = (): Html => html`<button type="button" class="back" data-do="go" data-view="vaults">${icon('arrow', 'back')}All vaults</button>`;

/** The line above a title: the way back, and to the folders, unless they are at the side. */
export const wayUp = (back: Html | false): Html => html`<div class="way-up">${back}<button type="button" class="back tree-show" data-do="tree-show" title="Folders (t)">${icon('sidebar')}Folders</button></div>`;

const side = (): HTMLElement => one('.tree');
const list = (): HTMLElement => one('.tree-list');
const { body } = document;
const isDocked = (): boolean => body.classList.contains('tree-docked');
const isInFront = (): boolean => body.classList.contains('tree-open');
const isNearVaults = (): boolean => here()?.view === 'vaults' || vaultAt() !== undefined;
const hasTree = (): boolean => isNearVaults() && knownVaults().length > 1;

/** Where somebody is. A folder ends with a slash, so that it is inside of itself. */
function place(): string {
  const route = here();
  return vaultAt() ?? (route?.view === 'vaults' && route.folder ? `${route.folder}/` : '');
}

const isOpen = ({ path }: Folder): boolean => chosen.get(path) ?? (knownVaults().length <= MANY || isInside(place(), path));

const current = raw(' aria-current="page"');

const allRow = (siblings: number): Entry => ({
  key: '/',
  markup: html`<li role="treeitem" class="tree-row" data-item tabindex="-1" aria-level="1" aria-posinset="1" aria-setsize="${siblings + 1}"${place() === '' && current} data-do="tree-go"><span class="tree-mark">${icon('list')}</span><span class="tree-name">All vaults</span><small>${knownVaults().length}</small></li>`,
});

function rowFor(row: Row): Entry {
  // The first row of all is the one with all vaults.
  const first = row.level === 1 ? 1 : 0;
  const position = html`aria-level="${row.level}" aria-posinset="${row.position + first}" aria-setsize="${row.siblings + first}"`;
  if ('vault' in row) {
    const { path, folder, file, error, isOpen: canRead } = row.vault;
    // There is nothing to open in a file that SLV can't read. Its card says why.
    const target = error ? html`data-folder="${folder}"` : html`data-path="${path}"`;
    return {
      key: path,
      markup: html`<li role="treeitem" class="tree-row vault${canRead && ' open'}${error && ' broken'}" data-item tabindex="-1" ${position}${place() === path && current} data-do="tree-go" ${target} title="${error ? `SLV can’t read ${path}` : path}"><span class="tree-mark">${error ? icon('file') : lock()}</span><span class="tree-name">${stem(file)}</span>${!error && html`<span class="hidden-label">${canRead ? 'You can read it' : 'You can only add'}</span>`}</li>`,
    };
  }
  const { path, label, count } = row.folder;
  return {
    key: `${path}/`,
    markup: html`<li role="treeitem" class="tree-row folder${!row.isOpen && place() !== `${path}/` && isInside(place(), path) && ' around'}" data-item tabindex="-1" ${position} aria-expanded="${String(row.isOpen)}"${place() === `${path}/` && current} data-do="tree-go" data-folder="${path}" title="${path}"><span class="tree-mark" data-do="tree-fold">${icon('chevron')}</span><span class="tree-name">${label}</span><small>${count}</small></li>`,
  };
}

function draw(animated = true): void {
  if (!hasTree()) return;
  const rows = rowsOf(treeOf(knownVaults()), isOpen);
  sync(list(), [allRow(rows[0]!.siblings), ...rows.map(rowFor)], animated && (isDocked() || isInFront()));
}

/** Brings the vault that is open into sight, without moving the page. */
function reveal(): void {
  const row = list().querySelector<HTMLElement>('[aria-current]');
  if (!row) return;
  const [top, bottom] = [row.offsetTop, row.offsetTop + row.offsetHeight];
  const area = list();
  if (top < area.scrollTop + 20) area.scrollTop = top - 60;
  else if (bottom > area.scrollTop + area.clientHeight - 20) area.scrollTop = bottom - area.clientHeight + 60;
}

/** There is enough room for the folders next to a vault. */
function fits(): boolean {
  const edge = Number.parseFloat(getComputedStyle(one('.top-inner')).paddingLeft);
  const guide = document.querySelector<HTMLElement>('.guide-panel:not(.leaving)')?.offsetWidth ?? 0;
  return document.documentElement.clientWidth - guide - WIDTH - 3 * edge >= VAULT;
}

/** Puts the folders to the side of the page, or behind a button. */
function settle(): void {
  if (!here()) return;
  const isAtSide = hasTree() && !preferences().isTreeHidden && fits();
  // They slide in when somebody makes room for them, but not with every page that has them.
  if (isAtSide && !isDocked() && !one('.frame').classList.contains('still')) {
    side().classList.add('arrives');
    setTimeout(() => document.querySelector('.tree')?.classList.remove('arrives'), 450);
  }
  body.classList.toggle('has-tree', hasTree());
  body.classList.toggle('tree-docked', isAtSide);
  if (isAtSide || !hasTree()) body.classList.remove('tree-open');
  if (hasTree()) arrange(list());
}

function open(): void {
  if (fits()) {
    prefer({ isTreeHidden: false });
    settle();
  } else {
    giveBack = keepPlace();
    body.classList.add('tree-open');
  }
  reveal();
}

function close(): void {
  const hadFocus = side().contains(document.activeElement);
  body.classList.remove('tree-open');
  if (hadFocus) giveBack();
}

/** With a key, somebody gets to the folders from everywhere, and back again. */
export async function jumpToTree(): Promise<void> {
  if (side().contains(document.activeElement)) {
    close();
    return;
  }
  if (!isNearVaults()) await go({ view: 'vaults' });
  if (!hasTree()) return;
  giveBack = keepPlace();
  if (!isDocked()) open();
  const item = list().querySelector<HTMLElement>('[aria-current]') ?? stopOf(list());
  if (item) focusOn(item);
}

/** Leaves the folders with Esc. Returns false if nobody is there. */
export function leaveTree(): boolean {
  const isThere = isInFront() || side().contains(document.activeElement);
  if (isThere) close();
  return isThere;
}

function fold(path: string, isUnfolded: boolean): void {
  chosen.set(path, isUnfolded);
  draw();
}

sideways.set('tree', (item, step) => {
  const { folder } = item.dataset;
  const rows = all('.tree-row:not(.leaving)', list());
  const index = rows.indexOf(item);
  if (step > 0) {
    if (item.ariaExpanded === 'false') fold(folder!, true);
    if (item.ariaExpanded === 'true') focusOn(rows[index + 1]!);
  } else if (item.ariaExpanded === 'true') fold(folder!, false);
  else {
    const parent = rows.slice(0, index).findLast((other) => Number(other.ariaLevel) < Number(item.ariaLevel));
    if (parent) focusOn(parent);
  }
});

whenShown((route) => {
  // Nothing slides when somebody opens another view, because that has an animation of its own.
  const frame = one('.frame');
  frame.classList.add('still');
  // Whatever is open has to be in sight.
  for (const [path, isUnfolded] of chosen) if (!isUnfolded && isInside(place(), path)) chosen.delete(path);
  if (route.view === 'vaults' && route.folder) chosen.set(route.folder, true);
  if (isInFront()) close();
  settle();
  draw(false);
  reveal();
  void frame.offsetWidth;
  frame.classList.remove('still');
});
watchVaults(() => {
  settle();
  draw();
});
addEventListener('resize', settle);
// The guide has opened or closed at the other side.
document.addEventListener('slv-room', settle);
// Somebody goes on with the page behind them.
for (const name of ['pointerdown', 'focusin']) {
  document.addEventListener(name, ({ target }) => {
    if (isInFront() && !(target as Element).closest('.tree, .tree-show')) close();
  });
}

export function forgetTree(): void {
  chosen.clear();
  giveBack = () => undefined;
}

when({
  'tree-show': () => {
    if (isInFront()) close();
    else open();
  },
  'tree-hide': () => {
    const hadFocus = side().contains(document.activeElement);
    if (isInFront()) {
      close();
      return;
    }
    prefer({ isTreeHidden: true });
    settle();
    if (hadFocus) document.querySelector<HTMLElement>('.tree-show')?.focus();
  },
  'tree-fold': (mark) => {
    const row = mark.closest<HTMLElement>('.tree-row')!;
    fold(row.dataset.folder!, row.ariaExpanded === 'false');
  },
  'tree-go': async (row) => {
    const { path, folder } = row.dataset;
    if (isInFront()) close();
    // The history of a vault is only a step away from it.
    if (!row.ariaCurrent || here()?.view === 'history') await go(path ? { view: 'vault', path } : folder ? { view: 'vaults', folder } : { view: 'vaults' });
    // Somebody is there already.
    else if (folder) fold(folder, row.ariaExpanded === 'false');
    else scrollTo({ top: 0 });
  },
});
