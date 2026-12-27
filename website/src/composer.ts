/** Builds commands from what somebody wants to do. The page starts with one, and the browser keeps it up to date. */

export type Values = Record<string, string>;

export interface Field {
  id: string;
  label: string;
  value: string;
  /** Makes it a choice. Otherwise it is a line of text, or a checkbox if the value is `yes` or empty and `check` is set. */
  options?: [value: string, label: string][];
  check?: boolean;
  /** May stay empty. Every other field falls back to its example. */
  optional?: boolean;
  /** Only shown for these choices of another field. */
  when?: [field: string, ...values: string[]];
}

export interface Task {
  id: string;
  title: string;
  icon: 'person' | 'file' | 'plus' | 'play' | 'people' | 'close' | 'cube';
  fields: Field[];
  command: (values: Values) => string[];
  note: (values: Values) => string;
}

const quote = (text = ''): string => (/^[\w@%+=:,./{}-]+$/.test(text) ? text : `'${text.replaceAll("'", "'\\''")}'`);
const option = (name: string, value?: string): string => (value ? ` ${name} ${quote(value)}` : '');

const vault: Field = { id: 'vault', label: 'Vault', value: 'shop.slv.yaml' };
const reader = (label: string, value: string): Field[] => [
  {
    id: 'reader',
    label,
    value,
    options: [
      ['self', 'Me, on this computer'],
      ['name', 'Somebody in the profile'],
      ['key', 'A public key'],
      ['cluster', 'The connected cluster'],
    ],
  },
  { id: 'search', label: 'Name, email or tag', value: 'bob@example.com', when: ['reader', 'name'] },
  { id: 'key', label: 'Public key', value: 'SLV_EPK_...', when: ['reader', 'key'] },
];
const readerOption = ({ reader: who, search, key }: Values): string =>
  ({ self: ' --env-self', name: option('-s', search), key: option('-k', key), cluster: ' --env-k8s' })[who ?? 'self'] ?? '';

export const TASKS: Task[] = [
  {
    id: 'environment',
    title: 'Create an environment',
    icon: 'person',
    fields: [
      {
        id: 'owner',
        label: 'For whom?',
        value: 'self',
        options: [
          ['self', 'Me, on this computer'],
          ['direct', 'A machine with a plain key'],
          ['aws', 'A machine on AWS'],
          ['gcp', 'A machine on Google Cloud'],
          ['azure', 'A machine on Azure'],
        ],
      },
      { id: 'name', label: 'Your name', value: 'alice', when: ['owner', 'self'] },
      { id: 'email', label: 'Your email', value: 'alice@example.com', when: ['owner', 'self'] },
      { id: 'machine', label: 'Name', value: 'ci', when: ['owner', 'direct', 'aws', 'gcp', 'azure'] },
      { id: 'tag', label: 'Tag, if you like', value: '', optional: true },
      { id: 'arn', label: 'ARN of the KMS key', value: 'arn:aws:kms:REGION:ACCOUNT:key/ID', when: ['owner', 'aws'] },
      { id: 'resource', label: 'Name of the KMS key', value: 'projects/PROJECT/locations/global/keyRings/RING/cryptoKeys/KEY', when: ['owner', 'gcp'] },
      { id: 'url', label: 'Address of the key vault', value: 'https://NAME.vault.azure.net/', when: ['owner', 'azure'] },
      { id: 'cloudKey', label: 'Name of the key', value: 'KEY', when: ['owner', 'azure'] },
      { id: 'add', label: 'Add it to the profile', value: '', check: true, when: ['owner', 'direct', 'aws', 'gcp', 'azure'] },
    ],
    command: ({ owner = 'self', name, email, machine, tag, arn, resource, url, cloudKey, add }) =>
      owner === 'self'
        ? [`slv env new self${option('--name', name)}${option('--email', email)}${option('--tags', tag)}`]
        : [
            `slv env new service ${owner}${option('--name', machine)}${option('--tags', tag)}${
              owner === 'aws' ? option('--arn', arn) : owner === 'gcp' ? option('--resource-name', resource) : owner === 'azure' ? option('--vault-url', url) + option('--key-name', cloudKey) : ''
            }${add ? ' --add' : ''}`,
          ],
    note: ({ owner }) =>
      owner === 'self'
        ? 'SLV asks for a password that protects your key.'
        : owner === 'direct'
          ? 'SLV shows the secret key once. Save it as SLV_ENV_SECRET_KEY on the machine.'
          : 'SLV prints a secret binding. Set it as SLV_ENV_SECRET_BINDING on the machine.',
  },
  {
    id: 'create',
    title: 'Create a vault',
    icon: 'file',
    fields: [vault, ...reader('First reader', 'self')],
    command: (values) => [`slv vault new${option('-v', values.vault)}${readerOption(values)}`],
    note: () => 'You can add more readers now by adding more options, or at any time later.',
  },
  {
    id: 'add',
    title: 'Add secrets',
    icon: 'plus',
    fields: [
      vault,
      {
        id: 'source',
        label: 'Where is the value?',
        value: 'ask',
        options: [
          ['ask', 'I type it'],
          ['file', 'In a file'],
          ['random', 'Make a random one'],
          ['env', 'In a .env file, with others'],
        ],
      },
      { id: 'name', label: 'Name', value: 'STRIPE_KEY', when: ['source', 'ask', 'file', 'random'] },
      { id: 'file', label: 'File', value: 'server.key', when: ['source', 'file'] },
      { id: 'env', label: 'File', value: '.env', when: ['source', 'env'] },
      { id: 'force', label: 'Replace what exists', value: '', check: true },
    ],
    command: ({ vault: file, source, name, file: from, env, force }) => {
      const put = `slv vault put${option('-v', file)}`;
      const end = force ? ' --force' : '';
      const named = `${put}${option('-n', name)}`;
      if (source === 'env') return [`${put}${option('--file', env)}${end}`];
      if (source === 'file') return [`${named} --value -${end} < ${quote(from)}`];
      if (source === 'random') return [`openssl rand -hex 32 | tr -d '\\n' | ${named} --value -${end}`];
      return [`${named}${end}`];
    },
    note: ({ source }) => (source === 'ask' ? 'SLV asks for the value and keeps it invisible.' : 'The value does not show up in the history of your shell.'),
  },
  {
    id: 'use',
    title: 'Use secrets',
    icon: 'play',
    fields: [
      vault,
      {
        id: 'how',
        label: 'What for?',
        value: 'run',
        options: [
          ['run', 'Start a program'],
          ['one', 'Read one value'],
          ['json', 'Read all, as JSON'],
          ['deref', 'Fill in a file'],
        ],
      },
      { id: 'program', label: 'Program', value: 'npm start', when: ['how', 'run'] },
      { id: 'prefix', label: 'Prefix for the names', value: '', optional: true, when: ['how', 'run'] },
      { id: 'name', label: 'Name', value: 'STRIPE_KEY', when: ['how', 'one'] },
      { id: 'file', label: 'File', value: 'config.yaml', when: ['how', 'deref'] },
    ],
    command: ({ vault: file, how, program, prefix, name, file: target }) => {
      const from = option('-v', file);
      if (how === 'one') return [`slv vault get${from}${option('-n', name)}`];
      if (how === 'json') return [`slv vault get${from} --format json`];
      if (how === 'deref') return [`slv vault deref${from}${option('--file', target)}`];
      return [`slv vault run${from}${option('--prefix', prefix)} -- ${program}`];
    },
    note: ({ how }) =>
      ({
        run: 'The program gets the values as environment variables. Nothing is written to disk.',
        one: 'The value goes to the output, so other programs can use it too.',
        json: 'Every programming language can read this.',
        deref: 'The file has real values afterwards. Never commit it.',
      })[how ?? 'run'] ?? '',
  },
  {
    id: 'grant',
    title: 'Give access',
    icon: 'people',
    fields: [vault, ...reader('To whom?', 'name')],
    command: (values) => [`slv vault access grant${option('-v', values.vault)}${readerOption(values)}`],
    note: () => 'You need a key that can open the vault. Commit the file afterwards.',
  },
  {
    id: 'revoke',
    title: 'Take access away',
    icon: 'close',
    fields: [vault, ...reader('From whom?', 'name')],
    command: (values) => [`slv vault access rm${option('-v', values.vault)}${readerOption(values)}`],
    note: () => 'The vault gets a new key. Change the secrets too, because old versions stay readable for this reader.',
  },
  {
    id: 'kubernetes',
    title: 'Deploy to a cluster',
    icon: 'cube',
    fields: [vault, { id: 'secret', label: 'Name of the secret', value: 'shop' }, { id: 'namespace', label: 'Namespace', value: 'web' }],
    command: ({ vault: file, secret, namespace }) => {
      const target = option('-v', file);
      return [
        `slv vault access grant${target} --env-k8s`,
        `slv vault update${target}${option('--name', secret)}${option('--k8s-namespace', namespace)}`,
        `kubectl apply -f ${quote(file)}`,
      ];
    },
    note: () => 'The operator in the cluster turns the vault into a normal secret.',
  },
];

/** The commands for what somebody has filled in. */
export function compose({ fields, command }: Task, values: Values): string {
  const complete = fields.map(({ id, value, optional, check }): [string, string] => [id, values[id]?.trim() || (optional || check ? '' : value)]);
  return command(Object.fromEntries(complete)).join('\n');
}

export const defaults = (task: Task): Values => Object.fromEntries(task.fields.map(({ id, value }) => [id, value]));

export const isVisible = ({ when }: Field, values: Values): boolean => !when || when.slice(1).includes(values[when[0]] ?? '');
