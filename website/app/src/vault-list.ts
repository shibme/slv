/** The vaults that SLV has found. The overview, the folders at the side and the search all use this list. */

import { ask, state, watchState } from './session.ts';
import { report } from './toast.ts';
import type { Summary, VaultList } from './types.ts';

const NOTHING: VaultList = { vaults: [], isComplete: true, onlyHere: false };
let list = NOTHING;
let [asked, answered] = [0, 0];
let reader = '';
const listeners = new Set<() => void>();

export const vaultList = (): VaultList => list;
export const knownVaults = (): Summary[] => list.vaults;
export const stem = (file: string): string => file.replace(/\.slv(\.ya?ml)?$/, '');

/** The name of the folder that SLV was started in. On Windows, its path is written in another way. */
export const rootName = (): string => state().folder.split(/[\\/]/).at(-1) || state().folder;

/** Calls somebody whenever SLV has looked again. */
export const watchVaults = (listener: () => void): void => void listeners.add(listener);

export async function loadVaults(quiet = false): Promise<void> {
  const mine = ++asked;
  const next = await ask<VaultList>('vaults', {}, { quiet });
  // The answer to a later question was faster.
  if (mine < answered) return;
  answered = mine;
  list = next;
  for (const listener of listeners) listener();
}

export function forgetVaults(): void {
  list = NOTHING;
  reader = '';
}

// Which vaults somebody can read depends on their environment.
watchState(() => {
  const { me } = state();
  const now = `${me.status} ${me.environment?.key}`;
  if (reader && reader !== now) loadVaults(true).catch(report);
  reader = now;
});
