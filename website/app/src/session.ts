/** What all parts of the page share: the connection, what SLV says about itself, and what happens when something changes. */

import { Refusal, type Connection, type Settings } from './connection.ts';
import type { State } from './types.ts';

let connection: Connection | undefined;
let known: State | undefined;
const listeners = new Set<() => void>();

export const use = (value: Connection): void => void (connection = value);
export const isConnected = (): boolean => connection !== undefined;
export const sessionId = (): string => connection?.sessionId ?? '';
export const forget = (): void => {
  connection = undefined;
  known = undefined;
};

/** Asks SLV to do something. */
export function ask<T>(action: string, details?: object, settings?: Settings): Promise<T> {
  if (!connection) return Promise.reject(new Refusal('ended', 'The connection to SLV has ended.'));
  return connection.ask<T>(action, details, settings);
}

export const state = (): State => known!;

export async function loadState(settings?: Settings): Promise<State> {
  known = await ask<State>('state', {}, settings);
  for (const listener of listeners) listener();
  return known;
}

/** Calls somebody whenever SLV has said something new about itself. */
export const watchState = (listener: () => void): void => void listeners.add(listener);
