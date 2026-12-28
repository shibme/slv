/** Everything that somebody can do with a vault as a whole. */

import { one } from '../../src/client/dom.ts';
import { html, type Html } from '../../src/html.ts';
import { icon } from '../../src/icons.ts';
import { copySecret } from './clipboard.ts';
import { confirm, openDialog, type Dialog } from './dialog.ts';
import { fill, setText, settled } from './dom.ts';
import { count, list, quote } from './format.ts';
import { filesField, startFiles } from './files.ts';
import { readerOptions } from './new-vault.ts';
import { check, chooseFile, commandLine, field, nameOf, readFile, segments, setCommand } from './parts.ts';
import { loadPeople, pickerField, startPicker, type Picker } from './people.ts';
import { go } from './router.ts';
import { ask } from './session.ts';
import { report, say } from './toast.ts';
import type { Vault } from './types.ts';
import { loadVaults } from './vault-list.ts';

type Apply = (vault: Vault) => void;

const target = (vault: Vault): { path: string; version: string } => ({ path: vault.path, version: vault.version });
const v = (vault: Vault): string => `-v ${quote(vault.path)}`;

/** Text with everything marked that SLV puts in. */
const marked = (text: string): Html => {
  const parts = text.split(/(\{\{\s*(?:SLV|slv)\.[^{}\n]+\}\}|•{8})/);
  return html`${parts.map((part, index) => (index % 2 ? html`<mark>${part}</mark>` : part))}`;
};

const sheet = (name = '', placeholder = 'Choose a file to see what happens to it.'): Html => html`<div class="window preview"><div class="window-bar">${icon('file')}<span data-name>${name}</span><span class="preview-tools"></span></div><pre tabindex="0"><code data-text class="empty">${placeholder}</code></pre></div>`;

function showText(area: Element, text: string, name?: string): void {
  const code = one('[data-text]', area);
  code.classList.remove('empty');
  fill(code, marked(text));
  if (name !== undefined) one('[data-name]', area).textContent = name;
}

type Content = { text: string } | { encoded: string };

/** From a file on this computer, from the folder, or pasted. */
export function openImport(vault: Vault, apply: Apply, dropped?: { file: string } & Content): void {
  let source: Partial<{ text: string; encoded: string; file: string }> = {};
  let found: { name: string; exists: boolean }[] = [];
  let from = '.env';
  openDialog({
    title: 'Import secrets',
    icon: 'upload',
    guide: 'import-many-at-once',
    submit: 'Import',
    isWide: true,
    body: html`<div class="split"><div class="split-form">
<p class="sheet-lead">SLV reads <code>.env</code> files, JSON and YAML, and encrypts every value on its own.</p>
<div class="actions import-from"><button type="button" class="button" data-choose>${icon('laptop')}Choose a file</button><button type="button" class="button" data-folder>${icon('folder')}From the folder</button></div>
<div data-files hidden>${filesField('A file in the folder')}</div>
<div class="field full"><label for="import-text">Or paste it here</label><textarea id="import-text" name="text" rows="7" class="mono" spellcheck="false" autocomplete="off" autocapitalize="off" writingsuggestions="false" translate="no" placeholder="DATABASE_URL=…&#10;SESSION_KEY=…"></textarea></div>
</div><div class="split-preview"><h3 data-title>What is in there</h3><ul class="import-names"></ul><p class="quiet" data-hint></p><div class="import-choice" data-choice hidden><p data-existing></p>${segments('existing', [['keep', 'Keep their values'], ['replace', 'Replace them']])}</div></div></div>
${commandLine(`slv vault put ${v(vault)} --file .env`)}`,
    start: (dialog) => {
      const { element, form, value, offer } = dialog;
      const area = one<HTMLTextAreaElement>('textarea', form);
      const describe = (): void => {
        const existing = found.filter(({ exists }) => exists).length;
        const isReplaced = value('existing') === 'replace';
        const number = isReplaced ? found.length : found.length - existing;
        offer(number ? `Import ${count(number, 'secret')}` : 'Import', number > 0);
        one('[data-choice]', element).hidden = !existing;
        one('[data-existing]', element).textContent = existing === 1 ? 'The vault has one of them already.' : `The vault has ${existing} of them already.`;
        element.classList.toggle('keeps', !isReplaced);
        // On the command line, there is only everything or nothing.
        one('.cli', element).hidden = existing > 0 && !isReplaced;
        setCommand(element, `slv vault put ${v(vault)} --file ${quote(from)}${existing ? ' --force' : ''}`);
      };
      const look = async (next: typeof source, name = ''): Promise<void> => {
        source = next;
        let problem = '';
        let names: typeof found = [];
        if (Object.values(next).some(Boolean)) {
          try {
            ({ names } = await ask<{ names: typeof found }>('vault.import', { ...target(vault), ...next, preview: true }));
          } catch (error) {
            problem = (error as Error).message;
          }
        }
        // Something else has come in the meantime.
        if (source !== next) return;
        found = names;
        from = next.file ?? (name || '.env');
        fill(one('.import-names', element), html`${found.map((entry) => html`<li class="${entry.exists && 'exists'}">${icon(entry.exists ? 'refresh' : 'plus')}<code>${entry.name}</code>${entry.exists && html`<small></small>`}</li>`)}`);
        one('[data-title]', element).textContent = found.length ? `${count(found.length, 'secret')}${name && ` in ${name}`}` : 'What is in there';
        const hint = one('[data-hint]', element);
        hint.textContent = problem || (found.length ? '' : 'Nothing yet. You only see names here, and no values.');
        hint.classList.toggle('wrong', Boolean(problem));
        describe();
      };
      const take = (name: string, content: Content): void => {
        area.value = '';
        area.placeholder = `The content of ${name}`;
        void look(content, name);
      };
      form.addEventListener('change', describe);
      area.addEventListener('input', settled(() => void look({ text: area.value }), 200));
      one('[data-choose]', element).addEventListener('click', async () => {
        const file = await chooseFile();
        if (file) take(file.name, await readFile(file));
      });
      one('[data-folder]', element).addEventListener('click', () => {
        const files = one('[data-files]', element);
        if (files.hidden) startFiles(files, (file) => void look({ file }, file));
        files.hidden = false;
      });
      if (dropped) {
        const { file, ...content } = dropped;
        take(file, content as Content);
      } else void look({});
    },
    act: async ({ value }) => {
      const { vault: next, count: number } = await ask<{ vault: Vault; count: number }>('vault.import', { ...target(vault), ...source, replace: value('existing') === 'replace' });
      apply(next);
      say(`Imported ${count(number, 'secret')}`);
    },
  });
}

export function openExport(vault: Vault): void {
  let isShown = false;
  openDialog({
    title: 'Export',
    icon: 'download',
    guide: 'read-secrets',
    isWide: true,
    body: html`<div class="toolbar">${segments('format', [['json', 'JSON'], ['yaml', 'YAML'], ['env', '.env']])}${check('isEncoded', 'Base64')}${check('hasDetails', 'With details')}</div>
${sheet(`${vault.file}`, '')}
${commandLine(`slv vault get ${v(vault)} --format json`)}`,
    start: ({ element, form, value, checked }) => {
      const tools = one('.preview-tools', element);
      fill(tools, html`<button type="button" class="tool" data-show aria-pressed="false" aria-label="Show the values" title="Show the values">${icon('eye')}${icon('hide')}</button><button type="button" class="tool" data-copy aria-label="Copy everything" title="Copy everything">${icon('copy')}${icon('check')}</button>`);
      let timer = 0;
      const draw = async (): Promise<void> => {
        const settings = { path: vault.path, format: value('format'), isEncoded: checked('isEncoded'), hasDetails: checked('hasDetails') };
        const isEnv = settings.format === 'env';
        one('[name=hasDetails]', form).closest<HTMLElement>('.switch')!.hidden = isEnv;
        setCommand(element, `slv vault get ${v(vault)} --format ${isEnv ? 'envar' : settings.format}${settings.isEncoded ? ' --base64' : ''}${settings.hasDetails && !isEnv ? ' --with-metadata' : ''}`);
        const { text } = await ask<{ text: string }>('vault.export', { ...settings, mode: isShown ? 'show' : 'conceal' });
        if (element.isConnected) showText(element, text, `${vault.file}, as ${isEnv ? '.env' : settings.format.toUpperCase()}`);
      };
      const setShown = (next: boolean): void => {
        isShown = next;
        clearTimeout(timer);
        if (next) timer = window.setTimeout(() => setShown(false), 10_000);
        one('[data-show]', element).setAttribute('aria-pressed', String(next));
        redraw();
      };
      const redraw = (): void => void draw().catch((error: Error) => showText(element, error.message));
      form.addEventListener('change', redraw);
      one('[data-show]', element).addEventListener('click', () => setShown(!isShown));
      one('[data-copy]', element).addEventListener('click', async ({ currentTarget }) => {
        const button = currentTarget as HTMLElement;
        await copySecret('vault.export', { path: vault.path, format: value('format'), isEncoded: checked('isEncoded'), hasDetails: checked('hasDetails'), mode: 'copy' });
        button.classList.add('done');
        setTimeout(() => button.classList.remove('done'), 1400);
        say('Copied all values');
      });
      element.addEventListener('close', () => clearTimeout(timer));
      redraw();
    },
  });
}

type Use = 'program' | 'shell';
const USES: Record<Use, string> = {
  program: 'The program gets every secret as an environment variable, and nothing is written to disk.',
  shell: 'Your own shell opens with every secret as an environment variable, and nothing is written to disk. Whatever you start in it has them too, until you leave it with “exit”.',
};

/** The page never runs anything itself. It only says how. */
export function openRun(vault: Vault, use: Use): void {
  const command = (value: Dialog['value']): string => {
    const program = value('program').trim() || 'npm start';
    const prefix = value('prefix').trim();
    return `slv vault run ${v(vault)}${prefix ? ` --prefix ${quote(prefix)}` : ''}${value('use') === 'shell' ? '' : ` -- ${program}`}`;
  };
  openDialog({
    title: 'Use the secrets in your terminal',
    icon: 'terminal',
    guide: 'run-a-program-with-secrets',
    body: html`<div class="toolbar">${segments('use', [['program', 'A program'], ['shell', 'Your shell']], use)}</div>
<p class="sheet-lead"><span data-use></span> You start it yourself, because a page should never run programs on your computer.</p>
<div class="fields">${field({ name: 'program', label: 'Program', placeholder: 'npm start', isMono: true })}${field({ name: 'prefix', label: 'Prefix for the names', placeholder: 'TF_VAR_', isMono: true })}</div>
<p class="quiet" data-names></p>
<div class="cli open"><div class="cli-code"><pre tabindex="0"><code data-command></code></pre><button type="button" class="copy" data-do="copy-code" aria-label="Copy the command">${icon('copy')}${icon('check')}</button></div></div>`,
    start: ({ element, form, value }) => {
      const draw = (): void => {
        const isShell = value('use') === 'shell';
        setCommand(element, command(value));
        setText(one('[data-use]', element), USES[isShell ? 'shell' : 'program']);
        one('[name=program]', form).closest<HTMLElement>('.field')!.hidden = isShell;
        const names = vault.items.slice(0, 3).map(({ name }) => value('prefix').trim() + name);
        const more = vault.items.length - names.length;
        setText(one('[data-names]', element), names.length ? `It gets ${list(more ? [...names, `${more} more`] : names)}.` : '');
      };
      form.addEventListener('input', draw);
      draw();
    },
  });
}

export function openDetails(vault: Vault, apply: Apply): void {
  openDialog({
    title: 'Name and details',
    icon: 'gear',
    guide: 'deploy-a-vault',
    submit: 'Save',
    body: html`<div class="fields">${field({ name: 'name', label: 'Name', value: vault.name, isRequired: true, isMono: true, hint: 'References in files use it, and in Kubernetes the secret has this name.' })}${field({ name: 'namespace', label: 'Kubernetes namespace', value: vault.namespace, isMono: true })}${field({ name: 'type', label: 'Type of the secret', value: vault.type, isMono: true, placeholder: 'Opaque', list: ['Opaque', 'kubernetes.io/tls', 'kubernetes.io/dockerconfigjson', 'kubernetes.io/basic-auth', 'kubernetes.io/ssh-auth'] })}</div>
${commandLine(`slv vault update ${v(vault)}`)}`,
    start: ({ element, form, value }) => {
      const draw = (): void => {
        const options = ([['name', '--name'], ['namespace', '--k8s-namespace'], ['type', '--k8s-secret-type']] as const).map(([name, option]) => (value(name).trim() ? ` ${option} ${quote(value(name).trim())}` : ''));
        setCommand(element, `slv vault update ${v(vault)}${options.join('')}`);
      };
      form.addEventListener('input', draw);
      draw();
    },
    act: async ({ value }) => {
      apply(await ask<Vault>('vault.update', { ...target(vault), name: value('name'), namespace: value('namespace'), type: value('type') }));
      say('Saved');
    },
  });
}

export function openRename(vault: Vault, apply: Apply): void {
  openDialog({
    title: 'Rename the file',
    icon: 'pencil',
    guide: 'find-rename-and-remove',
    submit: 'Rename',
    body: html`<div class="fields">${field({ name: 'file', label: 'Name of the file', value: vault.file, isRequired: true, isMono: true, isWide: true, hint: `Everything that uses ${vault.path} has to know about it: scripts, pipelines and your colleagues.` })}</div>${commandLine(`mv ${quote(vault.path)} …`)}`,
    start: ({ element, form, value }) => {
      const draw = (): void => setCommand(element, `mv ${quote(vault.path)} ${quote(`${vault.folder && `${vault.folder}/`}${value('file')}`)}`);
      form.addEventListener('input', draw);
      draw();
    },
    act: async ({ value }) => {
      const next = await ask<Vault>('vault.rename', { path: vault.path, file: value('file') });
      apply(next);
      say(`Renamed to ${next.path}`);
      loadVaults(true).catch(report);
    },
  });
}

export const openDelete = (vault: Vault): void =>
  void confirm(`Delete ${vault.file}?`, html`${vault.items.length ? html`<strong>${count(vault.items.length, 'secret')}</strong> will be gone` : 'The file will be gone'} from this folder. If it is in Git, you can still get it back from there.`, 'Delete the vault', async () => {
    await ask('vault.delete', target(vault));
    say(`Deleted ${vault.path}`);
    await go({ view: 'vaults' }, { replace: true, kind: 'back' });
  });

export async function openGrant(vault: Vault, apply: Apply): Promise<void> {
  const people = await loadPeople();
  const present = new Set(vault.readers.map(({ owner }) => owner));
  let picker: Picker | undefined;
  openDialog({
    title: 'Give access',
    icon: 'people',
    guide: 'give-and-take-away-access',
    submit: 'Give access',
    body: html`<p class="sheet-lead">SLV encrypts the key of the vault once more, for each of them. The values in the file stay as they are.</p>${pickerField('Who should be able to read it?')}${people.root && !present.has(people.root.owner) && html`<p class="quiet">${icon('shield')}Your root environment ${nameOf(people.root)} gets access as well, as always.</p>`}${commandLine(`slv vault access grant ${v(vault)}`)}`,
    start: ({ element }) => {
      picker = startPicker(element, people, { present }, (readers) => setCommand(element, `slv vault access grant ${v(vault)}${readerOptions(readers)}`));
    },
    act: async () => {
      const readers = picker!.chosen();
      if (!readers.length) throw new Error('Choose somebody first.');
      const { vault: next, added } = await ask<{ vault: Vault; added: string[] }>('vault.grant', { ...target(vault), readers: readers.map(({ key }) => key) });
      apply(next);
      say(added.length ? `${list(added)} can read it now` : 'They could read it already');
    },
  });
}

export function openRevoke(vault: Vault, owner: string, apply: Apply): void {
  const env = vault.readers.find((reader) => reader.owner === owner)!;
  const name = nameOf(env);
  openDialog({
    title: `Take access away from ${name}?`,
    icon: 'close',
    guide: 'somebody-leaves',
    submit: 'Take access away',
    isDanger: true,
    body: html`<div class="sheet-text"><p>The vault gets a new key, and SLV encrypts every value again. ${env.isMe ? html`<strong>You can’t read this vault any more after that.</strong>` : `${name} can’t read any new version of it.`}</p><p>Old versions in Git stay readable for ${env.isMe ? 'you' : name}. So change the secrets too, if that matters.</p></div>${commandLine(`slv vault access rm ${v(vault)}${readerOptions([env])}`)}`,
    act: async () => {
      apply(await ask<Vault>('vault.revoke', { ...target(vault), readers: [env.key] }));
      say(`${name} has no access any more`);
    },
  });
}

export function openKubernetes(vault: Vault, apply: Apply): void {
  let file: string | undefined;
  openDialog({
    title: 'Take over a Kubernetes secret',
    icon: 'cube',
    guide: 'turn-a-secret-into-a-vault',
    submit: 'Take it over',
    body: html`<p class="sheet-lead">The values of the secret go into the vault, along with its name, namespace, type and labels.</p>
<div class="field full"><label for="secret-text">Paste the secret, as YAML or JSON</label><textarea id="secret-text" name="text" rows="6" class="mono" spellcheck="false" autocomplete="off" writingsuggestions="false" translate="no" placeholder="kubectl get secret web-shop -o yaml"></textarea></div>
${filesField('Or choose a file in the folder')}
${commandLine(`slv vault update ${v(vault)} --k8s-secret secret.yaml`)}`,
    start: ({ element }) => startFiles(element, (path) => {
      file = path;
      one<HTMLTextAreaElement>('textarea', element).value = '';
      setCommand(element, `slv vault update ${v(vault)} --k8s-secret ${quote(path)}`);
    }),
    act: async ({ value }) => {
      const text = value('text');
      if (!text.trim() && !file) throw new Error('Paste a secret, or choose a file.');
      apply(await ask<Vault>('vault.kubernetes', { ...target(vault), ...(text.trim() ? { text } : { file }) }));
      say('The secret is in the vault now');
    },
  });
}

interface Referenced {
  text: string;
  format: string;
  count: number;
  vault: Vault;
}

export function openReference(vault: Vault, apply: Apply): void {
  let file = '';
  openDialog({
    title: 'Move values out of a file',
    icon: 'link',
    guide: 'keep-secrets-out-of-configuration-files',
    submit: 'Move the values',
    isWide: true,
    body: html`<div class="split"><div class="split-form"><p class="sheet-lead">The values go into the vault, and references stay in the file. Then you can commit both.</p>${filesField('Configuration file')}<div class="fields">${field({ name: 'name', label: 'First part of the names', placeholder: 'app', isMono: true })}</div>${check('replace', 'Replace secrets with the same name')}</div><div class="split-preview">${sheet('What remains in the file')}<p class="quiet" data-count></p></div></div>
${commandLine(`slv vault ref ${v(vault)} --file config.yaml`)}`,
    start: ({ element, form, value, checked, complain }) => {
      const look = settled(async () => {
        if (!file) return;
        const name = value('name').trim();
        setCommand(element, `slv vault ref ${v(vault)} --file ${quote(file)}${name ? ` -n ${quote(name)}` : ''}${checked('replace') ? ' --force' : ''}`);
        try {
          const { text, count: number } = await ask<Referenced>('vault.ref', { path: vault.path, file, name, replace: checked('replace'), preview: true });
          showText(element, text, file);
          one('[data-count]', element).textContent = number ? `${count(number, 'value')} will move into the vault.` : 'There is no text in this file that SLV could move.';
          complain('');
        } catch (error) {
          one('[data-count]', element).textContent = '';
          showText(element, (error as Error).message, file);
        }
      }, 120);
      form.addEventListener('input', look);
      startFiles(element, (path) => {
        file = path;
        look();
      });
    },
    act: async ({ value, checked }) => {
      if (!file) throw new Error('Choose a file first.');
      const { count: number, vault: next } = await ask<Referenced>('vault.ref', { ...target(vault), file, name: value('name'), replace: checked('replace') });
      if (!number) throw new Error('There is no text in this file that SLV could move.');
      apply(next);
      say(`Moved ${count(number, 'value')} from ${file} into the vault`);
    },
  });
}

export function openDereference(vault: Vault): void {
  let file = '';
  openDialog({
    title: 'Fill in a file',
    icon: 'file',
    guide: 'keep-secrets-out-of-configuration-files',
    submit: 'Write the values into the file',
    isDanger: true,
    isWide: true,
    body: html`<div class="split"><div class="split-form"><p class="sheet-lead">SLV replaces every reference to this vault with its value. The file has real secrets after that, so never commit it.</p>${filesField('File with references')}</div><div class="split-preview">${sheet('The file')}</div></div>
${commandLine(`slv vault deref ${v(vault)} --file config.yaml`)}`,
    start: ({ element }) => {
      const tools = one('.preview-tools', element);
      let timer = 0;
      const look = async (mode: 'conceal' | 'show'): Promise<void> => {
        clearTimeout(timer);
        try {
          const { text } = await ask<{ text: string }>('vault.deref', { path: vault.path, file, mode });
          showText(element, text, file);
          fill(tools, html`<button type="button" class="tool" data-show aria-pressed="${mode === 'show' ? 'true' : 'false'}" aria-label="Show the values" title="Show the values">${icon('eye')}${icon('hide')}</button>`);
          one('[data-show]', tools).addEventListener('click', () => void look(mode === 'show' ? 'conceal' : 'show'));
          if (mode === 'show') timer = window.setTimeout(() => void look('conceal'), 10_000);
        } catch (error) {
          tools.replaceChildren();
          showText(element, (error as Error).message, file);
        }
      };
      startFiles(element, (path) => {
        file = path;
        setCommand(element, `slv vault deref ${v(vault)} --file ${quote(path)}`);
        void look('conceal');
      });
      element.addEventListener('close', () => clearTimeout(timer));
    },
    act: async () => {
      if (!file) throw new Error('Choose a file first.');
      await ask('vault.deref', { path: vault.path, file, mode: 'write' });
      say(`${file} has the real values now`);
    },
  });
}
