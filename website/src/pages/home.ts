import { highlight } from '../highlight.ts';
import { html, plain, raw, type Html } from '../html.ts';
import { icon, lock, logo, type IconName } from '../icons.ts';
import type { Page } from '../layout.ts';
import { codeBlock, flatten, flow, tabs, type Document } from '../markdown.ts';
import type { Screens } from '../screens.ts';
import { site } from '../site.ts';
import { accessDemo, cipher, keysDemo, quantumDemo, terminalDemo } from '../widgets.ts';

interface Step {
  name: string;
  icon: IconName;
  title: string;
  text: Html;
  command: string;
  output: string[];
  /** What else happens, next to the file. */
  scene: Html;
}

const row = (symbol: IconName, name: string, what: string): Html => html`<li>${icon(symbol)}<strong>${name}</strong><span>${what}</span></li>`;

const STEPS: Step[] = [
  {
    name: 'Create',
    icon: 'file',
    title: 'Create a vault',
    text: html`A vault is a file. When you create it, you say who can read it. Here, that is you and the pipeline, which is called <code>ci</code>.`,
    command: 'slv vault new -v shop.slv.yaml --env-self -s ci',
    output: ['Created vault: shop.slv.yaml'],
    scene: html`<p>Readers</p><ul>${row('person', 'You', 'with your own key')}${row('branch', 'ci', 'the pipeline')}</ul>`,
  },
  {
    name: 'Add',
    icon: 'pencil',
    title: 'Anyone adds secrets',
    text: html`SLV encrypts each value with the public key in the file. So everyone in the team can add a secret, even those who can’t read any.`,
    command: 'slv vault put -v shop.slv.yaml -n STRIPE_KEY',
    output: ['Enter the secret value for STRIPE_KEY:', 'Successfully added/updated secret STRIPE_KEY into the vault shop.slv.yaml'],
    scene: html`<p>A colleague types</p><div class="scene-value"><span>pay-4fQ2m9LkVx7T</span>${icon('arrow')}${icon('lock')}</div><small>Takes no key</small>`,
  },
  {
    name: 'Commit',
    icon: 'branch',
    title: 'Commit it with your code',
    text: html`The vault takes part in everything that your code does: branches, reviews, releases and rollbacks. The secrets of version 2.4 are in version 2.4.`,
    command: 'git commit -am "Accept payments"',
    output: ['[main 4f1c2ab] Accept payments', ' 2 files changed'],
    scene: html`<p>One commit</p><ol class="scene-commits"><li>Add a cart</li><li><strong>Accept payments</strong><code>checkout.js</code><code>shop.slv.yaml</code></li></ol>`,
  },
  {
    name: 'Share',
    icon: 'key',
    title: 'Let production in',
    text: html`Production is a reader like any other. SLV encrypts the key of the vault once more, for the cluster called <code>prod</code>. Nothing else in the file changes.`,
    command: 'slv vault access grant -v shop.slv.yaml -s prod',
    output: ['Added vault access: shop.slv.yaml'],
    scene: html`<p>Readers</p><ul>${row('person', 'You', 'with your own key')}${row('branch', 'ci', 'the pipeline')}${row('cube', 'prod', 'the cluster')}</ul>`,
  },
  {
    name: 'Run',
    icon: 'play',
    title: 'Start your program',
    text: html`Each reader opens the vault with its own key, and your program gets the values as environment variables. Nothing is written to disk.`,
    command: 'slv vault run -v shop.slv.yaml -- npm start',
    output: ['Running command [npm start] with secrets loaded as environment variables from the vault shop.slv.yaml.', 'The shop is open.'],
    scene: html`<p>Inside your program</p><div class="scene-env"><b>STRIPE_KEY</b><span>pay-4fQ2m9LkVx7T</span></div><small>Gone when it ends</small>`,
  },
];

/** The file in every step: from which step a line is there, in which steps it matters, and what it is. */
const FILE: { text: string; from?: number; marks?: number[]; note?: string }[] = [
  { text: 'apiVersion: slv.sh/v1' },
  { text: 'kind: SLV' },
  { text: 'metadata:' },
  { text: '    name: shop' },
  { text: 'spec:' },
  { text: '    slvConfig:' },
  { text: '        publicKey: SLV_VPK_AEAVMAAAAIY2...', marks: [2], note: 'encrypts new secrets' },
  { text: '        wrappedKeys:' },
  { text: '            - SLV_EWK_AFCWWL75E4AC...', marks: [1, 5], note: 'you' },
  { text: '            - SLV_EWK_AFCWWL75E4AD...', marks: [1], note: 'ci, the pipeline' },
  { text: '            - SLV_EWK_AFCWWL75E4AE...', from: 4, marks: [4], note: 'prod, the cluster' },
  { text: '    slvData:', from: 2 },
  { text: '        STRIPE_KEY: SLV_VSS_AFLGWL75...', from: 2, marks: [2, 5], note: 'the secret' },
];

const fileLine = ({ text, note }: (typeof FILE)[number]): Html => html`<code>${highlight(text, 'yaml')}</code>${note && html`<span class="file-note">${note}</span>`}`;

/** The lines that matter in a step, for windows without room for the whole scene. */
const excerpt = (step: number): Html => {
  const lines = FILE.filter(({ marks, from = 1 }) => marks?.includes(step) && from <= step);
  return html`${lines.length > 0 && html`<div class="excerpt" aria-hidden="true">${lines.map((line) => html`<div>${fileLine({ ...line, text: line.text.trim() })}</div>`)}</div>`}`;
};

const first = (index: number): Html | false => index === 0 && raw(' class="now"');

const story = (): Html => html`<div class="story-main">
<ol class="story-steps">${STEPS.map(({ title, text, command, icon: symbol }, index) => html`<li${first(index)} data-step="${index + 1}"><span class="story-number" aria-hidden="true">${icon(symbol)}</span><h3>${title}</h3><p>${text}</p><div class="story-extra">${codeBlock(command, 'bash')}${excerpt(index + 1)}</div></li>`)}</ol>
<div class="stage" data-stage data-now="1" aria-hidden="true">
<div class="window stage-file"><div class="window-bar">${icon('file')}<span>shop.slv.yaml</span><span class="stage-commit">${icon('check')}committed</span></div><div class="stage-lines">${FILE.map((line) => html`<div class="stage-line${(line.from ?? 1) === 1 && ' in'}${line.marks?.includes(1) && ' mark'}" data-from="${line.from ?? 1}" data-marks="${(line.marks ?? []).join(' ')}"><div>${fileLine(line)}</div></div>`)}</div></div>
<div class="window stage-terminal"><div class="window-bar"><i></i><i></i><i></i><span>Terminal</span></div><div class="stage-commands">${STEPS.map(({ command, output }, index) => html`<div class="stage-command${index === 0 && ' now'}" data-step="${index + 1}"><p class="typed"><b>$</b> <code style="--letters:${command.length}">${highlight(command, 'bash')}</code></p>${output.map((line) => html`<p class="printed">${line}</p>`)}</div>`)}</div></div>
<div class="scenes">${STEPS.map(({ scene }, index) => html`<div class="scene${index === 0 && ' now'}" data-step="${index + 1}">${scene}</div>`)}</div>
</div>
</div>`;

const rules = (items: [symbol: IconName, text: string][]): Html => html`<ul class="rules">${items.map(([symbol, text]) => html`<li>${icon(symbol)}${text}</li>`)}</ul>`;

/** Who decides about a change, depending on where a vault is. */
const KEEPERS = [
  { title: 'Git', body: rules([['branch', 'Write access to the repository'], ['shield', 'Protected branches'], ['people', 'Reviews and code owners']]) },
  { title: 'Kubernetes', body: rules([['people', 'The roles of the cluster'], ['cube', 'Rights for each namespace'], ['branch', 'Git, with Argo CD or Flux']]) },
  { title: 'Files', body: rules([['person', 'The owner of the file'], ['people', 'The group of the file'], ['gear', 'The permissions of both']]) },
];

/** The way of a secret through a vault. Something else decides about every step. */
const rights = (): Html => {
  const [value, sealed] = ['pay-4fQ2m9LkVx7T', cipher('STRIPE_KEY', 30)];
  const step = (kind: string, text: string, question: string, answer: string, reason: string, more: Html): Html => html`<li class="panel ${kind}"><p class="rights-value" aria-hidden="true"><span>STRIPE_KEY</span><code>${text}</code></p>
<h3><small>${question}</small> ${answer}</h3>
<p>${reason}</p>
<div>${more}</div></li>`;
  return html`<ol class="rights">
${step('plain', value, 'Who can encrypt a secret?', 'Everyone', 'The key for that is in the vault itself, and it can’t read anything.', rules([['check', 'No account'], ['check', 'No password'], ['check', 'No key of your own']]))}
${step('now', sealed, 'Who can save it?', 'Whoever may change the file', 'The place where you keep the vault decides, with the rules that you already have there.', tabs('rights', KEEPERS, 'Where is the vault?'))}
${step('plain', value, 'Who can read it?', 'Only the readers', 'That takes the secret key of a reader. The place where the vault is stored has none.', rules([['person', 'You, with your own key'], ['branch', 'ci, the pipeline'], ['cube', 'prod, the cluster']]))}
</ol>`;
};

interface Place {
  title: string;
  hint: string;
  icon: IconName;
  text: Html;
  opens: string;
  gets: string;
  flow: string;
  /** A section of the documentation, and which of its code to show. */
  code: [section: string, ...indexes: number[]];
  more: [label: string, target: string];
}

const PLACES: Place[] = [
  {
    title: 'Your computer',
    hint: 'For everyone in the team',
    icon: 'laptop',
    text: html`Every secret in the vault becomes an environment variable, only for the program that you start.`,
    opens: 'Your password, which the keychain can remember',
    gets: 'Environment variables',
    flow: 'file: shop.slv.yaml | key: Your key | terminal: Your program',
    code: ['your-first-vault', 1, 2, 4],
    more: ['Create your first vault', 'your-first-vault'],
  },
  {
    title: 'GitHub Actions',
    hint: 'And every other pipeline',
    icon: 'branch',
    text: html`The action installs SLV, opens the vault, and hides the values in the log.`,
    opens: 'One secret in the repository, or none with a cloud key',
    gets: 'Environment variables for the steps',
    flow: 'file: deploy.slv.yaml | branch: SLV action | play: Your steps',
    code: ['github-actions', 0],
    more: ['Use SLV in a pipeline', 'pipelines-and-containers'],
  },
  {
    title: 'Kubernetes',
    hint: 'Argo CD and Flux, too',
    icon: 'cube',
    text: html`A vault is a Kubernetes resource. Apply the same file, and the SLV operator turns it into a normal secret.`,
    opens: 'The key of the cluster',
    gets: 'A Kubernetes secret for your pods',
    flow: 'file: shop.slv.yaml | key: Operator | lock: Secret | server: Your pods',
    code: ['deploy-a-vault', 0],
    more: ['Set up a cluster', 'kubernetes'],
  },
  {
    title: 'Containers',
    hint: 'Any Linux image',
    icon: 'container',
    text: html`SLV is a single program without dependencies. Copy it into your image and let it start your application.`,
    opens: 'A key, or the role of the machine in the cloud',
    gets: 'Environment variables',
    flow: 'container: Your image | key: Role of the machine | play: Your application',
    code: ['containers', 1],
    more: ['Use SLV in containers', 'containers'],
  },
  {
    title: 'Your own code',
    hint: 'In every language',
    icon: 'code',
    text: html`Every language can read the output of <code>slv vault get</code>. For everything that speaks C, there is a library with three functions.`,
    opens: 'The same key as on the command line',
    gets: 'JSON, or bytes from the library',
    flow: 'code: Your code | file: shop.slv.yaml | check: The value',
    code: ['call-the-command', 0],
    more: ['Open vaults from a program', 'use-slv-from-your-own-programs'],
  },
];

const choose = (title: string, items: string[], symbol: IconName, kind: string): Html =>
  html`<div class="choice ${kind}"><h3>${title}</h3><ul>${items.map((item) => html`<li>${icon(symbol)}${item}</li>`)}</ul></div>`;

const QUESTIONS: [question: string, answer: Html][] = [
  [
    'Is it safe to commit a vault?',
    html`Yes. Each value is encrypted, and only the readers of the vault have a key for it. What everybody can see are the names of the secrets, who the readers are, and when a value was changed. <a href="${site.path('docs/#security')}">Security</a> explains the details and the limits.`,
  ],
  [
    'If anyone can add a secret, can anyone change my vault?',
    html`No. Anyone can encrypt a value for it, but that only counts once it is in the file. Who may change the file is decided where it is stored: in Git by write access, protected branches and reviews, in Kubernetes by the roles of the cluster. See <a href="${site.path('docs/#write-without-access')}">Write without access</a>.`,
  ],
  [
    'What happens when somebody leaves the team?',
    html`Remove their access with one command. The vault gets a new key, and they can’t read any new version of it. They may remember old values, and old versions in Git stay readable for them, so change those secrets too. See <a href="${site.path('docs/#somebody-leaves')}">Somebody leaves</a>.`,
  ],
  [
    'What if I lose my key or my password?',
    html`Nobody can recover them for you. Create a new environment and let another reader give it access. A <a href="${site.path('docs/#the-root-environment')}">root environment</a> is a spare key for the day when there is no other reader.`,
  ],
  [
    'Does SLV need a server or the internet?',
    html`No. SLV is one program and some files. It only needs a connection if you use a cloud key or update the profile of your team.`,
  ],
  [
    'Why not simply use a .env file?',
    html`A .env file is not encrypted, so it can’t be in Git. It gets sent around, and soon everyone has a different one. A vault can be in Git, everyone has the same version, and only its readers can open it. You can <a href="${site.path('docs/#move-from-a-env-file')}">import a .env file</a> with one command.`,
  ],
  [
    'Is SLV zero-knowledge?',
    html`In the sense that password managers use the word, yes: GitHub, or any other place where you store a vault, can’t read the values. But the word has no fixed meaning, so it is better to know exactly what that place can do. It sees the names of the secrets, who the readers are, and when something was changed. Whoever controls it could also exchange the key of a vault, to read what is added later. <a href="${site.path('docs/#what-slv-protects-against')}">What SLV protects against</a> says how to prevent that.`,
  ],
  ['What does it cost?', html`Nothing. SLV is free and open source under the MIT license.`],
];

export function homePage(document: Document, screens: Screens, screensAddress: string): Page {
  const sections = new Map(flatten(document.parts).map((section) => [section.id, section]));
  const code = (id: string, ...indexes: number[]): Html => {
    const tokens = indexes.map((index) => {
      const token = sections.get(id)?.codes[index];
      if (!token) throw new Error(`The documentation has no code ${index} in "${id}"`);
      return token;
    });
    return codeBlock(tokens.map(({ text }) => text).join('\n'), tokens[0]?.lang);
  };
  const docs = (id = ''): string => site.path(`docs/${id && `#${id}`}`);
  const more = (label: string, id: string): Html => html`<a class="more" href="${docs(id)}">${label}${icon('arrow')}</a>`;
  const installers = ['Homebrew', 'Linux and macOS', 'Windows'].map((title, index) => ({ title, body: code('install', index) }));
  /** Room for the longest command and for the button that copies it. */
  const room = Math.max(...installers.map(({ body: markup }) => plain(markup.value).length)) * 0.52 + 4.2;
  const description = 'Keep passwords, API keys and certificates in encrypted files next to your code. Anyone can add a secret, only the people, pipelines and clusters you choose can read it.';

  const emblem = (id: string): Html => html`<div class="emblem" data-shine aria-hidden="true"><div style="--shape:url(${site.path('img/slv.svg')})">${logo(id)}</div></div>`;
  const actions = html`<div class="actions"><a class="button primary" href="${docs('your-first-vault')}">Create your first vault${icon('arrow')}</a><a class="button" href="${docs()}">Read the documentation</a></div>`;

  // First the impression, what it is and how to get it. Then what it does, where it runs, and a try. Details come last.
  const body = html`
<section class="hero">
<canvas class="hero-field" data-field aria-hidden="true"></canvas>
<div class="hero-first">
<div class="hero-text">
${emblem('big')}
<p class="hero-name">${site.longName}</p>
<h1>Commit your secrets. <em data-decrypt>Safely.</em></h1>
<p class="lead">SLV keeps passwords, API keys and certificates in encrypted files next to your code. Anyone can add a secret. Only the people, pipelines and clusters that you choose can read it.</p>
${actions}
<div class="install" id="install" style="--command:${room}rem">${tabs('install', installers, 'How do you want to install SLV?')}${more('More ways', 'install')}</div>
</div>
<a class="cue" href="#see"><i aria-hidden="true"></i>See how it works</a>
</div>
<div class="hero-demo" id="see">${accessDemo(true)}</div>
<ul class="facts"><li>${icon('server')}No server, no account</li><li>${icon('cloud')}Works offline</li><li>${icon('atom')}Resists quantum computers</li><li>${icon('code')}Free and open source</li></ul>
</section>

<section class="story" id="how" data-story>
<div class="story-pin">
<header class="head"><h2>One file, from your computer to production</h2><p>There is a file with encrypted values, and a list of those who can open it. This is all there is to it.</p></header>
<div class="track"><div class="track-line" aria-hidden="true"><i></i><span>${icon('file')}</span></div><ol>${STEPS.map(({ name }, index) => html`<li><button type="button" data-go="${index + 1}"${index === 0 && raw(' aria-current="step"')}>${name}</button></li>`)}</ol></div>
${story()}
</div>
</section>

<section class="band" id="write">
<header class="head split"><h2>Write without access</h2><p>Nobody needs access to a vault to add a secret. The rules that you already have for your code decide who may change the file. ${more('How that works', 'write-without-access')}</p></header>
${rights()}
</section>

<section class="band" id="where">
<header class="head split"><h2>The same file, wherever your code runs</h2><p>There is nothing to convert or to copy. Every reader opens the same file with a key of its own.</p></header>
<div class="places">${tabs(
    'where',
    PLACES.map(({ title, hint, icon: symbol, text, opens, gets, flow: way, code: [id, ...indexes], more: [label, target] }) => ({
      title,
      hint,
      icon: symbol,
      body: html`<div class="place"><p class="place-text">${text}</p>${flow(way)}${code(id, ...indexes)}<dl class="place-facts"><div><dt>What opens the vault</dt><dd>${opens}</dd></div><div><dt>How the values arrive</dt><dd>${gets}</dd></div></dl><p>${more(label, target)}</p></div>`,
    })),
    'Where does your code run?',
    true,
  )}</div>
</section>

<section class="band" id="terminal">
<header class="head split"><h2>Prefer menus? Try them right here</h2><p>These are the real screens of <code>slv tui</code>. Click into the window and use your keyboard, or press the keys below it.</p></header>
${terminalDemo(screens, screensAddress)}
<div class="panel browser-panel"><div><h3>Or use your browser</h3><p><code>slv web</code> opens a page for your vaults, with this documentation built in. It runs on your computer, and no other one can connect. Both sides show the same ID, and you confirm it in the terminal. From then on, everything between them is encrypted.</p><p>${more('Web interface', 'web-interface')}</p></div>
<div class="browser-pair" aria-hidden="true"><div class="window"><div class="window-bar"><i></i><i></i><i></i><span>127.0.0.1</span></div><p><small>Does your terminal show the same ID?</small><b>NV5K-EXS9</b></p></div><span class="browser-lock">${lock()}</span><div class="window"><div class="window-bar"><i></i><i></i><i></i><span>slv web</span></div><p class="browser-terminal"><small>A browser wants to connect</small><b>NV5K-EXS9</b><small><kbd>Enter</kbd> yes</small></p></div></div></div>
</section>

<section class="band" id="security">
<header class="head split"><h2>Access is mathematics, not a setting</h2><p>No service decides who may read, and none can be talked into it. A reader can open a vault because its key was encrypted for them, and for no other reason.</p></header>
<div class="panel">${keysDemo()}</div>
<div class="pair">
<div class="panel"><h3>Two locks, in case one fails</h3><p>Files in Git live long, and somebody may keep a copy for the day when quantum computers work. So SLV uses two methods at once. An attacker has to break both.</p>${quantumDemo()}<p>${more('Post-quantum or classic', 'post-quantum-or-classic')}</p></div>
<div class="panel"><h3>Honest about its limits</h3><p>This is what everybody learns who gets a copy of the file:</p>
<ul class="limits"><li>${icon('eye')}<span>The names of the secrets</span></li><li>${icon('eye')}<span>The public keys of the readers</span></li><li>${icon('eye')}<span>When a value was changed</span></li><li class="no">${icon('lock')}<span><strong>The values stay secret</strong></span></li></ul>
<p>And no tool can make somebody forget what they have read. When a person leaves, remove their access and change the secrets.</p><p>${more('What SLV protects against', 'what-slv-protects-against')}</p></div>
</div>
</section>

<section class="band" id="features">
<header class="head split"><h2>The details that matter later</h2><p>A team grows, a laptop gets lost, a configuration file needs a password. SLV has an answer for each.</p></header>
<div class="cards">
<article class="card spot large"><div class="swap" data-swap><div class="segmented" role="group" aria-label="Where the file is"><button type="button" aria-pressed="true" data-side="git">In Git</button><button type="button" aria-pressed="false" data-side="server">On the server</button></div>
<pre tabindex="0"><code><span class="t-attr">db:</span>
    <span class="t-attr">user:</span> <span class="swap-value" data-git="{{SLV.shop.db__user}}" data-server="shop">{{SLV.shop.db__user}}</span>
    <span class="t-attr">password:</span> <span class="swap-value" data-git="{{SLV.shop.db__password}}" data-server="hunter2">{{SLV.shop.db__password}}</span>
    <span class="t-attr">port:</span> 5432</code></pre></div>
<h3>Config files without secrets</h3><p>SLV moves the values of a configuration file into the vault and leaves references behind. Commit the file, and fill it in where the program runs.</p><p>${more('References', 'keep-secrets-out-of-configuration-files')}</p></article>
<article class="card spot large"><div class="diff" aria-hidden="true"><p>shop.slv.yaml</p><pre><code>  slvData:
      LOG_LEVEL: info
<del>-     STRIPE_KEY: SLV_VSS_AFLGWL75E4DE…</del>
<ins>+     STRIPE_KEY: SLV_VSS_AFLGWL75E5QA…</ins></code></pre><p class="comment">${icon('person')}<span>New key from the payment provider. Looks good.</span></p></div>
<h3>Secrets take part in the review</h3><p>Every secret is a line of its own. A pull request shows which ones have changed and who can read them, but never what they are.</p><p>${more('Anatomy of a vault', 'anatomy-of-a-vault')}</p></article>
<article class="card spot"><div class="cloud-keys" aria-hidden="true"><span>AWS KMS</span><span>Google Cloud KMS</span><span>Azure Key Vault</span></div><h3>Nothing to steal in the cloud</h3><p>Let the role of a machine unlock its key. Then there is no secret to store in the pipeline or on the server.</p><p>${more('Cloud keys', 'a-machine-with-a-cloud-key')}</p></article>
<article class="card spot"><ul class="address-book" aria-hidden="true"><li>${icon('person')}alice<span>a person</span></li><li>${icon('branch')}ci<span>the pipeline</span></li><li>${icon('cube')}prod<span>the cluster</span></li></ul><h3>Names instead of keys</h3><p>A profile is the address book of your team, in a Git repository. Write <code>prod</code>, and SLV finds the key.</p><p>${more('Profiles', 'profiles')}</p></article>
<article class="card spot"><div class="spare" aria-hidden="true">${icon('file')}${icon('file')}${icon('file')}<span>${icon('key')}</span></div><h3>A spare key for bad days</h3><p>The root environment can open all vaults of the team. Keep its key offline, and nobody locks you out by accident.</p><p>${more('Root environment', 'the-root-environment')}</p></article>
</div>
</section>

<section class="band" id="fit">
<header class="head split"><h2>When to use SLV, and when not to</h2><p>SLV and a secret server also work together: a vault can hold the credential for the server. ${more('How SLV compares', 'how-slv-compares')}</p></header>
<div class="choices">
${choose('SLV fits well if', ['your secrets belong to code that is in Git', 'you don’t want to run or pay for another service', 'you have to work offline or in closed networks', 'people should add secrets that they can’t read'], 'check', 'yes')}
${choose('A secret server fits better if', ['you need credentials that expire by themselves', 'you need a log of every single read', 'secrets change every few minutes', 'your secrets have nothing to do with code'], 'arrow', 'other')}
</div>
</section>

<section class="band ask" id="questions">
<header class="head"><h2>What people ask first</h2><p>Something else? ${more('Search the documentation', '')}</p></header>
<div class="questions">${QUESTIONS.map(([question, answer]) => html`<details name="questions"><summary>${question}${icon('plus')}</summary><p>${answer}</p></details>`)}</div>
</section>

<section class="closing">
${emblem('last')}
<h2>Your first vault is five minutes away</h2>
${actions}
</section>`;

  return {
    path: '',
    name: 'home',
    title: 'SLV: encrypted secrets that live next to your code',
    description,
    body,
    facts: [
      { '@type': 'WebSite', '@id': `${site.url()}#site`, name: site.name, alternateName: site.longName, url: site.url(), description },
      {
        '@type': ['SoftwareApplication', 'SoftwareSourceCode'],
        '@id': `${site.url()}#software`,
        name: site.name,
        alternateName: `${site.longName} (${site.name})`,
        description,
        url: site.url(),
        image: site.url('img/slv-social-card.jpg'),
        applicationCategory: 'SecurityApplication',
        operatingSystem: 'macOS, Linux, Windows, Kubernetes',
        offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' },
        isAccessibleForFree: true,
        license: `${site.github}/blob/main/LICENSE`,
        codeRepository: site.github,
        programmingLanguage: 'Rust',
        downloadUrl: `${site.github}/releases`,
        softwareHelp: { '@type': 'CreativeWork', url: site.url('docs/') },
        featureList: ['Encrypted vault files in Git', 'Post-quantum encryption with X25519 and ML-KEM-1024', 'Adding secrets without read access', 'GitHub Action', 'Kubernetes operator', 'AWS KMS, Google Cloud KMS and Azure Key Vault', 'Web interface', 'Terminal interface', 'C library'],
      },
      {
        '@type': 'FAQPage',
        mainEntity: QUESTIONS.map(([question, answer]) => ({ '@type': 'Question', name: question, acceptedAnswer: { '@type': 'Answer', text: plain(answer.value) } })),
      },
    ],
  };
}
