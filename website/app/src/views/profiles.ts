import { one } from '../../../src/client/dom.ts';
import { html, type Html } from '../../../src/html.ts';
import { icon } from '../../../src/icons.ts';
import { Refusal } from '../connection.ts';
import { confirm, openDialog } from '../dialog.ts';
import { fill, sync, when, type Entry } from '../dom.ts';
import { count, quote } from '../format.ts';
import { explain } from '../guide.ts';
import { check, choices, commandLine, field, hotkey, setCommand, tag, time } from '../parts.ts';
import { addView, here } from '../router.ts';
import { ask, loadState } from '../session.ts';
import { inTerminal } from '../terminal.ts';
import { say } from '../toast.ts';
import type { Profile } from '../types.ts';

let profiles: Profile[] = [];

const interval = (text = ''): string => text.replace(/^(\d+h)0m0s$/, '$1').replace(/^((?:\d+h)?\d+m)0s$/, '$1');

const card = (profile: Profile): Entry => ({
  key: profile.name,
  markup: html`<li class="profile-card spot${profile.isActive && ' active'}" data-item tabindex="-1"><div class="profile-head"><span class="env-icon">${icon(profile.type === 'http' ? 'cloud' : 'branch')}</span><div><h2>${profile.name}</h2><p>${profile.address ? html`<code>${profile.address}</code>${profile.branch && html` <span>branch ${profile.branch}</span>`}` : ''}</p></div>${profile.isActive ? tag('in use', 'good') : ''}</div>
${profile.problem && html`<p class="wrong">${profile.problem}</p>`}
<dl class="profile-facts"><div><dt>Environments</dt><dd>${profile.environments ?? 0}</dd></div><div><dt>Root environment</dt><dd>${profile.root ?? 'none'}</dd></div><div><dt>Updated</dt><dd>${time(profile.syncedAt)}</dd></div><div><dt>Interval</dt><dd>${interval(profile.interval)}</dd></div><div><dt>Changes</dt><dd>${profile.canWrite ? 'possible' : 'read only'}</dd></div></dl>
<div class="actions">${!profile.isActive && html`<button type="button" class="button primary" data-enter tabindex="-1" data-do="profile-use" data-name="${profile.name}">${icon('check')}Use it</button>`}<button type="button" class="button" tabindex="-1" data-do="profile-sync" data-name="${profile.name}" ${hotkey('s', 'Update now')}>${icon('refresh')}Update now</button>${!profile.isActive && html`<button type="button" class="button danger-text" tabindex="-1" data-do="profile-delete" data-name="${profile.name}" ${hotkey('d', 'Remove')}>${icon('trash')}Remove</button>`}</div></li>`,
});

const draw = (): Html => html`<div class="page">
<header class="page-head"><div class="page-title"><h1>Profiles</h1><p class="page-sub">The address books of your teams</p></div><div class="actions"><button type="button" class="button primary" data-do="new-profile" ${hotkey('n', 'New profile')}>${icon('plus')}New profile</button></div></header>
<ul class="profile-list" data-area="main"></ul><div class="book-empty" hidden></div>
<div class="cli-place">${commandLine('slv profile ls')}</div></div>`;

function update(animated = true): void {
  const page = document.querySelector('main[data-view=profiles] .page');
  if (!page) return;
  sync(one('.profile-list', page), profiles.map(card), animated);
  const empty = one('.book-empty', page);
  empty.hidden = profiles.length > 0;
  if (!profiles.length) fill(empty, html`<div class="empty-state">${icon('people')}<h2>Names instead of keys</h2><p>A profile is a list of environments that you share with your team, in a Git repository or on a web server. With one, you write <code>prod</code> or <code>bob@example.com</code>, and SLV finds the key.</p><div class="actions"><button type="button" class="button primary" data-do="new-profile">${icon('plus')}Set up a profile</button>${explain('set-up-a-profile-for-your-team')}</div></div>`);
}

async function load(): Promise<void> {
  ({ profiles } = await ask<{ profiles: Profile[] }>('profiles', {}, { quiet: true }));
  profiles.sort((a, b) => Number(b.isActive) - Number(a.isActive) || a.name.localeCompare(b.name));
}

async function refresh(): Promise<void> {
  await Promise.all([load(), loadState({ quiet: true })]);
  if (here()?.view === 'profiles') update();
}

addView('profiles', {
  tab: 'profiles',
  guide: ['set-up-a-profile-for-your-team', 'keep-up-to-date', 'the-root-environment', 'more-than-one-profile', 'a-profile-on-a-web-server'],
  title: () => 'Profiles',
  load,
  draw,
  start: () => update(false),
  refresh,
  forget: () => {
    profiles = [];
  },
});

interface Part {
  id: string;
  label: string;
  option: string;
  placeholder?: string;
  hint?: string;
  isRequired?: boolean;
  isSecret?: boolean;
  /** Only makes sense for some addresses. */
  fits?: (address: string) => boolean;
  /** Few people need it. */
  isRare?: boolean;
}

const isWeb = (address: string): boolean => /^https?:/.test(address);
const isSsh = (address: string): boolean => address !== '' && !isWeb(address);

/** The parts of a remote profile, with words that people know. */
const REMOTES: Record<string, Part[]> = {
  git: [
    { id: 'repo', label: 'Repository', placeholder: 'git@github.com:team/slv-profile.git', isRequired: true, option: '--repo' },
    { id: 'username', label: 'User name', option: '--username', fits: isWeb },
    { id: 'token', label: 'Token', isSecret: true, hint: 'SLV encrypts it before it is saved.', option: '--token', fits: isWeb },
    { id: 'ssh-key', label: 'SSH key', placeholder: '~/.ssh/id_ed25519', hint: 'The path to the file. Without it, your SSH agent has to know the key.', option: '--ssh-key', fits: isSsh },
    { id: 'branch', label: 'Branch', placeholder: 'the usual one', option: '--branch', isRare: true },
    { id: 'committer-name', label: 'Your name in commits', placeholder: 'as in your Git', option: '--committer-name', isRare: true },
    { id: 'committer-email', label: 'Your email in commits', placeholder: 'as in your Git', option: '--committer-email', isRare: true },
  ],
  http: [
    { id: 'url', label: 'Address', placeholder: 'https://example.com/slv', isRequired: true, hint: 'The folder with the file environments.yaml', option: '--url' },
    { id: 'auth-header', label: 'Header to sign in', placeholder: 'Authorization: Bearer …', isSecret: true, hint: 'SLV encrypts it before it is saved.', option: '--auth-header' },
  ],
};

/** Without those that don't fit to the address, even if somebody has filled them in before. */
const partsFor = (type: string, value: (name: string) => string): Part[] => REMOTES[type]!.filter(({ fits }) => !fits || fits(value('repo').trim()));

function openNewProfile(): void {
  openDialog({
    title: 'New profile',
    icon: 'people',
    guide: 'set-up-a-profile-for-your-team',
    submit: 'Create the profile',
    isWide: true,
    body: html`${choices('type', [
      { value: 'git', icon: 'branch', title: 'A Git repository', text: 'The usual way. Your team can add environments, and see who did it.' },
      { value: 'http', icon: 'cloud', title: 'A web server', text: 'Read only. For large teams that make the list themselves.' },
    ])}
<div class="fields">${field({ name: 'name', label: 'Name', placeholder: 'team', isRequired: true, isWide: true })}</div>
<div class="remote-fields fields"></div>
<details class="more-options"><summary>More options${icon('chevron')}</summary><div class="fields rare-fields"></div><div class="fields">${field({ name: 'interval', label: 'Update every', placeholder: '1h', hint: 'For example 30m or 12h' })}</div><div class="switches" data-read-only>${check('isReadOnly', 'Only read it', 'SLV never writes into the repository.')}</div></details>
${commandLine('slv profile new git')}`,
    start: ({ element, form, value, checked }) => {
      const describe = (): void => {
        const type = value('type');
        for (const { id, fits } of REMOTES[type]!) if (fits) one(`[name="${id}"]`, form).closest<HTMLElement>('.field')!.hidden = !fits(value('repo').trim());
        // What is secret has no place in a command that people copy.
        const options = partsFor(type, value).map(({ id, option, isSecret }) => (value(id).trim() ? ` ${option} ${isSecret ? '...' : quote(value(id).trim())}` : ''));
        setCommand(element, `slv profile new ${type} --name ${quote(value('name').trim() || 'team')}${options.join('')}${value('interval').trim() ? ` --sync-interval ${quote(value('interval').trim())}` : ''}${type === 'git' && checked('isReadOnly') ? ' --read-only' : ''}`);
      };
      const change = (): void => {
        const type = value('type');
        const draw = ({ id, label, placeholder, hint, isRequired, isSecret }: Part): Html => field({ name: id, label, placeholder, hint, isRequired, isMono: true, isWide: isRequired, type: isSecret ? 'password' : 'text' });
        fill(one('.remote-fields', element), html`${REMOTES[type]!.filter(({ isRare }) => !isRare).map(draw)}`);
        fill(one('.rare-fields', element), html`${REMOTES[type]!.filter(({ isRare }) => isRare).map(draw)}`);
        one('[data-read-only]', element).hidden = type !== 'git';
        describe();
      };
      form.addEventListener('input', describe);
      form.addEventListener('change', ({ target }) => (target as HTMLInputElement).name === 'type' && change());
      change();
    },
    act: async ({ value, checked }) => {
      const type = value('type');
      const config = Object.fromEntries(partsFor(type, value).map(({ id }) => [id, value(id)]));
      const details = { name: value('name'), type, isReadOnly: checked('isReadOnly'), interval: value('interval'), config };
      try {
        await ask('profile.new', details);
      } catch (error) {
        if (!(error instanceof Refusal) || error.kind !== 'exposed') throw error;
        confirm('Send the credentials without encryption?', 'The address starts with http://, so others on the way can read them, and change the list.', 'Send them anyway', async () => {
          await ask('profile.new', { ...details, allowExposed: true });
          document.querySelector<HTMLDialogElement>('dialog.sheet')?.close();
          await refresh();
          say(`Created ${value('name')}`);
        }, 'shield');
        return false;
      }
      await refresh();
      say(`Created ${value('name')}`);
      return true;
    },
  });
}

when({
  'new-profile': openNewProfile,
  'profile-use': async ({ dataset }) => {
    await ask('profile.use', { name: dataset.name });
    await refresh();
    say(`SLV uses ${dataset.name} from now on`);
  },
  'profile-sync': async (button) => {
    const { name } = button.dataset;
    const before = profiles.find((profile) => profile.name === name)?.environments ?? 0;
    button.classList.add('busy');
    try {
      await ask('profile.sync', { name });
      await refresh();
      const difference = (profiles.find((profile) => profile.name === name)?.environments ?? 0) - before;
      say(difference > 0 ? `Updated ${name}, with ${count(difference, 'new environment')}` : `Updated ${name}`);
    } finally {
      button.classList.remove('busy');
    }
  },
  'profile-delete': async ({ dataset }) => {
    await inTerminal(`SLV asks whether it should remove ${dataset.name} from this computer.`, ask('profile.delete', { name: dataset.name }));
    await refresh();
    say(`Removed ${dataset.name}`);
  },
});
