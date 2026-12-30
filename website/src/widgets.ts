import type { Token, Tokens } from 'marked';
import { compose, defaults, isVisible, TASKS, type Field } from './composer.ts';
import { highlight } from './highlight.ts';
import { html, raw, type Html } from './html.ts';
import { icon, lock, type IconName } from './icons.ts';
import { codeBlock, renderToken, type Widget } from './markdown.ts';
import { screenTable, type Screens } from './screens.ts';

/** Looks like a value from a vault, always the same for the same text. */
export function cipher(seed: string, length = 26): string {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  let state = 7;
  for (const letter of seed) state = (state * 31 + letter.charCodeAt(0)) >>> 0;
  let text = 'SLV_VSS_AFLGWL75';
  while (text.length < length) {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    text += alphabet[(state >>> 16) % 32];
  }
  return text;
}

/** Who can read the vault in every example. */
const READERS: { id: string; icon: IconName; label: string }[] = [
  { id: 'person', icon: 'person', label: 'A person' },
  { id: 'pipeline', icon: 'branch', label: 'A pipeline' },
  { id: 'cluster', icon: 'cube', label: 'A cluster' },
];
const VISITORS: typeof READERS = [...READERS, { id: 'stranger', icon: 'stranger', label: 'Someone else' }];

const SAMPLES = [
  ['API_KEY', 'pay-4fQ2m9LkVx7T'],
  ['DATABASE_URL', 'postgres://shop:hunter2@db'],
  ['SESSION_KEY', 'b7e1f0c49ad25c3e'],
] as const;

const rows = (readable: boolean): Html =>
  html`<dl class="demo-rows">${SAMPLES.map(([name, value]) => html`<div><dt>${name}</dt><dd data-plain="${value}" data-cipher="${cipher(name, 30)}">${readable ? value : cipher(name, 30)}</dd></div>`)}<div class="ghost"><dt>YOUR_SECRET</dt><dd>${readable ? 'not there yet' : 'goes here'}</dd></div></dl>`;

/** Anyone adds, only readers read. The file in the middle stays encrypted, whoever opens it. */
export const accessDemo = (autoplay = false): Html => html`<figure class="demo open" data-widget="access"${autoplay && raw(' data-autoplay')}>
<div class="demo-stage">
<form class="demo-add">
<p class="demo-title">${icon('pencil')}Anyone can add</p>
<p class="demo-text">The key for writing is in the file. Who may save the change is up to your repository.</p>
<label class="hidden-label" for="demo-value">A secret to add</label>
<input id="demo-value" name="value" type="text" placeholder="Type a secret" maxlength="24" autocomplete="off" spellcheck="false">
<button type="submit" class="button primary">Encrypt and add</button>
<p class="demo-examples">Or take <button type="button" data-example="correct-horse-battery">a password</button> <button type="button" data-example="key-7Kx2mQ9vRt4L">an API key</button></p>
</form>
<div class="demo-way in" aria-hidden="true"></div>
<div class="demo-file window">
<div class="window-bar">${icon('file')}<span>shop.slv.yaml</span><span class="demo-git">${icon('check')}safe in Git</span></div>
<p class="demo-key">${icon('pencil')}<span>Key for writing</span><code>${`SLV_VPK_${cipher('vault', 60).slice(8)}`}</code></p>
${rows(false)}
<div class="demo-readers" role="group" aria-label="Readers of the vault"><span>Readers</span>${READERS.map(({ id, icon: symbol, label }) => html`<button type="button" data-reader="${id}" aria-pressed="true">${icon(symbol)}${label}</button>`)}</div>
</div>
<div class="demo-way out" aria-hidden="true"><span class="demo-lock">${lock()}</span></div>
<div class="demo-read">
<p class="demo-title">${icon('eye')}Only readers can read</p>
<div class="demo-who" role="group" aria-label="Who opens the vault?">${VISITORS.map(({ id, icon: symbol, label }, index) => html`<button type="button" data-who="${id}" aria-pressed="${index ? 'false' : 'true'}">${icon(symbol)}<span>${label}</span></button>`)}</div>
${rows(true)}
</div>
</div>
<figcaption><span data-caption>This person is a reader of the vault, so their key opens it.</span>${autoplay && html`<button type="button" class="demo-pause" data-pause aria-label="Stop the animation" hidden>${icon('pause')}Stop</button>`}</figcaption>
</figure>`;

/** A line, and the dots that move along it. */
const wire = (line: string): Html => html`<path d="${line}" vector-effect="non-scaling-stroke"/><path class="flow-dots" d="${line}" vector-effect="non-scaling-stroke"/>`;

/** How readers get to the values: through the key of the vault, which is wrapped once for each of them. */
export const keysDemo = (): Html => html`<figure class="keys" data-widget="keys">
<div class="segmented" role="group" aria-label="What happens?"><button type="button" data-act="read" aria-pressed="true">Read a value</button><button type="button" data-act="grant" aria-pressed="false">Give access</button><button type="button" data-act="revoke" aria-pressed="false">Take it away</button></div>
<div class="keys-map">
<ul class="keys-readers">${[...READERS, { id: 'colleague', icon: 'people' as const, label: 'A colleague' }].map(({ id, icon: symbol, label }, index) => html`<li data-key="${id}"${index === 0 && raw(' class="now"')}${id === 'colleague' && raw(' class="ghost"')}><button type="button" aria-pressed="${index === 0 ? 'true' : 'false'}"${id === 'colleague' && raw(' disabled')}>${icon(symbol)}<span><strong>${label}</strong><code>${`SLV_EWK_${cipher(id, 24).slice(8)}`}</code></span></button></li>`)}</ul>
<svg class="keys-wires" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">${[0, 1, 2, 3].map((row) => html`<g data-wire="${row}"${row === 0 && raw(' class="now"')}${row === 3 && raw(' class="ghost"')}>${wire(`M0 ${12.5 + row * 25}C55 ${12.5 + row * 25} 45 50 100 50`)}</g>`)}</svg>
<p class="keys-vault"><span>${icon('key')}</span><strong>Key of the vault</strong><small>only inside the wrapped keys</small></p>
<svg class="keys-wires" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true"><g class="now">${wire('M0 50H100')}</g></svg>
<dl class="keys-values">${SAMPLES.map(([name, value]) => html`<div><dt>${name}</dt><dd data-plain="${value}" data-cipher="${cipher(name, 26)}">${value}</dd></div>`)}<div class="keys-note"><dt>In the file</dt><dd>nothing changes</dd></div></dl>
</div>
<figcaption aria-live="polite">Each reader has a wrapped copy of the same key. Unwrapped with their own secret key, it opens every value.</figcaption>
</figure>`;

const barrier = (id: string, name: string, text: string): Html => html`<button type="button" class="barrier" data-barrier="${id}" aria-pressed="false">${icon('ring')}<strong>${name}</strong><span>${text}</span><em>Break it</em></button>`;

/** Two rings around a value. It is only readable when both are broken. */
export const quantumDemo = (): Html => html`<figure class="quantum" data-widget="quantum">
<div class="quantum-grid">
<div class="quantum-rings"><svg viewBox="0 0 200 200" aria-hidden="true">${['lattice', 'curve'].map((id, index) => html`<g data-ring="${id}">${[0, 1, 2, 3, 4, 5].map((part) => html`<path style="--turn:${part * 60}deg" d="${ringPart(index ? 62 : 86)}"/>`)}</g>`)}</svg><code data-plain="${SAMPLES[2][1]}" data-cipher="${cipher('quantum', 22).slice(8)}">${cipher('quantum', 22).slice(8)}</code></div>
<div class="quantum-side">
<div class="segmented" role="group" aria-label="Kind of key"><button type="button" data-kind="hybrid" aria-pressed="true">Post-quantum</button><button type="button" data-kind="classic" aria-pressed="false">Classic</button></div>
${barrier('curve', 'X25519', 'Elliptic curve, tested for many years')}
${barrier('lattice', 'ML-KEM-1024', 'Made for the time of quantum computers')}
</div>
</div>
<figcaption aria-live="polite">Two locks protect the value. Break one and see what happens.</figcaption>
</figure>`;

/** A sixth of a ring around the middle of a picture of 200 by 200, with a small gap. */
function ringPart(radius: number): string {
  const point = (degrees: number): string => [Math.sin, (angle: number) => -Math.cos(angle)].map((side) => (100 + radius * side((degrees * Math.PI) / 180)).toFixed(2)).join(' ');
  return `M${point(-27)}A${radius} ${radius} 0 0 1 ${point(27)}`;
}

const field = (task: string, { id, label, value, options, check, when }: Field, visible: boolean): Html => {
  const name = `${task}-${id}`;
  const control = options
    ? html`<select id="${name}" name="${id}">${options.map(([key, text]) => html`<option value="${key}"${key === value && raw(' selected')}>${text}</option>`)}</select>`
    : check
      ? html`<input id="${name}" name="${id}" type="checkbox" value="yes">`
      : html`<input id="${name}" name="${id}" type="text" value="${value}" autocomplete="off" spellcheck="false" autocapitalize="off">`;
  return html`<div class="field${check ? ' check' : ''}"${when && raw(` data-when="${when.join(' ')}"`)}${!visible && raw(' hidden')}><label for="${name}">${label}</label>${control}</div>`;
};

/** Choose what to do, fill in the blanks and copy the command. */
export const composer = (): Html => html`<div class="composer" data-widget="composer">
<div class="composer-tasks" role="tablist" aria-label="What do you want to do?">${TASKS.map(({ id, title, icon: symbol }, index) => html`<button type="button" role="tab" id="composer-tab-${id}" aria-controls="composer-${id}" aria-selected="${index ? 'false' : 'true'}"${index > 0 && raw(' tabindex="-1"')}>${icon(symbol)}${title}</button>`)}</div>
${TASKS.map((task, index) => {
  const values = defaults(task);
  return html`<div class="composer-task" role="tabpanel" id="composer-${task.id}" aria-labelledby="composer-tab-${task.id}"${index > 0 && raw(' hidden')}><form data-task="${task.id}">
<div class="fields">${task.fields.map((item) => field(task.id, item, isVisible(item, values)))}</div>
<div aria-live="polite">${codeBlock(compose(task, values), 'bash')}</div>
<div class="composer-end"><p class="composer-note">${task.note(values)}</p><button type="submit" class="button">${icon('copy')}<span>Copy command</span></button></div>
</form></div>`;
})}
</div>`;

const PARTS = ['publicKey', 'wrappedKeys', 'slvData', 'metadata.name'];

/** A file next to the explanation of its parts. Pointing at one lights up the other. */
const anatomy: Widget = (following) => {
  const [code, list] = following as [Tokens.Code, Tokens.List];
  if (code?.type !== 'code' || list?.type !== 'list') throw new Error('The anatomy needs a file and a list');
  const path: { indent: number; key: string }[] = [];
  const markup = highlight(code.text, code.lang ?? '')
    .value.split('\n')
    .map((line, index) => {
      const source = code.text.split('\n')[index] ?? '';
      const [, spaces = '', key] = source.match(/^(\s*)([\w.-]+):/) ?? source.match(/^(\s*)/) ?? [];
      while (path.length && path.at(-1)!.indent >= spaces.length) path.pop();
      if (key) path.push({ indent: spaces.length, key });
      const full = path.map((step) => step.key).join('.');
      const part = source.startsWith('#') ? -1 : PARTS.findIndex((name) => `.${full}.`.includes(`.${name}.`));
      return `<span class="line"${part < 0 ? '' : ` data-part="${part}"`}>${line}</span>`;
    })
    .join('\n');
  const items = list.items.map((item) => {
    const name = item.text.match(/`([^`]+)`/)?.[1] ?? '';
    const part = PARTS.indexOf(name);
    if (part < 0) throw new Error(`The file has no part "${name}"`);
    return html`<li data-part="${part}" tabindex="0">${raw(renderToken({ type: 'text', raw: item.text, text: item.text, tokens: (item.tokens.find(({ type }) => type === 'text') as Tokens.Text | undefined)?.tokens } as Token).value)}</li>`;
  });
  return { markup: html`<div class="anatomy"><figure class="code"><pre tabindex="0"><code>${raw(markup)}</code></pre></figure><ul class="anatomy-parts">${items}</ul></div>`, used: 2 };
};

/** Before and after, side by side, with the commands that lead from one to the other. */
const references: Widget = (following) => {
  const [before, after] = following as [Tokens.Code, Tokens.Code];
  if (before?.type !== 'code' || after?.type !== 'code') throw new Error('The references need two files');
  return {
    markup: html`<div class="references">${codeBlock(before.text, before.lang)}<div class="references-ways" aria-hidden="true"><span>ref ${icon('arrow')}</span><span>${icon('arrow', 'back')} deref</span></div>${codeBlock(after.text, after.lang)}</div>`,
    used: 2,
  };
};

/** Screens of the terminal interface. The browser loads the others when somebody gets close. */
export const terminalDemo = (screens: Screens, address: string): Html => html`<figure class="tui" data-widget="tui" data-screens="${address}">
<div class="window"><div class="window-bar" aria-hidden="true"><i></i><i></i><i></i><span>slv tui</span><span class="tui-leave">Shift+Tab leaves the window</span></div>
<div class="screen" role="group" tabindex="0" aria-label="Terminal interface of SLV. Shift+Tab leaves it">${screenTable(screens, screens.first)}</div></div>
<div class="tui-keys" role="group" aria-label="Keys">${[['1', 'Vaults'], ['2', 'Profiles'], ['3', 'Environments'], ['4', 'System'], ['5', 'Help'], ['Tab', 'Next'], ['j', 'Down'], ['k', 'Up'], ['Enter', 'Open'], ['x', 'Show a secret'], ['h', 'History'], ['l', 'Lock'], ['m', 'Menu'], ['Escape', 'Back']].map(([key = '', label = '']) => html`<button type="button" data-key="${key}"><kbd>${key === 'Escape' ? 'Esc' : key}</kbd>${label}</button>`)}</div>
</figure>`;

const alone = (markup: () => Html): Widget => () => ({ markup: markup(), used: 0 });

export const docsWidgets = (screens: Screens, address: string): Record<string, Widget> => ({
  access: alone(() => accessDemo()),
  quantum: alone(quantumDemo),
  keys: alone(keysDemo),
  composer: alone(composer),
  tui: alone(() => terminalDemo(screens, address)),
  anatomy,
  references,
});
