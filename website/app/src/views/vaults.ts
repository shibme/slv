import { html, type Html } from '../../../src/html.ts';
import { icon, lock } from '../../../src/icons.ts';
import { one } from '../../../src/client/dom.ts';
import { advice } from '../advice.ts';
import { focusOn, isKeyboardInUse, setStop } from '../areas.ts';
import { fill, sync, when, type Entry } from '../dom.ts';
import { isInside, nameIn } from '../folders.ts';
import { count, quote } from '../format.ts';
import { enliven, explain, piece } from '../guide.ts';
import { commandLine, hotkey, nameOf, tag, time } from '../parts.ts';
import { created, openNewVault } from '../new-vault.ts';
import { addView, here, refreshView, vaultAt, type Route } from '../router.ts';
import { ask, loadState, state, watchState } from '../session.ts';
import { inTerminal } from '../terminal.ts';
import { say } from '../toast.ts';
import { forgetTree, toAllVaults, wayUp } from '../tree.ts';
import { forgetVaults, knownVaults, loadVaults, rootName, stem, vaultList, watchVaults } from '../vault-list.ts';
import type { Summary } from '../types.ts';

/** What somebody has typed to find a vault. */
let filter = '';

/** Without one, all vaults are on the page. */
const folder = (): string => {
  const route = here();
  return (route?.view === 'vaults' && route.folder) || '';
};

const LETTERS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
/** Looks like the encrypted value in the file. The real one is only read when somebody opens the vault. */
function sealed(name: string): string {
  let number = 7;
  let text = 'SLV_VSS_AFLG';
  for (const letter of name) number = (number * 31 + letter.charCodeAt(0)) >>> 0;
  while (text.length < 34) {
    number = (Math.imul(number, 1103515245) + 12345) >>> 0;
    text += LETTERS[(number >>> 16) % 32];
  }
  return text;
}

const LINES = 4;

const card = (vault: Summary): Entry => {
  const secrets = vault.secrets ?? [];
  const more = secrets.length - LINES;
  if (vault.error)
    return {
      key: vault.path,
      markup: html`<li class="vault-item"><div class="vault-card broken"><span class="vault-top"><span class="vault-lock">${icon('file')}</span><span class="vault-name"><strong>${stem(vault.file)}</strong><small>${vault.path}</small></span></span><span class="vault-problem"><strong>SLV can’t read this file</strong>${vault.error.charAt(0).toUpperCase() + vault.error.slice(1)}</span><span class="vault-end">${explain('messages-and-what-to-do', 'What can I do?', true)}${time(vault.changed)}</span></div></li>`,
    };
  return {
    key: vault.path,
    markup: html`<li class="vault-item"><button type="button" class="vault-card spot${vault.isOpen && ' open'}" data-item tabindex="-1" data-do="go" data-view="vault" data-path="${vault.path}">
<span class="vault-top"><span class="vault-lock">${lock()}</span><span class="vault-name"><strong>${stem(vault.file)}</strong><small>${vault.path}</small></span>${vault.namespace && tag(vault.namespace, 'cube')}</span>
<span class="vault-lines">${secrets.slice(0, more === 1 ? LINES + 1 : LINES).map((name) => html`<span><b>${name}</b><i>${sealed(name)}</i></span>`)}${more > 1 && html`<span class="vault-more">and ${more} more</span>`}${!secrets.length && html`<span class="vault-more">No secrets yet</span>`}</span>
<span class="vault-end"><span>${icon('people')}${count(vault.readers ?? 0, 'reader')}</span><span>${vault.isOpen ? 'You can read it' : 'You can only add'}</span>${time(vault.changed)}</span>
</button></li>`,
  };
};

const wanted = (): Summary[] => {
  const query = filter.trim().toLowerCase();
  const inFolder = knownVaults().filter(({ path }) => isInside(path, folder()));
  return inFolder.filter(({ path, name = '', namespace = '', secrets = [] }) => !query || [path, name, namespace, ...secrets].join('\n').toLowerCase().includes(query));
};

/** The first steps, in an empty folder. */
function tour(): Html {
  const { me, folder: root } = state();
  const name = root === '~' ? 'your home folder' : rootName();
  const hasKey = me.isRegistered || me.status === 'open';
  const steps: { title: string; text: string; isDone: boolean; action?: Html }[] = [
    { title: 'Create your environment', text: 'It is your key. A password protects it, and you only enter that in the terminal.', isDone: hasKey, action: html`<button type="button" class="button primary" data-do="new-self">${icon('person')}Create your environment</button>` },
    { title: 'Create a vault', text: 'It is a file in this folder, next to your code. You decide who can read it.', isDone: false, action: html`<button type="button" class="button ${hasKey && 'primary'}" data-do="new-vault" ${hotkey('n', 'New vault')}>${icon('file')}Create a vault</button>` },
    { title: 'Add your first secret', text: 'Type it in, or import a .env file. SLV encrypts every value on its own.', isDone: false },
    { title: 'Commit the file', text: 'It belongs to your code from now on. Nobody can read the values without being a reader.', isDone: false },
  ];
  const now = steps.findIndex(({ isDone }) => !isDone);
  return html`<section class="tour">
<div class="tour-head"><h1>Four steps to your first secret</h1><p class="lead">There is no vault in <strong title="${root}">${name}</strong> yet. This is all that it takes, and SLV leads you through it.</p></div>
<ol class="tour-steps">${steps.map(({ title, text, isDone, action }, index) => html`<li class="spot ${isDone ? 'done' : index === now ? 'now' : 'next'}"><span class="tour-number">${isDone ? icon('check') : index + 1}</span><h2>${title}</h2><p>${text}</p>${!isDone && action}</li>`)}</ol>
<div class="tour-idea"><div class="section-head"><h2>This is the idea</h2>${explain('how-it-works-in-one-minute', 'Read more about it')}</div></div>
</section>`;
}

/** Shows how vaults work, with the piece from the guide that everybody can play with. */
function showIdea(page: Element): void {
  const demo = piece('how-it-works-in-one-minute', 'access');
  const place = page.querySelector('.tour-idea');
  if (!demo || !place) return;
  place.append(demo);
  enliven(place);
}

const cards = (): Html => {
  const path = [state().folder, folder()].filter(Boolean).join('/');
  const { isComplete, onlyHere } = vaultList();
  return html`<header class="page-head"><div class="page-title">${wayUp(folder() !== '' && toAllVaults())}<h1>${folder() ? nameIn(folder()) : 'Vaults'}</h1><p class="page-sub path-line" title="${path}">${icon('folder')}<code>‎${path}</code></p></div>
<div class="actions">${knownVaults().length > 5 && html`<div class="filter-field">${icon('search')}<input type="search" name="filter" value="${filter}" aria-label="Filter vaults" placeholder="Filter by name or secret" autocomplete="off" spellcheck="false" ${hotkey('f', 'Filter')}></div>`}<button type="button" class="button primary" data-do="new-vault" ${hotkey('n', 'New vault')}>${icon('plus')}New vault</button></div></header>
<div class="advice-place">${advice()}</div>
<ul class="vault-grid" data-area="main"></ul>
<p class="grid-empty" hidden></p>
${!isComplete && html`<p class="quiet page-note">This folder is very large, so there may be more vaults than SLV has found in time. Start it closer to them.</p>`}
${onlyHere && html`<p class="quiet page-note">SLV doesn’t look into the folders below, because this is your home folder. Start it in your project to see more.</p>`}
<div class="cli-place">${commandLine(folder() ? `slv vault ls ${quote(folder())} -r -l` : 'slv vault ls -r -l')}</div>`;
};

const isTour = (): boolean => !knownVaults().length;
let wasTour = false;

function update(animated = true): void {
  const page = document.querySelector('main[data-view=vaults] .page');
  if (!page) return;
  if (isTour() || wasTour) {
    fill(page, isTour() ? tour() : cards());
    wasTour = isTour();
    if (wasTour) showIdea(page);
  }
  if (isTour()) return;
  const found = wanted();
  sync(one('.vault-grid', page), found.map(card), animated && !wasTour);
  const empty = one('.grid-empty', page);
  empty.hidden = found.length > 0;
  empty.textContent = filter ? 'No vault and no secret has this name.' : 'There is no vault in this folder any more.';
  fill(one('.advice-place', page), html`${advice()}`);
}

/** How long somebody waits for new information about vaults that the page knows already. */
const PATIENCE = 150;

addView('vaults', {
  tab: 'vaults',
  guide: ['how-it-works-in-one-minute', 'create-a-vault', 'use-one-vault-for-each-stage', 'move-between-vaults', 'your-first-vault', 'keys-in-the-web-interface'],
  title: ({ folder: name }: { folder?: string }) => name ?? 'Vaults',
  load: async () => {
    const work = loadVaults();
    work.catch(() => undefined);
    await (isTour() ? work : Promise.race([work, new Promise((resolve) => setTimeout(resolve, PATIENCE))]));
  },
  draw: () => {
    wasTour = isTour();
    return html`<div class="page">${isTour() ? tour() : cards()}</div>`;
  },
  start: (main, _, before?: Route) => {
    main.querySelector('input[name=filter]')?.addEventListener('input', ({ target }) => {
      filter = (target as HTMLInputElement).value;
      update(false);
    });
    if (isTour()) showIdea(main);
    else update(false);
    // Whoever comes back from a vault goes on at the same place.
    const from = before && vaultAt(before);
    const card = from && main.querySelector<HTMLElement>(`[data-path="${CSS.escape(from)}"]`);
    if (!card) return;
    setStop(card);
    if (isKeyboardInUse()) queueMicrotask(() => focusOn(card));
  },
  forget: () => {
    filter = '';
    forgetVaults();
    forgetTree();
    created.clear();
  },
});

watchVaults(() => {
  if (here()?.view === 'vaults') update();
});
// The first steps and the advice depend on the environment of the user.
watchState(() => update(false));

when({
  // In the folder that somebody looks at, or next to the vault that is open
  'new-vault': () => {
    const near = vaultAt()?.split('/').slice(0, -1).join('/') ?? folder();
    return openNewVault(near);
  },
  'open-environment': async () => {
    const me = await inTerminal('SLV needs the password of your environment. You only enter it there, never in a page.', ask<{ status: string; environment: Parameters<typeof nameOf>[0] | null }>('environment.open'));
    await Promise.all([loadState(), refreshView()]);
    if (me.status === 'open') say(`${me.environment ? nameOf(me.environment) : 'Your environment'} is open now`);
  },
});
