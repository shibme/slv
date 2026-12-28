/** The frame around every view: the way to the others, the search, and the state of the session. */

import { followPointer } from '../../src/client/spot.ts';
import { switchTheme } from '../../src/client/theme.ts';
import { all, slide } from '../../src/client/dom.ts';
import { html, type Html } from '../../src/html.ts';
import { icon, lock, logo } from '../../src/icons.ts';
import { askWhether, hasUnsaved, openDialog, unsavedDialog } from './dialog.ts';
import { make, when } from './dom.ts';
import { openPalette } from './palette.ts';
import { nameOf, symbolOf } from './parts.ts';
import { prefer } from './preferences.ts';
import { beforeLeaving, currentView, go, refreshView, type Route } from './router.ts';
import { ask, loadState, sessionId, state, watchState } from './session.ts';
import { tree } from './tree.ts';
import { loadVaults } from './vault-list.ts';

const TABS: [view: Route['view'], label: string][] = [
  ['vaults', 'Vaults'],
  ['environments', 'Environments'],
  ['profiles', 'Profiles'],
  ['guide', 'Guide'],
];

const RELOAD = 'Reloading the page ends the session. Use this instead.';

export const frame = (): HTMLElement => make(html`<div class="frame">
<a class="skip" href="#content">Skip to the content</a>
<header class="top">
<div class="top-inner">
<button type="button" class="brand" data-do="go" data-view="vaults" aria-label="SLV, all vaults">${logo('top')}<span>SLV</span></button>
<nav class="slide" aria-label="Main">${TABS.map(([view, label], index) => html`<button type="button" data-do="go" data-view="${view}" title="${label} (${index + 1})">${label}</button>`)}</nav>
<div class="top-tools">
<button type="button" class="search-button" data-do="search" aria-label="Search everything">${icon('search')}<span>Search</span><kbd>/</kbd></button>
<span class="refresh-tool"><button type="button" class="tool" data-do="refresh" data-hotkey="r" aria-label="Refresh. ${RELOAD}">${icon('refresh')}</button><span class="refresh-note" aria-hidden="true"><strong>Refresh</strong>${RELOAD}</span></span>
<button type="button" class="tool" data-do="help" aria-label="Guide" title="Guide (?)" aria-expanded="false">${icon('help')}</button>
<button type="button" class="tool" data-do="theme" data-theme-switch aria-label="Switch between light and dark">${icon('sun')}${icon('moon')}</button>
<button type="button" class="session-pill" data-do="session" title="The connection to SLV"></button>
</div>
</div>
<div class="loading-bar" aria-hidden="true"></div>
</header>
${tree()}
<main id="content" tabindex="-1"></main>
</div>`);

const pill = (): Html => {
  const { me } = state();
  const isOpen = me.status === 'open';
  return html`<span class="pill-lock${isOpen && ' open'}">${lock()}</span><span class="pill-name">${me.environment ? nameOf(me.environment) : 'No environment'}</span>`;
};

export function startShell(): void {
  const update = (): void => {
    const button = document.querySelector<HTMLElement>('.session-pill');
    if (button) button.replaceChildren(...make(html`<span>${pill()}</span>`).childNodes);
  };
  update();
  watchState(update);
  followPointer();
  new ResizeObserver(() => all('.top nav.slide').forEach(slide)).observe(document.documentElement);
  // Somebody may press the button to go back once more, instead of an answer.
  let question: Promise<boolean> | undefined;
  beforeLeaving(async () => {
    const lost = currentView()?.unsaved?.() ?? unsavedDialog();
    if (!lost) return true;
    question ??= askWhether('Leave without saving?', lost, 'Leave').finally(() => (question = undefined));
    return question;
  });
  addEventListener('beforeunload', (event) => {
    if (hasUnsaved()) event.preventDefault();
  });
}

/** Reads everything again, instead of loading the page again. */
export async function refresh(button = document.querySelector<HTMLElement>('[data-do=refresh]')): Promise<void> {
  button?.classList.add('turning');
  try {
    await Promise.all([loadState(), loadVaults(true), refreshView(), new Promise((resolve) => setTimeout(resolve, 550))]);
  } finally {
    button?.classList.remove('turning');
  }
}

function showSession(): void {
  const { me, folder, profile, idle, version, platform } = state();
  const env = me.environment;
  openDialog({
    title: 'This session',
    icon: 'lock',
    guide: 'web-interface',
    body: html`<div class="session-card"><div><small>Session ID</small><output class="session-id small">${sessionId()}</output><p>Your terminal shows the same, along with everything that you do here.</p></div></div>
<dl class="facts-list">
<div><dt>Encryption</dt><dd>X25519 and AES-256-GCM, with keys that only exist in memory</dd></div>
<div><dt>Folder</dt><dd><code>${folder}</code></dd></div>
<div><dt>Environment</dt><dd>${env ? html`${icon(symbolOf(env))}${nameOf(env)}${me.status !== 'open' && ', not open'}` : 'None yet'}</dd></div>
<div><dt>Profile</dt><dd>${profile?.name ?? 'None'}</dd></div>
<div><dt>Ends</dt><dd>after ${Math.round(idle / 60) || 1} minutes without use, when you reload, or when you close this page</dd></div>
<div><dt>SLV</dt><dd>${version}, ${platform}</dd></div>
</dl>
<div class="actions session-actions"><button type="button" class="button" data-do="system">${icon('gear')}About this installation</button><button type="button" class="button" data-do="end">${icon('exit')}End the session</button></div>`,
  });
}

const closeDialogs = (): void => {
  for (const dialog of document.querySelectorAll('dialog')) dialog.close();
};

when({
  go: ({ dataset }) => go({ view: dataset.view, path: dataset.path } as Route),
  refresh: (button) => refresh(button),
  theme: (button) => switchTheme(button, (theme) => prefer({ theme: theme ?? null })),
  search: () => openPalette(),
  session: showSession,
  system: () => {
    closeDialogs();
    return go({ view: 'system' });
  },
  end: () => ask('end').catch(() => undefined),
});
