import { one } from '../../../src/client/dom.ts';
import { html, type Html } from '../../../src/html.ts';
import { icon } from '../../../src/icons.ts';
import { copySecret, copyText } from '../clipboard.ts';
import { Refusal } from '../connection.ts';
import { confirm, openDialog } from '../dialog.ts';
import { fill, make, settled, sync, when, type Entry } from '../dom.ts';
import { count, quote, short, words } from '../format.ts';
import { explain } from '../guide.ts';
import { check, choices, commandLine, field, hotkey, kindOf, nameOf, setCommand, symbolOf, tag, time } from '../parts.ts';
import { loadPeople } from '../people.ts';
import { addView, here } from '../router.ts';
import { ask, loadState, state } from '../session.ts';
import { inTerminal } from '../terminal.ts';
import { report, say } from '../toast.ts';
import type { Environment, People } from '../types.ts';

let people: People;
let filter = '';

interface Details extends Environment {
  definition?: string;
  hasSecretDefinition: boolean;
}

const card = (env: Environment): Entry => ({
  key: env.owner,
  markup: html`<li><button type="button" class="env-card spot" data-item tabindex="-1" data-do="environment" data-id="${env.key}"><span class="env-icon">${icon(symbolOf(env))}</span><span class="env-text"><strong>${nameOf(env)}${env.isMe && tag('You')}${env.isRoot && tag('Root', 'shield')}</strong><small>${env.email || kindOf(env)}</small></span><span class="env-tags">${(env.tags ?? []).slice(0, 4).map((text) => tag(text))}</span></button></li>`,
});

const found = (): Environment[] => {
  const query = filter.trim().toLowerCase();
  const all = [...people.list];
  // The root environment has a place of its own in the profile, but people look for it here.
  if (people.root && !all.some(({ owner }) => owner === people.root!.owner)) all.unshift(people.root);
  return all.filter(({ name, email, type, tags }) => !query || [name, email, type, ...(tags ?? [])].join('\n').toLowerCase().includes(query));
};

/** The environment of the user. */
function own(): Html {
  const { me } = state();
  const env = me.environment;
  if (!env)
    return html`<section class="own-card none"><span class="own-icon">${icon('person')}</span><div><h2>You have no environment yet</h2><p>It is your key to all vaults that you may read. A password protects it, and you only enter that in the terminal.</p></div><div class="actions"><button type="button" class="button primary" data-do="new-self">${icon('plus')}Create your environment</button><button type="button" class="button" data-do="register-self">I have one already</button></div></section>`;
  const isOpen = me.status === 'open';
  return html`<section class="own-card${isOpen && ' open'}"><span class="own-icon">${icon('person')}</span><div><small>${isOpen ? 'You read vaults as' : 'Not open'}</small><h2>${nameOf(env)}</h2><p>${isOpen ? (env.email ?? '') : me.problem}</p></div><div class="actions">${!isOpen && html`<button type="button" class="button primary" data-do="open-environment">${icon('key')}Open it</button>`}${me.isRegistered && html`<button type="button" class="button" data-do="copy-definition" data-id="${env.key}">${icon('copy')}Copy your definition</button>`}<button type="button" class="button" data-do="environment" data-id="${env.key}">Details</button></div></section>`;
}

const draw = (): Html => html`<div class="page">
<header class="page-head"><div class="page-title"><h1>Environments</h1><p class="page-sub">Everybody and everything that can read vaults</p></div><div class="actions"><button type="button" class="button" data-do="cluster">${icon('cube')}Your cluster</button><button type="button" class="button" data-do="add-somebody" ${hotkey('a', 'Add somebody')}>${icon('people')}Add somebody</button><button type="button" class="button primary" data-do="new-environment" ${hotkey('n', 'New environment')}>${icon('plus')}New environment</button></div></header>
<div class="own-place"></div>
<section class="book" aria-labelledby="book"><div class="section-head"><div><h2 id="book">In your profile</h2><p class="page-sub" data-profile></p></div><div class="filter-field">${icon('search')}<input type="search" name="filter" value="${filter}" aria-label="Search environments" placeholder="Name, email or tag" autocomplete="off" spellcheck="false" ${hotkey('f', 'Search')}></div></div>
<ul class="env-list" data-area="main"></ul><div class="book-empty" hidden></div></section>
<div class="cli-place">${commandLine('slv env ls')}</div>
</div>`;

function update(animated = true): void {
  const page = document.querySelector('main[data-view=environments] .page');
  if (!page) return;
  fill(one('.own-place', page), own());
  const { profile } = people;
  fill(one('[data-profile]', page), profile ? html`<span><strong>${profile.name}</strong>, ${count(profile.environments ?? 0, 'environment')}${profile.syncedAt && html`, updated ${time(profile.syncedAt)}`}${!profile.canWrite && ', read only'}</span>` : html`No profile is active`);
  const all = found();
  sync(one('.env-list', page), all.map(card), animated);
  const empty = one('.book-empty', page);
  empty.hidden = all.length > 0;
  if (!all.length)
    fill(
      empty,
      profile
        ? html`<p>${filter ? 'Nobody has this name, email or tag.' : 'Nobody is in there yet.'}</p>`
        : html`<p>A profile is the address book of your team, in a Git repository or on a web server. With one, you give access by name, such as <code>prod</code>, and don’t need any keys.</p><div class="actions"><button type="button" class="button primary" data-do="go" data-view="profiles">Set up a profile</button>${explain('set-up-a-profile-for-your-team')}</div>`,
    );
  one<HTMLElement>('.filter-field', page).hidden = !all.length && !filter;
}

async function refresh(isDue = false): Promise<void> {
  people = await loadPeople(isDue);
  if (here()?.view === 'environments') update();
}

addView('environments', {
  tab: 'environments',
  guide: ['what-belongs-to-an-environment', 'pass-on-an-environment', 'a-machine-with-a-plain-key', 'the-root-environment', 'find-environments'],
  title: () => 'Environments',
  load: async () => {
    people = await loadPeople();
  },
  draw,
  start: (main, route: { key?: string }) => {
    one<HTMLInputElement>('input[name=filter]', main).addEventListener('input', ({ target }) => {
      filter = (target as HTMLInputElement).value;
      update(false);
    });
    update(false);
    if (route.key) openEnvironment(route.key).catch(report);
    // Not again when somebody comes back later
    route.key = undefined;
    // The copy on this computer is there at once. If it is time for that, SLV updates it now.
    if (people.profile) refresh(true).catch(() => undefined);
  },
  refresh: () => refresh(),
  forget: () => {
    people = undefined!;
    filter = '';
  },
});

const fact = (label: string, value: Html | string | false | null | undefined): Html | false => Boolean(value) && html`<div><dt>${label}</dt><dd>${value}</dd></div>`;

/** Something long that nobody reads, but that people pass on. */
const passage = (label: string, text: string, said: string, hint: string): Html => html`<div class="passage"><div><h3>${label}</h3><p>${hint}</p></div><div class="passage-line"><code class="cipher">${short(text, 70)}</code><button type="button" class="button" data-do="copy-text" data-text="${text}" data-said="${said}">${icon('copy')}Copy</button></div></div>`;

const hidden = (label: string, key: string, part: string, hint: string): Html => html`<div class="passage secret-passage"><div><h3>${icon('lock')}${label}</h3><p>${hint}</p></div><div class="passage-line"><code class="cipher" data-part-text>••••••••••••••••</code><button type="button" class="button" data-do="reveal-part" data-id="${key}" data-part="${part}">${icon('eye')}Show</button><button type="button" class="button" data-do="copy-part" data-id="${key}" data-part="${part}">${icon('copy')}Copy</button></div></div>`;

const DEFINITION_HINT = 'For your colleagues, so that they can give access by name. There is nothing secret in it.';
const SECRET_DEFINITION_HINT = 'With the binding to the key service. Only for the machine itself, and for those who set it up.';
const BINDING_HINT: Record<string, string> = {
  password: 'Together with your password, this is your key. Keep a copy in a safe place, because nobody can recover it for you.',
  '': 'Opens the environment, for everybody who may use the key of the service.',
};

async function openEnvironment(key: string): Promise<void> {
  const env = await ask<Details>('environment', { key });
  const isInProfile = people.list.some(({ owner }) => owner === env.owner);
  const canWrite = people.profile?.canWrite;
  openDialog({
    title: nameOf(env),
    icon: symbolOf(env),
    guide: 'what-belongs-to-an-environment',
    body: html`<div class="env-details"><p class="tag-line">${tag(kindOf(env))}${env.isRoot && env.isMe && tag('Root', 'shield')}${(env.tags ?? []).map((text) => tag(text))}</p>
<dl class="facts-list">${fact('Email', env.email)}${fact('Key', env.isQuantumSafe ? 'Post-quantum' : 'Classic')}${fact('Opened by', { password: 'A password', aws: 'AWS KMS', gcp: 'Google Cloud KMS', azure: 'Azure Key Vault' }[env.binding ?? ''])}</dl>
${passage('Public key', env.key, 'Copied the public key', 'Whoever has it can give access to this environment.')}
${env.definition ? passage('Definition', env.definition, 'Copied the definition', DEFINITION_HINT) : hidden('Definition', env.key, 'definition', SECRET_DEFINITION_HINT)}
${env.binding && hidden('Secret binding', env.key, 'binding', BINDING_HINT[env.binding] ?? BINDING_HINT['']!)}
${canWrite && isInProfile && html`<div class="actions env-actions"><button type="button" class="button" data-do="edit-environment" data-id="${env.key}">${icon('pencil')}Change</button>${!people.root && html`<button type="button" class="button" data-do="root-environment" data-id="${env.key}">${icon('shield')}Make it the root environment</button>`}<button type="button" class="button danger-text" data-do="remove-environment" data-id="${env.key}">${icon('trash')}Remove from the profile</button></div>`}</div>`,
  });
}

/** A change that waits on a branch of its own, until somebody has looked at it. */
interface Proposal {
  branch: string;
  into: string;
  link: string | null;
}

const waiting = ({ branch, into, link }: Proposal): Html => html`<p>It is on the branch <code>${branch}</code>. The profile stays as it is until somebody merges that into <code>${into}</code>.${!link && ' Open a pull request for it on your Git server.'}</p>`;

const pullRequest = ({ link }: Proposal): Html | null => link ? html`<a class="button primary" href="${link}" target="_blank" rel="noopener noreferrer" autofocus>${icon('branch')}Open the pull request</a>` : null;

/** What came of a change. Without a proposal, the list is like that now. */
interface Changed {
  proposal: Proposal | null;
}

const propose = (action: string, details: object): Promise<Changed> => ask<Changed>(action, { ...details, propose: true });

/** Offers a branch for a change that the server doesn’t take. There is no answer if the user doesn’t want that. */
const offerBranch = (reason: string, action: string, details: object): Promise<Changed | undefined> =>
  new Promise((resolve) => {
    let changed: Changed | undefined;
    openDialog({
      title: 'Put it on a branch?',
      icon: 'branch',
      guide: 'review-changes-to-the-profile',
      body: html`<div class="sheet-text"><p>${reason}</p><p>SLV can put this change on a branch of its own. Others can look at it there, and your profile changes when somebody merges it.</p></div>`,
      submit: 'Put it on a branch',
      act: async () => void (changed = await propose(action, details)),
      closed: () => resolve(changed),
    });
  });

/** Changes the list of the team, with a review if its server wants one. Returns false if nothing was changed. */
async function changeList(action: string, details: object, said: string): Promise<boolean> {
  const changed = await ask<Changed>(action, details).catch((error: unknown) => {
    if (error instanceof Refusal && error.kind === 'refused') return offerBranch(error.message, action, details);
    throw error;
  });
  if (!changed) return false;
  const { proposal } = changed;
  if (proposal) {
    // Whatever happens to the list now, the user needs the link.
    refresh().catch(report);
    const link = pullRequest(proposal);
    const body = html`<div class="sheet-text">${waiting(proposal)}${link && html`<p>${link}</p>`}</div>`;
    setTimeout(() => openDialog({ title: 'Your change waits for a review', icon: 'branch', guide: 'review-changes-to-the-profile', body }), 180);
    return true;
  }
  await refresh();
  say(said);
  return true;
}

const closeAll = (): void => {
  for (const dialog of document.querySelectorAll<HTMLDialogElement>('dialog.sheet')) dialog.close();
};
const byKey = (key: string): Environment => [people.root, people.self, ...people.list].find((env) => env?.key === key)!;
const profileName = (): string => people.profile?.name ?? '';

function openEdit(env: Environment): void {
  closeAll();
  openDialog({
    title: `Change ${nameOf(env)}`,
    icon: 'pencil',
    guide: 'find-environments',
    submit: 'Save',
    body: html`<div class="fields">${field({ name: 'name', label: 'Name', value: env.name ?? '', isRequired: true })}${field({ name: 'email', label: 'Email', type: 'email', value: env.email ?? '' })}${field({ name: 'tags', label: 'Tags', value: (env.tags ?? []).join(', '), hint: 'Separated by commas. They help to find environments, and to give access to many at once.', isWide: true })}</div><p class="quiet">SLV writes this into the profile ${profileName()}, for your whole team.</p>`,
    act: ({ value }) => changeList('environment.edit', { key: env.key, name: value('name'), email: value('email'), tags: words(value('tags')) }, 'Saved for your team'),
  });
}

/** Reads a definition that somebody has sent, and shows who it is before anything happens. */
async function openAdd(): Promise<void> {
  people ??= await loadPeople();
  const { profile } = people;
  if (!profile?.canWrite) {
    openDialog({ title: 'Add somebody', icon: 'people', guide: 'somebody-joins', body: html`<div class="sheet-text"><p>${profile ? html`SLV can only read the profile <strong>${profile.name}</strong>. Whoever looks after it has to add new environments.` : 'You need a profile first. It is the list of environments that you share with your team.'}</p>${!profile && html`<p><button type="button" class="button primary" data-do="go" data-view="profiles">Set up a profile</button></p>`}</div>` });
    return;
  }
  openDialog({
    title: 'Add somebody',
    icon: 'people',
    guide: 'somebody-joins',
    submit: `Add to ${profile.name}`,
    body: html`<div class="field full"><label for="definition">Their definition</label><textarea id="definition" name="definition" rows="3" class="mono" spellcheck="false" autocomplete="off" placeholder="SLV_EDS_…"></textarea><p class="hint">Everybody gets one when they create their environment. It has a name and a public key, and nothing secret.</p></div><div class="found-person" aria-live="polite"></div>${!people.root && check('asRoot', 'As the root environment', 'A spare key that gets access to every new vault. Keep it offline.')}${commandLine('slv env add --env-def SLV_EDS_...')}`,
    start: ({ element, value }) => {
      const area = one('.found-person', element);
      const look = settled(async () => {
        const definition = value('definition').trim();
        if (!definition) return void area.replaceChildren();
        try {
          const { environment: env, isThere } = await ask<{ environment: Environment; isThere: boolean }>('environment.read', { definition });
          fill(area, html`<div class="person"><span class="person-icon">${icon(symbolOf({ ...env, isMe: false }))}</span><span class="person-text"><strong>${env.name || 'Without a name'}</strong><small>${[kindOf({ ...env, isMe: false, isRoot: false }), env.email, ...(env.tags ?? [])].filter(Boolean).join(' · ')}</small></span>${isThere && tag('in the profile already', 'amber')}</div>`);
        } catch (error) {
          fill(area, html`<p class="wrong">${(error as Error).message}</p>`);
        }
      });
      one('textarea', element).addEventListener('input', look);
    },
    act: ({ value, checked }) => changeList('environment.add', { definition: value('definition'), asRoot: checked('asRoot') }, `Added to ${profile.name}`),
  });
}

interface Created {
  environment: Environment;
  hasSecretKey: boolean;
  /** Why it isn’t in the profile, although it should be. */
  problem: { kind: string; text: string } | null;
}

const PROVIDERS: Record<string, { command: string; fields: { id: string; label: string; placeholder: string; option: string; isRequired?: boolean }[] }> = {
  password: { command: 'self', fields: [] },
  direct: { command: 'service direct', fields: [] },
  aws: { command: 'service aws', fields: [{ id: 'arn', label: 'ARN of the KMS key', placeholder: 'arn:aws:kms:eu-central-1:123456789012:key/…', option: '--arn', isRequired: true }] },
  gcp: { command: 'service gcp', fields: [{ id: 'resource-name', label: 'Name of the KMS key', placeholder: 'projects/…/locations/…/keyRings/…/cryptoKeys/…', option: '--resource-name', isRequired: true }] },
  azure: {
    command: 'service azure',
    fields: [
      { id: 'vault-url', label: 'Address of the key vault', placeholder: 'https://NAME.vault.azure.net/', option: '--vault-url', isRequired: true },
      { id: 'key-name', label: 'Name of the key', placeholder: 'slv', option: '--key-name', isRequired: true },
      { id: 'key-version', label: 'Version of the key', placeholder: 'the latest one', option: '--key-version' },
    ],
  },
};

async function openNewEnvironment(first = 'direct'): Promise<void> {
  people ??= await loadPeople();
  const isSelf = first === 'password';
  const canAdd = Boolean(people.profile?.canWrite);
  openDialog({
    title: isSelf ? 'Create your environment' : 'New environment',
    icon: isSelf ? 'person' : 'plus',
    guide: isSelf ? 'a-person' : 'a-machine-with-a-cloud-key',
    submit: 'Create the environment',
    isWide: !isSelf,
    body: html`${!isSelf && html`<h3 class="group-title">Who or what is it for?</h3>${choices(
      'provider',
      [
        { value: 'direct', icon: 'server', title: 'A machine with a plain key', text: 'For a pipeline or a server. You store its secret key there.' },
        { value: 'aws', icon: 'cloud', title: 'A machine on AWS', text: 'AWS KMS opens it, so there is no key to store.' },
        { value: 'gcp', icon: 'cloud', title: 'A machine on Google Cloud', text: 'Cloud KMS opens it, so there is no key to store.' },
        { value: 'azure', icon: 'cloud', title: 'A machine on Azure', text: 'Azure Key Vault opens it, so there is no key to store.' },
        { value: 'password', icon: 'person', title: 'Yourself, on this computer', text: 'A password protects your key.' },
      ],
      first,
    )}`}
<div class="fields">${field({ name: 'name', label: 'Name', placeholder: isSelf ? 'alice' : 'ci', isRequired: true })}${field({ name: 'email', label: 'Email', type: 'email', placeholder: isSelf ? 'alice@example.com' : 'team@example.com' })}${field({ name: 'tags', label: 'Tags', placeholder: 'backend, dev', hint: 'Separated by commas', isWide: true })}</div>
<div class="provider-fields fields"></div>
<div data-rsa hidden><div class="field full"><label for="rsa">Public key of the KMS key <small>only without access to the cloud</small></label><textarea id="rsa" name="rsa-pubkey" rows="3" class="mono" spellcheck="false" placeholder="-----BEGIN PUBLIC KEY-----"></textarea></div></div>
<p class="note-line" data-password hidden>${icon('terminal')}SLV asks for a new password in your terminal. You only enter it there.</p>
<div class="switches">${canAdd && check('add', `Add it to the profile ${people.profile!.name}`, 'Your team finds it there by its name.', true)}${check('isClassic', 'Classic key', 'Smaller, but no protection against future quantum computers.')}</div>
${commandLine('slv env new')}`,
    start: ({ element, form, value, checked }) => {
      const provider = (): string => (isSelf ? 'password' : value('provider'));
      const describe = (): void => {
        const { command, fields } = PROVIDERS[provider()]!;
        const options = [['--name', value('name')], ['--email', value('email')], ['--tags', words(value('tags')).join(',')], ...fields.map(({ id, option }) => [option, value(id)])] as [string, string][];
        setCommand(element, `slv env new ${command}${options.map(([option, text]) => (text.trim() ? ` ${option} ${quote(text.trim())}` : '')).join('')}${checked('isClassic') ? ' --ecc' : ''}${checked('add') ? ' --add' : ''}`);
      };
      const change = (): void => {
        const { fields } = PROVIDERS[provider()]!;
        fill(one('.provider-fields', element), html`${fields.map(({ id, label, placeholder, isRequired }) => field({ name: id, label, placeholder, isRequired, isMono: true, isWide: fields.length === 1 }))}`);
        one('[data-password]', element).hidden = provider() !== 'password';
        one('[data-rsa]', element).hidden = !fields.length;
        describe();
      };
      form.addEventListener('input', describe);
      form.addEventListener('change', ({ target }) => (target as HTMLInputElement).name === 'provider' && change());
      change();
    },
    act: async ({ value, checked }) => {
      const provider = isSelf ? 'password' : value('provider');
      const inputs = Object.fromEntries([...PROVIDERS[provider]!.fields.map(({ id }) => id), 'rsa-pubkey'].map((id) => [id, value(id)]));
      const work = ask<Created>('environment.new', { provider, name: value('name'), email: value('email'), tags: words(value('tags')), isClassic: checked('isClassic'), add: checked('add'), inputs: provider === 'direct' || provider === 'password' ? {} : inputs });
      const created = provider === 'password' ? await inTerminal('SLV asks for a password that protects your new key.', work) : await work;
      await Promise.all([loadState(), refresh()]);
      setTimeout(() => showCreated(created, provider), 180);
    },
  });
}

/** What to do with a new environment. Its secret key is only here, and only now. */
async function showCreated({ environment: env, hasSecretKey, problem }: Created, provider: string): Promise<void> {
  const details = await ask<Details>('environment', { key: env.key });
  const isSelf = provider === 'password';
  const isRefused = problem?.kind === 'refused';
  if (problem && !isRefused) say(`The environment exists, but SLV couldn’t add it to the profile: ${problem.text}`, 'bad');
  openDialog({
    title: `${env.name} is ready`,
    icon: 'check',
    guide: isSelf ? 'pass-on-an-environment' : hasSecretKey ? 'a-machine-with-a-plain-key' : 'which-key-slv-uses',
    body: html`<div class="env-details">
${hasSecretKey && html`${hidden('Secret key', env.key, 'key', 'SLV doesn’t keep it, so this is the only moment to save it. Store it as SLV_ENV_SECRET_KEY where the machine runs.')}`}
${isRefused && html`<div class="passage"><div><h3>${icon('branch')}Not in your profile yet</h3><p>${problem.text} SLV can put the new environment on a branch of its own, where others can look at it.</p></div><div class="passage-line"><button type="button" class="button" data-do="propose-environment" data-id="${env.key}">Put it on a branch</button></div></div>`}
${details.binding && !isSelf && hidden('Secret binding', env.key, 'binding', 'Set it as SLV_ENV_SECRET_BINDING where the machine runs. It only works with the permission to use the KMS key.')}
${isSelf && html`<p class="sheet-lead">SLV uses it on this computer from now on. Send your definition to somebody who can read the vaults of your team, and they can give you access.</p>`}
${details.definition ? passage('Definition', details.definition, 'Copied the definition', DEFINITION_HINT) : ''}
${isSelf && hidden('Secret binding', env.key, 'binding', BINDING_HINT.password!)}
</div>`,
    closed: () => refresh().catch(report),
  });
}

interface Cluster {
  name: string;
  address: string;
  user: string;
  namespace: string;
  environment: Environment;
}

async function openCluster(button: HTMLElement): Promise<void> {
  button.classList.add('busy');
  try {
    const cluster = await ask<Cluster>('cluster');
    openDialog({
      title: cluster.name,
      icon: 'cube',
      guide: 'install-the-operator',
      body: html`<dl class="facts-list">${fact('Address', html`<code>${cluster.address}</code>`)}${fact('User', html`<code>${cluster.user}</code>`)}${fact('Namespace of SLV', html`<code>${cluster.namespace}</code>`)}${fact('Environment', cluster.environment.name ?? 'Not in your profile')}</dl>${passage('Public key', cluster.environment.key, 'Copied the public key', 'With access for this key, the cluster can open a vault.')}${commandLine('slv env show k8s')}`,
    });
  } finally {
    button.classList.remove('busy');
  }
}

when({
  environment: ({ dataset }) => openEnvironment(dataset.id!),
  'new-environment': () => openNewEnvironment(),
  'new-self': () => openNewEnvironment('password'),
  'add-somebody': openAdd,
  'edit-environment': ({ dataset }) => openEdit(byKey(dataset.id!)),
  'root-environment': ({ dataset }) => {
    const env = byKey(dataset.id!);
    closeAll();
    confirm(
      `Make ${nameOf(env)} the root environment?`,
      'It gets access to every vault that somebody in your team creates or shares from now on. There can only be one, and SLV can’t change it later.',
      'Make it the root environment',
      () => changeList('environment.root', { key: env.key }, `${nameOf(env)} is the root environment now`),
      'shield',
    );
  },
  'remove-environment': ({ dataset }) => {
    const env = byKey(dataset.id!);
    closeAll();
    confirm(`Remove ${nameOf(env)} from ${profileName()}?`, 'Your team doesn’t find it by its name any more. It can still read every vault that it has access to, so take that away first.', 'Remove', () => changeList('environment.remove', { key: env.key }, `Removed ${nameOf(env)}`));
  },
  // The dialog stays open, because it may show a secret key that nobody can get again.
  'propose-environment': async (button) => {
    const place = button.closest('.passage')!;
    button.classList.add('busy');
    try {
      const { proposal } = await propose('environment.add', { key: button.dataset.id });
      if (!proposal) return place.remove();
      const link = pullRequest(proposal);
      fill(place, html`<div><h3>${icon('branch')}Waiting for a review</h3>${waiting(proposal)}</div>${link && html`<div class="passage-line">${link}</div>`}`);
      place.querySelector('a')?.focus();
    } finally {
      button.classList.remove('busy');
    }
  },
  'register-self': () => {
    openDialog({
      title: 'Use an environment that you have',
      icon: 'person',
      guide: 'a-person',
      submit: 'Use it on this computer',
      body: html`<div class="field full"><label for="own-definition">Its definition</label><textarea id="own-definition" name="definition" rows="3" class="mono" spellcheck="false" placeholder="SLV_EDS_…"></textarea></div><p class="note-line">${icon('terminal')}SLV asks for the secret binding and for your password in the terminal.</p>${commandLine('slv env set-self --env-def SLV_EDS_...')}`,
      act: async ({ value }) => {
        const me = await inTerminal('SLV needs the secret binding of your environment, and its password.', ask<{ status: string }>('environment.self', { definition: value('definition') }));
        await Promise.all([loadState(), refresh()]);
        say(me.status === 'open' ? 'This is your environment now' : 'It is registered, but not open yet', me.status === 'open' ? 'good' : 'note');
      },
    });
  },
  'copy-definition': async ({ dataset }) => {
    const { definition } = await ask<Details>('environment', { key: dataset.id });
    if (!definition) return;
    await copyText(definition);
    say('Copied your definition. Send it to somebody who can give you access.');
  },
  'reveal-part': async (button) => {
    const code = one('[data-part-text]', button.parentElement!);
    const isShown = button.classList.contains('showing');
    const label = make(html`<span>${icon(isShown ? 'eye' : 'hide')}${isShown ? 'Show' : 'Hide'}</span>`);
    const conceal = (): void => {
      code.textContent = '••••••••••••••••';
      button.classList.remove('showing');
      button.replaceChildren(...make(html`<span>${icon('eye')}Show</span>`).childNodes);
    };
    if (isShown) return conceal();
    const { value } = await ask<{ value: string }>('environment.reveal', { key: button.dataset.id, part: button.dataset.part });
    code.textContent = value;
    button.classList.add('showing');
    button.replaceChildren(...label.childNodes);
    setTimeout(() => button.classList.contains('showing') && conceal(), 20_000);
  },
  'copy-part': async ({ dataset }) => {
    await copySecret('environment.reveal', { key: dataset.id, part: dataset.part, copy: true });
    say({ key: 'Copied the secret key', binding: 'Copied the secret binding', definition: 'Copied the definition' }[dataset.part!] ?? 'Copied');
  },
  cluster: openCluster,
});
