/** Who has changed what in a vault, and when. Everybody can see that. Whoever could read an old value still can, and it can come back. */

import { one } from '../../../src/client/dom.ts';
import { html, type Html } from '../../../src/html.ts';
import { icon, type IconName } from '../../../src/icons.ts';
import { focusOn, isKeyboardInUse, setStop } from '../areas.ts';
import { copySecret } from '../clipboard.ts';
import { openDialog } from '../dialog.ts';
import { fill, make, setText, sync, when, type Entry } from '../dom.ts';
import { at, count, list, quote } from '../format.ts';
import { commandBox, commandLine, detailOf, hotkey, nameOf, tag, time } from '../parts.ts';
import { eye, hide, hideAll, isShown, show, type Value } from '../reveal.ts';
import { addView, back, go, here } from '../router.ts';
import { ask, watchState } from '../session.ts';
import { report, say } from '../toast.ts';
import { wayUp } from '../tree.ts';
import type { Change, History, Step } from '../types.ts';
import { forgetHistory, historyOf, loadHistory, watchHistory } from '../vault-history.ts';
import { stem } from '../vault-list.ts';

/** How many commits come at once. */
const PORTION = 100;
/** A commit with more changes than this only shows the first ones, until somebody wants all of them. */
const MANY = 8;
const CONCEALED = '••••••••';

let path = '';
/** If the page is only about one */
let secret: string | undefined;
/** What somebody has typed to find something. */
let filter = '';
let limit = PORTION;
/** The commits that show all of their changes. */
const complete = new Set<string>();
/** The commit that somebody has come from. */
let origin: string | undefined;

const page = (): HTMLElement | null => document.querySelector('.history-page');
const vaultName = (): string => stem(path.split('/').at(-1)!);

const LOOKS: Record<Change['type'], [symbol: IconName, label: string, tone?: 'good' | 'bad' | 'amber']> = {
  created: ['file', 'Created the vault', 'good'],
  broughtBack: ['undo', 'Brought back the vault', 'good'],
  deleted: ['trash', 'Deleted the vault', 'bad'],
  moved: ['folder', 'Moved from'],
  unreadable: ['help', 'Nobody can read this version:', 'amber'],
  unknown: ['help', 'Nobody can read the version before:', 'amber'],
  newKey: ['key', 'New key for the vault'],
  name: ['gear', 'New name'],
  namespace: ['gear', 'New namespace'],
  type: ['gear', 'New type'],
  accessAdded: ['person', 'Access for', 'good'],
  accessRemoved: ['stranger', 'No more access for', 'bad'],
  secretAdded: ['plus', 'Added', 'good'],
  secretChanged: ['pencil', 'Changed'],
  secretRemoved: ['trash', 'Removed', 'bad'],
  secretEncrypted: ['lock', 'Encrypted', 'good'],
  secretDecrypted: ['eye', 'Not encrypted any more:', 'amber'],
};

const isAboutSecret = ({ type }: Change): boolean => type.startsWith('secret');

/** What has happened, and to what. */
function wordsFor(change: Change): [label: string, subject: string] {
  const { type, name = '', value = '', reader, from, reason } = change;
  const [, label] = LOOKS[type];
  if (reader) return [label, nameOf(reader)];
  if (isAboutSecret(change)) return [label, name];
  if (['name', 'namespace', 'type'].includes(type) && !value) return [label.replace('New', 'No more'), ''];
  return [label, from ?? reason ?? value];
}

const keyOf = ({ commit }: Step): string => commit ?? 'now';
const keyOfChange = ({ type, name, reader }: Change): string => `${type} ${reader?.owner ?? name ?? ''}`;

/** Everything that fits to what somebody has typed. If only some changes of a commit do, the others stay away. */
function wanted({ entries }: History): Step[] {
  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  return entries.flatMap((step) => {
    const { commit = '', author = 'not committed yet', email = '', message = '' } = step;
    const about = `${author} ${email} ${message}`;
    const changes = step.changes.filter((change) => {
      if (secret !== undefined) return isAboutSecret(change) && change.name === secret;
      const text = `${about} ${wordsFor(change).join(' ')} ${change.reader?.email ?? ''}`.toLowerCase();
      return words.every((word) => text.includes(word) || (word.length > 3 && commit.startsWith(word)));
    });
    return changes.length ? [{ ...step, changes }] : [];
  });
}

const row = (change: Change): Entry => {
  const { type, name = '', value, isPlaintext, canRead, canRestore, isCurrent, sameAs, lostIn, reader } = change;
  const [symbol, , tone] = LOOKS[type];
  const [label, subject] = wordsFor(change);
  const isSecret = isAboutSecret(change);
  const marks = [isCurrent && 'value of today', sameAs && `as in ${sameAs}`, lostIn && `lost in the merge ${lostIn}`].filter((mark) => typeof mark === 'string');
  // Without a way to do something, the tooltip says why.
  const can = (key: string, title: string, problem: string | false = false): Html => (problem ? html`data-hotkey="${key}" title="${problem}" disabled` : hotkey(key, title));
  const isClosed = !canRead && 'Your environment can’t open the vault as it was then';
  const isInUse = isCurrent === true && 'The vault has this value today';
  const copy = html`${icon('copy')}${icon('check')}`;
  const tools = (): Html => html`${!isPlaintext && eye('old-show', name, can('x', 'Show', isClosed))}
<button type="button" class="tool" data-do="old-copy" data-copy tabindex="-1" aria-label="Copy ${name}" ${can('c', 'Copy', isClosed)}>${copy}</button>
<button type="button" class="tool" data-do="old-restore" tabindex="-1" aria-label="Bring back ${name}" ${can('b', 'Bring back', isInUse || (!canRestore && isClosed))}>${icon('undo')}</button>
${secret === undefined && html`<button type="button" class="tool" data-do="old-history" tabindex="-1" aria-label="Only the history of ${name}" ${can('h', 'Only this secret')}>${icon('history')}</button>`}`;
  return {
    key: keyOfChange(change),
    markup: html`<li class="change${tone && ` ${tone}`}${isPlaintext && ' plain'}" data-item tabindex="-1" aria-label="${[`${label} ${subject}`, ...marks].join(', ')}">
<span class="change-mark">${icon(symbol)}</span>
<span class="change-what" title="${subject}">${label}${subject && secret === undefined && html` <b${(isSecret || type === 'moved') && html` class="exact" translate="no"`}>${subject}</b>`}</span>
<span class="secret-value">${isSecret ? html`<code translate="no" data-value>${isPlaintext ? value : CONCEALED}</code>` : reader && html`<small>${detailOf(reader)}</small>`}</span>
<span class="change-tags">${isCurrent && tag('value of today', 'good')}${sameAs && tag(`as in ${sameAs}`)}${lostIn && tag(`lost in the merge ${lostIn}`, 'amber')}</span>
<span class="secret-actions">${isSecret ? tools() : reader && html`<button type="button" class="tool" data-do="copy-text" data-copy data-text="${reader.key}" data-said="Copied the public key of ${subject}" tabindex="-1" aria-label="Copy the public key of ${subject}" ${can('c', 'Copy the public key')}>${copy}</button>`}</span></li>`,
  };
};

const moment = (step: Step, animated: boolean): Entry => {
  const { commit, shortId = '', author = '', email = '', date = '', message = '' } = step;
  const exact = commit ? at(Date.parse(date)) : '';
  const [title = '', ...rest] = message.trim().split('\n');
  const more = rest.join('\n').trim();
  const who = commit ? html`<strong title="${email}">${author || 'Nobody'}</strong>${time(Date.parse(date))}` : html`<strong>Not committed yet</strong>`;
  const head = commit
    ? html`<span class="moment-title${!title && ' none'}">${title || 'No message'}</span>${more && html`<button type="button" class="tool moment-more" data-do="history-message" data-enter tabindex="-1" aria-expanded="false" title="Whole message"><span class="hidden-label">Whole message</span>${icon('dots')}</button>`}<span class="moment-date">${exact}</span><button type="button" class="moment-id" data-do="copy-text" data-text="${commit}" data-said="Copied the ID of the commit" tabindex="-1" aria-label="Copy the ID ${shortId}" data-hint="Copy the ID" ${hotkey('c', 'Copy the whole ID')}><code>${shortId}</code>${icon('copy')}</button>`
    : html`<span class="moment-title">Only in the file on this computer</span>`;
  return {
    key: keyOf(step),
    markup: html`<li class="moment${!commit && ' now'}"><div class="moment-who">${who}</div><span class="moment-dot" aria-hidden="true"></span>
<div class="moment-card"><div class="moment-head" role="group" data-item data-key="head" tabindex="-1" aria-label="${commit ? `${author}, ${exact}: ${title}` : 'Not committed yet'}">${head}</div>${more && html`<p class="moment-message" hidden>${more}</p>`}
<ul class="change-list"></ul><button type="button" class="more change-more" data-item data-key="more" tabindex="-1" data-do="history-complete" hidden></button></div></li>`,
    fillIn: (element) => {
      // Nobody has to press a button for only one or two more.
      const isShort = step.changes.length > MANY + 2 && !complete.has(keyOf(step));
      const changes = isShort ? step.changes.slice(0, MANY) : step.changes;
      sync(one('.change-list', element), changes.map(row), animated);
      const button = one('.change-more', element);
      button.hidden = !isShort;
      setText(button, `Show ${step.changes.length - MANY} more changes`);
    },
  };
};

const note = (title: string, text: string, command?: string): Html => html`<div class="advice">${icon('branch')}<div><strong>${title}</strong><p>${text}</p>${command && commandBox(command)}</div></div>`;

/** Without a history, what it takes to have one. */
function beginning({ isInGit, entries }: History): Html | false {
  if (!isInGit) return note('This vault isn’t in a Git repository', 'SLV reads the history of a vault from Git. As soon as the file is committed, you see here who has changed what, and when.');
  if (entries.some(({ commit }) => commit)) return false;
  return note('Nothing is committed yet', 'The history of this vault begins with its first commit. From then on, you see here who has changed what, and when.', `git add ${quote(path)}\ngit commit`);
}

/** After the oldest commit that SLV knows, why it isn't the first one. */
const ending = ({ gap }: History): Html | false => gap !== null && note('This isn’t everything', `${gap.reason.charAt(0).toUpperCase() + gap.reason.slice(1)}. This command helps:`, gap.remedy);

const facts = (steps: Step[]): Html => {
  const commits = steps.filter(({ commit }) => commit);
  const people = new Set(commits.map(({ author, email }) => email || author));
  const newest = steps.flatMap(({ changes }) => changes).find(({ lostIn }) => !lostIn);
  return html`<p><code>${path}</code>${commits.length > 0 && html`<span>${count(commits.length, secret === undefined ? 'commit' : 'change')} by ${people.size === 1 ? commits[0]!.author : count(people.size, 'person', 'people')}</span>`}${secret !== undefined && newest?.type === 'secretRemoved' && tag('not in the vault any more', 'amber')}</p>`;
};

function update(animated = true): void {
  const area = page();
  const history = historyOf(path);
  if (!area || !history) return;
  const steps = wanted(history);
  const isAll = steps.length <= limit;
  one('[data-facts]', area).replaceChildren(...make(facts(steps)).childNodes);
  one('.actions', area).hidden = !history.entries.length;
  fill(one('.history-start', area), html`${beginning(history)}`);
  const timeline = one('.timeline', area);
  sync(timeline, steps.slice(0, limit).map((step) => moment(step, animated)), animated);
  timeline.classList.toggle('goes-on', !isAll || history.gap !== null);
  const none = one('.grid-empty', area);
  none.hidden = steps.length > 0 || !history.entries.length;
  none.textContent = filter ? 'Nothing in the history fits to that.' : 'Nothing is known about this secret.';
  const older = one('.history-older', area);
  older.hidden = isAll;
  setText(older, `Show ${Math.min(PORTION, steps.length - limit)} older commits`);
  fill(one('.history-end', area), html`${isAll && ending(history)}`);
}

/** The commit and the change that a button belongs to. */
function changeAt(button: HTMLElement): { row: HTMLElement; step: Step; change: Change } {
  const row = button.closest<HTMLElement>('.change')!;
  const id = row.closest<HTMLElement>('.moment')!.dataset.key;
  const step = historyOf(path)!.entries.find((other) => keyOf(other) === id)!;
  return { row, step, change: step.changes.find((other) => keyOfChange(other) === row.dataset.key)! };
}

interface Preview {
  /** Whoever may still know the value, but can't read the vault any more. */
  former: string[];
  /** The value of today isn't in any commit, so it would be gone. */
  isLost: boolean;
  /** The vault doesn't have this secret today. */
  isNew: boolean;
}

/** Says what will happen to the vault, and asks for it. */
async function bringBack({ step, change: { name = '', type, valueIn } }: { step: Step; change: Change }): Promise<void> {
  const old = { path, name, commit: valueIn };
  const { former, isLost, isNew } = await ask<Preview>('secret.restore', { ...old, preview: true });
  const date = step.date && at(Date.parse(step.date));
  const value = type !== 'secretRemoved' ? `the value from ${date}` : date ? `the value that it had before ${date}` : 'the value that it had before';
  openDialog({
    title: `Bring back ${name}?`,
    icon: 'undo',
    guide: 'bring-back-an-old-value',
    body: html`<div class="sheet-text"><p>${isNew ? html`The vault gets <strong>${name}</strong> again, with ${value}.` : html`<strong>${name}</strong> gets ${value}, in place of the one of today.`}</p>
${isLost && html`<p class="note-line amber">${icon('help')}<span>The value of today isn’t in any commit. After this, nobody can get it back.</span></p>`}
${former.length > 0 && html`<p class="note-line amber">${icon('stranger')}<span>${list(former)} can’t read this vault any more, but may still know the old value. A new one is safer.</span></p>`}</div>`,
    submit: 'Bring it back',
    // As long as nothing gets lost, Enter is enough.
    isDanger: isLost,
    act: async () => {
      await ask('secret.restore', { ...old, version: historyOf(path)?.version });
      say(html`<strong>${name}</strong> has its old value again`);
      await loadHistory(path);
    },
  });
}

addView('history', {
  tab: 'vaults',
  guide: ['see-what-has-changed', 'bring-back-an-old-value', 'change-a-secret', 'somebody-leaves', 'keys-in-the-web-interface'],
  title: ({ path: file, secret: name }: { path: string; secret?: string }) => `History of ${name ?? stem(file.split('/').at(-1)!)}`,
  load: async (route: { path: string; secret?: string }) => {
    // The page of the vault knows it already, most of the time.
    if (!historyOf(route.path)) await loadHistory(route.path);
    return () => {
      ({ path, secret } = route);
      filter = '';
      limit = PORTION;
      complete.clear();
    };
  },
  draw: () => html`<div class="page history-page${secret !== undefined && ' of-one'}">
<header class="page-head">
<div class="page-title">${wayUp(html`<button type="button" class="back" data-do="history-leave">${icon('arrow', 'back')}${vaultName()}</button>`)}<h1>History of ${secret ?? vaultName()}</h1><p class="page-sub" data-facts></p></div>
<div class="actions">${secret === undefined ? html`<div class="filter-field">${icon('search')}<input type="search" name="filter" aria-label="Search the history" placeholder="Secret, person or message" autocomplete="off" spellcheck="false" ${hotkey('f', 'Search')}></div>` : html`<button type="button" class="button" data-do="history-whole" ${hotkey('h', 'Whole vault')}>${icon('history')}Whole vault</button>`}</div>
</header>
<div class="history-start"></div>
<ol class="timeline" data-area="main"></ol>
<p class="grid-empty" hidden></p>
<button type="button" class="button history-older" data-do="history-older" hidden></button>
<div class="history-end"></div>
<div class="cli-place">${commandLine(`slv vault history -v ${quote(path)}${secret === undefined ? '' : ` -n ${quote(secret)}`}`)}</div>
</div>`,
  start: (main) => {
    update(false);
    main.querySelector('input[name=filter]')?.addEventListener('input', ({ target }) => {
      filter = (target as HTMLInputElement).value;
      limit = PORTION;
      update(false);
    });
    // Whoever looks at only one secret, or at all of them again, goes on at the same commit.
    const place = origin && main.querySelector<HTMLElement>(`.moment[data-key="${origin}"] :is(.change, .moment-head)`);
    origin = undefined;
    if (place) {
      setStop(place);
      if (isKeyboardInUse()) queueMicrotask(() => focusOn(place));
    }
    loadHistory(path).catch(report);
  },
  refresh: () => loadHistory(path),
  stop: hideAll,
  forget: () => {
    filter = '';
    path = '';
    secret = undefined;
    forgetHistory();
  },
});

watchHistory(() => {
  if (here()?.view === 'history') update();
});
// Which old values somebody can read depends on their environment.
watchState(() => {
  if (here()?.view === 'history') loadHistory(path).catch(report);
});

when({
  'history-leave': back,
  'history-whole': () => go({ view: 'history', path }),
  'history-older': () => {
    limit += PORTION;
    update(false);
  },
  'history-complete': (button) => {
    const step = button.closest<HTMLElement>('.moment')!;
    const known = step.querySelectorAll('.change').length;
    complete.add(step.dataset.key!);
    update();
    // The button is gone now. The keyboard goes on with what came in its place.
    const next = step.querySelectorAll<HTMLElement>('.change')[known];
    if (next && isKeyboardInUse()) focusOn(next);
  },
  'history-message': (button) => {
    const message = one('.moment-message', button.closest('.moment-card')!);
    message.hidden = !message.hidden;
    button.setAttribute('aria-expanded', String(!message.hidden));
  },
  'old-show': async (button) => {
    const { row: element, change } = changeAt(button);
    if (isShown(element)) {
      hide(element);
      return;
    }
    const value = await ask<Value>('secret.show', { path, name: change.name, commit: change.valueIn });
    // The page may be another one by now.
    if (element.isConnected) show(element, value, CONCEALED);
  },
  'old-copy': async (button) => {
    const { name, valueIn } = changeAt(button).change;
    await copySecret('secret.copy', { path, name, commit: valueIn });
    button.classList.add('done');
    setTimeout(() => button.classList.remove('done'), 1400);
    say(html`Copied the value of <strong>${name}</strong>`);
  },
  'old-restore': (button) => bringBack(changeAt(button)),
  'old-history': (button) => {
    const { step, change } = changeAt(button);
    origin = keyOf(step);
    return go({ view: 'history', path, secret: change.name });
  },
});
