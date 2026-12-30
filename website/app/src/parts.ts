/** Small pieces that several parts of the page need. */

import { html, raw, type Html } from '../../src/html.ts';
import { icon, type IconName } from '../../src/icons.ts';
import { shell } from '../../src/shell.ts';
import { copyText } from './clipboard.ts';
import { build, when } from './dom.ts';
import { at, short } from './format.ts';
import { say } from './toast.ts';
import type { Environment } from './types.ts';

export const symbolOf = ({ isRoot, isMe, isKnown, type }: Environment): IconName => (isMe ? 'person' : isRoot ? 'shield' : !isKnown ? 'stranger' : type === 'user' ? 'person' : 'server');

export const nameOf = ({ name, key, isMe }: Environment): string => name || (isMe ? 'You' : short(key, 22));

/** What somebody is, in a few words. */
export const kindOf = ({ isMe, isRoot, isKnown, type }: Environment): string => (isMe ? 'You' : isRoot ? 'Root environment' : !isKnown ? 'Not in your profile' : type === 'user' ? 'Person' : 'Machine');

/** The line below the name of a reader */
export const detailOf = (env: Environment): string => (env.isMe || env.isRoot ? kindOf(env) : !env.isKnown && env.name ? 'Not in your profile any more' : env.email || kindOf(env));

export const tag = (text: string, kind = ''): Html => html`<span class="tag ${kind}">${text}</span>`;

/** The key that presses a button, and a tooltip that tells it. */
export const hotkey = (key: string, title: string): Html => html`data-hotkey="${key}" title="${title} (${key})"`;

/** Says how long ago something was. `build` writes the words, because they change by themselves. */
export const time = (value?: number | null): Html | false => Boolean(value) && html`<time datetime="${new Date(value!).toISOString()}" title="${at(value!)}"></time>`;

/** A command that somebody can copy. */
export const commandBox = (command: string): Html => html`<div class="cli-code"><pre tabindex="0"><code data-command>${raw(shell(command))}</code></pre><button type="button" class="copy" data-do="copy-code" aria-label="Copy the command">${icon('copy')}${icon('check')}</button></div>`;

/** The command that does the same, for everyone who wants to know or to write a script. */
export const commandLine = (command: string, isOpen = false): Html => html`<details class="cli"${isOpen && raw(' open')}><summary>${icon('terminal')}On the command line${icon('chevron')}</summary>${commandBox(command)}</details>`;

/** Shows another command in the same place. */
export function setCommand(area: Element, command: string): void {
  const code = area.querySelector('[data-command]');
  if (!code) return;
  const markup = shell(command);
  if (code.innerHTML === markup) return;
  const fresh = document.createElement('div');
  fresh.append(...parse(markup));
  code.replaceChildren(...fresh.childNodes);
}

const parse = (markup: string): ChildNode[] => [...build(raw(markup)).childNodes];

interface Field {
  name: string;
  label: string;
  value?: string;
  placeholder?: string;
  hint?: string | Html;
  type?: 'text' | 'search' | 'email' | 'password';
  isRequired?: boolean;
  isMono?: boolean;
  isWide?: boolean;
  list?: string[];
}

let ids = 0;
const nextId = (name: string): string => `f${++ids}-${name}`;

export function field({ name, label, value = '', placeholder = '', hint, type = 'text', isRequired, isMono, isWide, list }: Field): Html {
  const id = nextId(name);
  return html`<div class="field${isMono ? ' mono' : ' text'}${isWide && ' full'}"><label for="${id}">${label}${!isRequired && html` <small>optional</small>`}</label><input id="${id}" name="${name}" type="${type}" value="${value}" placeholder="${placeholder}" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" data-1p-ignore data-lpignore="true"${list && html` list="${id}-list"`}${isRequired && raw(' required')}>${list && html`<datalist id="${id}-list">${list.map((entry) => html`<option value="${entry}"></option>`)}</datalist>`}${hint && html`<p class="hint">${hint}</p>`}</div>`;
}

export function check(name: string, label: string, hint: string | Html = '', isChecked = false): Html {
  const id = nextId(name);
  return html`<div class="switch"><input id="${id}" name="${name}" type="checkbox" role="switch" value="yes"${isChecked && raw(' checked')}><label for="${id}"><span>${label}</span>${hint && html`<small>${hint}</small>`}</label></div>`;
}

interface Choice {
  value: string;
  title: string;
  text?: string;
  icon?: IconName;
}

/** One of several, each with a few words about it. */
export const choices = (name: string, items: Choice[], chosen = items[0]?.value): Html => html`<div class="choices-list" role="radiogroup">${items.map(({ value, title, text, icon: symbol }) => {
  const id = nextId(name);
  return html`<div class="choice-item"><input id="${id}" name="${name}" type="radio" value="${value}"${value === chosen && raw(' checked')}><label for="${id}">${symbol && icon(symbol)}<span><strong>${title}</strong>${text && html`<small>${text}</small>`}</span></label></div>`;
})}</div>`;

/** The same for short words. */
export const segments = (name: string, items: [value: string, label: string][], chosen = items[0]?.[0]): Html => html`<div class="segments" role="radiogroup">${items.map(([value, label]) => {
  const id = nextId(name);
  return html`<input id="${id}" name="${name}" type="radio" value="${value}"${value === chosen && raw(' checked')}><label for="${id}">${label}</label>`;
})}</div>`;

/** A field for something that nobody else should read along. Browsers must not offer to save it, or send it anywhere to check its spelling. */
export function secretField(name: string, label: string, { placeholder = '', hint = '', tools = true, isLabelHidden = false }: { placeholder?: string; hint?: string; tools?: boolean; isLabelHidden?: boolean } = {}): Html {
  const id = nextId(name);
  return html`<div class="field secret-field full"><label for="${id}"${isLabelHidden && raw(' class="hidden-label"')}>${label}</label><div class="secret-box"><textarea id="${id}" name="${name}" rows="1" placeholder="${placeholder}" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" writingsuggestions="false" translate="no" data-1p-ignore data-lpignore="true" data-secret></textarea><div class="secret-tools">${tools && html`<button type="button" class="tool" data-do="secret-dice" aria-label="Make a random value" title="Make a random value">${icon('dice')}</button><button type="button" class="tool" data-do="secret-file" aria-label="Take the content of a file" title="Take the content of a file">${icon('upload')}</button>`}<button type="button" class="tool" data-do="secret-eye" aria-pressed="false" aria-label="Show what you type" title="Show what you type">${icon('eye')}${icon('hide')}</button></div></div>${hint && html`<p class="hint">${hint}</p>`}</div>`;
}

/** Makes the field as high as what is in it. */
export function grow(area: HTMLTextAreaElement): void {
  area.style.height = 'auto';
  area.style.height = `${Math.min(area.scrollHeight + 2, 260)}px`;
}
document.addEventListener('input', ({ target }) => {
  if (target instanceof HTMLTextAreaElement) grow(target);
});

const LETTERS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789';
/** 32 letters and digits, all with the same chance. */
export function randomValue(length = 32): string {
  let text = '';
  while (text.length < length) for (const byte of crypto.getRandomValues(new Uint8Array(64))) if (byte < 248 && text.length < length) text += LETTERS[byte % 62];
  return text;
}

/** Lets somebody choose a file of this computer. */
export function chooseFile(accept = ''): Promise<File | undefined> {
  const input = document.createElement('input');
  Object.assign(input, { type: 'file', accept });
  return new Promise((resolve) => {
    input.addEventListener('change', () => resolve(input.files?.[0]));
    input.addEventListener('cancel', () => resolve(undefined));
    input.click();
  });
}

/** The content of a file: as text, or as Base64 if it isn't any. */
export async function readFile(file: File): Promise<{ text: string } | { encoded: string }> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  try {
    return { text: new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes) };
  } catch {
    let letters = '';
    for (let start = 0; start < bytes.length; start += 32_768) letters += String.fromCharCode(...bytes.subarray(start, start + 32_768));
    return { encoded: btoa(letters) };
  }
}

const areaOf = (button: HTMLElement): HTMLTextAreaElement => button.closest('.secret-box')!.querySelector('textarea')!;

export function setSecret(area: HTMLTextAreaElement, text: string): void {
  area.value = text;
  area.dispatchEvent(new Event('input', { bubbles: true }));
}

when({
  'copy-code': async (button) => {
    const code = button.closest('.cli-code, .code')?.querySelector('code');
    await copyText(code?.textContent ?? '');
    button.classList.add('done');
    setTimeout(() => button.classList.remove('done'), 1500);
  },
  'copy-text': async (button) => {
    await copyText(button.dataset.text ?? '');
    say(button.dataset.said ?? 'Copied');
  },
  'secret-eye': (button) => {
    const isShown = button.getAttribute('aria-pressed') !== 'true';
    button.setAttribute('aria-pressed', String(isShown));
    areaOf(button).classList.toggle('readable', isShown);
  },
  'secret-dice': (button) => {
    setSecret(areaOf(button), randomValue());
    areaOf(button).focus();
    say('A random value with 32 letters and digits', 'note');
  },
  'secret-file': async (button) => {
    const file = await chooseFile();
    if (!file) return;
    const content = await readFile(file);
    if ('encoded' in content) say('This file isn’t text. Use “Import” for keys and certificates in binary form.', 'bad');
    else setSecret(areaOf(button), content.text.replace(/\n$/, ''));
  },
});
