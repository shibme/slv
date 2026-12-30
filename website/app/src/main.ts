import { connect, type End } from './connection.ts';
import { listenToClicks, settled } from './dom.ts';
import { loadGuide } from './guide.ts';
import { setTimeLeft, stopWatching, watchUse } from './idle.ts';
import { startKeyboard } from './keyboard.ts';
import { readLink } from './noise.ts';
import { refreshView, startRouter, stopRouter } from './router.ts';
import { forget, loadState, use } from './session.ts';
import { frame, refresh, startShell } from './shell.ts';
import { report, say } from './toast.ts';
import { loadVaults } from './vault-list.ts';
import { removeGate, showComparison, showConnecting, showEnd, showWelcome } from './views/gate.ts';
import './views/environments.ts';
import './views/guide.ts';
import './views/history.ts';
import './views/profiles.ts';
import './views/system.ts';
import './views/vault.ts';
import './views/vaults.ts';

let isOver = false;

/** Forgets everything. What was on the page is gone, too. */
function end(reason: End): void {
  if (isOver) return;
  isOver = true;
  forget();
  stopWatching();
  stopRouter();
  for (const element of [...document.body.children]) if (element.id !== 'gate') element.remove();
  document.body.className = '';
  showEnd(reason);
}

/** Something has changed in the folder, for example because of `git pull`. */
const changed = settled(() => {
  if (isOver) return;
  // The folders at the side show all vaults, whatever else is on the page.
  Promise.all([loadVaults(true), refreshView()]).catch(report);
}, 250);

function listen(event: { event: string; text?: unknown; left?: unknown }): void {
  if (event.event === 'changed') changed();
  if (event.event === 'notice') say(String(event.text), 'note');
  if (event.event === 'time') setTimeLeft(Number(event.left));
}

async function canEncrypt(): Promise<boolean> {
  try {
    await crypto.subtle.generateKey({ name: 'X25519' }, false, ['deriveBits']);
    return true;
  } catch {
    return false;
  }
}

async function start(): Promise<void> {
  // A browser may prepare the page before anybody has opened it.
  const { prerendering } = document as Document & { prerendering?: boolean };
  if (prerendering) await new Promise((resolve) => document.addEventListener('prerenderingchange', resolve, { once: true }));
  const link = readLink(location.hash);
  // From now on, the key of the link is only in here.
  history.replaceState(null, '', '/');
  if (!link) {
    const [visit] = performance.getEntriesByType('navigation') as PerformanceNavigationTiming[];
    showEnd(visit?.type === 'reload' ? 'reloaded' : 'no-link');
    return;
  }
  showConnecting();
  if (!(await canEncrypt())) {
    showEnd('old-browser');
    return;
  }
  const connection = await connect(link, listen, end);
  showComparison(connection.sessionId);
  await connection.agreed;
  use(connection);
  const [state] = await Promise.all([loadState(), loadGuide(), showWelcome()]);
  setTimeLeft(state.idle);
  document.body.append(frame());
  startShell();
  startKeyboard(refresh);
  watchUse();
  await startRouter({ view: 'vaults' });
  removeGate();
}

listenToClicks(report);
// Somebody has pasted a new link into the same tab.
addEventListener('hashchange', () => {
  if (readLink(location.hash)) location.reload();
});
start().catch((error: unknown) => {
  if (!isOver) report(error);
});
