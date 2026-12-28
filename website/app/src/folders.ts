/** Puts the vaults into a tree of their folders. */

import type { Summary } from './types.ts';

export interface Folder {
  path: string;
  /** Its name. A folder with nothing in it but another one has the names of both, such as `web/deploy`. */
  label: string;
  folders: Folder[];
  vaults: Summary[];
  /** How many vaults are in it, and below it. */
  count: number;
}

/** `position` counts from 1, among the `siblings` in the same folder. */
export type Row = { level: number; position: number; siblings: number } & ({ folder: Folder; isOpen: boolean } | { vault: Summary });

const NAMES = new Intl.Collator('en', { numeric: true, sensitivity: 'base' });

export const nameIn = (path: string): string => path.split('/').at(-1)!;
export const isInside = (path: string, folder: string): boolean => !folder || path.startsWith(`${folder}/`);

export function treeOf(vaults: Summary[]): Folder {
  const known = new Map<string, Folder>();
  const root: Folder = { path: '', label: '', folders: [], vaults: [], count: 0 };
  for (const vault of vaults) {
    let folder = root;
    folder.count++;
    for (const label of vault.folder.split('/').filter(Boolean)) {
      const path = folder.path ? `${folder.path}/${label}` : label;
      let next = known.get(path);
      if (!next) {
        next = { path, label, folders: [], vaults: [], count: 0 };
        known.set(path, next);
        folder.folders.push(next);
      }
      folder = next;
      folder.count++;
    }
    folder.vaults.push(vault);
  }
  return tidy(root);
}

function tidy(folder: Folder): Folder {
  const folders = folder.folders.map((child) => {
    let [last, label] = [child, child.label];
    while (!last.vaults.length && last.folders.length === 1) {
      last = last.folders[0]!;
      label += `/${last.label}`;
    }
    return tidy({ ...last, label });
  });
  folders.sort((a, b) => NAMES.compare(a.label, b.label));
  const vaults = [...folder.vaults].sort((a, b) => NAMES.compare(a.file, b.file));
  return { ...folder, folders, vaults };
}

/** What is on the screen, from top to bottom: folders first, and only what is in those that are open. */
export function rowsOf(folder: Folder, isOpen: (folder: Folder) => boolean, level = 1): Row[] {
  const { folders, vaults } = folder;
  const siblings = folders.length + vaults.length;
  return [
    ...folders.flatMap((child, index): Row[] => {
      const row = { level, position: index + 1, siblings, folder: child, isOpen: isOpen(child) };
      return row.isOpen ? [row, ...rowsOf(child, isOpen, level + 1)] : [row];
    }),
    ...vaults.map((vault, index) => ({ level, position: folders.length + index + 1, siblings, vault })),
  ];
}
