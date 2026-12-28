import { one } from '../../src/client/dom.ts';
import { html, type Html } from '../../src/html.ts';
import { icon } from '../../src/icons.ts';
import { openDialog } from './dialog.ts';
import { sync } from './dom.ts';
import { quote } from './format.ts';
import { check, commandLine, field, nameOf, setCommand } from './parts.ts';
import { loadPeople, pickerField, startPicker, type Picker } from './people.ts';
import { go } from './router.ts';
import { ask } from './session.ts';
import { report, say } from './toast.ts';
import type { Environment, Vault } from './types.ts';
import { knownVaults, loadVaults, rootName } from './vault-list.ts';

/** The vaults that somebody has made since the page is open. They show what to do next. */
export const created = new Set<string>();

/** The options that name these readers on the command line. */
export function readerOptions(readers: Environment[]): string {
  return readers.map((env) => (env.isMe ? ' --env-self' : env.name && env.isKnown ? ` -s ${quote(env.name)}` : ` -k ${env.key.slice(0, 14)}...`)).join('');
}

const line = (key: string, text: Html | string, note = ''): { key: string; markup: Html } => ({ key, markup: html`<div class="draft-line"><code>${text}</code>${note && html`<span class="file-note">${note}</span>`}</div>` });

/** `near` is the folder that somebody most likely wants. */
export async function openNewVault(near = ''): Promise<void> {
  const people = await loadPeople();
  const folders = [...new Set(knownVaults().map(({ folder }) => folder))].filter(Boolean);
  const me = people.inUse ?? people.self;
  let picker: Picker | undefined;
  openDialog({
    title: 'New vault',
    icon: 'file',
    isWide: true,
    guide: 'create-a-vault',
    submit: 'Create the vault',
    body: html`<div class="split"><div class="split-form">
<div class="fields">${field({ name: 'name', label: 'Name', placeholder: 'shop', isRequired: true, hint: 'For example the name of your program, or of a stage: shop.prod' })}${field({ name: 'folder', label: 'Folder', value: near, placeholder: rootName(), list: folders })}</div>
${pickerField('Who can read it?')}
<details class="more-options"><summary>More options${icon('chevron')}</summary><div class="switches">${check('isClassic', 'Classic keys', 'Smaller files, but no protection against future quantum computers.')}${check('hasFingerprints', 'Fingerprints of the values', 'Show when a value changes. They also help to guess weak values.')}</div>${field({ name: 'namespace', label: 'Kubernetes namespace', placeholder: 'web' })}</details>
</div>
<div class="split-preview"><div class="window draft"><div class="window-bar">${icon('file')}<span data-file></span></div><div class="draft-lines"></div></div><p class="quiet">This is the file that SLV writes. Everybody can add secrets to it, and only the readers can open them.</p></div></div>
${commandLine('slv vault new')}`,
    start: ({ element, form, value, checked }) => {
      const draw = (readers: Environment[]): void => {
        const name = value('name').trim() || 'shop';
        const folder = value('folder').trim().replace(/\/+$/, '');
        const file = `${folder && `${folder}/`}${name.replace(/\.slv\.ya?ml$/, '')}.slv.yaml`;
        one('[data-file]', element).textContent = file;
        const namespace = value('namespace').trim();
        const plain = (text: string): Html => html`${text}`;
        sync(one('.draft-lines', element), [
          line('api', 'apiVersion: slv.sh/v1'),
          line('kind', 'kind: SLV'),
          line('meta', 'metadata:'),
          line('name', plain(`    name: ${name.replace(/[^\w-]/g, '_')}`)),
          ...(namespace ? [line('namespace', plain(`    namespace: ${namespace}`))] : []),
          line('spec', 'spec:'),
          line('config', '    slvConfig:'),
          line('public', html`        publicKey: <span class="cipher">SLV_VPK_AEAVM…</span>`, 'encrypts new secrets'),
          ...(checked('hasFingerprints') ? [line('hash', '        hash: true')] : []),
          line('wrapped', '        wrappedKeys:'),
          ...readers.map((env, index) => line(`reader-${env.owner}`, html`            - <span class="cipher">SLV_EWK_AFCWWL7${'5ABCDEFGHJK'[index % 11]}…</span>`, nameOf(env))),
          ...(readers.length ? [] : [line('nobody', html`            <span class="t-comment"># nobody yet</span>`)]),
        ]);
        setCommand(element, `slv vault new -v ${quote(file)}${readerOptions(readers.filter(({ isRoot, isMe }) => isMe || !isRoot))}${checked('isClassic') ? ' --ecc' : ''}${checked('hasFingerprints') ? ' --hash' : ''}${namespace ? ` --k8s-namespace ${quote(namespace)}` : ''}`);
      };
      // Whoever creates a vault usually wants to read it, and the spare key can open all of them.
      const first = [me, people.root].filter((env, index, all): env is Environment => env !== null && all.findIndex((other) => other?.owner === env.owner) === index);
      picker = startPicker(element, people, { chosen: first }, draw);
      form.addEventListener('input', () => draw(picker!.chosen()));
    },
    act: async ({ value, checked }) => {
      const folder = value('folder').trim().replace(/^\.\/|\/+$/g, '');
      const vault = await ask<Vault>('vault.new', {
        path: `${folder && `${folder}/`}${value('name').trim()}`,
        name: '',
        namespace: value('namespace'),
        hasFingerprints: checked('hasFingerprints'),
        isClassic: checked('isClassic'),
        readers: picker!.chosen().map(({ key }) => key),
      });
      created.add(vault.path);
      say(`Created ${vault.path}`);
      loadVaults(true).catch(report);
      await go({ view: 'vault', path: vault.path });
    },
  });
}
