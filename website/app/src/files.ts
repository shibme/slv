/** Lets somebody choose a file from the folder of SLV. It stays there, and SLV reads it itself. */

import { one } from '../../src/client/dom.ts';
import { html, type Html } from '../../src/html.ts';
import { icon } from '../../src/icons.ts';
import { firstOf, focusOn } from './areas.ts';
import { sync } from './dom.ts';
import { ask, state } from './session.ts';
import { report } from './toast.ts';

interface Folder {
  folder: string;
  entries: { name: string; isFolder: boolean; size: number }[];
}

const size = (bytes: number): string => (bytes < 1024 ? `${bytes} B` : bytes < 1024 ** 2 ? `${Math.round(bytes / 1024)} KB` : `${(bytes / 1024 ** 2).toFixed(1)} MB`);

export const filesField = (label: string): Html => html`<div class="files field full"><span class="picker-label">${label}</span><p class="files-path"></p><ul class="files-list" role="listbox" aria-label="${label}" data-area="files"></ul><input type="hidden" name="file"></div>`;

/** `chosen` hears about every file that somebody points at. */
export function startFiles(area: Element, chosen: (path: string) => void): void {
  const field = one('.files', area);
  const list = one('.files-list', field);
  const path = one('.files-path', field);
  const hidden = one<HTMLInputElement>('input[type=hidden]', field);

  async function open(folder: string): Promise<void> {
    const { entries } = await ask<Folder>('files', { folder });
    const parts = folder.split('/').filter(Boolean);
    path.replaceChildren(document.createTextNode([state().folder, ...parts].join('/')));
    const up = folder ? [{ key: '..', markup: html`<li role="option" data-item tabindex="-1" data-folder="${parts.slice(0, -1).join('/')}">${icon('up')}<span>One folder up</span></li>` }] : [];
    // Without a field before it, the list is the first thing that somebody needs.
    const isNext = list.contains(document.activeElement) || Boolean(document.activeElement?.closest('.sheet-foot'));
    list.replaceChildren();
    sync(
      list,
      [
        ...up,
        ...entries.map(({ name, isFolder, size: bytes }) => {
          const full = folder ? `${folder}/${name}` : name;
          return { key: full, markup: isFolder ? html`<li role="option" data-item tabindex="-1" data-folder="${full}">${icon('folder')}<span>${name}</span></li>` : html`<li role="option" data-item tabindex="-1" aria-selected="false" data-file="${full}">${icon('file')}<span>${name}</span><small>${size(bytes)}</small></li>` };
        }),
      ],
      false,
    );
    list.scrollTop = 0;
    const first = firstOf(list);
    if (isNext && first) focusOn(first);
  }

  function choose(item: HTMLElement): void {
    if (item.dataset.folder !== undefined) {
      open(item.dataset.folder).catch(report);
      return;
    }
    for (const other of list.children) other.setAttribute('aria-selected', String(other === item));
    hidden.value = item.dataset.file!;
    chosen(item.dataset.file!);
  }

  list.addEventListener('click', ({ target }) => {
    const item = (target as Element).closest<HTMLElement>('li');
    if (item) choose(item);
  });
  list.addEventListener('keydown', (event) => {
    if (event.ctrlKey || event.metaKey) return;
    const item = event.target as HTMLElement;
    const isFolder = item.dataset.folder !== undefined;
    const up = list.querySelector<HTMLElement>('[data-key=".."]');
    const wanted = { Enter: item, ' ': item, ArrowRight: isFolder ? item : null, ArrowLeft: up, Backspace: up }[event.key];
    if (!wanted) return;
    event.preventDefault();
    choose(wanted);
  });
  open('').catch(report);
}
