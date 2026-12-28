import { execFileSync } from 'node:child_process';

/** What the content is written for. Builds of a fork replace it with their own repository and address. */
const ORIGINAL = { repository: 'amagioss/slv', url: 'https://slv.sh' };

function git(...args: string[]): string {
  try {
    return execFileSync('git', args, { cwd: import.meta.dirname, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  } catch {
    return '';
  }
}

function findRepository(): string {
  const remote = git('config', '--get', 'remote.origin.url').match(/github\.com[:/]([^/]+\/[^/]+?)(?:\.git)?$/);
  return process.env.GITHUB_REPOSITORY || remote?.[1] || ORIGINAL.repository;
}

const repository = findRepository();
const owner = repository.split('/')[0] ?? '';
const origin = (process.env.SLV_SITE_URL?.trim() || ORIGINAL.url).replace(/\/+$/, '');
const folder = (process.env.SLV_BASE_URL ?? '').trim().replace(/^\/+|\/+$/g, '');
const base = folder ? `/${folder}/` : '/';

export const site = {
  name: 'SLV',
  longName: 'Secure Local Vault',
  repository,
  github: `https://github.com/${repository}`,
  origin,
  base,
  /** True for the address that the content is written for, and not for the site of a fork. */
  isOriginal: origin + base === `${ORIGINAL.url}/`,
  /** A path on this site, for links in pages: `/docs/` or `/slv/docs/`. */
  path: (path = ''): string => base + path.replace(/^\//, ''),
  /** The full address of a page, for search engines and agents. */
  url: (path = ''): string => origin + base + path.replace(/^\//, ''),
};

/** Points commands and links in the content to the repository and the site that are being built. */
export const localize = (text: string): string =>
  text
    .replaceAll(`ghcr.io/${ORIGINAL.repository}`, `ghcr.io/${repository.toLowerCase()}`)
    .replaceAll(`${ORIGINAL.repository}/slv`, `${owner}/slv/slv`)
    .replaceAll(ORIGINAL.repository, repository)
    .replaceAll(ORIGINAL.url, origin + base.slice(0, -1));

/** The day a file was last changed, for search engines. */
export const changedOn = (file: string): string =>
  git('log', '-1', '--format=%cs', '--', file) || new Date().toISOString().slice(0, 10);
