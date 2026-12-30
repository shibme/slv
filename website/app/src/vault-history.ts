/** What is known about the past of the vault that is open. Its page and the one with its history both show it. */

import { ask } from './session.ts';
import type { History, Step } from './types.ts';

let path = '';
let known: History | undefined;
let work: Promise<void> | undefined;
let isOld = false;
const listeners = new Set<() => void>();

export const historyOf = (vault: string): History | undefined => (vault === path ? known : undefined);

/** Calls somebody whenever SLV has looked again. */
export const watchHistory = (listener: () => void): void => void listeners.add(listener);

/**
 * Reads the history of a vault. That takes a while in a large repository. So there is only one question at a time, however
 * often something changes, and the last answer is always about the newest state.
 */
export function loadHistory(vault: string): Promise<void> {
  if (vault !== path) forgetHistory();
  path = vault;
  isOld = true;
  work ??= read().finally(() => (work = undefined));
  return work;
}

async function read(): Promise<void> {
  while (isOld) {
    isOld = false;
    const asked = path;
    try {
      const next = await ask<History>('history', { path }, { quiet: true });
      // Somebody has asked again in the meantime, maybe about another vault.
      if (isOld || path !== asked) continue;
      known = next;
    } catch (error) {
      if (isOld) continue;
      throw error;
    }
    for (const listener of listeners) listener();
  }
}

export function forgetHistory(): void {
  path = '';
  known = undefined;
}

/** What has led to the value of today, for each secret where somebody knows that. */
export function lastChanges({ entries, lastChanges: last }: History): Map<string, Step> {
  const byCommit = new Map(entries.map((step) => [step.commit ?? null, step]));
  // Without any commit, there is nothing to tell.
  if (byCommit.size === Number(byCommit.has(null))) return new Map();
  return new Map(Object.entries(last).map(([name, commit]) => [name, byCommit.get(commit)!]));
}
