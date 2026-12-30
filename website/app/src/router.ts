/** Which part of SLV is on the page, and how somebody gets from one to the other. */

import { slide } from '../../src/client/dom.ts';
import type { Html } from '../../src/html.ts';
import { arrangeAll } from './areas.ts';
import { build, transition } from './dom.ts';
import { report } from './toast.ts';

export type Route =
  /** All vaults, or only those in a folder and below it. */
  | { view: 'vaults'; folder?: string }
  | { view: 'vault'; path: string }
  /** What has happened to a vault, or only to one of its secrets. */
  | { view: 'history'; path: string; secret?: string }
  | { view: 'environments'; key?: string }
  | { view: 'profiles' }
  | { view: 'guide'; section?: string }
  | { view: 'system' };

interface View {
  /** Which entry of the navigation belongs to it. */
  tab: string;
  /** The sections of the guide that help here, the best one first. */
  guide: string[];
  title: (route: never) => string;
  /**
   * Gets what the view needs. After that, it can be drawn at once. What this returns is called when the view gets onto the
   * page. Until then, the one before it still works, and must not work with the data of the next one.
   */
  load: (route: never) => Promise<void | (() => void)>;
  draw: (route: never) => Html;
  /** The view is on the page now. */
  start?: (main: HTMLElement, route: never, before?: Route) => void;
  /** Something may have changed. */
  refresh?: () => Promise<void>;
  /** What somebody has typed and not saved, in a sentence. */
  unsaved?: () => string | undefined;
  /** The page before or after this one, for the arrow keys. */
  turn?: (step: 1 | -1) => void;
  stop?: () => void;
  /** The session is over, so nothing may stay in the memory either. */
  forget?: () => void;
}

const views = new Map<string, View>();
/** The address in the browser never changes, so that its history has no names of vaults in it. */
const visited: { route: Route; scrollY: number }[] = [];
let position = -1;
let current: { route: Route; view: View } | undefined;
let turn = 0;
let mayLeave = async (): Promise<boolean> => true;
const listeners = new Set<(route: Route, view: View) => void>();

export const addView = (name: Route['view'], view: View): void => void views.set(name, view);
export const whenShown = (listener: (route: Route, view: View) => void): void => void listeners.add(listener);
/** Asks before something is gone that somebody has typed. */
export const beforeLeaving = (question: () => Promise<boolean>): void => void (mayLeave = question);
export const here = (): Route | undefined => current?.route;
export const currentView = (): View | undefined => current?.view;
/** The vault that somebody looks at. */
export const vaultAt = (route = here()): string | undefined => (route && 'path' in route ? route.path : undefined);

/** `arrived` is called as soon as nothing can go wrong any more, and says how far down the view was the last time. */
async function show(route: Route, kind: string, arrived: () => number): Promise<void> {
  const view = views.get(route.view)!;
  const mine = ++turn;
  document.body.classList.add('loading');
  let takeOver: void | (() => void);
  try {
    takeOver = await view.load(route as never);
  } finally {
    if (mine === turn) document.body.classList.remove('loading');
  }
  // Somebody has gone on in the meantime.
  if (mine !== turn) return;
  if (visited[position]) visited[position]!.scrollY = scrollY;
  const top = arrived();
  const main = document.querySelector<HTMLElement>('main')!;
  await transition(() => {
    const before = current?.route;
    current?.view.stop?.();
    // They belong to the view that is gone. One that has brought somebody here closes by itself.
    for (const dialog of document.querySelectorAll<HTMLDialogElement>('dialog.sheet[open]:not(.busy)')) dialog.close();
    current = { route, view };
    takeOver?.();
    main.replaceChildren(build(view.draw(route as never)));
    main.dataset.view = route.view;
    document.title = `${view.title(route as never)} – SLV`;
    for (const link of document.querySelectorAll('.top nav [data-view]')) {
      if ((link as HTMLElement).dataset.view === view.tab) link.setAttribute('aria-current', 'page');
      else link.removeAttribute('aria-current');
    }
    slide(document.querySelector<HTMLElement>('.top nav')!);
    // What had the focus is gone. Whoever uses the keyboard or listens to the page goes on with the new view.
    main.focus({ preventScroll: true });
    for (const listener of listeners) listener(route, view);
    view.start?.(main, route as never, before);
    arrangeAll(main);
    scrollTo({ top, behavior: 'instant' });
  }, kind);
}

/** Opens another view. */
export async function go(route: Route, { replace = false, kind = 'forward' } = {}): Promise<void> {
  if (!(await mayLeave())) return;
  await show(route, kind, () => {
    position = Math.max(0, replace ? position : position + 1);
    visited.length = position;
    visited.push({ route, scrollY: 0 });
    history[replace ? 'replaceState' : 'pushState']({ position }, '');
    return 0;
  });
}

/** Goes back to where somebody came from. From one of several vaults, that is not the one before it, but the list. */
export async function back(): Promise<void> {
  const now = current?.route;
  if (!now) return;
  if (now.view === 'vaults') {
    if (now.folder) await go({ view: 'vaults' }, { kind: 'back' });
    return;
  }
  const target = visited.slice(0, position).findLastIndex(({ route }) => route.view !== now.view);
  if (target >= 0) history.go(target - position);
  else await go({ view: 'vaults' }, { kind: 'back' });
}

async function goThrough(next: number): Promise<void> {
  if (!(await mayLeave())) {
    // The browser is there already.
    history.go(position - next);
    return;
  }
  await show(visited[next]!.route, next < position ? 'back' : 'forward', () => {
    position = next;
    return visited[next]!.scrollY;
  });
}

export function startRouter(first: Route): Promise<void> {
  addEventListener('popstate', ({ state }) => {
    const next = (state as { position?: number } | null)?.position;
    if (next === undefined || next === position || !visited[next]) return;
    goThrough(next).catch(report);
  });
  return go(first, { replace: true, kind: 'page' });
}

/** The same vault has another path now. Nothing on the page has to change for that. */
export function moved(from: string, path: string): void {
  for (const { route } of visited) if ('path' in route && route.path === from) route.path = path;
  if (!current) return;
  const { route, view } = current;
  document.title = `${view.title(route as never)} – SLV`;
  for (const listener of listeners) listener(route, view);
}

export function stopRouter(): void {
  turn++;
  current?.view.stop?.();
  current = undefined;
  visited.length = 0;
  for (const view of views.values()) view.forget?.();
}

/** Reads everything again that is on the screen. */
export const refreshView = async (): Promise<void> => current?.view.refresh?.();
