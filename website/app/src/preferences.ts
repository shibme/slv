/** What the user likes. SLV keeps it, so that nothing stays in the browser. */

import { ask, state } from './session.ts';
import type { Preferences } from './types.ts';

export const preferences = (): Preferences => state().preferences;

export function prefer(change: Partial<Preferences>): void {
  const before = JSON.stringify(preferences());
  if (JSON.stringify(Object.assign(preferences(), change)) === before) return;
  // If SLV can't save it, the choice is still good for this session.
  ask('preferences', preferences(), { quiet: true }).catch(() => undefined);
}
